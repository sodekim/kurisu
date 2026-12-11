#!/usr/bin/env bash
# Reproduces the wayfinder #55 prototype check.
# Needs: mise (temurin-8), cargo, Git Bash.
set -euo pipefail
cd "$(dirname "$0")"

JAVA="java@temurin-8.0.504+1"
JAVAC=(mise x "$JAVA" -- javac -J-Duser.language=en -encoding UTF-8)
JAVA_RUN=(mise x "$JAVA" -- java)

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

contains() {
    grep -Fq "$2" "$1" || fail "missing in $1: $2"
}

absent() {
    if grep -Fq "$2" "$1"; then
        fail "unexpected in $1: $2"
    fi
}

cargo build --release --quiet

rm -rf work
mkdir -p work/classes work/gen work/gen-classes
mkdir -p work/probes work/probe-gen work/snapshot work/fail

echo "== 1. compile fixtures with javac 8"
"${JAVAC[@]}" -g -source 8 -target 8 -d work/classes fixtures/fixtures/*.java

echo "== 2. inline local/anonymous classes back into the host"
./target/release/local-anon-inline-probe --in work/classes --out work/gen | tee work/report.txt

echo "== 3. report shape"
G=work/gen/fixtures
grep -q "written=15 failed=0" work/report.txt || fail "expected 15 hosts written"
[ "$(grep -c 'inline folded=' work/report.txt)" -eq 16 ] || fail "expected 16 inlined nested classes"
if grep -q unsupported work/report.txt; then
    fail "unexpected unsupported nested class"
fi
# No synthetic capture field or constructor parameter may survive in source.
if grep -RInE --exclude=LocalUnusedCapture.java 'val\$|this\$|\$[0-9]' work/gen > work/synthetic.txt; then
    cat work/synthetic.txt
    fail "synthetic capture names leaked into generated source"
fi
# A never-instantiated local class has no call site to read the capture value
# from; the prototype keeps the field/parameter (degraded) and moves the
# prologue assignment after super() so the constructor is legal source.
contains "$G/LocalUnusedCapture.java" "final int val\$a;"
contains "$G/LocalUnusedCapture.java" "Never(int arg1)"
contains "$G/LocalUnusedCapture.java" "super();"
contains "$G/LocalUnusedCapture.java" "this.val\$a = arg1;"

contains "$G/AnonCapture.java" "new Runnable() {"
contains "$G/AnonCapture.java" "AnonCapture.this.field + b + AnonCapture.sfield"
absent "$G/AnonCapture.java" "val\$b"
contains "$G/LocalCapture.java" "class Local {"
contains "$G/LocalCapture.java" "Local l = new Local();"
contains "$G/LocalCapture.java" "new Local().v()"
absent "$G/LocalCapture.java" "val\$a"
contains "$G/CtorAnon.java" "new Base(n + 1) {"
contains "$G/CtorAnon.java" "Trace.add(n);"
contains "$G/CtorAnon.java" "return this.value + n;"
contains "$G/InitHost.java" "class L {"
contains "$G/InitHost.java" "class S {"
contains "$G/InitHost.java" "static {"
contains "$G/InitHost.java" "InitHost.this.seed"
contains "$G/AnonField.java" "AnonField.this.seed"
contains "$G/LocalUnused.java" "class Never {"
contains "$G/LocalCtor.java" "class L {"
contains "$G/LocalCtor.java" "new L(3)"
absent "$G/LocalCtor.java" "new L(3, a)"
contains "$G/AnonArg.java" "AnonArg.take(new Runnable() {"
contains "$G/AnonReturn.java" "return new Runnable() {"
contains "$G/AnonCtorHost.java" "AnonCtorHost.this.field + p"
contains "$G/AnonOuterValue.java" "Trace.add(AnonOuterValue.id(AnonOuterValue.this))"
contains "$G/LocalInCtor.java" "class L {"
contains "$G/LocalInCtor.java" "new L()"
contains "$G/LocalRunnable.java" "class L implements Runnable {"
contains "$G/LocalRunnable.java" "public void run()"
contains "$G/AnonSnapshotLocal.java" "int x = Trace.next();"
contains "$G/AnonSnapshotLocal.java" "Trace.add(x);"
echo "  shapes ok (no val\$/this\$ left)"

echo "== 4. compile generated sources with javac 8"
"${JAVAC[@]}" -g -cp work/classes -d work/gen-classes "$G"/*.java

echo "== 5. run original vs generated classes"
"${JAVA_RUN[@]}" -cp work/classes fixtures.Run > work/orig.txt
"${JAVA_RUN[@]}" -cp "work/gen-classes;work/classes" fixtures.Run > work/gen.txt
if ! diff --strip-trailing-cr -u work/orig.txt work/gen.txt; then
    fail "fixture trace mismatch"
fi
echo "  traces match ($(wc -l < work/orig.txt) lines, $(grep '^calls=' work/orig.txt))"

echo "== 6. expected-boundary probes"
probe() {
    local name="$1"
    local diagnostic="$2"
    mkdir -p "work/probes/$name"
    "${JAVAC[@]}" -g -source 8 -target 8 -d "work/probes/$name" "probes/$name/$name"/*.java
    set +e
    ./target/release/local-anon-inline-probe \
        --in "work/probes/$name" --out "work/probe-gen/$name" \
        > "work/probes/$name.txt"
    local code=$?
    set -e
    [ "$code" -eq 4 ] || fail "$name: expected exit 4, got $code"
    grep -Fq "$diagnostic" "work/probes/$name.txt" \
        || fail "$name: expected diagnostic $diagnostic"
    echo "  $name -> $diagnostic"
}

probe lambda LocalClassInLambda
probe enumhost EnumConstantHostUnsupported
probe privateaccess NeedsAccessor
probe thisdeleg CaptureViaThisDelegation
probe nested "nested host"
probe unusedinit LocalClassUnhosted

echo "== 7. snapshot counterexample (safe local vs inlined call)"
"${JAVAC[@]}" -g -source 8 -target 8 -d work/snapshot probes/snapshot/snapshot/*.java
"${JAVA_RUN[@]}" -cp work/snapshot snapshot.SnapshotProbe > work/snapshot.txt
grep -Fq "safe-calls=1" work/snapshot.txt || fail "safe snapshot should evaluate once"
grep -Fq "unsafe-calls=2" work/snapshot.txt || fail "inlined call should evaluate per run()"
echo "  safe evaluates once, inlined call evaluates per use"

echo "== 8. effectively-final guard (javac must reject the output form)"
if "${JAVAC[@]}" -g -source 8 -target 8 -d work/fail probes/fail/fail/*.java > work/fail.txt 2>&1; then
    fail "expected javac to reject Reassigned.java"
fi
grep -Fq "effectively final" work/fail.txt || fail "unexpected javac error"
echo "  reassigned capture rejected by javac"

echo "ALL CHECKS PASSED"
