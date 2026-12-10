# D11 — Adopt Clippy + rustfmt; forbid `unsafe`
Status: Accepted · Date: 2026-08-09 · Supersedes —

## Context

Formatting and lint consistency should come from the official toolchain rather than a hand-written style guide. A watch-only wallet never needs `unsafe`.

## Decision

Use **rustfmt** (`cargo fmt`) for formatting and **Clippy** (`cargo clippy`) for linting — both ship with the toolchain. Convention: run `cargo fmt` and `cargo clippy` before each commit, and treat Clippy warnings like errors to clear. Codify this project-wide via a `[lints.rust]` table in `Cargo.toml` with `unsafe_code = "forbid"` — justified because a watch-only wallet never needs `unsafe` (a real, present reason, not speculative).

## Alternatives considered

- Pre-commit hooks and CI enforcement were deferred per YAGNI as overkill for a single-developer repository; revisit if collaboration or CI appears.

## Consequences

Formatting and lints are uniform and run from the standard toolchain. `unsafe` is forbidden at the crate level. Enforcement before a commit relies on the convention, not on a hook.
