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
# Gate 3 builds the test programs first (cargo test --no-run; a compile error shows its text,
# untimed), then runs them under a 900 s (15 min) limit that covers only the run, not the build.
# Measured 2026-12-31: in CI logs of 2026-12-26 to 30, gate 3 including its build took 2 m 26 s
# to 9 m 21 s on GitHub's macos-26-intel runner; the six failed runs that logged a build time
# show a 2 m 27 s to 4 m 51 s build and a 1 m 23 s to 2 m 41 s test run; a local Mac under heavy
# load (load average ~34) ran the tests in 43 s. 15 min is over 5x the slowest measured test run
# and leaves plenty of room under CI's 60 min job limit for the remaining gates. At the limit the
# test programs and all their children are stopped, the tests still running (taken from Rust's
# "has been running for over 60 seconds" lines) are printed first, then the usual bounded
# output, and the test gate fails. An interrupted run stops them too.
# GATES_TEST_LIMIT overrides the limit, in seconds (a positive integer of at most 5 digits, for
# trying the limit).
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
    -h|--help) sed -n '2,/^# Usage:/p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "gates.sh: unknown option $arg (try --help)" >&2; exit 2 ;;
  esac
done

if [ -z "${TMPDIR:-}" ]; then
  TMPDIR="$ROOT/tmp/test-tmp"
fi
mkdir -p "$TMPDIR" || exit 1
export TMPDIR

TEST_LIMIT=${GATES_TEST_LIMIT:-900}
case $TEST_LIMIT in
  ''|*[!0-9]*) echo "gates.sh: GATES_TEST_LIMIT must be a positive number of seconds" >&2; exit 2 ;;
esac
if [ "${#TEST_LIMIT}" -gt 5 ] || [ "$TEST_LIMIT" -lt 1 ]; then
  echo "gates.sh: GATES_TEST_LIMIT must be a positive number of seconds" >&2
  exit 2
fi

LOG=$(mktemp -d "$TMPDIR/gates.XXXXXX") || exit 1
TEST_PID=""

# The PID and every process below it, one per line.
tree_pids() {
  ps -axo pid=,ppid= | awk -v root="$1" '
    { parent[$1] = $2 }
    END {
      seen[root] = 1
      print root
      changed = 1
      while (changed) {
        changed = 0
        for (p in parent)
          if (!(p in seen) && (parent[p] in seen)) { seen[p] = 1; print p; changed = 1 }
      }
    }'
}

# Stop PID and all its descendants: TERM, wait up to 5 s, then KILL the survivors.
stop_tree() {
  stop_pids=$(tree_pids "$1")
  kill -TERM $stop_pids 2>/dev/null
  stop_wait=0
  while [ "$stop_wait" -lt 5 ]; do
    stop_alive=
    for stop_p in $stop_pids; do
      if kill -0 "$stop_p" 2>/dev/null; then stop_alive="$stop_alive $stop_p"; fi
    done
    [ -z "$stop_alive" ] && return 0
    sleep 1
    stop_wait=$((stop_wait + 1))
  done
  kill -KILL $stop_pids 2>/dev/null
  return 0
}

cleanup() {
  if [ -n "$TEST_PID" ]; then
    stop_tree "$TEST_PID"
    wait "$TEST_PID" 2>/dev/null
    TEST_PID=""
  fi
  rm -rf "$LOG"
}
trap cleanup EXIT
trap 'cleanup; exit 129' HUP
trap 'cleanup; exit 130' INT
trap 'cleanup; exit 143' TERM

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

# 3. The Rust tests: build first, then run under a time limit. On failure, print the failed
# tests' names first (the indented list under "failures:"), then their messages
# ("---- <name> stdout ----" blocks). On a timeout, print the tests still running first. A
# compile error or an abort has neither: drop progress lines before the cap.
cargo test --no-run > "$LOG/test.build" 2>&1 &
TEST_PID=$!
wait "$TEST_PID"
st=$?
TEST_PID=""
if [ $st -ne 0 ]; then
  grep -vE '^ +(Compiling|Downloading|Downloaded) |^test .* \.\.\. (ok|ignored)$' \
    "$LOG/test.build" > "$LOG/test.fail" || true
  [ -s "$LOG/test.fail" ] || cp "$LOG/test.build" "$LOG/test.fail"
  report test $st "0 passed, 0 failed, 0 ignored" "$LOG/test.fail"
else
  cargo test > "$LOG/test" 2>&1 &
  TEST_PID=$!
  test_elapsed=0
  test_timeout=0
  while kill -0 "$TEST_PID" 2>/dev/null; do
    if [ "$test_elapsed" -ge "$TEST_LIMIT" ]; then
      test_timeout=1
      stop_tree "$TEST_PID"
      break
    fi
    sleep 1
    test_elapsed=$((test_elapsed + 1))
  done
  wait "$TEST_PID"
  st=$?
  TEST_PID=""
  sums=$(awk '/^test result:/ { for (i = 1; i <= NF; i++) {
      if ($(i+1) ~ /^passed/) p += $i; if ($(i+1) ~ /^failed/) f += $i; if ($(i+1) ~ /^ignored/) g += $i } }
    END { printf "%d passed, %d failed, %d ignored", p, f, g }' "$LOG/test")
  if [ $st -eq 0 ]; then
    report test 0 "$sums" "$LOG/test"
  elif [ $test_timeout -eq 1 ] && [ $st -ge 128 ]; then
    awk '
      /^test .* has been running for over [0-9]+ seconds$/ {
        name = $0
        sub(/^test /, "", name)
        sub(/ has been running for over [0-9]+ seconds$/, "", name)
        sub(/ - should panic$/, "", name)
        if (!(name in slow)) { slow[name] = 1; order[++n] = name }
        next
      }
      /^test .* \.\.\. / {
        name = $0
        sub(/^test /, "", name)
        sub(/ \.\.\. .*$/, "", name)
        sub(/ - should panic$/, "", name)
        ended[name] = 1
      }
      END { for (i = 1; i <= n; i++) if (!(order[i] in ended)) print "    " order[i] }
    ' "$LOG/test" > "$LOG/test.running"
    {
      if [ -s "$LOG/test.running" ]; then
        echo "tests still running at the ${TEST_LIMIT}s limit:"
        cat "$LOG/test.running"
      else
        echo "tests did not end within the ${TEST_LIMIT}s limit:"
      fi
      grep -vE '^ +(Compiling|Downloading|Downloaded) |^test .* \.\.\. (ok|ignored)$' \
        "$LOG/test" || true
    } > "$LOG/test.fail"
    report test 1 "timed out after ${TEST_LIMIT}s" "$LOG/test.fail"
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
