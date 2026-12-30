#!/bin/sh
# The Definition-of-Done gates, in order, one summary line each:
#   1. cargo fmt --check
#   2. cargo clippy --all-targets -- -D warnings
#   3. cargo test                      (passed / failed / ignored)
#   4. the page harness                (tests/page/page_test.js, macOS JavaScriptCore)
#   5. the test count                  (cargo test -- --list), to prove a move kept every test
#   6. cargo doc --no-deps             (no warnings: every intra-doc link resolves)
#   7. with --shots: tools/screenshots.sh (captures and installs changed docs/images/)
# A gate that fails prints its output (up to 200 lines) under its summary line; the test gate
# prints the failed tests' names, then their messages. Every gate runs, and the script exits 1 if
# any failed.
#
# Builds go to $CARGO_TARGET_DIR if the caller set it (else cargo's default), and the tests'
# scratch files to $TMPDIR if set (else the repo's git-ignored tmp/test-tmp — never the system
# temp folder). Nothing here binds a port; the tests use their own fakes on ephemeral ports and
# screenshots.sh uses only the fixed 47610–47613 ports.
#
# Usage: tools/gates.sh [--shots]
set -u

ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT" || exit 1

SHOTS=0
for arg in "$@"; do
  case $arg in
    --shots) SHOTS=1 ;;
    -h|--help) sed -n '2,19p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "gates.sh: unknown option $arg (try --help)" >&2; exit 2 ;;
  esac
done

if [ -z "${TMPDIR:-}" ]; then
  TMPDIR="$ROOT/tmp/test-tmp"
fi
mkdir -p "$TMPDIR" || exit 1
export TMPDIR

LOG=$(mktemp -d "$TMPDIR/gates.XXXXXX") || exit 1
trap 'rm -rf "$LOG"' EXIT INT TERM

FAILED=0

# report NAME STATUS DETAIL LOGFILE — one line; the log only on failure.
report() {
  if [ "$2" -eq 0 ]; then
    printf 'passed  %-14s %s\n' "$1" "$3"
  else
    printf 'FAILED  %-14s %s\n' "$1" "$3"
    n=$(wc -l < "$4" | tr -d ' ')
    sed -n '1,200p' "$4" | sed 's/^/    | /'
    [ "$n" -gt 200 ] && echo "    | … ($((n - 200)) more lines)"
    FAILED=1
  fi
}

# 1. Formatting.
cargo fmt --check -- --color=never > "$LOG/fmt" 2>&1
st=$?
files=$(grep -c '^Diff in' "$LOG/fmt")
if [ $st -eq 0 ]; then report fmt 0 "" "$LOG/fmt"; else report fmt 1 "(files to format: $files)" "$LOG/fmt"; fi

# 2. Lints.
cargo clippy --all-targets -- -D warnings > "$LOG/clippy" 2>&1
st=$?
errs=$(grep -c '^error' "$LOG/clippy")
if [ $st -eq 0 ]; then report clippy 0 "" "$LOG/clippy"; else report clippy 1 "(errors: $errs)" "$LOG/clippy"; fi

# 3. The Rust tests: sum every "test result:" line. On failure, print the failed tests' names
# first (the indented list under "failures:"), then their messages ("---- <name> stdout ----"
# blocks). A compile error or an abort has neither: drop progress lines before the cap.
cargo test > "$LOG/test" 2>&1
st=$?
sums=$(awk '/^test result:/ { for (i = 1; i <= NF; i++) {
    if ($(i+1) ~ /^passed/) p += $i; if ($(i+1) ~ /^failed/) f += $i; if ($(i+1) ~ /^ignored/) g += $i } }
  END { printf "%d passed, %d failed, %d ignored", p, f, g }' "$LOG/test")
if [ $st -eq 0 ]; then
  report test 0 "$sums" "$LOG/test"
else
  awk '
    /^failures:$/ { list = 1; next }
    list && /^    [^ ]/ { print; next }
    list { list = 0 }
  ' "$LOG/test" > "$LOG/test.names"
  awk '
    /^---- .* stdout ----$/ { show = 1; print; next }
    /^failures:$/ { show = 0 }
    show { print }
  ' "$LOG/test" > "$LOG/test.messages"
  if [ -s "$LOG/test.names" ] || [ -s "$LOG/test.messages" ]; then
    {
      if [ -s "$LOG/test.names" ]; then
        echo "failures:"
        cat "$LOG/test.names"
      fi
      cat "$LOG/test.messages"
    } > "$LOG/test.fail"
  else
    grep -vE '^ +(Compiling|Downloading|Downloaded) |^test .* \.\.\. (ok|ignored)$' \
      "$LOG/test" > "$LOG/test.fail" || true
    [ -s "$LOG/test.fail" ] || cp "$LOG/test" "$LOG/test.fail"
  fi
  report test $st "$sums" "$LOG/test.fail"
fi

# 4. The page harness (needs macOS osascript).
if command -v osascript > /dev/null 2>&1; then
  osascript -l JavaScript tests/page/page_test.js "$ROOT" > "$LOG/page" 2>&1
  st=$?
  line=$(grep -E '^[0-9]+/[0-9]+ checks passed' "$LOG/page" | tail -1)
  [ -n "$line" ] || line="(stopped: $(grep -c '^FAIL' "$LOG/page") checks failed before the error)"
  grep -v '^ok  ' "$LOG/page" > "$LOG/page.fail"   # on failure, show only what failed
  report page $st "$line" "$LOG/page.fail"
else
  echo "FAILED  page           (osascript not found: the page harness needs macOS)" > "$LOG/page"
  report page 1 "(no osascript)" "$LOG/page"
fi

# 5. The test count (the list includes the ignored tests).
cargo test -- --list > "$LOG/list" 2>&1
st=$?
count=$(grep -c ': test$' "$LOG/list")
[ $st -eq 0 ] && [ "$count" -gt 0 ] || st=1
report count $st "$count tests listed" "$LOG/list"

# 6. The rustdoc: a warning (most often a link to an item that moved) fails the gate.
cargo doc --no-deps > "$LOG/doc" 2>&1
st=$?
warns=$(grep '^warning' "$LOG/doc" | grep -vc 'generated [0-9]* warning')
[ "$warns" -eq 0 ] || st=1
if [ $st -eq 0 ]; then report doc 0 "" "$LOG/doc"; else report doc 1 "(warnings: $warns)" "$LOG/doc"; fi

# 7. Screenshots, on request.
if [ $SHOTS -eq 1 ]; then
  tools/screenshots.sh > "$LOG/shots" 2>&1
  st=$?
  summary=$(grep '^done: ' "$LOG/shots" | tail -1)
  if [ -z "$summary" ]; then st=1; summary="done: screenshots gave no summary"; fi
  report shots $st "${summary#done: }" "$LOG/shots"
fi

if [ $FAILED -eq 0 ]; then echo "all gates passed"; else echo "some gates FAILED"; fi
exit $FAILED
