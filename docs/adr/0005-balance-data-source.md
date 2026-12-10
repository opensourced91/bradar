# D5 — Balance data source: own node over Tor first; abstract behind a trait
Status: Accepted · Date: 2026-07-05 · Revised by D24 · Supersedes —

## Context

Full privacy is the point, and a full node is already part of the setup.

## Decision

The first `BalanceProvider` implementation targets the user's own Electrum server over Tor. The provider is a **trait** so other backends (public Esplora, etc.) can be added later without touching the rest of the tool.

## Alternatives considered

No alternatives were recorded.

## Consequences

The data source stays on the user's own infrastructure over Tor. The trait would let other backends (public Esplora, etc.) be added later without touching the rest of the tool.

D24 removed the `BalanceProvider` trait (one implementation, no consumer — YAGNI); the data source is still the user's own Electrum server over Tor.
