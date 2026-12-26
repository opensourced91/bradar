# D28 — Idle auto-lock: default 15 min, 1–720, human activity only
Status: Accepted · Date: 2026-11-01 · Revised by D30 · Supersedes —

## Context

Unlocked, the dashboard stayed unlocked until the server stopped. The session had no idle timeout:
a machine left unattended kept the decrypted state and the history open.

## Decision

- **A config setting** `auto_lock_minutes` (in the vault; serde default **15** for older vaults;
  validated **1..=720**; editable in Settings). **No "never":** an always-on session on a
  machine left unattended is exactly the exposure this closes; 12 h covers a working day.
- **Only human activity counts.** The server's `last_activity` is set by `POST /api/activity` — the
  page's heartbeat on `keydown` / `pointerdown` / `pointermove` / `wheel`, at most once a minute —
  and by user-initiated POSTs (setup, unlock, config save, change passphrase, `POST /rescan` after
  D30). **GETs never count**: the page and its live updates run in the background, and a left-open
  tab must not keep the app unlocked.
- **The lock is exactly the Lock path** (drop the decrypted state, stop the engine, close the DB),
  from a task checking every 30 s, when idle longer than the setting **plus 60 s**: the heartbeat's
  throttle means the last report can be up to a minute older than the last real input; without the
  grace, a 1-minute setting could lock someone typing.
- **Why.** The server holds the secrets and the decrypted state, so it must decide when to drop
  them; a setting in the vault survives a restart and can be changed without a new dependency.

## Alternatives considered

- **Client-side-only timers.** Rejected: a closed laptop lid or a crashed tab never fires them, and
  the server would stay unlocked.
- **Counting every request as activity.** Rejected: background polling would defeat the timeout.
- **A session cookie expiry.** Rejected: it doesn't drop the decrypted state on the server.

## Consequences

An unattended session closes after the configured idle time, with no "never" option. Background
requests cannot keep it unlocked, and a 1-minute setting still gives a typist the 60 s grace. The
lock is checked every 30 s once the grace has expired. The page learns of the lock on its next
request (401 → the unlock screen), and after D30 at once through its event stream (`event:
locked`).

## Amendments

- **2026-12-26 — time asleep counts.** Idle time is the larger of the uptime clock (`Instant`)
  and the wall clock (`SystemTime`), recorded together as `Moment`: `Instant` stops while the
  computer sleeps on macOS and Linux, so after a night with the lid closed a 15-minute setting
  could still be unlocked. `SystemTime` counts sleep but can be set by hand; a wall clock set
  back counts as zero, so the uptime clock decides then. The 30 s task alone was not enough: the
  page's heartbeat uses `Date.now()`, so the first mouse move posts `/api/activity` at once on
  wake and renewed the overdue session. The same check now also runs in `require_session`,
  before every gated route's handler, through the same Lock path. A clock moved far forward can
  lock once early; that fails safe.
