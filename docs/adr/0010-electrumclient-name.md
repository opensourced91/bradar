# D10 — Name the type `ElectrumClient`, not `FulcrumClient`
Status: Accepted · Date: 2026-07-05 · Supersedes —

## Context

The client speaks the generic **Electrum protocol** (`server.version`, `blockchain.scripthash.get_balance`). Nothing in it is Fulcrum-specific; it works identically against electrs/ElectrumX.

## Decision

Name the type `ElectrumClient`, after the contract it embodies, not the incidental server instance behind it. Rename the config keys `fulcrum_onion`/`fulcrum_port` to `electrum_onion`/`electrum_port` to match. Apply the rename during the module split.

## Alternatives considered

- `FulcrumClient` was rejected: it over-specifies the incidental server instance and would mislead.
- Naming after the transport (Tor) was rejected: the transport is likewise incidental to the name.

## Consequences

The name works for electrs/ElectrumX as well as Fulcrum, and the config keys match the type. It is a pure naming change: no capability was added, so YAGNI does not apply.
