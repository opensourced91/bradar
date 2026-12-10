# D55 — One area, one folder under `src/`; `main.rs` is startup, the HTTP layer is `server/`
Status: Accepted · Date: 2026-11-20 · Supersedes —

## Context

A refactor on 2026-11-20. `src/` held 40 files and 28 folders with no single rule for where an
area lived, and `main.rs` mixed startup with the HTTP layer. The change is behaviour-neutral:
nothing served or stored changes, and there is no schema or dependency change.

## Decision

- **An area is a folder with a `mod.rs`:** `server/`, `wallet/`, `chain/`, `storage/`,
  `labels/`, `lightning/`, `privacy/`, `testing/`. Each `mod.rs` starts with a `//!` line per
  file of the area. `web/` holds what the browser gets (`include_str!`'d), `util.rs` and `cli.rs`
  stay at the root.
- **A leaf module stays `foo.rs`**, its tests in `foo/tests.rs` (D54); a leaf with children puts
  them in `foo/` (`storage/store.rs` + `storage/store/migrations.rs`, `chain/live.rs` +
  `chain/live/`). No `#[path]` in `src/`.
- **Where things went:** `labels/store.rs` (was `label_store`), `lightning/store.rs` and
  `lightning/channels.rs` (`ln_store`, `ln_channels`), `server/routes/labels.rs` (`labels_api`),
  `wallet/pending_tx.rs`; `testing/` holds the fakes and the multisig vectors (`cfg(test)`).
- **`main.rs` is startup:** command line → data directory → router → serve. `server/mod.rs` has
  the state, the router and `AppError`; `gate`, `blocking`, `session`, `events`, `assets` and
  `routes/` (one file per area) the rest. Its tests are `server/tests/` — `mod.rs` the shared
  helpers, one file per area — and the router scan reads every file of `server/`. An item used
  outside its file is `pub(super)`, or `pub(crate)` when that isn't enough.
- **No aliases.** A path in the code names where the file is (`crate::storage::store`); no
  `use` at the root keeps an old path alive.
- **Why.** `ls src/` names the areas (3 files + 11 folders, was 40 files + 28 folders), and an
  area is one directory to open: `src/lightning/` is the whole of Lightning. *(Decided and built
  2026-11-20.)*

## Alternatives considered

- **Keep the flat `src/` layout.** Rejected: `src/` did not name the areas, and an area's files
  were scattered among the others.
- **Keep root `use` aliases for the old paths.** Rejected: a path in the code names where the
  file is, and no alias keeps a retired path alive.
- **Leave `main.rs` as startup and HTTP together.** Rejected: startup is command line → data
  directory → router → serve, while the HTTP layer lives in `server/`.

## Consequences

`ls src/` names the areas: 3 files and 11 folders instead of 40 files and 28 folders, and
`src/lightning/` is the whole of Lightning. A leaf keeps `foo.rs` with `foo/tests.rs`, and a leaf
with children keeps them in `foo/`; no `#[path]` is used. `main.rs` is startup only, and
`server/mod.rs` holds the state, the router and `AppError`, with one route file per area. The
router scan reads every file of `server/`. An item used outside its file is `pub(super)` or, when
necessary, `pub(crate)`. There is no schema or dependency change.
