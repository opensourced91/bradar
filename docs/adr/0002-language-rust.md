# D2 — Language: Rust
Status: Accepted · Date: 2026-07-05 · Supersedes —

## Context

The project is a local, security-sensitive Bitcoin viewer that handles wallet data.

## Decision

The project is written in Rust.

## Alternatives considered

No alternatives were recorded.

## Consequences

The toolchain follows from Rust: the `bitcoin` crate (D3), rustfmt and Clippy with `unsafe_code = "forbid"` (D11), and SOLID/YAGNI applied through Rust idioms (D9). No trade-offs were recorded.
