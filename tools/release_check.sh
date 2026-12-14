#!/usr/bin/env bash
# Release acceptance checks (#39, spec §9.6): release build + CLI exit-code
# matrix + the full T2 corpus run, which carries the whole-tree `javac` gate
# (v0.3's head-line metric, ADR 0032).
#
# Local-only: uses the extracted corpus/edge classes for the 4/5 cases and the
# local-only corpus for T2. The T2 step runs by default; `KURISU_RELEASE_SKIP_T2=1`
# is the only way to skip it, and the script then ends with a loud warning.
set -euo pipefail
cd "$(dirname "$0")/.."

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*) BIN="target/release/kurisu.exe" ;;
  *) BIN="target/release/kurisu" ;;
esac
WORK="target/release-check"
rm -rf "$WORK"
mkdir -p "$WORK"

cargo build --release

pass=0
fail=0
record() {
  if [ "$1" -eq 0 ]; then
    pass=$((pass + 1))
    printf 'PASS  %s\n' "$2"
  else
    fail=$((fail + 1))
    printf 'FAIL  %s\n' "$2"
  fi
}

run_code() {
  local expected="$1" label="$2"
  shift 2
  set +e
  "$BIN" "$@" >"$WORK/stdout" 2>"$WORK/stderr"
  local code=$?
  set -e
  if [ "$code" -eq "$expected" ]; then
    record 0 "$label (exit $code, expected $expected)"
  else
    record 1 "$label (exit $code, expected $expected)"
  fi
}

# The version is read from the crate manifest: `.mise.toml` and `Cargo.toml`
# are the only version sources (spec §9.6), so this assertion can never drift
# into the hard-coded value it used to be.
VERSION="$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
if [ -z "$VERSION" ]; then
  echo "cannot read the version from Cargo.toml" >&2
  exit 1
fi

if [ ! -f "corpus/edge/classes/javac8/edge/Enums.class" ]; then
  echo "missing corpus/edge classes; run python corpus/edge/generate.py first" >&2
  exit 1
fi

run_code 0 "--help" --help
run_code 0 "--help short-circuits other args" --help --nope
run_code 0 "--version" --version
run_code 0 "--version short-circuits other args" --version ignored
if [ "$("$BIN" --version)" = "kurisu $VERSION" ]; then
  record 0 "--version text (kurisu $VERSION)"
else
  record 1 "--version text (got '$("$BIN" --version)', expected 'kurisu $VERSION')"
fi
run_code 2 "no arguments"
run_code 2 "unknown option" --nope
run_code 2 "multiple inputs" one.class two.class
run_code 2 "--dump with -o" --dump=cfg -o "$WORK/x" corpus/edge/classes/javac8/edge/Arrays.class
run_code 2 "--dump-after without body" --dump=cfg --dump-after=names corpus/edge/classes/javac8/edge/Arrays.class
run_code 2 "unknown dump kind" --dump=nope corpus/edge/classes/javac8/edge/Arrays.class
run_code 2 "invalid struct-limit" --struct-limit=x corpus/edge/classes/javac8/edge/Arrays.class
: >"$WORK/not-a-dir"
run_code 2 "out is a file" -o "$WORK/not-a-dir" missing.class
run_code 3 "missing input" definitely-not-here.class
run_code 3 "double dash treats --help as input" -- --help

printf '\xca\xfe\xba\xbe\x00\x00\x00\x33' >"$WORK/Old.class"
run_code 3 "non-52 class" "$WORK/Old.class"

run_code 0 "structured class exits 0" -o "$WORK/zero" corpus/edge/classes/javac8/edge/Synchronized.class
run_code 4 "method placeholder exits 4" -o "$WORK/four" corpus/edge/classes/javac8/edge/Enums.class
if find "$WORK/four" -name '*.java' | grep -q .; then
  record 0 "exit 4 writes source"
else
  record 1 "exit 4 writes source"
fi

rm -rf "$WORK/five"
run_code 5 "class-level failure exits 5" -o "$WORK/five" 'corpus/edge/classes/javac8/edge/Anonymous$1.class' 
if [ ! -s "$WORK/stdout" ] && ! find "$WORK/five" -name '*.java' 2>/dev/null | grep -q .; then
  record 0 "exit 5 writes no stdout and no file"
else
  record 1 "exit 5 writes no stdout and no file"
fi

set +e
"$BIN" corpus/edge/classes/javac8/edge/Arrays.class --dump=body >"$WORK/dump" 2>"$WORK/dump.err"
code=$?
set -e
if [ "$code" -eq 0 ] && grep -q '^body ' "$WORK/dump"; then
  record 0 "dump body"
else
  record 1 "dump body (exit $code)"
fi

if "$BIN" corpus/edge/classes/javac8/edge/Arrays.class --dump=body --dump-after=names >"$WORK/dump2" 2>/dev/null; then
  record 0 "dump-after names"
else
  record 1 "dump-after names"
fi

run_code 0 "struct-limit=0 without handlers" --struct-limit=0 -o "$WORK/limit0" corpus/edge/classes/javac8/edge/Arrays.class
run_code 4 "struct-limit=0 with handlers" --struct-limit=0 -o "$WORK/limit1" corpus/edge/classes/javac8/edge/TryFinally.class
if grep -q 'StructDispatchUnsound' "$WORK/stderr"; then
  record 0 "struct-limit=0 handler reason code"
else
  record 1 "struct-limit=0 handler reason code"
fi

if python tools/check_no_unwrap.py; then
  record 0 "product code has no unwrap/expect"
else
  record 1 "product code has no unwrap/expect"
fi

# The full T2 run, with the whole-tree `javac 8` gate (spec §9.4). It compares
# against `corpus/baseline.toml` and never writes it: `KURISU_T2_UPDATE` is
# reserved for a reviewed, separate signature commit (ADR 0026 §6).
if [ "${KURISU_RELEASE_SKIP_T2:-0}" = "1" ]; then
  :
elif cargo test --release --test t2 -- --ignored --nocapture; then
  record 0 "T2 full corpus run (including the compile gate)"
else
  record 1 "T2 full corpus run (including the compile gate)"
fi

printf '\n%d passed, %d failed\n' "$pass" "$fail"
if [ "${KURISU_RELEASE_SKIP_T2:-0}" = "1" ]; then
  printf '\n'
  printf '!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!\n'
  printf '!! T2 SKIPPED: KURISU_RELEASE_SKIP_T2=1                                  !!\n'
  printf '!! The compile gate (v0.3 headline metric) did NOT run. This run proves   !!\n'
  printf '!! the CLI exit-code matrix only; it is not a release acceptance.        !!\n'
  printf '!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!\n'
fi
[ "$fail" -eq 0 ]
