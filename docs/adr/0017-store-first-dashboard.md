# D17 — Dashboard is store-first: render from `history.db`, then reconcile with a live scan
Status: Accepted · Date: 2026-09-06 · Revised by D27, D30 · Supersedes —

## Context

The dashboard originally ran an always-live portfolio scan on open, so the page waited on the Tor scan and leaked traffic on every view.

## Decision

Opening the dashboard must be **instant and offline**: show what is already in the encrypted history store first, *then* trigger a live scan in the background to reconcile. This superseded the original always-live portfolio scan on open.

- **On open**: derive balances and the UTXO set from `history.db` (an unspent output = one of the app's outputs that no stored input spends) and render immediately — no Tor round-trip required.
- **Then scan**: kick off an **incremental** scan/sync in the background. It updates the stored graph (new txs, newly-spent outputs) *and* discovers UTXOs not yet in the store.
- **Flag provenance in the UI**: mark each UTXO as **already tracked in the history DB** vs. **newly found by the scan** (present on-chain but not yet stored). The scan folds the "missing" ones into `history.db` so a subsequent open shows them as tracked.
- **Why**: the tx graph already stored is enough to compute current balances and UTXOs, so re-scanning live on every open is redundant and slow (and leaks Tor traffic on every page view). Store-first makes the common case fast, leak-free and works offline; the live scan becomes a *reconciliation* step, not a prerequisite. This unifies the old "Refresh" (live balances) and "Sync history" (grow the graph) into one incremental reconcile, and is effectively the front half of D16's second step (the control layer).

## Alternatives considered

- An always-live portfolio scan on open was rejected: the stored tx graph is enough for balances and UTXOs, and a live scan on every open is redundant, slow and leaks Tor traffic on every page view.
- Keeping "Refresh" and "Sync history" as two actions was rejected: one incremental reconcile covers both.

## Consequences

Opening is instant and works offline; store-first makes the common case fast and leak-free. The live scan becomes reconciliation rather than a prerequisite. The two old actions become one.

D27 and D30 revised the reconcile: the background pass is the live engine (catch-up, then notifications), and the "newly found by the scan" flag went with Refresh — pending coins come from the engine's overlay. Store-first rendering stands.
