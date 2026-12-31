# D46 — Lightning payments and invoices, copied into history.db, checked page by page, one node at a time
Status: Accepted · Date: 2026-11-17 · Revised by D48 · Supersedes —

## Context

Your node's payments and invoices next to its channels — still read-only. Four product decisions
were made on 2026-11-17: where payments live, whether they can carry labels, whether routing
income is shown, and how failed payments appear. It was built on 2026-11-17.

## Decision

- **Four product decisions.** (1) Payments live on the **Lightning tab** (a Payments section),
  not in Activity — Activity stays on-chain. (2) **No labels** for Lightning rows. (3) **No
  routing income** (no `ForwardingHistory`). (4) **Failed payments hidden by default**, counted,
  with *show*.
- **Seven calls.** The allow list gains `ListPayments` and `ListInvoices`. Bake command:
  `lncli bakemacaroon --save_to btc_tracker.macaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices`
  (Umbrel: `docker exec -it lightning_lnd_1 lncli bakemacaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices`).
  One source: `macaroon::BAKE_COMMAND` / `BAKE_COMMAND_UMBREL`; tests pin them to `CALLS` and
  the page's copies to them. A five-call macaroon stays valid: the Payments section names the
  two missing calls and shows the commands. Anything else is still refused (D45's rules).
- **Copied, not fetched per view.** Unlike the channel snapshot (memory only, D45), payments
  and invoices go into `history.db` — schema **v10**, tables `ln_payments` and `ln_invoices`
  keyed `(node_pubkey, index)` with LND's `payment_index` / `add_index` — so the list pages
  locally (O(page)) and the history survives Lock. **Never stored:** preimages, payment
  requests, routes beyond the succeeded attempt's last hop. Migration v9 → v10 in one
  transaction; `BASELINE_VERSION` stays 8; the committed v9 fixture is migrated on a copy.
- **Paging as LND documents it** — and checked. `index_offset` exclusive, ascending, `reversed`
  backwards (offset 0 = the newest); a short page ends a direction. Every page must keep to
  this (unique indexes, ≤ the size asked, all past the offset in the asked direction) or is
  refused whole. The first sync pages **backwards from the newest** — so if the 100,000-row cap
  is reached the newest are kept and older ones are not fetched (the page says so) — then new
  entries forwards from the highest index; unfinished ones (in flight, open and not expired)
  are re-read from the lowest, ≤ 5 pages a round, rotating. ≤ 5 catch-up pages a round, the
  next round 2 s later while more is left; ≤ 500 a page, halved while an answer is over 2 MiB.
  *(The design first named forward paging only: forward-only from index 0 would keep the oldest
  100,000 and never reach new payments once capped.)*
- **Every value checked**, all or nothing per page: index 1..2^53, hash 64 hex (invoices:
  base64 of 32 bytes), destination 66 hex, amounts ≤ 21 M BTC in msat (unsigned only), times
  from 2009 to a day ahead, memo ≤ 1,024 bytes cut on a character boundary, controls and bidi
  marks turned into spaces. Unknown statuses are read as unfinished.
- **One node.** Rows belong to the `GetInfo` pubkey (`meta.ln_node`). Another pubkey behind the
  configured address purges first; removing the node purges after the vault write (D44's
  order: a failed purge is logged, `ln_store::reconcile` at the next unlock finishes it — no
  node configured, no rows); **Rescan from scratch** forgets and refetches. `secure_delete`
  overwrites; VACUUM best effort.
- **The write gate reaches the DB.** Each DB step of the poll task checks the hub's generation
  *under the DB lock*; a config save suspends the task (generation + 1) before its vault write
  and restarts it afterwards (the view kept for the same node). So no step of a replaced task
  can write after a purge.
- **Classification.** Sent = a payment; received = a settled invoice; **to yourself** = a
  payment whose hash is one of this node's invoices — one row, the amount, only the fee as a
  cost, your invoice's memo; the invoice isn't listed again. Keysend / AMP read *Keysend*.
- **The page.** Lightning tab → Payments (before Channels): All · Sent · Received · To
  yourself, Load more by cursor; green `+` received, `−` sent never red, no sign to yourself;
  sats with decimals only for leftover msat; the fee; the memo, *Keysend* or the destination
  (a channel peer's alias, else the short key); *In flight* in amber; *N failed payments ·
  show*; *Waiting to be paid* with the expiry; the first sync's progress. Overview's Lightning
  card: the latest three. Hide amounts masks every amount, fee and memo; memos escaped,
  isolated, cut. CSP unchanged, nothing external.
- **API.** `GET /api/lightning/payments?filter=all|sent|received|self&cursor=<time:p|i:index>&limit=≤100&failed=0|1`
  (gated, strict 400s) → rows, `next_cursor`, `failed_count`, `waiting` (first page, ≤ 50),
  `missing`, `configured`. `LightningView` gains `history` (counts, `loading`, `capped`) and
  `latest`.
- **New dependency:** `base64` 0.22 (already in the tree through `age`); rusqlite's
  `fallible_uint` feature (checked u64 in and out of SQL). `cargo audit` exit 0.

## Alternatives considered

- **Put payments in Activity.** Rejected: Activity stays on-chain, and payments have one home on
  the Lightning tab.
- **Allow labels on Lightning rows.** Rejected: no labels for Lightning.
- **Show routing income (`ForwardingHistory`).** Rejected: it is not part of this decision.
- **Show failed payments by default.** Rejected: they are hidden, counted, with *show*.
- **Fetch payments and invoices again for every view.** Rejected: they are copied into
  `history.db`, so paging is local and history survives Lock.
- **Page forwards from index 0.** Rejected after checking LND's contract: once the 100,000-row cap
  is reached it would keep the oldest entries and never reach new payments. The first sync pages
  backwards from the newest instead.

## Consequences

The history survives Lock and pages locally in O(page). The first sync keeps the newest 100,000
rows when the cap is reached; older ones are not fetched, and the page says so. A five-call
macaroon keeps working, with the Payments section naming the two missing calls. Every page is
checked as a whole, so a malformed row refuses the page rather than being stored. One node's rows
belong to its `GetInfo` pubkey, and a node change, a removal or a rescan purges them in the D44
order. The poll's DB steps check the hub's generation under the DB lock, so a replaced task
cannot write after a purge. No real node is reached by the tests: still to confirm against a real
node are the first sync's pages and their order, a new payment appearing within a minute, an
in-flight payment turning final, and a five-call macaroon showing the update path before a
seven-call one is saved. **D48 revised this decision:** the allow list is eight calls (+
`WalletKit.ListAccounts`); a five- or seven-call macaroon stays valid.

## Amendments

**2026-11-26 — invoice rereads and cancellation.** Synchronization rereads open invoices at any
expiry; expiry filters only the waiting presentation. Because LND's canceled-invoice garbage
collection and `DeleteCanceledInvoice` remove canceled invoices, an open invoice a checked reread
page proves absent is stored as canceled. The full/short-page range rules are in architecture §
Lightning payments; the inference remains on the real-node checklist.

**2026-12-26 — the Lightning history at unlock is deleted only when the pending-removal mark
names it.** A config save with no node left writes `lightning` to `meta.pending_forget` before
the vault write and clears it after the Lightning purge; `lightning::store::reconcile` deletes
the stored rows at unlock only when no node is configured and the mark names `lightning`. An
unmarked Lightning history beside a vault with no node — an older vault, an older history, or a
removal begun under an earlier version — is refused unchanged by `access::check_listed` (428)
from the listing `store::listing_at` reads through a read-only connection before any migration.
The rule "no node configured, no rows" therefore holds after a confirmed removal finishes, not
for unmarked stored history.

**2026-12-28 — bounded unfinished rereads.** Step ④ asks at most the current page size and only
through the last unfinished index within one page of the first plus one more entry
(`last − first + 2`), so one old open entry followed by newer entries costs a few entries rather
than a full page while the full/short absence proof stays the same; the extra entry leaves the
page short when that unfinished index is the node's last entry. Open entries more than a page
apart take separate small pages, and a request capped below the page size for a small reread
halves only itself when the answer is too large.

**2026-12-30 — an empty invoice hash is accepted.** LND writes `r_hash: ""` for a spontaneous
AMP receipt and, from 0.22, for a hold invoice whose stored request it can no longer decode; the
checked-values rule accepts an empty invoice hash (kept as empty, never equal to a payment's
hash) and refuses every other wrong length as before. The reasons and sources are in D59's
amendment of the same date.

**2026-12-30 — retried LND payments.** While the highest stored payment is failed, the newer page
starts one index earlier so a retry that reused the index replaces the row; a missing in-flight
payment whose hash is stored under a higher index becomes failed, and without that newer try it
stays in flight. The reasons and sources are in D59's amendments of the same date.

**2026-12-31 — Core Lightning keysend receipts are keysends with the sender's text.** The
`keysend` plugin records a receipt as an invoice labelled `keysend-<seconds>.<nanoseconds>`
(nine nanosecond digits) with description `keysend` or `keysend: <text>`
([keysend.c](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/keysend.c#L519)):
an invoice with that exact label is marked keysend, and its description's text after
`keysend: ` (none for a bare `keysend`) is kept as the cleaned memo without the prefix. The page
shows *Keysend* followed by that text; LND rows still show *Keysend* alone. A keysend receipt is
a *Received* row, never *Waiting to be paid*, and left out of the route-hint count. Stored rows
change only after a rescan from scratch; no new request and no schema change.

**2026-12-31 — a circular payment without an invoice is to yourself.** Classification's "to
yourself" is a payment whose hash is one of this node's invoices **or whose destination is the
node's own pubkey**. Rebalancing plugins (for example
[sling](https://github.com/daywalker90/sling/blob/master/src/slings.rs) and
[circular](https://github.com/giovannizotta/circular)) call `sendpay` with a made-up hash and no
invoice; Core Lightning stores the last hop, our node, as `destination`
([pay.c](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/pay.c#L1268)).
Both node kinds keep a destination only for a succeeded payment, so a pending or failed circular
payment stays *Sent*. The rule uses SQL `IS` (null-safe equality), not `=`, so a payment with no
destination compares false rather than NULL and stays under *Sent*, and the query keeps using
`idx_ln_invoices_hash_idx`. Stored rows reclassify at read time, with no rescan and no schema
change.
