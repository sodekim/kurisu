#!/usr/bin/env bash
# Reproduces the wayfinder #14 prototype check.
# Needs: mise (temurin-8), cargo (rustc 1.100), python, Git Bash.
set -euo pipefail
cd "$(dirname "$0")"

JAVA="java@temurin-8.0.504+1"
JAVAC=(mise x "$JAVA" -- javac -J-Duser.language=en -encoding UTF-8)
JAVAP=(mise x "$JAVA" -- javap -J-Duser.language=en)
BIN=./target/release/skeleton-pipeline

cargo build --release --quiet

rm -rf work
mkdir -p work/classes work/gen work/gen-classes

echo "== 1. compile sample sources with javac 8"
mapfile -t sources < <(find samples -name '*.java' | sort)
"${JAVAC[@]}" -g -d work/classes "${sources[@]}"

echo "== 2. generate skeletons"
for f in $(find work/classes -name '*.class' | sort); do
  "$BIN" --out work/gen "$f" >/dev/null
done

echo "== 3. compile generated skeletons with javac 8"
mapfile -t generated < <(find work/gen -name '*.java' | sort)
"${JAVAC[@]}" -d work/gen-classes "${generated[@]}"

echo "== 4. compare public/protected API descriptors"
for f in $(find work/classes -name '*.class' | sort); do
  internal=${f#work/classes/}
  internal=${internal%.class}
  class=${internal//\//.}
  "${JAVAP[@]}" -protected -s -classpath work/classes "$class" | tail -n +2 > work/orig.api
  "${JAVAP[@]}" -protected -s -classpath work/gen-classes "$class" | tail -n +2 > work/gen.api
  if ! diff -q work/orig.api work/gen.api >/dev/null; then
    echo "  API mismatch: $class"
    diff -u work/orig.api work/gen.api || true
    exit 1
  fi
  echo "  API OK: $class"
done

echo "== 5. probe: constructor super() dependency (expected failure)"
mkdir -p work/probe/classes work/probe/gen work/probe/out
"${JAVAC[@]}" -g -d work/probe/classes probes/*.java
"$BIN" --out work/probe/gen work/probe/classes/probe/Child.class >/dev/null
if "${JAVAC[@]}" -classpath work/probe/classes -d work/probe/out work/probe/gen/probe/Child.java 2>work/probe/child.err; then
  echo "  UNEXPECTED: Child skeleton compiled"
  exit 1
else
  grep -q "constructor Base" work/probe/child.err
  echo "  expected failure: implicit super() cannot call Base(int)"
fi

echo "== 6. probe: JDK 8 classes"
RT="$(mise where "$JAVA")/jre/lib/rt.jar"
mkdir -p work/jdk/classes work/jdk/gen work/jdk/out
python - "$RT" work/jdk/classes <<'PY'
import pathlib
import sys
import zipfile

rt, out = sys.argv[1], pathlib.Path(sys.argv[2])
for name in [
    "java/lang/String.class",
    "java/util/AbstractList.class",
    "java/util/ArrayList.class",
    "java/util/Collections.class",
    "java/util/HashMap.class",
]:
    target = out / name
    target.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(rt) as archive:
        target.write_bytes(archive.read(name))
PY
for f in $(find work/jdk/classes -name '*.class' | sort); do
  "$BIN" --out work/jdk/gen "$f" >/dev/null
done
for name in java/lang/String java/util/AbstractList java/util/ArrayList java/util/Collections; do
  if "${JAVAC[@]}" -d work/jdk/out "work/jdk/gen/$name.java" 2>work/jdk/err.txt; then
    echo "  OK: $name"
  else
    echo "  FAIL: $name"
    head -5 work/jdk/err.txt
    exit 1
  fi
done
# HashMap's own fields and methods mention its nested Node/TreeNode, so a
# single-class source has no declaration for them.
if "${JAVAC[@]}" -d work/jdk/out work/jdk/gen/java/util/HashMap.java 2>work/jdk/hashmap.err; then
  echo "  UNEXPECTED: HashMap skeleton compiled"
  exit 1
else
  echo "  expected failure: HashMap needs nested Node/TreeNode declarations"
fi

echo "== 7. MethodParameters names"
mkdir -p work/params/classes
"${JAVAC[@]}" -parameters -g -d work/params/classes samples/demo/Weird.java
"$BIN" work/params/classes/demo/Weird.class | grep -q "int\[\]\[\] src"
echo "  named parameters OK"

echo "ALL CHECKS PASSED"
