# D3 — Use the `bitcoin` crate (rust-bitcoin), v0.32.101
Status: Accepted · Date: 2026-07-05 · Supersedes —

## Context

The tool needs Bitcoin primitives (keys, addresses, scripts, transactions) without implementing them itself.

## Decision

Use the `bitcoin` crate (rust-bitcoin), v0.32.101. It is the standard, well-maintained Bitcoin library for Rust. The project is a binary crate, `btc_tracker`, on Rust edition 2024.

## Alternatives considered

No alternatives were recorded.

## Consequences

Bitcoin types and encodings come from one maintained library rather than local code. No trade-offs were recorded.
