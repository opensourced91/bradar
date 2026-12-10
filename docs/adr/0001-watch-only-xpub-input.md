# D1 — Watch-only, xpub input, never private keys
Status: Accepted · Date: 2026-07-05 · Revised by D12 · Supersedes —

## Context

A viewer needs wallet data to derive addresses and read balances, but it must not hold the keys that can spend them.

## Decision

The tool takes xpubs (public data) and only *derives and reads*. It never handles private keys, so it can never move funds. This is the core safety property.

D12 revised the input: it became an output descriptor (which carries the xpub and says the script type); watch-only, never a private key, stands.

## Alternatives considered

No alternatives were recorded.

## Consequences

The worst-case failure is a wrong number on screen. The watch-only property is the core safety property of the tool.
