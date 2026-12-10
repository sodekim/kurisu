#!/usr/bin/env bash
# Reproduces the wayfinder #16 prototype check.
# Needs: mise (temurin-8), cargo, Git Bash.
set -euo pipefail
cd "$(dirname "$0")"

JAVA="java@temurin-8.0.504+1"
JAVAC=(mise x "$JAVA" -- javac -J-Duser.language=en -encoding UTF-8)
JAVA_RUN=(mise x "$JAVA" -- java)

cargo build --release --quiet

rm -rf work/classes work/gen work/gen-classes
mkdir -p work/classes work/gen work/gen-classes

echo "== 1. compile fixtures and harness with javac 8"
mapfile -t fixture_sources < <(find fixtures -name '*.java' | sort)
"${JAVAC[@]}" -g -d work/classes "${fixture_sources[@]}"

echo "== 2. lift, structure, emit"
cargo run --release --quiet -- --fixtures work/classes --out work/gen | tee work/report.txt

echo "== 3. compile generated sources with javac 8"
"${JAVAC[@]}" -cp work/classes -d work/gen-classes \
  work/gen/Hand.java work/gen/HandCheck.java work/gen/Trace.java \
  work/gen/fixtures/Fixtures.java

echo "== 4. run the same fixture harness against original and decompiled"
"${JAVA_RUN[@]}" -cp work/classes fixtures.Harness > work/orig-fixtures.txt
"${JAVA_RUN[@]}" -cp "work/gen-classes;work/classes" fixtures.Harness > work/gen-fixtures.txt
if ! diff -u work/orig-fixtures.txt work/gen-fixtures.txt; then
  echo "FIXTURE TRACE MISMATCH"
  exit 1
fi
echo "  fixture traces match ($(wc -l < work/orig-fixtures.txt) cases)"

echo "== 5. run hand CFG interpreter vs emitted Java"
"${JAVA_RUN[@]}" -cp work/gen-classes HandCheck > work/gen-hand.txt
if ! diff --strip-trailing-cr -u work/gen/expected-hand.txt work/gen-hand.txt; then
  echo "HAND CFG TRACE MISMATCH"
  exit 1
fi
echo "  hand traces match ($(wc -l < work/gen/expected-hand.txt) cases)"

echo "== 6. fallback levels"
if grep -E '^fixture ' work/report.txt | grep -vq 'fallback=none'; then
  echo "FIXTURE FELL BACK:"
  grep -E '^fixture ' work/report.txt | grep -v 'fallback=none'
  exit 1
fi
echo "  fixtures structured without D/S"
grep -E '^hand ' work/report.txt | sed 's/ dump=.*//' | sed 's/^/  /'

echo "ALL CHECKS PASSED"
