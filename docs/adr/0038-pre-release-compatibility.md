# D38 — Pre-release compatibility: upgrade only from the previous version; refuse older data unchanged
Status: Accepted · Date: 2026-11-10 · Supersedes —

## Context

The app carried one-time upgrade paths for every earlier data layout: the move from the launch
folder (D22), the address backfill and leftover purge (D21), the re-key of passphrase-keyed DBs
(D23), the vsize and input fill-ins (D26, D33), and tolerance for a stored config breaking the
onion rule (D29). Existing data is at schema v8, every path has run on it, and the catch-up
reports nothing left to fill.

## Decision

- **Policy until a public release.** A version must upgrade data only from the **previous**
  version — the previous released or supported version. A one-time upgrade path is removed once
  existing data has passed it. The migration *mechanism* stays (future schema changes, e.g. wallet
  fingerprinting); migrations v1–v8 stay in code, and a new DB still runs all of them.
- **Data safety stays non-negotiable.** What this version can't use as it is, it **refuses —
  never opens for writing, migrates, modifies or deletes**; the file stays byte-identical, and the
  409 message says what to do:
  - a `history.db` below `store::BASELINE_VERSION` = 8 → move it aside, unlock (rebuilt from the
    node), import a labels export; one **newer** than the app knows → run that version, or restore
    the copy made before it. The version is read through a **read-only** connection before
    anything is written or re-permissioned; a version-0 file holds no data (each migration commits
    with its version bump) and is set up like a new one;
  - a vault in the old format — a bare config, or `migration_pending = true` (half-way through the
    D23 move) → move `vault.age` and `history.db` aside and set up again with your descriptors;
  - a stored config breaking D29 → the same, with an onion host and a local proxy. This replaces
    D29's "no lockout": the engine's `Misconfigured` phase is gone, so the engine only ever gets a
    config that passed the rules — and still re-checks before connecting, a breach being a panic
    (→ `Failed`) with nothing sent;
  - Setup next to a `history.db` with no vault → move it aside, or put its vault back.
- **Kept deliberately.** `migration_pending` stays in the vault, always written `false`, so the
  on-disk format doesn't change; the then-unused `meta` table stays (dropping it would be a
  migration; since D44 it holds the pending-rescan mark); serde defaults for `gap_limit` /
  `auto_lock_minutes` (a stored config may lack them — removing them could lock a user out); the
  outpoint-link path in "touches" and the `COALESCE` in the history view (cheap, and they only ever
  add ownership a NULL `inputs.address` would miss); the page's honest fallbacks for an unknown
  rate or input value.
- **At a public release: a "1.0 baseline".** Squash the migrations into one clean schema and
  promise full compatibility from then on — planned before 1.0, not done now.
- **Why.** Each upgrade path is code, tests and docs to maintain for data that no longer exists
  (YAGNI) — and each one that writes to old data is a way to damage it. Refusing with a clear
  message keeps the one guarantee that matters: nothing is ever lost or changed behind the user's
  back.

## Alternatives considered

- **Keep every one-time upgrade path.** Rejected: code, tests and docs for data that no longer
  exists, and each writing path is a way to damage old data.
- **Migrate older data in place.** Rejected: a refusal keeps the file byte-identical; a migration
  would change it behind the user's back.
- **Keep tolerating a stored config that breaks D29.** Rejected: the engine would still receive an
  invalid config; the `Misconfigured` phase is gone, so the config is refused at unlock instead.

## Consequences

The app carries only the migration mechanism and the migrations a new DB needs, not one path per
past layout. Data older than the baseline is refused unchanged, with a 409 message that says how to
move it aside, rebuild from the node and import a labels export; data newer than the app should be
opened by that version, or restored from the copy made before it. A version-0 file is set up like
a new one, and a setup next to a database without a vault is refused with the two ways out. The
compatibility fields (`migration_pending`, `meta`, serde defaults) stay so the on-disk format does
not change. The cost is that an older data
directory is not upgraded automatically, and the user must move files or restore a copy; the
benefit is that nothing is opened for writing, migrated, modified or deleted behind their back.
The 1.0 baseline is planned for later, not part of this decision.
