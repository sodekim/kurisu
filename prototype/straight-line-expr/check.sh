#!/usr/bin/env bash
# Reproduces the wayfinder #15 prototype check.
# Needs: mise (temurin-8), cargo, Git Bash.
set -euo pipefail
cd "$(dirname "$0")"

JAVA="java@temurin-8.0.504+1"
JAVAC=(mise x "$JAVA" -- javac -J-Duser.language=en -encoding UTF-8)
JAVA_BIN=(mise x "$JAVA" -- java)
BIN=./target/release/straight-line-expr

cargo build --release --quiet

rm -rf work
mkdir -p work/classes work/gen work/gen-classes work/gen-probe work/probe-classes work/probe-gen work/probe-gen-classes work/probe-out work/probe

echo "== 1. compile sample sources with javac 8"
"${JAVAC[@]}" -g -d work/classes samples/demo/*.java

echo "== 2. generate Java sources from each sample class"
for f in work/classes/demo/*.class; do
  case "$f" in
    *Probe.class) continue ;;
  esac
  "$BIN" --out work/gen "$f" > /dev/null || { echo "  generator failed on $f"; exit 1; }
done
echo "  generated: $(find work/gen -name '*.java' | wc -l) files"

echo "== 3. compile generated sources with javac 8"
"${JAVAC[@]}" -d work/gen-classes work/gen/demo/*.java

echo "== 4. run Probe against original and generated classes, diff output"
"${JAVA_BIN[@]}" -cp work/classes demo.Probe > work/probe-orig.txt
"${JAVAC[@]}" -cp work/gen-classes -d work/probe-gen samples/demo/Probe.java
# Probe references the generated sample classes; the original Probe class is
# not on this classpath.
"${JAVA_BIN[@]}" -cp "work/probe-gen;work/gen-classes" demo.Probe > work/probe-gen.txt
diff -u work/probe-orig.txt work/probe-gen.txt
echo "  runtime output identical"

echo "== 5. probe: branchy methods must be refused with a compilable placeholder"
"${JAVAC[@]}" -g -d work/probe-classes probes/probe/Branchy.java
set +e
"$BIN" --out work/probe-gen work/probe-classes/probe/Branchy.class > /dev/null 2> work/probe/branchy.err
status=$?
set -e
if [ "$status" -ne 4 ]; then
  echo "  UNEXPECTED: expected exit 4 (method-level refusal), got $status"
  exit 1
fi
grep -q "UnsupportedOperationException" work/probe-gen/probe/Branchy.java
"${JAVAC[@]}" -d work/probe-gen-classes work/probe-gen/probe/Branchy.java
echo "  refused with exit 4, placeholder compiles"

echo "== 6. probe: LocalGet read across a store (expected semantic drift)"
"${JAVAC[@]}" -g -d work/probe-classes probes/probe/Hazard.java
"$BIN" --out work/probe-gen work/probe-classes/probe/Hazard.class > /dev/null
cat work/probe-gen/probe/Hazard.java
"${JAVAC[@]}" -d work/probe-gen-classes work/probe-gen/probe/Hazard.java
"${JAVA_BIN[@]}" -cp work/probe-classes probe.Hazard > work/probe/hazard-orig.txt
"${JAVA_BIN[@]}" -cp work/probe-gen-classes probe.Hazard > work/probe/hazard-gen.txt
if diff -q work/probe/hazard-orig.txt work/probe/hazard-gen.txt > /dev/null; then
  echo "  UNEXPECTED: hazard probe matched"
  exit 1
fi
echo "  expected drift: original=$(cat work/probe/hazard-orig.txt) generated=$(cat work/probe/hazard-gen.txt)"

echo "== 7. fallback without debug info (-g:none): names degrade, output still compiles"
mkdir -p work/nog/classes work/nog/gen work/nog/gen-classes
"${JAVAC[@]}" -g:none -d work/nog/classes samples/demo/*.java
for f in work/nog/classes/demo/*.class; do
  case "$f" in
    *Probe.class) continue ;;
  esac
  "$BIN" --out work/nog/gen "$f" > /dev/null
done
"${JAVAC[@]}" -d work/nog/gen-classes work/nog/gen/demo/*.java
echo "  without LVT: parameters become argN, locals vN, temp naming unchanged"

echo "== 8. value DAG / statements dump for one method"
"$BIN" --dump --out work/gen work/classes/demo/Locals.class 2> work/locals.dump > /dev/null
sed -n '/method Locals.squareSum/,/method Locals.chain/p' work/locals.dump | head -20

echo "ALL CHECKS PASSED"
