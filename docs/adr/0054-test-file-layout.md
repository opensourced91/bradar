# D54 — Tests in a file beside their module, shared test fixtures, `AppError`'s constructors
Status: Accepted · Date: 2026-11-20 · Supersedes —

## Context

A refactor on 2026-11-20. Production files carried their tests inline, so opening a module to read
its code meant scrolling through its tests, and each test file repeated the defaults of a fresh
setup. The change is behaviour-neutral: nothing served or stored changes.

## Decision

- **Where tests live.** Never inline in a production file. A module's tests are a file beside it,
  declared `#[cfg(test)] mod tests;`: `foo.rs` → `foo/tests.rs`, a `mod.rs` → `tests.rs` beside
  it, the crate root `main.rs` → `src/tests.rs`. More than one test file for a module: named by
  topic (`store/fixture_tests.rs`, `live/next_spend_tests.rs`). No `#[path]`; the name stays
  `tests`, so every test keeps its full name. The test-only files (`fake_electrum.rs`,
  `fake_lnd.rs`, `fake_cln.rs`, `multisig_vectors.rs`) keep their tests inside — they are test
  code already.
- **Shared fixtures.** `Config::for_tests(wallets)` (`cfg(test)`, `config.rs`) gives the defaults
  a fresh setup gets, behind the fake Electrum onion; a test that depends on another value names
  it with `Config { gap_limit: 5, ..Config::for_tests(w) }`. A new setting is one test edit, not
  one per test file. One live-engine start (`live::tests::start_demo(chain, tag)`: fake Electrum,
  a fresh history DB, the engine), one Lightning history setup (`history_fixture`), one session
  with a node added (`node_session`); copies that differ in substance stay as written.
- **`AppError::locked()`, `::bad(msg)`, `::internal(e)`** — 401 `locked`, 400 with the message,
  500 with the error's text — replace the handlers' hand-written repeats (promoted from
  `labels_api.rs`). The same status and the same body text.
- **Why.** Opening a module to read its code no longer means reading its tests:
  `main.rs` 339 KB → 113 KB, `live.rs` 149 KB → 86 KB; production Rust 39,765 → 23,730 lines.
- Proof: `cargo test -- --list` identical before and after (552 + 1 ignored), clippy and fmt
  clean, the page harness output unchanged, no served file changed. *(Decided and built
  2026-11-20.)*

## Alternatives considered

- **Keep tests inline in production files.** Rejected: a reader of the module paid for its tests
  in the same file.
- **Name test files through `#[path]`.** Rejected: the name stays `tests`, so every test keeps
  its full name.
- **Repeat the fresh-setup defaults in every test file.** Rejected: one shared
  `Config::for_tests` makes a new setting one test edit instead of one per file.

## Consequences

A module's tests sit beside it and keep their full names; the test-only files keep their tests
inside because they are test code already. Shared fixtures cut repeated setup, while copies that
differ in substance stay as written. `AppError`'s three constructors keep the same status and
body text as the hand-written handlers they replace. The measured effect is `main.rs` 339 KB → 113 KB
and `live.rs` 149 KB → 86 KB, with production Rust 39,765 → 23,730 lines. The test list
is identical (552 + 1 ignored), clippy and fmt are clean, the page harness output is unchanged,
and no served file changed.
