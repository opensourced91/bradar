# D49 — Node wallets marked: kept out of Receive; a single-path change chain recorded as change
Status: Accepted · Date: 2026-11-19 · Supersedes —

## Context

Two problems the D48 build found, fixed 2026-11-19. (1) Receive could hand out an address of a
wallet imported from the node; LND only sees a payment to an address it derived itself. (2) The
hybrid account's change wallet `wpkh(K/1/*)` is single-path, so every walk numbered it **chain
0**: Receive offered it, its coins were never change (`is_change` needs chain 1), the privacy
change rules didn't apply.

## Decision

- **Two optional fields on `Wallet`, like `origin` (D38).** `source = "node"` (absent = your
  own wallet) and `chain = "receive" | "change"` (only on a single-path descriptor; absent =
  receive). Typed enums with serde `rename_all = "lowercase"`; an unknown word is refused by
  serde, a `chain` on a `<0;1>` descriptor by validation, naming the wallet. `#[serde(default,
  skip_serializing_if = "Option::is_none")]`: an old vault loads and re-saves byte-identical.
  Neither field is part of the wallet id — marking re-keys nothing.
- **One source of truth for chain numbers: `Wallet::chains()`** (`config::chains_of`) —
  `(number, single-path descriptor)` pairs: a multipath descriptor's paths in order, a
  single-path one numbered by its marker. The live engine's catch-up, the label checks
  (`label_store::Ownership`), the import's "already watched" map, Receive
  (`Wallet::receive_chain`) and Settings' first address go through it. `Config::check_distinct`
  (addresses only, no numbers) and the import's walk over a *proposed* descriptor stay as they
  were.
- **Receive.** A node wallet → **409** *take its addresses from your node (for example `lncli
  newaddress p2tr`)*; a change-only wallet → 409 too (change addresses aren't handed out). The
  portfolio's wallets carry `node` and `receive`; the page leaves those out of the picker and
  shows one line for node wallets — that line alone when only node wallets are configured.
- **The import.** Proposed wallets carry `source = "node"`, the hybrid change wallet also
  `chain = "change"`. A watched wallet without the markers (imported before, or added by hand)
  gets a `mark` — its id and the markers to set (the change marker only on a single-path
  wallet of the node's change chain) — shown *already watched — mark as the node's wallet*
  with a tick, saved through the normal passphrase-gated config save. Nothing changes by itself.
- **Settings → Wallets** shows a neutral *Lightning node* tag; no toggle elsewhere (YAGNI). The
  page sends the markers back with every save, and drops them with a descriptor that is another
  wallet.
- **The stored chain follows the marker, in the same save.** Only `addresses.chain` is keyed by
  chain (outputs, inputs and labels name an address; live cursors and the pending overlay are
  rebuilt by the engine restart). After the vault write, `ownership::align_chains` rewrites it
  for every single-path wallet in one transaction (`UPDATE … WHERE wallet_id = ? AND chain <>
  ?`); statuses stay, so the engine's catch-up re-fetches nothing. Every unlock's reconcile runs
  it too, finishing a save whose rewrite failed (logged, like a failed purge). No rescan needed,
  **no schema change**. `is_change` stays the one change rule; the wallet's coins now satisfy it.
- **Tested** end to end over the fake Electrum chain: a funding tx from the node's receive
  wallet with its change on the unmarked change wallet — not change; marked → change, the total,
  the tx's type and amount and the privacy report's coins unchanged, Receive refuses both;
  the same after an unlock and after a Rescan. No new dependency; `cargo audit` exit 0.
  *(Decided and built 2026-11-19.)*

## Alternatives considered

- **Leave node wallets in Receive.** Rejected: LND only sees payments to addresses it derived
  itself, so the payer's coins would be invisible to the node.
- **Add a Settings toggle for node wallets.** Rejected (YAGNI): a neutral *Lightning node* tag
  and the picker rule are enough.
- **Make marking a new wallet id.** Rejected: neither field is part of the id, so marking
  re-keys nothing.
- **Rewrite the stored chain numbers with a rescan or a schema change.** Not needed: only
  `addresses.chain` is keyed by chain, and `align_chains` rewrites it in one transaction after
  the vault write.

## Consequences

An old vault loads and re-saves byte-identical, and marking a wallet re-keys nothing. Receive
refuses a node wallet and a change-only wallet with a 409, and the page shows one line for node
wallets instead of offering them. `Wallet::chains()` is the one source of chain numbers, so the
engine, labels, import, Receive and Settings agree. `align_chains` follows the marker in the same
save, survives a failed rewrite at the next unlock, and needs no rescan and no schema change.
`is_change` remains the one change rule, and the marked wallet's coins now satisfy it.
