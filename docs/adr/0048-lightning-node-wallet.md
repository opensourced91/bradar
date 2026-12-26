# D48 — The Lightning node's on-chain wallet watched by a confirmed import, channel opens and closes tagged on-chain
Status: Accepted · Date: 2026-11-17 · Revised by D49, D50 · Supersedes —

## Context

The coins of your LND's own on-chain wallet belong next to your other wallets, and the channel
transactions belong in Activity and in a coin's history — still read-only. Four product decisions
were made on 2026-11-17: how the wallet is imported, how the gap limit is handled, whether channel
transactions get privacy notes, and which network is accepted. Designed 2026-11-17, built
2026-11-19.

## Decision

- **Four product decisions.** (1) **A one-time import, confirmed by you** — the app never changes
  the config by itself. (2) **The gap limit:** a warning at import when what the node derived
  needs a larger one, with the number to set — no per-wallet gap limit. (3) **No privacy notes
  for channel transactions** yet; the existing findings apply to them as to any transaction.
  (4) **Mainnet only:** an account key of another network is refused, said clearly.
- **Eight calls.** The allow list gains `WalletKit.ListAccounts` (public account keys only).
  Bake command:
  `lncli bakemacaroon --save_to btc_tracker.macaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts`
  (Umbrel: `docker exec -it lightning_lnd_1 lncli bakemacaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts`).
  One source, as in D46. A five- or seven-call macaroon stays valid; the import button names
  the missing call and shows the new commands.
- **The import: asked on a button, saved by you.** Settings → Lightning → *Watch the node's
  on-chain wallet* calls `GET /api/lightning/accounts`, which reads `ListAccounts` over Tor
  **only then** (never in the poll loop; one at a time) and answers a proposal; it changes
  nothing. The ticked wallets go through the normal, passphrase-gated config save as ordinary
  wallets named e.g. *Node · Native SegWit* (renamable, origin settable). Removing the Lightning
  node keeps them.
- **What was relied on from LND's documentation** (no real node reached): `ListAccounts` is
  `GET /v2/wallet/accounts` on the REST proxy (`walletkit.yaml`); `Account { name,
  address_type, extended_public_key, master_key_fingerprint (bytes), derivation_path,
  external_key_count, internal_key_count, watch_only }` and the address-type table of
  `walletkit.proto` — `HYBRID_NESTED_WITNESS_PUBKEY_HASH` = NP2WKH external, P2WKH internal.
  Still to confirm against a real node: the exact JSON (the fingerprint's form, the counts), the
  key prefixes LND writes per account, and that the addresses match the node's
  (`lncli wallet addresses list`).
- **Keys through the `bitcoin` crate.** `base58::decode_check`, a SLIP-132 version swap, then
  `Xpub::decode`: no hand-written crypto. Test-network versions are refused (decision 4).
- **Descriptors.** Native SegWit `wpkh(K/<0;1>/*)`, Taproot `tr(K/<0;1>/*)`, Nested SegWit
  `sh(wpkh(K/<0;1>/*))`; the **hybrid nested** account → two single-chain wallets
  `sh(wpkh(K/0/*))` (receive) and `wpkh(K/1/*)` (change), only when the node used an address in
  it. `[fingerprint/path]` only with a non-zero fingerprint and a path matching the key's depth
  and last step. Already watched = an existing wallet derives the same first address on a
  chain (same key, same script type, whatever the origin).
- **The gap warning.** A walk with gap limit `G` reaches index `L + G` (`L` = the last used
  index the store knows, none for a wallet not watched yet); `N` derived addresses need
  `G ≥ N − (L + 1)`. Shown per chain, with the number to set and a link to the setting.
- **Channel transactions, schema v12.** `ln_channel_txs (node_pubkey, txid, role,
  channel_point, peer_pubkey, capacity)`, roles `open` / `close` / `sweep`, filled each round
  from the lists the poll already reads (channel points; `closing_txid` of waiting and force
  closes; `closing_tx_hash`; LND's `resolutions[].sweep_txid`), every value checked, upserted,
  purged with the payments (`ln_store`'s purge: another node, removal after the vault write,
  reconcile at unlock, rescan). A stored tx spending a close's output is a sweep too (at read
  time). Migration v11 → v12 in one transaction; the v9 fixture migrates on a copy.
- **Activity and a coin's history.** Rows, pending rows and the detail carry the tag: *Channel
  open* / *Channel close* / *Channel close · swept*, the peer's alias (when the node knows it,
  escaped) or short key, the capacity (masked with the amounts), the channel point in the
  detail; amounts unchanged; the type filter keeps its three words (open = sent, close and
  sweep = received). A coin's history: a step spending a channel point — or sweeping a close's
  output — is *From a channel* and the walk stops there; a funding tx's change is *Channel
  open*. *(Choice: the sweep counts as "from a channel" too — it is how a force-closed
  channel's coins reach the wallet.)* The unified total is unchanged; a funding output is never
  a coin of yours (tested).
- **Known limit.** The Receive tab can hand out an address of an imported node wallet that the
  node hasn't derived yet; the node wouldn't see coins sent there until it derives it. The page
  and the guide say to take node addresses from the node. D49 closes this limit (see
  Consequences).
- No new dependency; `cargo audit` exit 0.

## Alternatives considered

- **Let the app add the node's wallets to the config by itself.** Rejected: the import is
  one-time and confirmed by the user; nothing changes without a normal, passphrase-gated save.
- **Set a per-wallet gap limit.** Rejected: the import warns with the number to set instead.
- **Add privacy notes for channel transactions in this decision.** Deferred; the existing findings
  apply to them as to any transaction. D50 later lifted this decision.
- **Accept an account key from another network.** Rejected: mainnet only, refused clearly.
- **Unpack the account key by hand.** Rejected in favour of `base58::decode_check`, a SLIP-132
  version swap and `Xpub::decode` from the `bitcoin` crate.

## Consequences

The node's on-chain coins sit next to the other wallets, and channel opens and closes are tagged
in Activity and in a coin's history; nothing is sent, paid, opened or closed. The import is a
proposal until a normal config save, and removing the Lightning node keeps the imported wallets.
A five- or seven-call macaroon still works, with the import button naming the missing call. The
gap warning gives the number to set rather than adding a per-wallet setting. Channel transactions
are stored in schema v12 and purged with the payments. A sweep counts as "from a channel" because
that is how a force-closed channel's coins reach the wallet, and a funding output is never a coin
of yours. **D49 revised this decision:** imported wallets are marked as the node's (Receive leaves
them out — the known limit is closed); the hybrid change wallet is recorded as chain 1. **D50
revised it again:** decision (3) is lifted — channel coins get privacy notes (a public channel's
funding change or close, a classic channel's close); `ln_channel_txs` gains `public` / `taproot`
(v13).

## Amendments

**2026-12-25 — a close's output that is yours is an ordinary coin.** An output of a close that is
already yours — a cooperative close paying your wallet — can be spent like any other coin of
yours: the payment is an ordinary payment, listed under *Sent*, its coin's history goes on
through it (showing the other coins spent with it), and its change takes no channel note of its
own; a new channel funded with such a coin is a *Channel open* whose change gets the funding note.
Only an output of a close that is **not** yours — the script a force close pays, which isn't a
wallet address — is a sweep when spent, at read time, in Activity's tag and type filter and in a
coin's history and notes. The close itself and the coin it pays you keep their notes. The stored
rows, the schema and the indexed lookups are unchanged.
