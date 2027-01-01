# D44 — Hardening: a second credential next to the cookie, one instance per data folder, a pinned vault cost, the vault written before the purge
Status: Accepted · Date: 2026-11-16 · Supersedes —

## Context

A review on 2026-11-16 covered security, resilience, consistency and documentation. Each fix
below closes one concrete failure; none adds a feature.

## Decision

- **A second credential (the page key).** Cookies are not isolated by port: the browser sends
  ours to every server on `127.0.0.1`, and `SameSite` treats another port as the same site. Any
  other local web server the user opens while unlocked could replay the cookie with forged
  `Host`/`Origin` headers (the guards stop browsers, not plain clients) and read every
  descriptor. Now `/unlock` and `/setup` also return a random 32-byte **page key** in their JSON
  body; the page keeps it in **`localStorage`** (scoped to scheme + host + port, and shared by
  this origin's tabs — `sessionStorage` would force a re-unlock per tab, and a second unlock
  replaces the first tab's session) and sends it as `X-BT-Key`; the event stream, which can't
  send headers, as `?k=`. Every session route needs cookie **and** key, checked by one layer
  before the handler — so before a body is read. The page forgets the key on Lock, `locked` and
  any 401. The cookie is renamed `bt_session_<port>` (another app's `session` cookie, Flask's
  default, no longer clashes). `GET /` still picks the page by the cookie alone (a navigation
  can't carry the key; the dashboard is static); a dashboard without a key goes to the new
  `GET /unlock`.
- **Cheap refusals before work.** Setup answers 409 on an existing vault before parsing;
  validation (setup, config save) runs on the blocking pool; a config holds at most **50
  wallets** and descriptors of at most **4,096 bytes** (about 8× the longest multisig vector we
  reproduce); `/setup` and `/config` take at most 256 KiB, `/unlock` and `/passphrase` 16 KiB.
- **A pinned vault cost.** Every vault save uses scrypt **2^18** (age's own default for `-p`),
  not a cost calibrated from one timing sample, which a busy or slow machine (or a debug build)
  lowers silently. Unlock accepts at most **2^22** — a fixed ceiling, 16× the pinned cost, so
  every vault an earlier, calibrating version wrote still opens (the next save rewrites it at
  2^18). Above it: a 409 of its own, never "wrong passphrase".
- **The vault before the purge.** A config save writes the vault first and only then forgets
  the removed wallets (D21's order reversed): a failed vault write deletes nothing, and labels
  can't be lost to it. A purge that fails after it is logged and doesn't fail the save; the
  unlock self-heal (`reconcile`) forgets the wallets the vault no longer has. `VACUUM` is best
  effort.
- **One instance per data folder.** An exclusive lock on `<data-dir>/.lock` (0600,
  `File::try_lock`, Rust ≥ 1.89) is taken before the vault or the DB is touched and held for
  the process's life; a second start exits with *btc_tracker is already running with this data
  folder*. The bind error now says a running btc_tracker may hold the port before suggesting
  `--port`.
- **The live engine.** A rescan answered with a connect error is no longer pending (no tight
  reconnect loop while offline). A rescan's "store every tx again" is marked in `meta` with the
  cleared statuses and resumed by the next engine (no schema change: `meta` already existed).
  The Electrum client shares the engine's stop flag and checks it between replies and chunks,
  so a Lock ends a long batch within one reply.
- **One change rule** (D25) on the server — chain 1 **and** made by a spend of yours — for
  Activity's outputs and inputs and the Coins tag. **The BIP329 export's `origin` fails
  closed**: a key it can't find, or anything key-like left over, gives the script type only.
- **Page fixes:** Hide amounts masks the labels import preview; a refused rescan shows the
  server's reason; one label length rule (255 characters as the server counts them — no HTML
  `maxlength`, which counts UTF-16 units); the label editor shows the coin's effective origin
  and whose label decided it; the sequence style is shown and counted (D43); a middle change
  habit picks the middle of three outputs (D43).
- **Assumption written down:** a single-user machine (another account could impersonate the
  Tor proxy or the dashboard's port). *(Decided 2026-11-16.)*

## Alternatives considered

- **Keep the cookie as the only credential.** Rejected: cookies are not isolated by port, so any
  local web server could replay it with forged `Host`/`Origin` headers and read every descriptor.
- **Keep the page key in `sessionStorage`.** Rejected: it would force a re-unlock per tab, and a
  second unlock replaces the first tab's session.
- **Keep the cookie named `session`.** Rejected: another app's `session` cookie (Flask's default)
  clashes with it.
- **Parse a setup or config body before refusing an existing vault.** Rejected in favour of a
  cheap 409 first.
- **Calibrate the scrypt cost from one timing sample.** Rejected: a busy or slow machine (or a
  debug build) lowers it silently; the cost is pinned at 2^18 and unlock accepts at most 2^22.
- **Purge removed wallets before writing the vault (D21's order).** Rejected: a failed vault
  write could lose labels.
- **Allow more than one instance per data folder.** Rejected: an exclusive lock on
  `<data-dir>/.lock` is held for the process's life.
- **Let the BIP329 export's `origin` fail open.** Rejected: a key it cannot find, or anything
  key-like left over, gives the script type only.

## Consequences

Every session route now needs both the cookie and the page key, and the key lives in
`localStorage` so tabs of this origin share it; a Lock or any 401 clears it. Setup answers 409 on
an existing vault before parsing, and validation runs on the blocking pool. A config holds at most
50 wallets and 4,096-byte descriptors; `/setup` and `/config` take at most 256 KiB, `/unlock` and
`/passphrase` 16 KiB. Vaults written by an earlier, calibrating version still open because unlock
accepts up to 2^22, and the next save rewrites them at 2^18. A failed vault write deletes nothing,
and a failed purge is finished by the next unlock's reconcile. The app assumes a single-user
machine: another account could impersonate the Tor proxy or the dashboard's port.

## Amendments

- **2026-12-18 — the minimum Rust is 1.95.** `AtomicUsize::try_update` (`take_one`) is stable
  since 1.95, and `fetch_update` is deprecated since 1.99; the single-instance lock's
  `File::try_lock` still needs only 1.89. `rust-version` is 1.95.
- **2026-12-20 — the lock file holds the running instance's port.** `lock_data_dir` empties
  `<data-dir>/.lock` as soon as it takes the lock, so a port from an earlier run never survives
  and a second start while the first is still starting sees an empty file. After the listener
  is bound, `paths::write_lock_port` writes the port there as plain decimal text — the port
  only, no path, key or token. With `--open`, a second start that gets `LockError::Held` reads
  it (`paths::read_lock_port`, bounded to six bytes: a port is at most five digits, and the
  sixth refuses longer text; digits for 1–65535 by `util::parse_port_text`), prints
  `Dashboard: http://127.0.0.1:<port>`, opens that address with exit 0, and keeps the printed
  address whatever the opener does. Empty or malformed keeps today's "already running"
  message and exit code; without `--open` a second start is unchanged. The lock is still taken
  before the vault or DB is touched and held for the process's life.
- **2026-12-26 — the config save marks what it removes before the vault write; unlock finishes
  only marked removals and refuses the rest.** "The vault before the purge" gains a mark
  between the two: `access::save_config` writes `meta.pending_forget` (the forgotten wallet ids
  and/or `lightning` when no node remains and rows are stored) **before** the vault write; if
  the mark can't be written the save is refused, and a failed vault write restores the earlier
  mark and deletes nothing. After the vault write it purges the marked wallets and Lightning
  history, then clears the mark once both succeeded; a failed purge keeps the mark for the next
  unlock. At unlock, `store::listing_at` reads the listing through a read-only connection before
  any migration and `access::check_listed` refuses unchanged (428 `AccessError::Unlisted`) any
  recorded wallet or stored Lightning rows the config lacks and no mark explains — an older
  `vault.age` beside a newer `history.db`, this vault beside an older `history.db`, or a removal
  begun under an earlier version, which has no mark — naming what is there, that nothing changed,
  the causes, the guide's Backup and restore steps and removing the wallet or node again if the
  user had removed it. `ownership::reconcile` and `lightning::store::reconcile` purge only what
  the mark names and the mark is cleared when both succeed; `setup` keeps working since a fresh
  database has nothing to refuse. The mark lives in `history.db`, never the vault, so vault
  backups don't carry it and a wallet removed and later added again is not purged.
- **2027-01-01 — the page forgets its key only while it is still the stored one.** With several
  tabs of this origin open, a new unlock replaces the stored key; a tab left on the earlier
  session (its event stream suspended or closed) could miss `locked` and answer a later 401 by
  removing the newer session's key, sending the other tab back to the unlock page at its next
  reload. `forgetKey` now removes `bradar.key` only when it equals the key the page loaded and
  uses: Lock, the `locked` event, auto-lock and every 401 still remove the ended session's own
  key, and a tab whose key no longer matches the session leaves the newer key in place.
