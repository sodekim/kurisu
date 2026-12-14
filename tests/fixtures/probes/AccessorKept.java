package demo;

import java.lang.reflect.Field;

/**
 * T0 probe (P5): behaviour plus the identity group (ADR 0019 §6). The identity
 * lines describe the *recompiled* fallback class — a top-level class named after
 * the original binary name whose outer-instance field is not synthetic.
 */
final class AccessorKeptProbe {
    public static void main(String[] args) throws Exception {
        System.out.println("B|K" + new AccessorKept().reader().get());
        Class<?> fallback = Class.forName("demo.AccessorKept$1Reader");
        System.out.println("N|" + fallback.getName());
        System.out.println("R|top=" + (fallback.getEnclosingClass() == null));
        System.out.println("R|anonymous=" + fallback.isAnonymousClass());
        System.out.println("R|local=" + fallback.isLocalClass());
        System.out.println("R|simple=" + fallback.getSimpleName());
        Field outer = null;
        for (Field field : fallback.getDeclaredFields()) {
            if (field.getName().startsWith("this$")) {
                outer = field;
            }
        }
        System.out.println("R|outer=" + (outer != null));
        System.out.println("R|outerSynthetic=" + (outer != null && outer.isSynthetic()));
    }
}
