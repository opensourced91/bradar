# D47 — Performance: crash recovery at unlock, a page cache, schema v11, render only what's shown, the address ceiling
Status: Accepted · Date: 2026-11-17 · Supersedes —

## Context

A performance review on 2026-11-17 used synthetic tiers: **S** a personal setup — 1,000 txs, fine
everywhere —, **M** ~9,500 txs and coins over 19,000 addresses, **L** 95,000 txs and 100,000
Lightning payments. It also found a robustness bug on the way.

## Decision

- **A hot journal no longer locks a user out.** A write cut short (kill, crash, power cut)
  leaves `history.db-journal`; the read-only version check (D38) may not roll it back, so every
  unlock answered 500 *attempt to write a readonly database* (`SQLITE_READONLY_ROLLBACK`).
  `check_version` keeps the read-only peek and, **only on that error**, reads the version again
  through `SQLITE_OPEN_READ_WRITE` **without** `SQLITE_OPEN_CREATE`: that first read is SQLite's
  own recovery, back to the last committed state. The same refusals follow; other errors are
  unchanged. SQLCipher journals encrypted pages, so the rollback is a byte copy that needs no
  key (tested: a wrong key restores exactly the committed bytes, then fails).
- **A 64 MiB page cache** (`PRAGMA cache_size = -65536` per connection). SQLCipher decrypts and
  HMAC-checks every page it reads, the OS caches only ciphertext, and SQLite's 2 MB default made
  whole-history queries decrypt the same pages over and over. Memory grows only as pages are read
  and is freed at Lock — decrypted data in process memory while unlocked, as the app's own
  structures already hold (security model updated).
- **Schema v11:** `idx_ln_invoices_hash_idx ON ln_invoices(node_pubkey, payment_hash, idx)`
  replaces `idx_ln_invoices_hash`. The Payments memo ("the first invoice with this hash", in `idx`
  order) walked the primary key — every invoice per payment row. `EXPLAIN QUERY PLAN` is asserted
  for every query that used the old index. `BASELINE_VERSION` stays 8; the v9 fixture migrates on
  a copy to v11.
- **A label search matching nothing** answers an empty page without reading the history.
- **An address-label save derives only what the store doesn't list**: the unused indexes
  below the last used one (Receive may hand one out — kept) and the gap window; used addresses
  come from `addresses`. Same answers as deriving everything (tested); kept under the DB lock — a
  few ms now, and splitting the callers would let the store change between read and write.
  *(The design first named "derive `last_used+1 ..= max`": that would have stopped counting
  unused addresses below the last used one as yours.)*
- **The page renders only the view on screen.** A change re-renders the shown view and marks the
  others; a marked view renders when shown, in the same task that unhides it. Coins and Privacy
  render once per change, when their notes arrive. One portfolio request at a time: the first
  state event shares the page's opening load; later changes get one more request after the one
  in flight (never older than the change). Among phase changes only entering or leaving Live
  reloads the portfolio. Coins paging is **not** part of this.
- **The address ceiling stays and is said clearly.** `MAX_SUBSCRIPTIONS` (20,000 watched:
  used addresses plus the unused ones walked past each chain's last used; ~19,000 used over 10
  chains) used to end every catch-up as "node misbehaving", Offline, retried forever. It is now
  `Phase::TooManyAddresses` (`too_many_addresses`, `address_limit` in `/api/live`): no retries;
  a Rescan walks again, a config save with fewer wallets or a lower gap limit starts a new engine.
  An amber pill *Sync paused — your wallets need more than 20,000 addresses*, the reason and what
  helps in Settings → Wallets; documented in the user guide's limits and troubleshooting.
- **Debug builds optimize the dependencies** (`[profile.dev.package."*"] opt-level = 3`): the
  unlock's work (age's scrypt at 2^18, SQLCipher's C and OpenSSL, secp256k1, rustls) is all in
  dependencies; a debug unlock took 18.8 s, now 0.35 s. Our crate stays a plain debug build (an
  edit still rebuilds in about a second); a clean debug build takes ~1.5 min instead of ~45 s.
  `--release` stays the documented way to run.
- **No new dependency;** `cargo audit` exit 0. *(Built 2026-11-17.)*

## Alternatives considered

- **Keep SQLite's 2 MB page cache.** Rejected: SQLCipher decrypts and HMAC-checks every page read,
  and whole-history queries decrypted the same pages repeatedly.
- **Derive `last_used + 1 ..= max` on an address-label save.** Rejected: it would stop counting
  unused addresses below the last used one as yours.
- **Keep the old address-ceiling behaviour.** Rejected: every catch-up ended as "node
  misbehaving", Offline, retried forever; the ceiling is now a clear paused state with a reason.

## Consequences

A crash during a write no longer makes every unlock fail; the first read through a read-write
connection performs SQLite's own rollback, and other errors are unchanged. The 64 MiB page cache
trades memory while unlocked for far fewer decrypt-and-HMAC passes, and Lock frees it. Schema v11
serves the Payments memo without walking every invoice per payment row. A label search with no
match costs no history read. Address-label saves derive only the missing indexes under the DB
lock, with the same answers as deriving everything. The page no longer re-renders hidden views,
and portfolio requests stay ordered. A wallet above 20,000 watched addresses now pauses with an
amber pill and a reason instead of retrying forever. Debug builds unlock in 0.35 s instead of
18.8 s, at the cost of a clean debug build of ~1.5 min instead of ~45 s.

Left for later: whole-history work per transaction detail and per privacy
request (caching per store version), every chart point sent, the portfolio query scanning all
outputs, the forget preview running real deletes, memory per concurrent privacy request, the
flood bound against a big burst, the Lightning first load's pacing, Coins paging, and the type
filter / label search scans.
