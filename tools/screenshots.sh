#!/bin/sh
# Rebuild every screenshot in docs/images/ from the REAL app, run against the in-process fake
# Electrum node (examples/fake_electrum), the fake LND (examples/fake_lnd) and the fake Core
# Lightning node (examples/fake_cln), reached through the fakes' proxy — public BIP84 test-vector
# keys and made-up channels only, no Tor, no node. The fake LND lists made-up payments and
# invoices (its demo ledger), and announces a made-up onion and a documentation-range IP
# (203.0.113.7) — the page shows only their kinds; the Lightning tab and Activity's Lightning
# rows are captured with a Core Lightning node (the fake CLN), then the fake LND is put back for
# the LND-backed shots. Settings → Node's Core Lightning setup, its summary and the unavailable
# on-chain-wallet note are captured too.
#
#   tools/screenshots.sh              # macOS only (WKWebView via JXA, sips)
#   SHOTS_OUT=tmp/shots-try tools/screenshots.sh   # install into a scratch folder instead
#   SHOTS_FORCE='pill-offline.png activity-consolidation.png' tools/screenshots.sh
#                                     # install these even when they are within the tolerance
#   SHOTS_LOCK_WAIT=5 tools/screenshots.sh
#                                     # shorten the lock wait (tests only; default 1800 s)
#
# Images are captured afresh and downscaled, then installed into docs/images/ (or SHOTS_OUT) only
# when new, named in SHOTS_FORCE, or more than PIXEL_TOLERANCE pixels different from the installed
# image; all other installed files stay untouched. The summary lists installed images and every
# kept difference with its pixel count. Fresh kept-different captures stay in tmp/shots-review/
# (replaced after a successful run; delete it after the review), so no visible change disappears
# with the scratch folder. SHOTS_OUT must be a folder under the repo's tmp/ (a relative path is
# taken from the repo root), so a trial run never rewrites docs/images/.
#
# The binaries are built into, and run from, $CARGO_TARGET_DIR (default: tmp/target-shots in the
# repo, so it never rebuilds target/; a relative path is taken from the repo root, as cargo does
# when run there).
#
# Safety: everything runs in a fresh scratch folder the script creates under the repo's
# git-ignored tmp/ (tmp/shots.XXXXXX — never /tmp or $TMPDIR, which a reboot empties; the app's
# --data-dir is inside it), on fixed loopback ports 47610 (app), 47611 (fake Electrum), 47612
# (fake LND) and 47613 (fake CLN). APP_PORT may be set only to 47610; any other value is refused, so the Settings pages
# and their images are identical on every run. The fixed ports mean two captures cannot run at
# once, so after their builds (which run in parallel) they queue on one lock shared by every
# worktree: <main checkout>/tmp/screenshots.lock, the tmp/ beside the git common dir. A waiting
# run prints the holder's PID and worktree, then waits up to SHOTS_LOCK_WAIT seconds (default
# 1800) before stopping and naming the holder. A lock whose PID is not a running screenshots.sh is
# stale and is taken over, as is one with no PID file that is older than the wait limit. Once the
# lock is held, an occupied canonical port still fails at once: something else is on the ports.
# The script refuses port 3000 or a scratch path that is not that fresh folder once resolved, so it
# can never touch your real vault or a running copy of the app.
# It stops everything it started and deletes the scratch folder on exit, however it exits, and
# releases the lock only when this run holds it.
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
OUT=${SHOTS_OUT:-$ROOT/docs/images}
case $OUT in /*) ;; *) OUT="$ROOT/$OUT";; esac
TARGET=${CARGO_TARGET_DIR:-$ROOT/tmp/target-shots}
case $TARGET in /*) ;; *) TARGET="$ROOT/$TARGET";; esac
APP_PORT=${APP_PORT:-47610}
FAKE_PORT=$((APP_PORT + 1))
LND_PORT=$((APP_PORT + 2))
CLN_PORT=$((APP_PORT + 3))
# Above the largest clock-only residual (6,201 pixels) in the final two-run comparisons, with 29% headroom.
# SHOTS_FORCE installs an intentional change smaller than this; a dimension change always installs.
PIXEL_TOLERANCE=8000
# The longest a second capture waits for the first. Measured capture phases took 283 s and 400 s
# (the longer under load); 1800 s is about 4.5X the longer, enough for a loaded machine without
# hiding a hung run forever.
# SHOTS_LOCK_WAIT shortens it only to test the timeout.
LOCK_WAIT=1800
BASE="http://127.0.0.1:$APP_PORT"
PASS="screenshot test passphrase"
X=xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V
ONION=fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion

die() { echo "screenshots: $*" >&2; exit 1; }

case ${SHOTS_LOCK_WAIT:-} in
  '') ;;
  *[!0-9]*|0) die "SHOTS_LOCK_WAIT must be a positive number of seconds";;
  *) LOCK_WAIT=$SHOTS_LOCK_WAIT;;
esac

[ "$(uname)" = Darwin ] || die "macOS only (WKWebView + sips)"
for tool in jq sips osascript curl lsof python3; do command -v "$tool" >/dev/null || die "needs $tool"; done
case $APP_PORT in *[!0-9]*|'') die "APP_PORT must be a number";; esac
[ "$APP_PORT" -ge 1024 ] && [ "$LND_PORT" -le 65535 ] || die "APP_PORT must be 1024-65533"
[ "$APP_PORT" = 47610 ] || die "APP_PORT must be 47610: screenshots use fixed ports so their images do not depend on the runner"
for p in "$APP_PORT" "$FAKE_PORT" "$LND_PORT" "$CLN_PORT"; do
  [ "$p" != 3000 ] || die "refusing port 3000 (the default app port)"
done

# One lock for every worktree, in the MAIN checkout's tmp/ (the tmp/ beside the git common dir);
# a worktree's own tmp/ differs, so a lock there would not be shared. The port check comes after
# the build and the lock: builds run in parallel, only the capture phase is queued.
COMMON=$(git -C "$ROOT" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || die "not in a git checkout"
COMMON=${COMMON%/}
MAIN=$(cd "$(dirname "$COMMON")" && pwd -P) || die "cannot resolve the main checkout"
LOCK="$MAIN/tmp/screenshots.lock"

# The scratch folder: always a NEW folder under the repo's tmp/ — never the default data dir.
# tmp/ is resolved (pwd -P) and must be the repo's own, not a symlink to somewhere else.
APP_PID= FAKE_PID= LND_PID= CLN_PID= SCRATCH= SHOTS_ROOT= LOCKED= TOOK_PORTS=
release_lock() {
  [ -n "$LOCKED" ] || return 0
  if [ "$(cat "$LOCK/pid" 2>/dev/null || true)" = "$$" ]; then
    rm -rf "$LOCK" || { echo "screenshots: could not remove $LOCK" >&2; status=1; }
  fi
  LOCKED=
}
cleanup() {
  status=$?
  exec 3>&- 2>/dev/null || true
  for pid in $APP_PID $FAKE_PID $LND_PID $CLN_PID; do kill "$pid" 2>/dev/null || true; done
  for pid in $APP_PID $FAKE_PID $LND_PID $CLN_PID; do wait "$pid" 2>/dev/null || true; done
  case $SCRATCH in "$SHOTS_ROOT"/shots.??????) rm -rf "$SCRATCH";; esac # only the folder it made
  if [ -n "$TOOK_PORTS" ]; then # a run that never took the ports must not blame another capture's ports
    for p in "$APP_PORT" "$FAKE_PORT" "$LND_PORT" "$CLN_PORT"; do
      if lsof -nP -iTCP:"$p" -sTCP:LISTEN >/dev/null 2>&1; then echo "screenshots: port $p still listening!" >&2; status=1; fi
    done
  fi
  release_lock
  exit $status
}
trap cleanup EXIT
trap 'exit 130' INT TERM

mkdir -p "$ROOT/tmp"
SHOTS_ROOT=$(cd "$ROOT/tmp" && pwd -P)
[ "$SHOTS_ROOT" = "$(cd "$ROOT" && pwd -P)/tmp" ] || die "tmp/ must be a folder in the repo, not a link"
REVIEW="$SHOTS_ROOT/shots-review"
if [ -n "${SHOTS_OUT:-}" ]; then
  case $OUT in "$ROOT"/tmp/?*) ;; *) die "SHOTS_OUT must be a folder under the repo's tmp/, not $OUT";; esac
  case $OUT in *..*) die "SHOTS_OUT must not contain '..'";; esac
  mkdir -p "$OUT"
  OUT=$(cd "$OUT" && pwd -P)
  case $OUT in "$SHOTS_ROOT"/?*) ;; *) die "SHOTS_OUT must be a folder under the repo's tmp/, not $OUT";; esac
fi
SCRATCH=$(mktemp -d "$SHOTS_ROOT/shots.XXXXXX")
SCRATCH=$(cd "$SCRATCH" && pwd -P)
case $SCRATCH in "$SHOTS_ROOT"/shots.??????) ;; *) die "unexpected scratch path $SCRATCH";; esac
DATA="$SCRATCH/data"
for real in "$HOME/Library/Application Support/bradar" "$HOME/.local/share/bradar" \
            "$HOME/Library/Application Support/btc_tracker" "$HOME/.local/share/btc_tracker"; do
  [ "$DATA" != "$real" ] || die "refusing the default data directory"
done

wait_for() { # <file> <text> — wait up to 20 s for a line in a log
  i=0
  until grep -q "$2" "$1" 2>/dev/null; do
    i=$((i + 1)); [ $i -le 200 ] || die "timed out waiting for '$2' in $1"; sleep 0.1
  done
}

holder_running() { # <pid> — kill -0 plus the command, because a PID can be reused
  kill -0 "$1" 2>/dev/null || return 1
  cmd=$(ps -p "$1" -o command= 2>/dev/null) || return 1
  case $cmd in *screenshots.sh*) return 0;; *) return 1;; esac
}

older_than() { # <path> <seconds>
  mtime=$(stat -f %m "$1" 2>/dev/null) || return 1
  [ $(( $(date +%s) - mtime )) -ge "$2" ]
}

take_over_stale() { # <stale PID; empty for no PID file> — move the lock aside, then check it
  stale=$1
  moved="$LOCK.stale.$$"
  # Re-read just before the move: a fresh holder may have taken the lock since the caller's check.
  now=$(cat "$LOCK/pid" 2>/dev/null || true)
  [ "$now" = "$stale" ] || return 1
  if [ -n "$stale" ]; then
    holder_running "$stale" && return 1
  else
    older_than "$LOCK" "$LOCK_WAIT" || return 1
  fi
  mv "$LOCK" "$moved" 2>/dev/null || return 0 # another waiter took it; retry mkdir
  pid=$(cat "$moved/pid" 2>/dev/null || true)
  if [ "$pid" = "$stale" ] && { [ -n "$stale" ] || older_than "$moved" "$LOCK_WAIT"; } \
    && { [ -z "$stale" ] || ! holder_running "$stale"; }; then
    rm -rf "$moved"
    return 0
  fi
  # We raced a fresh holder: put its lock back if the slot is still free.
  if [ ! -e "$LOCK" ] && mv "$moved" "$LOCK" 2>/dev/null; then return 1; fi
  die "moved a live lock to $moved during stale takeover; restore it by hand"
}

acquire_lock() {
  mkdir -p "$MAIN/tmp" || die "cannot create $MAIN/tmp"
  waited=0 announced=
  while :; do
    if mkdir "$LOCK" 2>/dev/null; then
      LOCKED=1
      printf '%s\n' "$$" >"$LOCK/pid"
      printf '%s\n' "$ROOT" >"$LOCK/worktree"
      return 0
    fi
    pid=$(cat "$LOCK/pid" 2>/dev/null || true)
    worktree=$(cat "$LOCK/worktree" 2>/dev/null || true)
    if [ -n "$pid" ] && ! holder_running "$pid"; then
      echo "screenshots: taking over a stale lock (PID $pid, ${worktree:-unknown worktree})"
      take_over_stale "$pid" || true
      sleep 1; waited=$((waited + 1)); continue
    fi
    if [ -z "$pid" ] && older_than "$LOCK" "$LOCK_WAIT"; then
      echo "screenshots: taking over a stale lock with no PID file"
      take_over_stale "" || true
      sleep 1; waited=$((waited + 1)); continue
    fi
    if [ -z "$announced" ]; then
      echo "screenshots: waiting for another capture (PID ${pid:-unknown}, ${worktree:-unknown worktree}) on the fixed ports; lock $LOCK"
      announced=1
    fi
    [ "$waited" -lt "$LOCK_WAIT" ] || die "gave up after ${LOCK_WAIT}s: another capture still holds the lock (PID ${pid:-unknown}, ${worktree:-unknown worktree})"
    sleep 1
    waited=$((waited + 1))
  done
}

echo "== build"
export CARGO_TARGET_DIR="$TARGET" # build where the binaries are run from
(cd "$ROOT" && cargo build --release --quiet && cargo build --release --quiet --example fake_electrum \
  && cargo build --release --quiet --example fake_lnd && cargo build --release --quiet --example fake_cln)

# Builds run in parallel; the lock queues only the part that uses the canonical ports.
acquire_lock
for p in "$APP_PORT" "$FAKE_PORT" "$LND_PORT" "$CLN_PORT"; do
  if lsof -nP -iTCP:"$p" -sTCP:LISTEN >/dev/null 2>&1; then die "port $p is already in use"; fi
done
TOOK_PORTS=1

echo "== fake node on 127.0.0.1:$FAKE_PORT, app on $BASE, data in $DATA"
mkfifo "$SCRATCH/fake.in"
"$TARGET/release/examples/fake_electrum" "$FAKE_PORT" <"$SCRATCH/fake.in" >"$SCRATCH/fake.log" 2>&1 &
FAKE_PID=$!
exec 3>"$SCRATCH/fake.in" # keep the fake's stdin open; its commands go through fd 3
wait_for "$SCRATCH/fake.log" "commands:"
mkdir -m 700 "$DATA"
"$TARGET/release/bradar" --data-dir "$DATA" --port "$APP_PORT" >"$SCRATCH/app.log" 2>&1 &
APP_PID=$!
wait_for "$SCRATCH/app.log" "Dashboard: $BASE"

fake() { echo "$*" >&3; sleep 0.4; }
# addr/chg hand out a fresh address of the test wallet, and refuse an index already handed out
# in this run: two plans paying the same address would add address-reuse findings no shot
# means to show. A plan that wants a reused address keeps reusing its variable (as S7 does).
# They run in $(…), a subshell, so the record is a file, and a refusal stops the main script.
handed() { # <chain/index>
  if grep -qx "$1" "$SCRATCH/handed-out" 2>/dev/null; then
    echo "screenshots: address $1 was already handed out in this run; reuse its variable instead" >&2
    kill -TERM $$; exit 1
  fi
  echo "$1" >>"$SCRATCH/handed-out"
}
addr() { handed "0/$1"; echo "address 0 $1" >&3; sleep 0.3; grep "^address 0/$1: " "$SCRATCH/fake.log" | tail -1 | cut -d' ' -f3; }
chg() { handed "1/$1"; echo "address 1 $1" >&3; sleep 0.3; grep "^address 1/$1: " "$SCRATCH/fake.log" | tail -1 | cut -d' ' -f3; }
KEY= # the scratch session's page key (the second credential next to its cookie)
post() { # <path> <json> — a same-origin POST with the scratch session cookie and page key
  curl -sf -b "$SCRATCH/jar" -c "$SCRATCH/jar" -H "Origin: $BASE" -H "X-BT-Key: $KEY" \
    -H 'Content-Type: application/json' -d "$2" "$BASE$1"
}
get() { curl -sf -b "$SCRATCH/jar" -H "X-BT-Key: $KEY" "$BASE$1"; } # <path> — a session GET
# Each capture fails on a broken image on screen (capture.js), and then on any request the app
# refused for want of a session (D51): the app logs each one ("session: refused …"); none is
# expected here — curl and the page always send the cookie and the page key.
refused_seen=0
no_refusals() { # <stage>
  n=$(grep -c "^session: refused " "$SCRATCH/app.log" || true)
  if [ "$n" -gt "$refused_seen" ]; then
    grep "^session: refused " "$SCRATCH/app.log" | tail -n $((n - refused_seen)) | sort | uniq -c >&2
    die "$1: the app refused $((n - refused_seen)) request(s) to a gated route (401) — every page request to one goes through api() (the X-BT-Key header); only the event stream takes ?k="
  fi
}
capture() {
  # -AppleShowScrollBars Always is osascript's per-process NSUserDefaults argument domain: it pins
  # WebKit's legacy 17 px scrollbar gutter without changing the user's scroll-bar preference (see
  # tools/capture.js's header). Without it, overlay scrollbars lay the page out 17 px wider.
  osascript -l JavaScript "$ROOT/tools/capture.js" "$1" "$SCRATCH/shots" -AppleShowScrollBars Always
  no_refusals "$(basename "$1" .json)"
}
mkdir "$SCRATCH/shots" "$SCRATCH/review"

echo "== setup page"
cat >"$SCRATCH/plan-setup.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.querySelector('.w-name').value = 'Savings'; document.querySelector('.w-desc').value = 'wpkh($X/<0;1>/*)'; document.getElementById('cfg-onion').value = '$ONION';"},
  {"shot": "setup", "height": "full"} ]
EOF
capture "$SCRATCH/plan-setup.json"

echo "== create the vault (3 test wallets), build a history, add labels"
MULTI="wsh(sortedmulti(2,$X/0/0/*,$X/1/0/*,$X/2/0/*))"
KEY=$(post /setup "$(jq -n --arg p "$PASS" --arg a "wpkh($X/<0;1>/*)" --arg b "tr($X/<0;1>/*)" --arg c "$MULTI" \
  --arg tor "127.0.0.1:$FAKE_PORT" --arg onion "$ONION" \
  '{passphrase:$p, wallets:[{name:"Savings",descriptor:$a},{name:"Spending",descriptor:$b,origin:"kyc"},
    {name:"Family vault",descriptor:$c}], tor_proxy:$tor, electrum_onion:$onion,
    electrum_port:50001, gap_limit:20}')" | jq -r .key)
CONFIG=$(get "/api/config")
TAPROOT0=$(printf "%s" "$CONFIG" | jq -r '.wallets[1].first_address')
MULTI0=$(printf "%s" "$CONFIG" | jq -r '.wallets[2].first_address')
S5=$(addr 5) S6=$(addr 6) S7=$(addr 7) S8=$(addr 8)
S0=$(printf "%s" "$CONFIG" | jq -r '.wallets[0].first_address')

fake block                         # the demo chain's mempool payment confirms
fake pay "$S5" 1250000
fake pay "$TAPROOT0" 2100000
fake pay "$MULTI0" 15000000
fake block; fake block
fake pay "$S6" 480000
fake block
fake spend "$TAPROOT0"             # a payment out of Spending
fake block
# Privacy findings: an address paid twice, then both its coins spent together with a round
# payment; a tiny coin from someone else; a Whirlpool-shaped coinjoin (5 × 1,000,000).
S9=$(addr 9) S10=$(addr 10) S11=$(addr 11) S12=$(addr 12) C1=$(chg 1)
fake pay "$S9" 300000
fake pay "$S9" 200000
fake pay "$S10" 546
fake pay "$S11" 1000500
fake block
fake tx "$S9,$S9" "ext:400000,$C1:99000"
fake tx "$S11,ext:1000500,ext:1000500,ext:1000500,ext:1000500" \
  "$S12:1000000,ext:1000000,ext:1000000,ext:1000000,ext:1000000"
fake block
fake pay "$S7" 75000               # pending, incoming
fake spend "$S5"                   # pending, outgoing (its coin shows as "spending")

i=0
until [ "$(get "/api/transactions" | jq '.pending | length')" = 2 ]; do
  i=$((i + 1)); [ $i -le 100 ] || die "the app never saw the pending transactions"; sleep 0.2
done
TXS=$(get "/api/transactions")
tx_paying() { printf "%s" "$TXS" | jq -r --arg n "$1" '.items[] | select(.net == ($n | tonumber)) | .txid' | head -1; }
label() { post /api/labels "$(jq -n --arg t "$1" --arg r "$2" --arg l "$3" '{type:$t, ref:$r, label:$l}')" >/dev/null; }
label tx "$(tx_paying 50000)" "Sold my old laptop"
label tx "$(tx_paying 15000000)" "Family savings — first deposit"
label tx "$(tx_paying 1250000)" "Salary — October"
label tx "$(tx_paying 2100000)" "Withdrawal to self-custody"
label tx "$(tx_paying -2100000)" "Rent — November"
label tx "$(tx_paying -31000)" "Bike from Marco"
label tx "$(tx_paying -401000)" "Laptop from Anna"
label addr "$S7" "Invoice 42 — design work"
label output "$(tx_paying 480000):0" "Tax reserve — do not spend"

# A BIP329 file to preview on Settings → Data: one new, one replacement, one foreign, one long.
LONG=$(printf 'Long note %.0s' $(seq 1 30))
{
  jq -cn --arg r "$S8" '{type:"addr", ref:$r, label:"Donations page"}'
  jq -cn --arg r "$(tx_paying 1250000)" '{type:"tx", ref:$r, label:"Salary — October (with bonus)"}'
  jq -cn '{type:"addr", ref:"bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4", label:"Not one of mine"}'
  jq -cn --arg r "$S0" --arg l "$LONG" '{type:"addr", ref:$r, label:$l}'
} >"$SCRATCH/import.jsonl"
# The file's text as a JS string literal, escaped once more to sit inside the plan's JSON.
IMPORT_JS=$(jq -Rs . <"$SCRATCH/import.jsonl" | jq -Rs . | sed 's/^"//; s/"$//')

post /logout '{}' >/dev/null || true # end the curl session: the page unlocks on its own

echo "== dashboard"
# Page JS below runs with capture.js's helpers: $(id), click(element), pill().
ready="pill().startsWith('Live') && document.getElementById('total').textContent.length > 0"
cat >"$SCRATCH/plan-app.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"shot": "unlock", "height": 640},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 30, "wait": 2},
  {"js": "BT.S.stale.recent = true; BT.route(false)", "wait": 0.5},
  {"until": "!\$('pending-callout').hidden && \$('pending-callout').textContent.includes('2 pending transactions')", "timeout": 30, "wait": 0.5},
  {"shot": "overview", "height": "full"},
  {"shot": "pill-live", "clip": "#pill", "pad": 6},
  {"js": "click(\$('hide-toggle'))", "wait": 1},
  {"shot": "overview-hidden", "height": 900},
  {"js": "click(\$('hide-toggle'))", "wait": 0.5},
  {"shot": "overview-phone", "height": 900, "width": 390},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"js": "location.hash = '#activity'", "wait": 2},
  {"shot": "activity", "height": "full"},
  {"js": "click([...document.querySelectorAll('#tx-list button.tx-row')].find(b => b.textContent.includes('Rent')))", "wait": 2},
  {"shot": "activity-details", "height": "full"},
  {"js": "click([...document.querySelectorAll('#tx-list button.tx-row')].find(b => b.textContent.includes('Rent')))", "wait": 0.5},
  {"js": "click([...document.querySelectorAll('#tx-list button.tx-row')].find(b => b.textContent.includes('Laptop')))", "wait": 2},
  {"js": "document.querySelector('#tx-list .pv-why').open = true", "wait": 0.5},
  {"shot": "activity-privacy", "height": "full", "clip": "#tx-list li.tx:has(> button[aria-expanded=\\"true\\"])", "pad": 8},
  {"js": "click([...document.querySelectorAll('#tx-list button.tx-row')].find(b => b.textContent.includes('Laptop')))", "wait": 0.5},
  {"js": "location.hash = '#coins'", "wait": 2},
  {"shot": "coins", "height": "full"},
  {"js": "location.hash = '#receive'", "wait": 2},
  {"shot": "receive", "height": "full"},
  {"js": "click([...\$('recv-wallets').querySelectorAll('button')].find(b => b.textContent.includes('Family')))", "wait": 2},
  {"shot": "receive-multisig", "height": "full"},
  {"js": "location.hash = '#settings'", "wait": 2},
  {"js": "click(document.querySelector('#w-list [data-act=\\"w-edit\\"][data-i=\\"1\\"]'))", "wait": 0.5},
  {"shot": "settings-wallets", "height": "full"},
  {"js": "click(document.querySelector('#w-list [data-act=\\"w-done\\"][data-i=\\"1\\"]'))", "wait": 0.5},
  {"js": "click(\$('sub-node'))", "wait": 1},
  {"shot": "settings-node-setup", "height": "full"},
  {"js": "click(\$('ln-kind-cln'))", "wait": 0.5},
  {"shot": "settings-node-setup-cln", "height": "full"},
  {"js": "click(\$('ln-kind-lnd'))", "wait": 0.5},
  {"js": "click(\$('sub-security'))", "wait": 1},
  {"shot": "settings-security", "height": "full"},
  {"js": "click(\$('sub-data'))", "wait": 1.5},
  {"js": "const dt = new DataTransfer(); dt.items.add(new File([$IMPORT_JS], 'sparrow-labels.jsonl', {type: 'application/jsonl'})); \$('lbl-file').files = dt.files; \$('lbl-file').dispatchEvent(new Event('change'));", "wait": 2},
  {"until": "!\$('lbl-preview').hidden", "timeout": 10},
  {"js": "click(\$('rescan-ask'))", "wait": 0.5},
  {"shot": "settings-data", "height": "full"},
  {"js": "click(\$('rescan-no')); click(\$('lbl-import-no'))", "wait": 0.5},
  {"js": "click(\$('sub-privacy'))", "wait": 1},
  {"shot": "settings-privacy", "height": "full"},
  {"js": "click(\$('sub-node')); click(\$('c-change')); \$('c-gap').value = '1000'; \$('c-gap').dispatchEvent(new Event('input')); click(\$('c-save'))", "wait": 1},
  {"js": "\$('c-pass').value = 'not shown'; window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "settings-ask", "clip": "#c-form", "pad": 8},
  {"js": "\$('c-pass').value = '$PASS'; click(\$('c-ok'))", "wait": 0},
  {"until": "pill().startsWith('Catching up')", "timeout": 20, "optional": true, "wait": 0},
  {"shot": "pill-catching-up", "clip": "#pill", "pad": 6, "if": "pill().startsWith('Catching up')", "until": "pill().startsWith('Catching up')", "timeout": 5, "optional": true},
  {"until": "\$('c-saved').textContent.length > 0", "timeout": 20},
  {"shot": "settings-saved", "clip": "#c-summary-box", "pad": 8},
  {"until": "$ready", "timeout": 60} ]
EOF
capture "$SCRATCH/plan-app.json"

echo "== coin privacy and the Privacy tab: origin tags, KYC and non-KYC coins spent together, a peel chain"
# A new session for curl (the page's ends with it): unlock with the form the page posts.
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the privacy scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
S13=$(addr 13) S14=$(addr 14) C2=$(chg 2) C3=$(chg 3) C4=$(chg 4)
fake pay "$S13" 800000             # bought on an exchange (tagged #kyc below)
fake pay "$S14" 350000             # cash at a meetup (tagged #nokyc below)
fake block
fake tx "$S13,$S14" "ext:500000,$C2:649000"   # both spent together; a round payment
fake block
fake tx "$C2" "ext:200000,$C3:448000"         # …then two more payments from the change
fake block
fake tx "$C3" "ext:100000,$C4:347000"
fake block
fake pay "$S14" 60000              # the meetup address paid again
fake block
i=0
until [ "$(get "/api/transactions" | jq '[.items[] | select(.net == 60000)] | length')" = 1 ]; do
  i=$((i + 1)); [ $i -le 300 ] || die "the app never stored the coin privacy scenario"; sleep 0.2
done
TXS=$(get "/api/transactions")
label tx "$(tx_paying 800000)" "Bitstamp withdrawal #kyc:exchange-a #kyc:exchange-b"
label output "$(tx_paying 350000):0" "Meetup — cash #nokyc"
label output "$(tx_paying 60000):0" "Meetup again #nokyc"
label addr "$S7" "Invoice 42 — design work #nokyc"
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-privacy.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#coins'", "wait": 1},
  {"until": "!!document.querySelector('#coins-table .pv-badge')", "timeout": 20, "wait": 0.5},
  {"js": "\$('coins-pv').value = 'kyc'; \$('coins-pv').dispatchEvent(new Event('change'))", "wait": 0.5},
  {"js": "click(document.querySelector('#coins-table .pv-exposed').closest('tr').querySelector('.coin-open'))", "wait": 0.5},
  {"js": "document.querySelector('#coins-table .coin-detail .pv-why').open = true", "wait": 0.5},
  {"shot": "coins-privacy", "height": "full"},
  {"js": "\$('coins-pv').value = ''; \$('coins-pv').dispatchEvent(new Event('change'))", "wait": 0.5},
  {"js": "const o = [...document.querySelectorAll('#coins-table tr.coin-row')].find(r => r.textContent.includes('Meetup again')).querySelector('.coin-open'); if (o.getAttribute('aria-expanded') !== 'true') click(o)", "wait": 0.5},
  {"js": "click(document.querySelector('#coins-table .coin-detail button[data-label-act=edit]'))", "wait": 1},
  {"shot": "label-origin", "clip": "#coins-table tr.editing", "pad": 8},
  {"js": "location.hash = '#privacy'", "wait": 1},
  {"until": "!!document.querySelector('#privacy-body .gcard')", "timeout": 20, "wait": 0.5},
  {"js": "document.querySelector('#privacy-body .advice .pv-why').open = true", "wait": 0.5},
  {"shot": "privacy-tab", "height": "full"},
  {"js": "click(\$('hide-toggle'))", "wait": 1},
  {"shot": "privacy-tab-hidden", "height": "full"},
  {"js": "click(\$('hide-toggle'))", "wait": 0.5} ]
EOF
capture "$SCRATCH/plan-privacy.json"

echo "== a coin's history: a KYC withdrawal, two payments, spent with a non-KYC coin, a salary and a"
echo "   coin made from two (four branches), a Whirlpool mix"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the history scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
S15=$(addr 15) S16=$(addr 16) S17=$(addr 17) C5=$(chg 5) C6=$(chg 6) C7=$(chg 7)
S24=$(addr 24) S25=$(addr 25) S26=$(addr 26) C15=$(chg 15)
fake pay "$S15" 10000000           # withdrawn from an exchange (tagged #kyc below)
fake block
fake tx "$S15" "ext:2000000,$C5:7989000"      # a round payment: its change identifiable
fake block
fake tx "$C5" "ext:1500000,$C6:6478500"       # …and another
fake block
fake pay "$S16" 1200000            # cash at a meetup (tagged #nokyc below)
fake block
fake pay "$S24" 810000             # a salary
fake pay "$S25" 1003000            # a sale (tagged #nokyc below)
fake pay "$S26" 497000             # a gift
fake block
fake tx "$S25,$S26" "ext:299000,$C15:1200000"   # groceries: two coins spent together
fake block
fake tx "$C6,$S16,$C15,$S24" "ext:8680000,$C7:1007500"  # spent together: four coins, KYC and non-KYC
fake block
fake tx "$C7,ext:1000500,ext:1000500,ext:1000500,ext:1000500" \
  "$S17:1000000,ext:1000000,ext:1000000,ext:1000000,ext:1000000"   # a Whirlpool mix
fake block
utxo_at() { get "/api/portfolio/stored" | jq -r --arg a "$1" '.utxos[] | select(.address == $a and .confirmations > 0) | "\(.txid):\(.vout)"'; }
i=0
until [ -n "$(utxo_at "$S17")" ]; do
  i=$((i + 1)); [ $i -le 300 ] || die "the app never stored the history scenario"; sleep 0.2
done
MIXED=$(utxo_at "$S17")
TXS=$(get "/api/transactions?limit=100")
label tx "$(tx_paying 10000000)" "Kraken withdrawal #kyc"
label tx "$(tx_paying -2011000)" "New laptop"
label tx "$(tx_paying -1510500)" "Rent — December"
label output "$(tx_paying 1200000):0" "Meetup — cash #nokyc"
label output "$(tx_paying -1510500):1" "Kraken change #kyc"
label tx "$(tx_paying -8681000)" "Car deposit"
label tx "$(tx_paying -300000)" "Groceries"
label tx "$(tx_paying 810000)" "Salary — November"
label tx "$(tx_paying 1003000)" "Sold my old bike #nokyc"
label tx "$(tx_paying 497000)" "Birthday gift"
label output "$MIXED" "Mixed — Whirlpool"
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-history.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#coins/history/$MIXED'", "wait": 1},
  {"until": "!!document.querySelector('#history-body .tree .st-this .pv-badge, #history-body .tree .st-this .note')", "timeout": 20, "wait": 1},
  {"shot": "coin-history-fit", "height": "full"},
  {"js": "click(\$('z-in')); click(\$('z-in')); click(\$('z-in')); click(\$('z-in')); click(\$('z-in')); click(\$('z-in'))", "wait": 1},
  {"shot": "coin-history", "height": "full"},
  {"js": "click(\$('hide-toggle'))", "wait": 1},
  {"shot": "coin-history-hidden", "height": "full"},
  {"js": "click(\$('hide-toggle'))", "wait": 0.5},
  {"shot": "coin-history-phone", "height": "full", "width": 390} ]
EOF
capture "$SCRATCH/plan-history.json"

echo "== channel transactions on the fake chain: an open from Savings, a cooperative close, a sweep"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the channel scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
S18=$(addr 18) S19=$(addr 19) S20=$(addr 20) C8=$(chg 8)
fake pay "$S18" 2500000
fake block
fake tx "$S18" "ext:2000000,$C8:499000"        # a channel open: the funding output + change
fake block
fake tx "ext:1000000" "$S19:640000,ext:359000" # a cooperative close of another channel
fake block
fake tx "ext:300000" "$S20:299000"             # the sweep of a force close's output
fake block
i=0
until [ "$(get "/api/transactions?limit=100" | jq '[.items[] | select(.net == 299000)] | length')" = 1 ]; do
  i=$((i + 1)); [ $i -le 300 ] || die "the app never stored the channel scenario"; sleep 0.2
done
TXS=$(get "/api/transactions?limit=100")
OPEN=$(tx_paying -2001000) CLOSE=$(tx_paying 640000) SWEEP=$(tx_paying 299000)
CLOSE_POINT=$(get "/api/transactions/$CLOSE" | jq -r '.inputs[0] | "\(.prev_txid):\(.prev_vout)"')
CLOSE_TXID=$(get "/api/transactions/$CLOSE" | jq -r '.inputs[0].prev_txid')
CLOSE_VOUT=$(get "/api/transactions/$CLOSE" | jq -r '.inputs[0].prev_vout')
FORCE=$(get "/api/transactions/$SWEEP" | jq -r '.inputs[0].prev_txid')
SWEEP_POINT=$(get "/api/transactions/$SWEEP" | jq -r '.inputs[0] | "\(.prev_txid):\(.prev_vout)"')
label output "$CLOSE:0" "Back from the channel with peer-alpha"
post /logout '{}' >/dev/null || true
P() { printf '02'; for _ in $(seq 1 32); do printf '%s' "$1"; done; } # a made-up node key
jq -n --arg open "$OPEN:0" --arg cpoint "$CLOSE_POINT" --arg close "$CLOSE" --arg force "$FORCE" \
  --arg a1 "$(P a1)" --arg b2 "$(P b2)" --arg c3 "$(P c3)" --arg a7 "$(P a7)" --arg f6 "$(P f6)" '{
  "/v1/channels": { channels: [
    { active: true, remote_pubkey: $a1, channel_point: $open, capacity: "2000000", local_balance: "1250000",
      remote_balance: "730000", private: false, peer_alias: "peer-alpha", commitment_type: "ANCHORS" },
    { active: true, remote_pubkey: $b2, channel_point: ("b2" * 32 + ":0"), capacity: "1000000",
      local_balance: "150000", remote_balance: "830000", private: true, peer_alias: "peer-bravo", commitment_type: "ANCHORS" },
    { active: false, remote_pubkey: $c3, channel_point: ("c3" * 32 + ":0"), capacity: "500000",
      local_balance: "480000", remote_balance: "0", private: false, peer_alias: "peer-charlie", commitment_type: "ANCHORS" } ] },
  "/v1/channels/closed": { channels: [
    { channel_point: $cpoint, remote_pubkey: $a7, capacity: "1000000", close_height: 140,
      settled_balance: "640000", time_locked_balance: "0", close_type: "COOPERATIVE_CLOSE", closing_tx_hash: $close },
    { channel_point: ("f6" * 32 + ":0"), remote_pubkey: $f6, capacity: "300000", close_height: 141,
      settled_balance: "0", time_locked_balance: "0", close_type: "REMOTE_FORCE_CLOSE", closing_tx_hash: $force } ] } }' \
  >"$SCRATCH/lnd-answers.json"

echo "== Lightning: the fake LND behind the fake node's proxy, connected in Settings → Node"
"$TARGET/release/examples/fake_lnd" "$LND_PORT" "$SCRATCH/lnd.cert" "$SCRATCH/lnd-answers.json" >"$SCRATCH/lnd.log" 2>&1 &
LND_PID=$!
wait_for "$SCRATCH/lnd.log" "^ready"
fake forward 8080 "127.0.0.1:$LND_PORT"     # the app's tor_proxy now reaches it on port 8080
MAC=$(awk '$1 == "macaroon" {print $3}' "$SCRATCH/lnd.log")
[ -n "$MAC" ] || die "the fake LND printed no macaroon"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the Lightning scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
CONFIG=$(get "/api/config")
# The page's Lightning save: the rest of the config as it is, the node with its macaroon (hex).
post /config "$(printf "%s" "$CONFIG" | jq --arg p "$PASS" --arg mac "$MAC" --arg onion "$ONION" \
  '{passphrase:$p, revision, wallets:[.wallets[] | {name, descriptor, origin, source, chain}], tor_proxy, electrum_onion,
    electrum_port, gap_limit, auto_lock_minutes, dust_threshold_sats, check_next_spends,
    lightning:{onion:$onion, port:8080, macaroon:$mac}}')" >/dev/null
i=0
until [ "$(get "/api/lightning" | jq -r .state)" = connected ]; do
  i=$((i + 1)); [ $i -le 150 ] || die "the app never connected to the fake LND"; sleep 0.2
done
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-lightning.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"until": "!\$('ln-overview').hidden && \$('ln-card').textContent.includes('Connected')", "timeout": 30, "wait": 1},
  {"shot": "overview-total-lightning", "clip": ".hero", "pad": 8},
  {"js": "\$('ln-overview').scrollIntoView()", "wait": 0.5},
  {"shot": "overview-lightning", "clip": "#ln-overview", "pad": 8},
  {"js": "location.hash = '#activity?source=lightning'", "wait": 2},
  {"until": "!!document.querySelector('#tx-list .ln-tx') && !\$('act-source').hidden", "timeout": 30, "wait": 0.5},
  {"js": "click(\$('tx-failed-btn'))", "wait": 1.5},
  {"until": "!!document.querySelector('#tx-list .ln-failed')", "timeout": 20, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-lightning", "height": "full"},
  {"js": "click(\$('tx-failed-btn'))", "wait": 1},
  {"js": "click(\$('act-src-all'))", "wait": 2},
  {"until": "!!document.querySelector('#tx-list .ln-tx')", "timeout": 30, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-all", "height": 1100},
  {"js": "location.hash = '#settings'", "wait": 1.5},
  {"js": "click(\$('sub-node'))", "wait": 1},
  {"shot": "settings-node", "height": "full"},
  {"js": "click(\$('sub-wallets'))", "wait": 1},
  {"js": "click(\$('ln-acc-read'))", "wait": 1},
  {"until": "!!document.querySelector('#ln-acc-body .ln-acc-list')", "timeout": 30, "wait": 0.5},
  {"js": "\$('h-ln-acc').scrollIntoView()", "wait": 0.5},
  {"shot": "settings-lightning-import", "clip": "#ln-acc-body", "pad": 8},
  {"js": "location.hash = '#activity?source=onchain'", "wait": 2},
  {"until": "document.getElementById('tx-list').textContent.includes('Channel close')", "timeout": 30, "wait": 0.5},
  {"shot": "activity-channels", "height": 900},
  {"js": "location.hash = '#coins/history/$CLOSE:0'", "wait": 1},
  {"until": "document.getElementById('history-body').textContent.includes('From a channel')", "timeout": 20, "wait": 1},
  {"shot": "coin-history-channel", "height": 900},
  {"js": "location.hash = '#privacy'", "wait": 1},
  {"until": "!!document.getElementById('h-pv-ln')", "timeout": 30, "wait": 0.5},
  {"js": "document.querySelector('#privacy-body section[aria-labelledby=h-pv-ln] .pv-why').open = true; window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "privacy-lightning", "height": "full", "clip": "#privacy-body section[aria-labelledby=h-pv-ln]", "pad": 8},
  {"js": "location.hash = '#coins'", "wait": 1},
  {"until": "!!document.querySelector('#coins-table [data-coin-open=\"$OPEN:1\"]') && !!document.querySelector('#coins-table .pv-badge')", "timeout": 30, "wait": 0.5},
  {"js": "click(document.querySelector('#coins-table [data-coin-open=\"$OPEN:1\"]'))", "wait": 0.5},
  {"js": "[...document.querySelectorAll('#coins-table .coin-detail .pv-why')].pop().open = true; window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "coins-lightning", "clip": "#coins-table tr.coin-detail", "pad": 8},
  {"js": "location.hash = '#settings'", "wait": 1.5},
  {"js": "click(\$('sub-wallets'))", "wait": 1},
  {"js": "click(\$('ln-acc-read'))", "wait": 1},
  {"until": "!!document.querySelector('#ln-acc-body .ln-acc-list')", "timeout": 30, "wait": 0.5},
  {"js": "click(\$('ln-acc-save'))", "wait": 1},
  {"js": "\$('lnacc-pass').value = '$PASS'; click(\$('lnacc-ok'))", "wait": 2},
  {"until": "\$('ln-acc-saved').textContent.includes('watching')", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#receive'", "wait": 2},
  {"until": "!\$('recv-node').hidden && !\$('recv-qr').hidden", "timeout": 30, "wait": 1},
  {"shot": "receive-node-wallet", "height": "full"} ]
EOF
capture "$SCRATCH/plan-lightning.json"

echo "== Lightning tab and Activity with a Core Lightning node: the fake CLN, connected in Settings → Node"
"$TARGET/release/examples/fake_cln" "$CLN_PORT" >"$SCRATCH/cln.log" 2>&1 &
CLN_PID=$!
wait_for "$SCRATCH/cln.log" "^ready"
fake forward 3010 "127.0.0.1:$CLN_PORT"     # the tor_proxy also reaches the fake CLN on its port
RUNE=$(awk '$1 == "rune" {print $3}' "$SCRATCH/cln.log")
[ -n "$RUNE" ] || die "the fake CLN printed no rune"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the Core Lightning scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
CONFIG=$(get "/api/config")
post /config "$(printf "%s" "$CONFIG" | jq --arg p "$PASS" --arg rune "$RUNE" --arg onion "$ONION" \
  '{passphrase:$p, revision, wallets:[.wallets[] | {name, descriptor, origin, source, chain}], tor_proxy, electrum_onion,
    electrum_port, gap_limit, auto_lock_minutes, dust_threshold_sats, check_next_spends,
    lightning:{kind:"cln", onion:$onion, port:3010, rune:$rune}}')" >/dev/null
i=0
until [ "$(get "/api/lightning" | jq -r .state)" = connected ]; do
  i=$((i + 1)); [ $i -le 150 ] || die "the app never connected to the fake CLN"; sleep 0.2
done
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-lightning-cln.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#settings'", "wait": 1.5},
  {"js": "click(\$('sub-node'))", "wait": 1},
  {"shot": "settings-node-cln", "height": "full"},
  {"js": "click(\$('sub-wallets'))", "wait": 1},
  {"until": "\$('ln-acc-body').textContent.includes('unavailable on Core Lightning')", "timeout": 30, "wait": 0.5},
  {"js": "\$('h-ln-acc').scrollIntoView()", "wait": 0.5},
  {"shot": "settings-wallets-cln", "clip": "#ln-acc-box", "pad": 8},
  {"js": "location.hash = '#lightning'", "wait": 1.5},
  {"until": "!!document.querySelector('#ln-body .ln-closed') && \$('ln-body').textContent.includes('approximate')", "timeout": 30, "wait": 0.5},
  {"js": "document.querySelector('#ln-body .ln-closed').open = true", "wait": 0.5},
  {"shot": "lightning", "height": "full"},
  {"js": "click(\$('hide-toggle'))", "wait": 1},
  {"shot": "lightning-hidden", "height": 900},
  {"js": "click(\$('hide-toggle'))", "wait": 0.5},
  {"js": "location.hash = '#activity?source=lightning'", "wait": 2},
  {"until": "!!document.querySelector('#tx-list .ln-tx')", "timeout": 30, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-lightning-cln", "height": "full"} ]
EOF
capture "$SCRATCH/plan-lightning-cln.json"

echo "== Activity channel tags and Privacy with that Core Lightning node: its chain moves and closed lists for the fake chain's channel transactions"
# The open channels' spendable_msat is to_us_msat less the 1% channel reserve and a plausible
# commitment fee (5,200 / 3,400 / 2,100 sats): this node opened them, and 0xa1 has no HTLC here.
jq -n --arg open "$OPEN" --arg close "$CLOSE" --arg close_txid "$CLOSE_TXID" --argjson close_vout "$CLOSE_VOUT" \
  --arg force "$FORCE" --arg sweep "$SWEEP" --arg sweep_point "$SWEEP_POINT" \
  --arg a1 "$(P a1)" --arg b2 "$(P b2)" --arg c3 "$(P c3)" --arg a7 "$(P a7)" --arg f6 "$(P f6)" '{
  "/v1/listpeerchannels": { channels: [
    { peer_id: $a1, peer_connected: true, state: "CHANNELD_NORMAL", funding_txid: $open, funding_outnum: 0,
      total_msat: 2000000000, to_us_msat: 1250000000, spendable_msat: 1224800000,
      receivable_msat: 730000000, private: false, htlcs: [] },
    { peer_id: $b2, peer_connected: true, state: "CHANNELD_NORMAL", funding_txid: ("b2" * 32), funding_outnum: 0,
      total_msat: 1000000000, to_us_msat: 150000000, spendable_msat: 136600000,
      receivable_msat: 830000000, private: true, htlcs: [] },
    { peer_id: $c3, peer_connected: false, state: "CHANNELD_NORMAL", funding_txid: ("c3" * 32), funding_outnum: 0,
      total_msat: 500000000, to_us_msat: 480000000, spendable_msat: 472900000,
      receivable_msat: 0, private: false, htlcs: [] } ] },
  "/v1/listclosedchannels": { closedchannels: [
    { peer_id: $a7, channel_id: ("a7" * 32), funding_txid: $close_txid, funding_outnum: $close_vout,
      total_msat: 1000000000, final_to_us_msat: 640000000, close_cause: "user", private: false },
    { peer_id: $f6, channel_id: ("f6" * 32), funding_txid: ("f6" * 32), funding_outnum: 0,
      total_msat: 300000000, final_to_us_msat: 0, close_cause: "remote", private: true } ] },
  "/v1/listchainmoves": { chainmoves: [
    { created_index: 1, account_id: ("a7" * 32), primary_tag: "channel_close", utxo: ("a7" * 32 + ":0"),
      spending_txid: $close, blockheight: 140 },
    { created_index: 2, account_id: ("f6" * 32), primary_tag: "channel_close", utxo: ("f6" * 32 + ":0"),
      spending_txid: $force, blockheight: 141 },
    { created_index: 3, account_id: ("f6" * 32), primary_tag: "to_wallet", utxo: $sweep_point,
      spending_txid: $sweep, blockheight: 141 } ] } }' >"$SCRATCH/cln-answers.json"
kill "$CLN_PID" 2>/dev/null || true; wait "$CLN_PID" 2>/dev/null || true; CLN_PID=
"$TARGET/release/examples/fake_cln" "$CLN_PORT" "$SCRATCH/cln.cert" "$SCRATCH/cln-answers.json" >"$SCRATCH/cln-tags.log" 2>&1 &
CLN_PID=$!
wait_for "$SCRATCH/cln-tags.log" "^ready"
RUNE=$(awk '$1 == "rune" {print $3}' "$SCRATCH/cln-tags.log")
[ -n "$RUNE" ] || die "the fake CLN printed no rune"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the Core Lightning tags scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
CONFIG=$(get "/api/config")
post /config "$(printf "%s" "$CONFIG" | jq --arg p "$PASS" --arg rune "$RUNE" --arg onion "$ONION" \
  '{passphrase:$p, revision, wallets:[.wallets[] | {name, descriptor, origin, source, chain}], tor_proxy, electrum_onion,
    electrum_port, gap_limit, auto_lock_minutes, dust_threshold_sats, check_next_spends,
    lightning:{kind:"cln", onion:$onion, port:3010, rune:$rune}}')" >/dev/null
i=0
until [ "$(get "/api/lightning" | jq -r .state)" = connected ]; do
  i=$((i + 1)); [ $i -le 150 ] || die "the app never reconnected to the fake CLN"; sleep 0.2
done
i=0
until [ "$(get "/api/transactions?limit=100" | jq '[.items[] | select(.channel != null) | .channel.role] | unique | length')" -ge 3 ]; do
  i=$((i + 1)); [ $i -le 150 ] || die "the Core Lightning channel tags were never stored"; sleep 0.2
done
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-lightning-cln-tags.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#activity?source=onchain'", "wait": 2},
  {"until": "document.getElementById('act-src-onchain').getAttribute('aria-pressed') === 'true' && document.getElementById('tx-list').textContent.includes('Channel close · swept') && document.getElementById('tx-list').textContent.includes('Channel close') && document.getElementById('tx-list').textContent.includes('Channel open')", "timeout": 30, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-channels-cln", "height": 900},
  {"js": "location.hash = '#privacy'", "wait": 1},
  {"until": "!!document.getElementById('h-pv-ln') && document.querySelector('#privacy-body section[aria-labelledby=h-pv-ln]').textContent.includes('does not report whether its channels are Taproot')", "timeout": 30, "wait": 0.5},
  {"js": "document.querySelector('#privacy-body section[aria-labelledby=h-pv-ln] .pv-why').open = true; window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "privacy-lightning-cln", "height": "full", "clip": "#privacy-body section[aria-labelledby=h-pv-ln]", "pad": 8} ]
EOF
capture "$SCRATCH/plan-lightning-cln-tags.json"

# Put the fake LND back for the scenarios after this: their error and privacy shots expect it.
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock to restore the LND node: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
CONFIG=$(get "/api/config")
post /config "$(printf "%s" "$CONFIG" | jq --arg p "$PASS" --arg mac "$MAC" --arg onion "$ONION" \
  '{passphrase:$p, revision, wallets:[.wallets[] | {name, descriptor, origin, source, chain}], tor_proxy, electrum_onion,
    electrum_port, gap_limit, auto_lock_minutes, dust_threshold_sats, check_next_spends,
    lightning:{kind:"lnd", onion:$onion, port:8080, macaroon:$mac}}')" >/dev/null
i=0
until [ "$(get "/api/lightning" | jq -r .state)" = connected ]; do
  i=$((i + 1)); [ $i -le 150 ] || die "the app never reconnected to the fake LND"; sleep 0.2
done
post /logout '{}' >/dev/null || true
kill "$CLN_PID" 2>/dev/null || true; wait "$CLN_PID" 2>/dev/null || true; CLN_PID=

echo "== what published chain analysis adds: an exchange's payout, oldest coins first at 10 sat/vB, close in time, change found by its next spend"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the published-rules scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
S1=$(addr 1) S3=$(addr 3) C0=$(chg 0) S21=$(addr 21) S22=$(addr 22) S23=$(addr 23)
C9=$(chg 9) C10=$(chg 10) C11=$(chg 11) C12=$(chg 12) C13=$(chg 13)
gap() { for _ in 1 2 3 4 5 6 7; do fake block; done; } # 7 blocks: apart in time from the rest
gap
# An exchange's batch payout: 4 inputs, 22 outputs of two address types (one Taproot: BIP350's
# public example address), 4 equal ones — one of them to Savings.
OUTS="$S21:51000,ext:51000,ext:51000,ext:51000"
for k in $(seq 0 16); do OUTS="$OUTS,ext:$((60000 + 1000 * k))"; done
OUTS="$OUTS,bc1p0xlxvlhemja6c4dqv22uapctqupfhlxm9h8z3k2e72q4k9hcz7vqzk5jj0:75000"
fake tx "ext:360000,ext:360777,ext:361554,ext:362331" "$OUTS"   # ~11 sat/vB
fake block
gap
# Savings' three oldest coins (20,000 + 7,000 + 19,000) at exactly 10 sat/vB (195 vB, 1,950
# sats), then two more payments through its change at 10 sat/vB (113 vB, 1,130 sats).
fake tx "$S1,$S3,$C0" "ext:30000,$C9:14050"
fake block
fake tx "$C9" "ext:5000,$C10:7920"
fake block
fake tx "$C10" "ext:2000,$C11:4790"
fake block
gap
# Two KYC withdrawals to one address (a group of two once one is spent with its change) and cash
# from a meetup, each spent on its own — one block apart.
fake pay "$S22" 500000
fake pay "$S22" 250000
fake pay "$S23" 300000
fake block
gap
fake tx "$S22" "ext:200000,$C12:298870"
fake block
fake tx "$S23" "ext:100000,$C13:198870"
fake block
i=0
until [ "$(get "/api/transactions?limit=100" | jq '[.items[] | select(.net == -101130)] | length')" = 1 ]; do
  i=$((i + 1)); [ $i -le 300 ] || die "the app never stored the published-rules scenario"; sleep 0.2
done
TXS=$(get "/api/transactions?limit=100")
PAYOUT=$(tx_paying 51000)
NEXT=$(tx_paying -6130) # the payment through change 9: its change (10) was spent next alike
label tx "$NEXT" "Coffee beans"
label tx "$(tx_paying 500000)" "Exchange withdrawal #kyc"
label tx "$(tx_paying 250000)" "Exchange withdrawal #kyc"
label output "$(tx_paying 300000):0" "Cash from a meetup #nokyc"
post /logout '{}' >/dev/null || true

cat >"$SCRATCH/plan-published.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#coins'", "wait": 1},
  {"until": "!!document.querySelector('#coins-table [data-coin-open=\"$PAYOUT:0\"]') && !!document.querySelector('#coins-table .pv-badge')", "timeout": 30, "wait": 0.5},
  {"js": "\$('coins-pv').value = 'payout'; \$('coins-pv').dispatchEvent(new Event('change'))", "wait": 0.5},
  {"js": "click(document.querySelector('#coins-table [data-coin-open=\"$PAYOUT:0\"]'))", "wait": 0.5},
  {"js": "document.querySelector('#coins-table .coin-detail .pv-why').open = true; window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "coins-payout", "clip": "#coins-table tr.coin-detail", "pad": 8},
  {"js": "click(document.querySelector('#coins-table [data-set-origin]'))", "wait": 2},
  {"until": "!!document.getElementById('lbl-edit-input')", "timeout": 20, "wait": 0.5},
  {"shot": "activity-set-origin", "clip": "#tx-focus .label-edit", "pad": 8},
  {"js": "click(document.querySelector('#tx-focus [data-label-act=cancel]'))", "wait": 0.5},
  {"js": "location.hash = '#coins'", "wait": 1},
  {"js": "\$('coins-pv').value = ''; \$('coins-pv').dispatchEvent(new Event('change'))", "wait": 0.5},
  {"js": "location.hash = '#privacy'", "wait": 1},
  {"until": "!!document.querySelector('#privacy-body .adv-pairs .pv-caution')", "timeout": 30, "wait": 0.5},
  {"js": "const b = document.getElementById('adv-more-btn'); if (b && b.getAttribute('aria-expanded') === 'false') click(b)", "wait": 0.5},
  {"js": "const c = document.querySelector('#privacy-body li.adv:has(.adv-pairs .pv-caution)'); c.querySelector('.pv-why').open = true; c.scrollIntoView(); window.scrollBy(0, -160)", "wait": 0.5},
  {"shot": "privacy-close-in-time", "clip": "#privacy-body li.adv:has(.adv-pairs .pv-caution)", "pad": 8},
  {"js": "\$('h-pv-fp').scrollIntoView(); window.scrollBy(0, -160)", "wait": 0.5},
  {"shot": "privacy-fingerprint", "clip": "#privacy-body section[aria-labelledby=h-pv-fp]", "pad": 8},
  {"js": "location.hash = '#activity?tx=$PAYOUT'", "wait": 2},
  {"until": "!!document.querySelector('#tx-focus .io-gap')", "timeout": 60, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-long-tx", "clip": "#tx-focus", "pad": 8},
  {"js": "location.hash = '#activity?tx=$NEXT'", "wait": 2},
  {"until": "(\$('tx-focus').textContent || '').includes('next spend was built')", "timeout": 60, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-next-spend", "clip": "#tx-focus", "pad": 8} ]
EOF
capture "$SCRATCH/plan-published.json"

echo "== a consolidation: 9 of your coins merged into one (its inputs fold in place)"
code=$(curl -s -o "$SCRATCH/unlock.out" -w '%{http_code}' -c "$SCRATCH/jar" -H "Origin: $BASE" \
  --data-urlencode "passphrase=$PASS" "$BASE/unlock")
[ "$code" = 200 ] || die "unlock for the consolidation scenario: HTTP $code $(cat "$SCRATCH/unlock.out")"
KEY=$(jq -r .key "$SCRATCH/unlock.out")
INS= TOTAL=0
for j in $(seq 1 9); do # fresh indices 33-41 (24-26 are the coin history's); same amounts as ever
  a=$(addr $((j + 32))); v=$((11000 * j + 300 * (j + 23)))
  fake pay "$a" "$v"; INS="$INS${INS:+,}$a"; TOTAL=$((TOTAL + v))
done
fake block
C14=$(chg 14)
fake tx "$INS" "$C14:$((TOTAL - 6000))"
fake block
i=0
until [ "$(get "/api/transactions?limit=100" | jq '[.items[] | select(.net == -6000)] | length')" = 1 ]; do
  i=$((i + 1)); [ $i -le 300 ] || die "the app never stored the consolidation"; sleep 0.2
done
TXS=$(get "/api/transactions?limit=100")
CONS=$(tx_paying -6000)
post /logout '{}' >/dev/null || true
cat >"$SCRATCH/plan-consolidation.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$ready", "timeout": 60, "wait": 1},
  {"js": "location.hash = '#activity?tx=$CONS'", "wait": 2},
  {"until": "!!document.querySelector('#tx-focus .io-gap')", "timeout": 60, "wait": 0.5},
  {"js": "window.scrollTo(0, 0)", "wait": 0.5},
  {"shot": "activity-consolidation", "clip": "#tx-focus", "pad": 8} ]
EOF
capture "$SCRATCH/plan-consolidation.json"

echo "== offline pill (the fake node stops)"
kill "$FAKE_PID"; wait "$FAKE_PID" 2>/dev/null || true; FAKE_PID=
offline="pill().startsWith('Offline — retrying in a few seconds')"
cat >"$SCRATCH/plan-offline.json" <<EOF
[ {"load": "$BASE/", "wait": 1},
  {"js": "document.getElementById('pass').value = '$PASS'; document.getElementById('unlock-form').requestSubmit();", "wait": 3},
  {"until": "$offline", "timeout": 30, "wait": 1},
  {"shot": "pill-offline", "clip": "#pill", "pad": 6, "until": "$offline"},
  {"shot": "overview-offline", "height": 520, "until": "$offline"} ]
EOF
capture "$SCRATCH/plan-offline.json"

echo "== downscale to 1280 px wide and install changed images into $OUT"
mkdir -p "$OUT"
forced() { # <filename> — exact, space-separated SHOTS_FORCE names bypass the pixel tolerance
  case " ${SHOTS_FORCE:-} " in *" $1 "*) return 0;; *) return 1;; esac
}
installed=0 different=0 installed_names= kept_diffs=
for f in "$SCRATCH"/shots/*.png; do
  name=$(basename "$f")
  w=$(sips -g pixelWidth "$f" | awk '/pixelWidth/ {print $2}')
  case $name in
    pill-*|*-phone.png) target=$w;; # the pills and phone shots stay at 2x: sharp text
    *) target=1280;;
  esac
  [ "$w" -le "$target" ] || sips --resampleWidth "$target" "$f" >/dev/null
  metrics=
  if [ ! -f "$OUT/$name" ]; then
    reason=new
  elif forced "$name"; then
    reason=named
  else
    if metrics=$(python3 -I "$ROOT/tools/pngdiff.py" "$OUT/$name" "$f" "$PIXEL_TOLERANCE" 2>&1); then
      changed=${metrics#*changed=}; changed=${changed%% *}
      case $changed in ''|*[!0-9]*) die "cannot read the changed-pixel count for $name: $metrics";; esac
      if [ "$changed" -gt 0 ]; then
        different=$((different + 1))
        kept_diffs="$kept_diffs${kept_diffs:+ · }$name $changed px"
        cp "$f" "$SCRATCH/review/$name"
      fi
      echo "  kept $name ($metrics)"
      continue
    else
      rc=$?
      [ "$rc" -eq 1 ] || die "cannot compare $name: $metrics"
      reason=$metrics
    fi
  fi
  cp "$f" "$OUT/$name"
  installed=$((installed + 1))
  installed_names="$installed_names${installed_names:+, }$name"
  echo "  installed $name  $(sips -g pixelWidth -g pixelHeight "$f" | awk '/pixel/ {printf "%s ", $2}') $(($(stat -f %z "$f") / 1024)) KB ($reason)"
done

# Replace the previous review set only after every capture and comparison succeeded. An empty set
# means no kept differences. This exact path is inside the verified repo tmp/, never a symlink.
case $REVIEW in "$SHOTS_ROOT/shots-review") ;; *) die "unexpected review path $REVIEW";; esac
[ ! -L "$REVIEW" ] || die "$REVIEW must not be a symlink"
rm -rf "$REVIEW"
mkdir "$REVIEW"
for f in "$SCRATCH"/review/*.png; do [ ! -e "$f" ] || cp "$f" "$REVIEW/"; done
captured=$(find "$SCRATCH/shots" -maxdepth 1 -name '*.png' | wc -l | tr -d ' ')
summary="$captured captured · $installed installed"
[ -z "$installed_names" ] || summary="$summary: $installed_names"
summary="$summary · $different kept with differences"
[ -z "$kept_diffs" ] || summary="$summary: $kept_diffs"
echo "done: $summary · kept captures tmp/shots-review"
