# D19 — Sync-engine target: store-first dashboard + a live layer; store only *deeply* confirmed txs
Status: Accepted · Date: 2026-10-31 · Revised by D27 · Supersedes D17 (original framing)

## Context

The mature shape of the app is a proper watch-only **sync engine** (cf. Sparrow / bwt / Specter): an immutable deep store, a live layer for the recent/mutable zone, and a reorg-safe boundary between them. This decision refined D18's store boundary.

## Decision

- **User-facing flow**: open → render instantly from `history.db` (D17 store-first); on open a reconcile (sync) runs in the **background** to catch new coins; the chart/balances fill progressively. Two background tasks then run on a persistent connection: (1) **new-block updates** — on each block, update the app's txs' confirmation depth; (2) **mempool** — surface txs not yet mined (pending).
- **Reorg resilience via the store boundary** (the key refinement to D18): a tx with `height > 0` is *confirmed* but **not yet final** — a chain reorg can re-mine it at another height, return it to the mempool, or drop it. So the **store persists only txs with ≥ N confirmations** (N≈6, "deeply confirmed" = practically irreversible), **not merely `height > 0`**. Everything shallower — mempool, 1…N−1 confs — lives in the **live layer**, provisional. A coin matures: mempool → 1 conf → … → N confs → **graduates into the immutable store**. This keeps D18's "if it's stored it's complete and never changes" invariant **honest** (it was wishful for low-conf txs), at the cost of the store lagging the tip by ~N blocks (~1h), which the live layer covers.
- **Reorg detection** is needed only in the shallow window: track the **block hash per height** there; on each new tip, walk back comparing hashes — a mismatch means a reorg, so re-fetch that window. The deep store is never touched.
- **Live layer = subscriptions**, unlocked by the `call()` id-matching fix (`19f4e5e`): a persistent connection running `blockchain.headers.subscribe` (new blocks → conf depth + reorg check) and `blockchain.scripthash.subscribe` (mempool/address activity → pending). This also retires the redundant live `scan_portfolio` double-walk once in place.
- **Steps**: (1) store-first open — `current_utxos` → `Portfolio` (in progress at the time); (2) background reconcile on open + progressive display; (3) live block subscription (conf depth + reorg window) and raise the store boundary to ≥ N confs; (4) mempool via scripthash subscription. Each step is additive; until the live layer exists, the current live `scan_portfolio` stays as the stand-in for "Refresh".

## Alternatives considered

- Storing every confirmed tx from `height > 0` (the D18 boundary) was rejected: a low-conf tx is not final and can change, so the immutable store would not be honest. Only deeply confirmed txs were to enter the store, with the shallow window in the live layer.

## Consequences

The store lags the tip by ~N blocks (~1h), which the live layer covers. Reorg detection is confined to the shallow window; the deep store is never touched. Each step is additive, and the live `scan_portfolio` remains the stand-in until the live layer exists.

## Amendments

**2026-11-01 — revised by D27.** The live layer was built without the deep-confirmation tier and the per-height block-hash window: txs are stored from 1 confirmation, and the store is kept a mirror of the chain by per-address **status** notifications, which reveal reorgs — also those that happened while disconnected. The text above is the original plan.
