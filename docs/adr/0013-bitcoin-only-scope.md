# D13 — Scope: a sovereign **Bitcoin** tool (on-chain + Lightning), not a multi-chain tracker
Status: Accepted · Date: 2026-08 · Supersedes —

## Context

The project's identity and scope were questioned: should it follow assets beyond bitcoin? This resolved the "identity fork" from the 2026-08 vision brainstorm.

## Decision

The app's identity and core focus is **Bitcoin and its sovereignty** — on-chain (descriptors) plus Lightning, all queried against the user's own infrastructure, leaking nothing. Non-BTC assets (USDT, other chains) are **out of core scope**. If a non-BTC asset is ever added, it must be **clearly walled off and visually distinguished from BTC**, with its privacy tradeoff explicit and opt-in.

## Alternatives considered

- Tracking non-BTC assets in core scope was rejected: most such assets cannot be tracked sovereignly (USDT lives on Tron/Ethereum, which needs a third-party API or a whole other node, and that breaks the north star).

## Consequences

The app stays a Bitcoin tool. A non-BTC addition would be isolated and opt-in, with its privacy cost stated, rather than blended into the Bitcoin view.
