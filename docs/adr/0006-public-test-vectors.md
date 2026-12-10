# D6 — Develop against public test vectors, not the real xpub
Status: Accepted · Date: 2026-07-05 · Supersedes —

## Context

Address derivation and balance reads need known-good inputs before they can be trusted with wallet data.

## Decision

During development, use the official BIP84 test-vector xpub (with known expected addresses) so results are verifiable. Point the tool at a real xpub only once it is trusted.

## Alternatives considered

No alternatives were recorded.

## Consequences

Development and tests can check derived addresses against public expected values without using wallet data. The switch to a real xpub waits for that verification. No trade-offs were recorded.
