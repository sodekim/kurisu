//! `lambda` stage: recognize `LambdaMetafactory` call sites and rewrite the
//! `InvokeKind::Dynamic` values into `ValueOp::Lambda` / `ValueOp::MethodRef`.
//!
//! Recognition follows ADR 0008 §1: only the real
//! `java/lang/invoke/LambdaMetafactory` bootstrap with the `metafactory` /
//! `altMetafactory` argument protocol. Anything else stays `Dynamic` and the
//! call site is rejected (`Unrepresentable`), never guessed.
//!
//! The lambda body is a finished IR-B body produced by recursively running the
//! whole per-method pipeline. The recursion is injected through
//! `MethodDecompiler` so this module never depends on the driver.

use std::sync::Arc;

use crate::diag::{Budget, DiagCode, DiagError, Stage};
use crate::ir::body::Body;
use crate::ir::value::{
    EffectMask, ErasedSam, LambdaBody, LocalId, MethodRefForm, MethodRefInfo, Value, ValueArena,
    ValueOp,
};
use crate::model::{
    AccessFlags, BootstrapArg, BootstrapRef, ClassFile, ClassRef, InvokeKind, MethodDescriptor,
    MethodHandleRef, MethodInfo, RefKind,
};

pub(crate) const LAMBDA_METAFACTORY: &str = "java/lang/invoke/LambdaMetafactory";

const FLAG_SERIALIZABLE: i32 = 1;
const FLAG_MARKERS: i32 = 2;
const FLAG_BRIDGES: i32 = 4;

/// Recursive per-method decompiler used to build lambda bodies.
pub(crate) trait MethodDecompiler {
    fn decompile_lambda_body(&mut self, target: &MethodHandleRef) -> Result<Body, DiagError>;
}

/// One validated bootstrap argument protocol.
struct Site<'a> {
    /// The erased SAM signature (`samMethodType`).
    sam: &'a MethodDescriptor,
    /// The implementation method (`implMethod`).
    impl_method: &'a MethodHandleRef,
    /// The instantiated generic signature (`instantiatedMethodType`).
    instantiated: &'a MethodDescriptor,
    markers: Vec<ClassRef>,
    /// A `FLAG_BRIDGES` entry disagrees with `instantiatedMethodType` in
    /// arity or return type (ADR 0008 §6): lambda syntax cannot express the
    /// site and it needs the anonymous-class fallback.
    bridges_incompatible: bool,
}

/// Lower every recognized call site in `values`. Unrecognized sites are
/// rejected; the function never leaves a `Dynamic` invoke behind.
pub(crate) fn lower<D: MethodDecompiler>(
    values: &mut ValueArena,
    class: &ClassFile,
    budget: &Budget,
    depth: usize,
    decompiler: &mut D,
) -> Result<(), DiagError> {
    for index in 0..values.values.len() {
        let Some(site) = dynamic_site(&values.values[index]) else {
            continue;
        };
        let bci = values.values[index].bci;
        let call_args = values.values[index].args.clone();
        let (desc, sam_name) = match &values.values[index].op {
            ValueOp::Invoke { desc, name, .. } => (desc.clone(), name.clone()),
            _ => continue,
        };
        let site = recognize(site, bci)?;
        let impl_lookup = find_method(class, site.impl_method);
        let is_lambda_body = impl_lookup.is_some_and(|method| {
            site.impl_method.owner == class.this_class
                && method.flags.contains(AccessFlags::SYNTHETIC)
                && method.code.is_some()
        });
        if site.bridges_incompatible {
            if !is_lambda_body {
                return Err(rejected(
                    bci,
                    "an incompatible FLAG_BRIDGES shape has no anonymous-class fallback for a method reference",
                ));
            }
            if !site.markers.is_empty() {
                // Java 8 only allows intersection casts on lambdas, and an
                // anonymous class cannot add marker interfaces of its own.
                return Err(rejected(
                    bci,
                    "an incompatible FLAG_BRIDGES shape with FLAG_MARKERS has no anonymous-class fallback",
                ));
            }
        }
        let op = if is_lambda_body {
            let lambda = build_lambda(budget, depth, &site, &desc, &sam_name, decompiler, bci)?;
            ValueOp::Lambda(Arc::new(lambda))
        } else {
            let receiver_is_this = call_args.first().is_some_and(|arg| {
                matches!(
                    values.values.get(arg.0 as usize).map(|value| &value.op),
                    Some(ValueOp::LocalGet(local)) if local.slot == 0 && local.version == 0
                )
            });
            let info = build_method_ref(class, &site, &desc, &call_args, receiver_is_this, bci)?;
            ValueOp::MethodRef(Arc::new(info))
        };
        values.values[index].op = op;
        values.values[index].effects = EffectMask::CALLS;
    }
    Ok(())
}

fn dynamic_site(value: &Value) -> Option<&BootstrapRef> {
    match &value.op {
        ValueOp::Invoke {
            kind: InvokeKind::Dynamic { bootstrap },
            ..
        } => Some(bootstrap.as_ref()),
        _ => None,
    }
}

fn recognize<'a>(bootstrap: &'a BootstrapRef, bci: u32) -> Result<Site<'a>, DiagError> {
    if bootstrap.owner.as_str() != LAMBDA_METAFACTORY {
        return Err(rejected(
            bci,
            "call site is not a LambdaMetafactory bootstrap",
        ));
    }
    let (sam, impl_method, instantiated, markers, bridges_incompatible) = match &*bootstrap.name {
        "metafactory" => {
            let (sam, impl_method, instantiated) = metafactory_args(bootstrap, bci)?;
            (sam, impl_method, instantiated, Vec::new(), false)
        }
        "altMetafactory" => alt_metafactory_args(bootstrap, bci)?,
        _ => {
            return Err(rejected(
                bci,
                "bootstrap is neither metafactory nor altMetafactory",
            ))
        }
    };
    if sam.params.len() != instantiated.params.len() {
        return Err(rejected(
            bci,
            "samMethodType and instantiatedMethodType disagree on arity",
        ));
    }
    if !matches!(
        impl_method.kind,
        RefKind::InvokeStatic
            | RefKind::InvokeVirtual
            | RefKind::InvokeSpecial
            | RefKind::InvokeInterface
            | RefKind::NewInvokeSpecial
    ) {
        return Err(rejected(bci, "implMethod reference kind is not supported"));
    }
    Ok(Site {
        sam,
        impl_method,
        instantiated,
        markers,
        bridges_incompatible,
    })
}

type MetafactoryArgs<'a> = (
    &'a MethodDescriptor,
    &'a MethodHandleRef,
    &'a MethodDescriptor,
);

fn metafactory_args(bootstrap: &BootstrapRef, bci: u32) -> Result<MetafactoryArgs<'_>, DiagError> {
    if bootstrap.args.len() != 3 {
        return Err(rejected(
            bci,
            "metafactory expects exactly three static arguments",
        ));
    }
    let sam = match &bootstrap.args[0] {
        BootstrapArg::MethodType(desc) => desc,
        _ => {
            return Err(rejected(
                bci,
                "first metafactory argument is not a MethodType",
            ))
        }
    };
    let impl_method = match &bootstrap.args[1] {
        BootstrapArg::MethodHandle(handle) => handle,
        _ => {
            return Err(rejected(
                bci,
                "second metafactory argument is not a MethodHandle",
            ))
        }
    };
    let instantiated = match &bootstrap.args[2] {
        BootstrapArg::MethodType(desc) => desc,
        _ => {
            return Err(rejected(
                bci,
                "third metafactory argument is not a MethodType",
            ))
        }
    };
    Ok((sam, impl_method, instantiated))
}

type AltMetafactoryArgs<'a> = (
    &'a MethodDescriptor,
    &'a MethodHandleRef,
    &'a MethodDescriptor,
    Vec<ClassRef>,
    bool,
);

fn alt_metafactory_args(
    bootstrap: &BootstrapRef,
    bci: u32,
) -> Result<AltMetafactoryArgs<'_>, DiagError> {
    if bootstrap.args.len() < 4 {
        return Err(rejected(
            bci,
            "altMetafactory expects at least four static arguments",
        ));
    }
    let sam = match &bootstrap.args[0] {
        BootstrapArg::MethodType(desc) => desc,
        _ => {
            return Err(rejected(
                bci,
                "first altMetafactory argument is not a MethodType",
            ))
        }
    };
    let impl_method = match &bootstrap.args[1] {
        BootstrapArg::MethodHandle(handle) => handle,
        _ => {
            return Err(rejected(
                bci,
                "second altMetafactory argument is not a MethodHandle",
            ))
        }
    };
    let instantiated = match &bootstrap.args[2] {
        BootstrapArg::MethodType(desc) => desc,
        _ => {
            return Err(rejected(
                bci,
                "third altMetafactory argument is not a MethodType",
            ))
        }
    };
    let flags = match bootstrap.args[3] {
        BootstrapArg::Int(flags) => flags,
        _ => {
            return Err(rejected(
                bci,
                "fourth altMetafactory argument is not a flags int",
            ))
        }
    };
    if flags & !(FLAG_SERIALIZABLE | FLAG_MARKERS | FLAG_BRIDGES) != 0 {
        return Err(rejected(bci, "altMetafactory flags contain unknown bits"));
    }
    let mut cursor = 4usize;
    let mut markers = Vec::new();
    let mut bridges_incompatible = false;
    if flags & FLAG_MARKERS != 0 {
        let count = count_arg(bootstrap, cursor, bci, "marker")?;
        cursor = cursor.saturating_add(1);
        for _ in 0..count {
            match bootstrap.args.get(cursor) {
                Some(BootstrapArg::Class(marker)) => markers.push(marker.clone()),
                _ => return Err(rejected(bci, "marker list is truncated or mistyped")),
            }
            cursor = cursor.saturating_add(1);
        }
    }
    if flags & FLAG_BRIDGES != 0 {
        let count = count_arg(bootstrap, cursor, bci, "bridge")?;
        cursor = cursor.saturating_add(1);
        for _ in 0..count {
            match bootstrap.args.get(cursor) {
                Some(BootstrapArg::MethodType(bridge)) => {
                    // Compatible bridges are only erasure differences; a
                    // lambda or method reference re-infers them (ADR 0008
                    // §9). An incompatible one needs tier 2 (§6).
                    bridges_incompatible |= !erasure_compatible(bridge, instantiated);
                }
                _ => return Err(rejected(bci, "bridge list is truncated or mistyped")),
            }
            cursor = cursor.saturating_add(1);
        }
    }
    if cursor != bootstrap.args.len() {
        return Err(rejected(
            bci,
            "altMetafactory static arguments have trailing entries",
        ));
    }
    Ok((
        sam,
        impl_method,
        instantiated,
        markers,
        bridges_incompatible,
    ))
}

fn count_arg(
    bootstrap: &BootstrapRef,
    index: usize,
    bci: u32,
    what: &str,
) -> Result<usize, DiagError> {
    match bootstrap.args.get(index) {
        Some(BootstrapArg::Int(count)) if *count >= 0 => Ok(*count as usize),
        _ => Err(rejected(
            bci,
            format!("{what} count is missing or negative"),
        )),
    }
}

fn erasure_compatible(bridge: &MethodDescriptor, instantiated: &MethodDescriptor) -> bool {
    bridge.params.len() == instantiated.params.len()
        && (bridge.ret == instantiated.ret
            || is_object(&bridge.ret)
            || is_object(&instantiated.ret))
}

fn is_object(ty: &crate::model::TypeRef) -> bool {
    matches!(ty, crate::model::TypeRef::Class(class) if class.as_str() == "java/lang/Object")
}

fn find_method<'a>(class: &'a ClassFile, target: &MethodHandleRef) -> Option<&'a MethodInfo> {
    class
        .methods
        .iter()
        .find(|method| method.name == target.name && method.desc == target.desc)
        .map(|method| &**method)
}

#[allow(clippy::too_many_arguments)]
fn build_lambda<D: MethodDecompiler>(
    budget: &Budget,
    depth: usize,
    site: &Site<'_>,
    indy: &MethodDescriptor,
    sam_name: &Arc<str>,
    decompiler: &mut D,
    bci: u32,
) -> Result<LambdaBody, DiagError> {
    if depth >= budget.max_lambda_depth {
        return Err(rejected(
            bci,
            format!(
                "lambda nesting exceeds max_lambda_depth={}",
                budget.max_lambda_depth
            ),
        ));
    }
    let impl_method = site.impl_method;
    let instance = matches!(
        impl_method.kind,
        RefKind::InvokeVirtual | RefKind::InvokeSpecial | RefKind::InvokeInterface
    );
    let sam_arity = site.instantiated.params.len();
    let captures = indy.params.len();
    let expected = captures + sam_arity - usize::from(instance);
    if impl_method.desc.params.len() != expected {
        return Err(rejected(
            bci,
            "impl method arity does not match the capture and SAM parameters",
        ));
    }
    let body = decompiler
        .decompile_lambda_body(impl_method)
        .map_err(|error| {
            rejected(
                bci,
                format!(
                    "lambda body could not be decompiled ({})",
                    error.code.as_str()
                ),
            )
        })?;
    if instance && !body.vars.vars.iter().any(|info| info.is_this) {
        return Err(rejected(bci, "instance lambda body has no `this` local"));
    }
    let mut params: Vec<LocalId> = body
        .vars
        .vars
        .iter()
        .filter(|info| info.is_param)
        .map(|info| info.local)
        .collect();
    params.sort_by_key(|local| local.slot);
    if params.len() < sam_arity {
        return Err(rejected(
            bci,
            "lambda body has fewer parameters than the SAM signature",
        ));
    }
    let params = params.split_off(params.len() - sam_arity);
    let anon = site.bridges_incompatible.then(|| ErasedSam {
        name: Arc::clone(sam_name),
        desc: site.sam.clone(),
    });
    Ok(LambdaBody {
        params,
        body,
        markers: site.markers.clone(),
        anon,
    })
}

fn build_method_ref(
    class: &ClassFile,
    site: &Site<'_>,
    indy: &MethodDescriptor,
    call_args: &[crate::ir::ValueId],
    receiver_is_this: bool,
    bci: u32,
) -> Result<MethodRefInfo, DiagError> {
    let impl_method = site.impl_method;
    let captures = indy.params.len();
    let p = impl_method.desc.params.len();
    let s = site.instantiated.params.len();
    let form = match impl_method.kind {
        RefKind::InvokeStatic => {
            if captures == 0 && s == p {
                Some(MethodRefForm::Type)
            } else {
                None
            }
        }
        RefKind::InvokeVirtual | RefKind::InvokeInterface => {
            if captures == 0 && s == p + 1 {
                Some(MethodRefForm::Type)
            } else if captures == 1 && s == p {
                Some(MethodRefForm::Bound)
            } else {
                None
            }
        }
        RefKind::InvokeSpecial => {
            if captures == 1 && s == p {
                if receiver_is_this && impl_method.owner != class.this_class {
                    Some(MethodRefForm::Super)
                } else {
                    Some(MethodRefForm::Bound)
                }
            } else {
                None
            }
        }
        RefKind::NewInvokeSpecial => {
            if captures == 0 && s == p {
                Some(MethodRefForm::Ctor)
            } else {
                None
            }
        }
    };
    let Some(form) = form else {
        return Err(rejected(
            bci,
            "impl method kind, arity and SAM shape do not agree on a method reference form",
        ));
    };
    if matches!(form, MethodRefForm::Bound | MethodRefForm::Super) && call_args.len() != 1 {
        return Err(rejected(
            bci,
            "bound method reference does not have exactly one receiver",
        ));
    }
    Ok(MethodRefInfo {
        form,
        owner: impl_method.owner.clone(),
        name: impl_method.name.clone(),
        desc: impl_method.desc.clone(),
        markers: site.markers.clone(),
    })
}

fn rejected(bci: u32, message: impl Into<String>) -> DiagError {
    DiagError::new(Stage::Lambda, DiagCode::Unrepresentable, message).at_bci(bci)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desc(text: &str) -> MethodDescriptor {
        MethodDescriptor::parse(text).expect("test descriptor")
    }

    fn handle(kind: RefKind, name: &str, params: &str, ret: &str) -> MethodHandleRef {
        MethodHandleRef {
            kind,
            owner: ClassRef::new("demo/Shapes"),
            name: Arc::from(name),
            desc: desc(&format!("({params}){ret}")),
        }
    }

    fn bootstrap(name: &str, args: Vec<BootstrapArg>) -> BootstrapRef {
        BootstrapRef {
            owner: ClassRef::new(LAMBDA_METAFACTORY),
            name: Arc::from(name),
            desc: desc("(Ljava/lang/invoke/MethodHandles$Lookup;Ljava/lang/String;Ljava/lang/invoke/MethodType;[Ljava/lang/Object;)Ljava/lang/invoke/CallSite;"),
            args,
        }
    }

    fn metafactory_args(impl_kind: RefKind) -> Vec<BootstrapArg> {
        vec![
            BootstrapArg::MethodType(desc("()Ljava/lang/Runnable;")),
            BootstrapArg::MethodHandle(handle(impl_kind, "lambda$0", "", "V")),
            BootstrapArg::MethodType(desc("()V")),
        ]
    }

    #[test]
    fn only_the_real_metafactory_call_site_is_recognized() {
        let valid = bootstrap("metafactory", metafactory_args(RefKind::InvokeStatic));
        assert!(recognize(&valid, 0).is_ok());

        let mut wrong_owner = bootstrap("metafactory", metafactory_args(RefKind::InvokeStatic));
        wrong_owner.owner = ClassRef::new("demo/MyMetafactory");
        assert!(recognize(&wrong_owner, 0).is_err());

        assert!(recognize(
            &bootstrap("other", metafactory_args(RefKind::InvokeStatic)),
            0
        )
        .is_err());
        assert!(recognize(
            &bootstrap("altMetafactory", metafactory_args(RefKind::InvokeStatic)),
            0
        )
        .is_err());
    }

    #[test]
    fn metafactory_arguments_must_have_the_exact_shape() {
        let mut args = metafactory_args(RefKind::InvokeStatic);
        args.push(BootstrapArg::Class(ClassRef::new("java/io/Serializable")));
        assert!(recognize(&bootstrap("metafactory", args), 0).is_err());

        let args = vec![
            BootstrapArg::MethodType(desc("(Ljava/lang/String;)V")),
            BootstrapArg::MethodHandle(handle(RefKind::InvokeStatic, "lambda$0", "", "V")),
            BootstrapArg::MethodType(desc("()V")),
        ];
        // A SAM arity that disagrees with `instantiatedMethodType`.
        assert!(recognize(&bootstrap("metafactory", args), 0).is_err());
    }

    #[test]
    fn alt_metafactory_flags_markers_and_bridges_are_validated() {
        let bridges = || BootstrapArg::MethodType(desc("(Ljava/lang/Object;)Ljava/lang/Object;"));

        let mut flags_ok = metafactory_args(RefKind::InvokeStatic);
        flags_ok.extend([
            BootstrapArg::Int(FLAG_SERIALIZABLE | FLAG_MARKERS),
            BootstrapArg::Int(1),
            BootstrapArg::Class(ClassRef::new("java/io/Serializable")),
        ]);
        let valid = bootstrap("altMetafactory", flags_ok);
        let site = recognize(&valid, 0).expect("valid markers");
        assert_eq!(site.markers, vec![ClassRef::new("java/io/Serializable")]);

        let mut unknown_flag = metafactory_args(RefKind::InvokeStatic);
        unknown_flag.push(BootstrapArg::Int(8));
        assert!(recognize(&bootstrap("altMetafactory", unknown_flag), 0).is_err());

        let mut truncated_markers = metafactory_args(RefKind::InvokeStatic);
        truncated_markers.extend([
            BootstrapArg::Int(FLAG_MARKERS),
            BootstrapArg::Int(2),
            BootstrapArg::Class(ClassRef::new("java/io/Serializable")),
        ]);
        assert!(recognize(&bootstrap("altMetafactory", truncated_markers), 0).is_err());

        let mut compatible = metafactory_args(RefKind::InvokeStatic);
        compatible[0] = BootstrapArg::MethodType(desc("(Ljava/lang/Object;)Ljava/lang/Object;"));
        compatible[2] = BootstrapArg::MethodType(desc("(Ljava/lang/String;)Ljava/lang/String;"));
        compatible.extend([
            BootstrapArg::Int(FLAG_BRIDGES),
            BootstrapArg::Int(1),
            bridges(),
        ]);
        let compatible_site = bootstrap("altMetafactory", compatible);
        let site = recognize(&compatible_site, 0).expect("erasure-only bridge");
        assert!(!site.bridges_incompatible);

        let mut incompatible = metafactory_args(RefKind::InvokeStatic);
        incompatible[0] = BootstrapArg::MethodType(desc("(Ljava/lang/Object;)Ljava/lang/Object;"));
        incompatible[2] = BootstrapArg::MethodType(desc("(Ljava/lang/String;)Ljava/lang/String;"));
        incompatible.extend([
            BootstrapArg::Int(FLAG_BRIDGES),
            BootstrapArg::Int(1),
            BootstrapArg::MethodType(desc("(Ljava/lang/Object;)Ljava/lang/CharSequence;")),
        ]);
        let incompatible_site = bootstrap("altMetafactory", incompatible);
        let site = recognize(&incompatible_site, 0)
            .expect("an incompatible bridge triggers tier 2 instead of rejecting");
        assert!(site.bridges_incompatible);
    }

    #[test]
    fn erasure_compatibility_is_about_shape_not_types() {
        let object_out = desc("(Ljava/lang/Object;)Ljava/lang/Object;");
        let string_out = desc("(Ljava/lang/String;)Ljava/lang/String;");
        assert!(erasure_compatible(&object_out, &string_out));
        assert!(!erasure_compatible(
            &desc("(Ljava/lang/Object;)Ljava/lang/String;"),
            &desc("()Ljava/lang/String;")
        ));
    }
}
