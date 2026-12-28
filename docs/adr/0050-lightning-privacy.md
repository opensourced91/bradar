# D50 — Lightning privacy: what your node shows an observer — schema v13 recorded while open, no new permission
Status: Accepted · Date: 2026-11-17 · Supersedes —

## Context

Lightning feeds the privacy findings: the node's own facts become privacy findings. The frame is the same
mirror as D37 — Note · Caution · Exposed, amber, no score, "an observer can / would"; pure
functions, and the page writes the sentences. Four points were decided on 2026-11-17, and it
was built 2026-11-19.

## Decision

- **Four product decisions.** (1) The levels below; a node linked to KYC coins is **Caution**.
  (2) **Invoices revealing private channels are included** — a v13 column, refilled by a rescan.
  (3) **Public / private recorded while the channel is open**; a channel closed before that is
  *may have been public* — never assumed private. (4) Out of scope: the network graph
  (`DescribeGraph`), probing, payment hop analysis.
- **No new macaroon permission, no new request.** Everything comes from the eight calls' answers
  the poll already reads: `GetInfo.uris`, `ListChannels` / `PendingChannels` (`private`,
  `commitment_type`), `ListInvoices.route_hints`; and the store.
- **Schema v13**, one migration (three `ADD COLUMN`s, one transaction): `ln_channel_txs.public`,
  `ln_channel_txs.taproot` (1 / 0 / NULL = not known) and `ln_invoices.route_hints` (a count; NULL
  = stored before v13). `store` only *learns* publicity and Taproot (`COALESCE`: a closed
  channel's list, which says neither, never clears them) and spreads them to the channel's other
  rows in one statement. An older LND without a pending channel's `private` reads as unknown.
  `BASELINE_VERSION` stays 8; the v9 fixture migrates on a copy to v13.
- **The node's addresses are counted, never kept.** Each uri is classified as it is parsed —
  IPv4 / IPv6 by `std::net::SocketAddr`, a v3 onion by D29's rule (`config::is_v3_onion`),
  anything else *other* (a name, an old onion, no port) — and only `AddressCounts` reach the view,
  the page and the logs.
- **Node findings**: `ln_clearnet_address` (an IP announced) **Exposed**; `ln_hybrid` (onion and
  clearnet) Caution; `ln_leaf_node` (exactly one open channel, or only private ones) Caution;
  `ln_invoice_hints` (invoices you issued carried route hints: count, newest; keysend left out)
  Caution; `ln_kyc_link` (a public or maybe-public channel funded with a coin of yours of KYC
  origin — D40's rule, label tag else wallet default) Caution. Only an onion is said to be fine,
  not a finding.
- **Coin notes**, merged into the coins' own (Coins, the group cards, the filters, a coin's
  history at the step that added them): `ln_public_funding` Caution — the change of a public or
  maybe-public channel's funding (a batch open: the most public of its channels), or a coin out
  of such a channel's close or a sweep of it; `ln_channel_close` Note — out of a **classic**
  channel's close. *(Choice: Taproot or classic is read from the chain first — the script type of
  the funding output as the close's input shows it, P2WSH or P2TR — and only then from what the
  node said; unknown says nothing. The chain is what the observer reads.)* "Out of a channel"
  follows D48's coin-history rule. The funding change is any coin of yours the funding tx made:
  the funding output is never yours, so no second change rule beside `classify::is_change` (D49).
  The funding's merge stays the common-input-ownership finding; Activity's sentence adds *to open
  a Lightning channel*.
- **Advice as data**, each only when relevant: fund channels with non-KYC coins (KYC link);
  announce only your onion address (clearnet, Exposed); prefer private or Taproot channels (a
  public-funding note — Caution; only a classic close — Note); don't fund a channel with coins
  from separate groups (a funding spent two or more of your coins); keep the change of a public
  channel's funding apart (the coins).
- **API.** `GET /api/privacy` gains `lightning` (`announced`, `channels` counts, `findings`,
  `advice`, `invoices_unchecked`), absent without a node; the coin notes join `coins[].notes`.
  `GET /api/lightning` gains `privacy_findings` — the same `node_findings` over facts read without
  the history (one pass over the invoices, one indexed query per funding tx); a failure only leaves
  it out.
- **The page.** Privacy → **Your Lightning node** after the summary (hidden without a node): each
  finding with a line of what an observer sees, the channel counts, older invoices not checked
  yet, the advice. The Lightning tab: *N privacy findings · see Privacy*. Aliases escaped, addresses
  only as kinds, no amounts. No new dependency; `cargo audit` exit 0.
  *(Designed 2026-11-17; built 2026-11-19.)*

## Alternatives considered

- **Assume a channel closed before its publicity was recorded is private.** Rejected: it is *may
  have been public*, because private is never assumed without a record.
- **List `ln_kyc_link` among the coin findings.** Rejected: it is about the node — decision (1)
  says "node linked to KYC coins" — and the funding change already carries the public-funding note
  and D40's KYC link.
- **Keep `commitment_type` per channel.** Reduced to one `taproot` flag: only Taproot versus
  classic is used.
- **Add a second change rule beside `classify::is_change`.** Rejected: the funding output is never
  yours, so the funding change is any coin of yours the funding tx made.
- **Analyse the network graph (`DescribeGraph`), probe, or analyse payment hops.** Out of scope.

## Consequences

No macaroon permission and no new request are added; every finding comes from the eight calls'
answers and the store. Schema v13 records publicity and Taproot while a channel is open and adds
an invoice route-hint count, so a channel closed before that stays *may have been public*. The
node's addresses are only counted, never kept, and aliases are escaped and shown without amounts.
The Privacy tab gains one section, and the Lightning tab one line pointing to it. A failure to
read the facts for `privacy_findings` only leaves that field out, so the Lightning view still
loads.

## Amendments

**2026-12-28 — announced addresses the app can't classify.** An address of kind `other` (a DNS
name, an old onion, no port) stays out of `clearnet()` and is not a finding. The page no longer
calls a node with one "only an onion" or says nothing stands out: it says how many addresses it
can't classify (with the onion, when there is one) and that a name can lead to where it runs.
Only a node that announces nothing else is called *only an onion* or fine.
