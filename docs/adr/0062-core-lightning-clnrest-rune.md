# D62 — Core Lightning: clnrest and a seven-method rune, one Lightning slot, forward-only history
Status: Accepted · Date: 2026-11-30 · Supersedes —

## Context

Core Lightning (CLN) is a second Lightning backend next to LND: read-only, over Tor, through
clnrest with a seven-method rune, one Lightning node of either kind at a time, and forward-only
payment and invoice history. The investigation fetched the [Core Lightning **v26.06.10**
release](https://github.com/ElementsProject/lightning/releases/tag/v26.06.10), tag object
`081a5a6e9f712d8e0aa8ae30557b97f6355727a0`, source commit
`e8b1609e67575036bd80aec32605e830f8f651cc`. Every source link below is pinned to that release.
Version-history claims come from its `CHANGELOG.md`. No real node was contacted.

This ADR is the API contract for a Core Lightning backend; it documents the design, not an
existing implementation. Decided 2026-11-30; choices 5–6 were added 2026-12-01, and the
idempotent head/parts model, the persisted cursor and the physical bounds were added 2026-12-02.

## Decision

### 1. Transport: use clnrest, not gRPC

- **clnrest + rune (chosen).** clnrest has been built in since v23.08. It serves JSON RPC
  methods at `/v1/<method>`; the built-in RPC route uses **POST**, including for reads, and checks
  the `rune` header before calling the RPC. HTTPS is the default. The server loads only
  `server.pem` / `server-key.pem`: it does **not** request a client certificate. Its generated CA
  and server certificate are self-signed infrastructure, with `cln` / `localhost` names rather
  than an onion name, so B-Radar must reuse D45's byte-pinned certificate or its onion-only
  verifier, not CA/hostname validation. The generated `client.pem` and `client-key.pem` are not
  needed. Sources: [REST guide](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/developers-guide/app-development/rest.md#L8-L83),
  [TLS setup](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/rest-plugin/src/main.rs#L166-L196),
  [certificate generation](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/rest-plugin/src/certs.rs#L19-L96),
  [POST and rune check](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/rest-plugin/src/handlers.rs#L208-L292).
- **gRPC + mTLS (rejected alternative).** The plugin forwards every protobuf RPC to
  JSON-RPC and authenticates any client certificate signed by its CA. At this release there is no
  rune check: the source even says runes “might” be added in future. The client must therefore
  hold `client-key.pem`, `client.pem` and `ca.pem`; that identity can call spending and
  node-changing RPCs, so it cannot satisfy this decision's least-privilege credential rule. The
  default server identity expects the name `cln`; a custom certificate can carry an onion SAN.
  Sources: [gRPC guide](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/developers-guide/app-development/grpc.md#L11-L35),
  [client certificates and default name](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/developers-guide/app-development/grpc.md#L65-L107),
  [custom SANs](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/developers-guide/app-development/grpc.md#L136-L186),
  [any CA-signed client, no runes](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/grpc-plugin/src/tls.rs#L26-L49),
  [mTLS server](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/grpc-plugin/src/main.rs#L143-L159).
- **Tor.** Neither API requires CLN's peer-to-peer Tor support. B-Radar connects to an onion
  service's TCP port through its existing by-name SOCKS5 implementation; clnrest is HTTP/1.1 and
  gRPC is HTTP/2, and either can be carried over that stream. TLS still runs end to end. The
  certificate-name caveat above is configuration, not a Tor transport obstacle. CLN's Tor guide
  also describes a Tor-created onion service forwarding a TCP port: [Tor
  guide](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/getting-started/advanced-setup/tor.md).
- **Dependencies.** clnrest needs **no new Rust dependency**: the existing SOCKS5, tokio-rustls,
  hyper 1 HTTP/1, `http-body-util`, `serde_json`, `base64` and `zeroize` cover it. gRPC would add
  `tonic` 0.14, protobuf support (`prost` / `tonic-prost`), generated bindings from the pinned
  `node.proto` / `primitives.proto` (or the `cln-grpc` 0.7 crate and its dependency tree), and
  HTTP/2 client integration over the Tor connector; streaming APIs would also use `tokio-stream`.
  The release's own dependency list is [cln-grpc/Cargo.toml](https://github.com/ElementsProject/lightning/blob/v26.06.10/cln-grpc/Cargo.toml#L16-L35).
- **What POST changes against D45.** D45's LND client stays GET-only. A CLN transport enum permits
  POST only for the seven fixed read endpoints below; no URL, method or RPC name supplied by the
  node or the page is forwarded. Request and response bodies retain D45's bounds and timeout.
  Thus read-only enforcement moves from “HTTP GET only” to “fixed read RPC + exact rune
  restriction”; POST itself grants no extra RPC capability. No websocket, notification or custom
  clnrest route is in scope.

### 2. The credential: one allowlist restriction, decoded locally

Create the rune on the node with exactly this command (no real credential is included here):

```sh
lightning-cli createrune restrictions='[["method=getinfo","method=listpeerchannels","method=listclosedchannels","method=listchainmoves","method=listsendpays","method=listinvoices","method=decode"]]'
```

The outer array contains **one restriction**; the inner array contains OR **alternatives**.
Separate `&` restrictions are ANDed. Seven separate one-method restrictions would therefore allow
nothing, while this single seven-alternative restriction allows exactly the seven reads. The
`readonly` shortcut is refused: it permits almost every `list*` / `get*` method and `summary`, not
just these reads. Sources: [restriction syntax and fields](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/createrune.json#L22-L60),
[operators and AND/OR encoding](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/createrune.json#L92-L114),
[the broad `readonly` expansion](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/createrune.json#L202-L249).

The local `rune::check` will mirror `macaroon::check` without doing cryptography:

- bound the encoded and decoded sizes, decode URL-safe base64, require at least the 32-byte
  authentication-hash prefix and valid UTF-8 after it, then parse `&` restrictions, `|`
  alternatives and backslash escapes exactly as CLN does;
- recognise the first restriction `=<n>` as the unique id: it has an **empty field name** and is
  credential metadata, not an ordinary restriction or a method permission. The rune parser must not
  refuse it as malformed and must not count it as the method-allowlist restriction. CLN's
  [`is_unique_id`](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/runes.c#L260-L272)
  requires it first and as the only alternative;
- require that unique id so the user can blacklist the rune, and at least one later restriction
  whose **every** alternative is an exact `method=<one of the seven>` condition. `getinfo` is
  required; a subset otherwise behaves like LND's allowed-call subsets. An alternative such as
  `method=getinfo|time<…` is not a method allowlist and is refused;
- other syntactically valid `&` restrictions may remain: restrictions are ANDed, so an expiry,
  rate or peer restriction can only narrow permission. Prefix, contains, not-equal and unrestricted
  method rules do not count as the allowlist. `readonly`, an unrestricted rune, and every rune
  without a qualifying method restriction are refused.

The encoding is [32 binary bytes followed by the restriction string](https://github.com/ElementsProject/lightning/blob/v26.06.10/ccan/ccan/rune/coding.c#L342-L400);
the escaping and restriction parser is [the preceding decoder](https://github.com/ElementsProject/lightning/blob/v26.06.10/ccan/ccan/rune/coding.c#L81-L115).
Only CLN can authenticate that hash, check blacklist state and evaluate the restrictions at call
time. The local check proves only that the declared permissions cannot exceed the allowlist; the
first `getinfo` checks that the node accepts the credential. [CLN's server-side
check](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/runes.c#L1013-L1050)
is the authority. The rune stays in the additive vault field and in `Zeroizing` memory, never in
logs, screenshots, `GET /api/config` or any page response.

### 3. The reads mapped to `LightningNode`

| Trait value | CLN method and fields | Mapping and explicit gaps |
|---|---|---|
| `NodeInfo` | [`getinfo`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/getinfo.json) | `alias` → alias, `id` → pubkey, `version`, `blockheight`; accept mainnet only when `network == "bitcoin"`; active / inactive / pending counts map directly. `synced_to_chain` is true only when both `warning_bitcoind_sync` and `warning_lightningd_sync` are absent. CLN has no LND `synced_to_graph` equivalent: make that trait field optional and report it unavailable, never invent `true`. |
| Announced addresses | `getinfo.address[]` | Count `type` + `address` + `port` by kind: `torv3` → onion, `ipv4` / `ipv6` → those kinds, `dns`, `torv2` and anything else → other. Never retain the addresses. [`address` schema](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/getinfo.json#L149-L230). |
| Open channels | [`listpeerchannels`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listpeerchannels.json) | `peer_id`; `funding_txid` + `funding_outnum` → channel point; `total_msat` → capacity; `spendable_msat` / `receivable_msat` → local / remote; active = `state == "CHANNELD_NORMAL" && peer_connected`; `private` negates publicity. There is no peer alias in this answer, so `peer_alias` stays empty rather than adding a per-peer `listnodes` call. |
| Pending channels | `listpeerchannels` | Opening states (`OPENINGD`, `DUALOPEND_OPEN_*`, `*_AWAITING_LOCKIN`, `CHANNELD_AWAITING_SPLICE`) → `opening`; cooperative shutdown states → `closing`; `AWAITING_UNILATERAL`, `FUNDING_SPEND_SEEN` and `ONCHAIN` → `force_closing`. Use `to_us_msat`, `total_msat - to_us_msat`, `private`, `our_to_self_delay`, and the funding point. Sum closing `to_us_msat` for limbo. `scratch_txid` is only what CLN *would* use onchain, so it is **not** a closing txid. |
| Closed channels | [`listclosedchannels`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listclosedchannels.json#L180-L270) plus `listchainmoves` | `peer_id`, funding point, `total_msat` → capacity, `final_to_us_msat` → settled, `close_cause` (+ `closer` when present) → close type. `listchainmoves` supplies close height and actual close / sweep txids as §6 describes. Outstanding `delayed_to_us` outputs supply time-locked sats; their blockheight plus `our_to_self_delay` and current `getinfo.blockheight` gives remaining maturity when known, otherwise `None`. |
| `ChannelBalance` | `listpeerchannels` | Sum open-channel spendable / receivable values; sum `htlcs[]` with `direction == "out"` / `"in"` for unsettled local / remote; sum opening channels' `to_us_msat` and `total_msat - to_us_msat` for pending-open local / remote. Every total uses checked arithmetic. **`listfunds` is unnecessary** and would expose unrelated on-chain outputs. |
| Payments | [`listsendpays`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listsendpays.json#L74-L191) | CLN exposes **one entry per sendpay route attempt / MPP part**, not LND's one entry per payment. Since v26.06, [`xpay` handles `pay` by default](https://github.com/ElementsProject/lightning/blob/v26.06.10/CHANGELOG.md#L283-L300) and [`injectpaymentonion` supplies `partid`, `groupid` and the amount shown in `listsendpays`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/injectpaymentonion.json#L11-L88). Thus eight failed attempts followed by three successful MPP parts are 11 entries: naively storing parts shows eight “Failed payment” rows and three “Sent” rows for one payment. Each entry has `created_index`, `payment_hash`, `groupid`, `partid`, `amount_msat`, `amount_sent_msat`, `status` and `created_at`; keep `completed_at` and `destination` for complete parts. A raw `sendonion` entry without `amount_msat` has no exact amount / fee and is reported unavailable, not zero. Choice 5 groups the parts by `(payment_hash, groupid)` into one payment row; one-row-per-part is rejected. |
| Invoices | [`listinvoices`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listinvoices.json#L85-L241) plus [`decode`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/decode.json) | `created_index`, `payment_hash`, `status`, `amount_msat` (or paid `amount_received_msat`), `description`, `expires_at`, `paid_at`; never retain `bolt11`, `bolt12` or `payment_preimage`. Decode the invoice string only in memory: BOLT11 `created_at` and `routes`; BOLT12 `invoice_created_at` and `invoice_paths`. `keysend = false`; spontaneous keysend / AMP receipts without an invoice have no `listinvoices` equivalent and are reported unavailable. |

The spendable / receivable and per-channel balance fields are specified in
[`listpeerchannels`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listpeerchannels.json#L536-L644);
funding, privacy and state fields are [in the same schema](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listpeerchannels.json#L81-L110).
BOLT11 creation time is [`created_at`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/decode.json#L1924-L1954),
its route hints are [`routes`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/decode.json#L2057-L2110),
and BOLT12 uses [`invoice_created_at`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/decode.json#L1639-L1649)
and [`invoice_paths`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/decode.json#L1515-L1540).

### 4. Paging and deletions: forward only, no absence-is-cancelled inference

- **Indexes.** `listinvoices` has `index=created|updated`, `start`, `limit` since v23.08;
  `listsendpays` has them since v23.11. `start` is **inclusive**, entries are ascending, and
  `limit` is a maximum. The sendpay tests pin `start=2` returning indexes 2 and 3: [paging
  test](https://github.com/ElementsProject/lightning/blob/v26.06.10/tests/test_pay.py#L5776-L5784).
  For B-Radar's exclusive `PageRequest.offset`, CLN asks `start = offset + 1`. Created indexes are
  the storage keys; updated indexes belong to a different monotonic sequence and are not mixed
  into that key. Indexes can have gaps but only increase in CLN's documented contract; no reuse is
  documented: [`wait` reliability](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/wait.json#L713-L733).
- **No reverse parameter exists.** The history backend therefore does not emulate LND's `reversed=true` with an
  unbounded read. A CLN history starts at created index 1 (a fresh node's `ln_cln_payments_seen`
  cursor) and uses only the existing forward “newer” pass, even while empty. At `MAX_ROWS`,
  existing newest-row retention drops the oldest rows while the forward catch-up continues to a
  short page; it does not mark an initial capped oldest-prefix complete. `check_page`'s forward
  checks stay unchanged and a CLN backend never receives a reversed request. The reread pass
  already works forward from `next - 1`.
- **Do not use `listpays` for these pages.** Its own schema warns that `start` / `limit` can make
  `amount_sent_msat` and `number_of_parts` partial, and that combining parts can return fewer rows
  than the limit. It forwards those parameters directly to `listsendpays`. Storing those partial
  aggregates would corrupt amounts and fees. Sources: [`listpays` warnings](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listpays.json#L50-L65),
  [forwarding to `listsendpays`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/listpays.c#L338-L389).
  `listsendpays` therefore discovers every part without trusting a page-local aggregate; Choice 5
  defines the stored grouping, presentation and corresponding `MAX_ROWS` rule.
- **Deleted invoices are not proof of cancellation.** `delinvoice` accepts `unpaid`, `paid` or
  `expired`: [`delinvoice`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/delinvoice.json#L5-L45).
  A paid invoice can disappear before B-Radar rereads it, so LND's `cancel_absent` inference could
  turn a settled receipt into “canceled”. **Never run `cancel_absent` for CLN.** CLN's
  `wait ... deleted` can skip events and cannot reconstruct a complete deletion history, so it
  cannot prove the final state either. Settled / failed history already copied into `history.db`
  remains.
- **What merely leaving a disappeared row `open` means.** `store::waiting` filters
  `status = 'open' AND expires > now`, so Activity's Pending list drops the row at expiry. The
  Lightning history still says **open** after expiry (with the `invoice_deletions` warning), and
  `next_unfinished` selects every open invoice regardless of expiry, so the reread pass visits it
  again every round, bounded only by `REREAD_PAGES`; it never stops as deleted invoices accumulate.
  Choice decision 6 replaces this with the terminal `deleted_unknown` status: the history says
  “Deleted on the node · final state unknown”, Pending excludes the row at once, and the reread
  pass stops visiting it.

### 5. Status mapping

| CLN | B-Radar |
|---|---|
| sendpay `pending` | `PaymentStatus::InFlight` |
| sendpay `complete` | `Succeeded`, with `completed_at` as settled time |
| sendpay `failed` | `Failed` |
| invoice `unpaid` | `InvoiceStatus::Open` |
| invoice `paid` | `Settled`, with `paid_at` and `amount_received_msat` |
| invoice `expired` | `Canceled`; it is no longer payable |
| an open invoice a checked CLN reread proves absent | `deleted_unknown` (Choice 6): a terminal state whose final outcome is unknown, never `Canceled` |

Unknown future statuses retain D46's conservative unfinished mapping (`in_flight` / `open`) rather
than being called final. Expired invoices are canceled locally; deletion alone never is.
`deleted_unknown` is local to the stored history: CLN never reports it, and it is what stops the
reread pass.

### 6. Channel transactions and privacy (D48 / D50)

- **Funding:** `funding_txid:funding_outnum` from open, pending and closed channel answers maps
  directly to `ChannelTx.role = open`.
- **Actual close and height:** [`listchainmoves`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listchainmoves.json#L46-L187)
  with `account_id == channel_id`, `primary_tag == "channel_close"` gives the funding `utxo`,
  `spending_txid` and `blockheight`. Do not substitute `scratch_txid`; do not treat
  `last_commitment_txid` as a complete close / sweep history.
- **Sweeps:** in the same paginated chain-move stream, a `to_wallet`, `htlc_timeout`,
  `htlc_fulfill` or `penalty` event with a `spending_txid`, whose `utxo` spends an output of that
  channel's close transaction, maps to `sweep`. Unknown tags are not guessed. The release test
  shows a `to_wallet` event linking a close output to the transaction that returns it to the
  wallet: [`test_coinmoves.py`](https://github.com/ElementsProject/lightning/blob/v26.06.10/tests/test_coinmoves.py#L657-L684).
  The history backend keeps a bounded forward `index=created,start=cursor+1,limit=…` chain-move cursor and drops
  unrelated `wallet` / `external` events without storing or logging them.
- **Publicity and Taproot:** open, pending and closed answers provide `private`, so all D50
  publicity findings map. CLN's `channel_type` has no Taproot marker in this API; the node-derived
  `Channel.taproot` is `None`, and D50's existing chain-first P2WSH / P2TR rule remains the source
  for the classic-close note. Do not report Taproot channels as unsupported or as definitely
  classic merely from this missing field.
- **Node findings:** announced-address counts and open-channel publicity / leaf facts map;
  public-channel funding and KYC linkage therefore map too. BOLT11 `routes.len()` and BOLT12
  `invoice_paths.len()` provide the invoice-hint count while the encoded invoice is discarded.
  Graph sync and spontaneous keysend receipts are unavailable as §3 says; no “fine” finding is
  emitted from missing data.

### 7. The node's on-chain wallet is unavailable on Core Lightning

There is no watch-only descriptor or xpub in the pinned RPC schemas. The closest read,
[`listaddresses`](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/listaddresses.json#L39-L75),
returns only `keyidx` and already-issued `bech32` / `p2tr` addresses. Neither that finite list nor
`listfunds` / `listchainmoves` can derive future receive and change addresses or supply D48's
confirmed `ListAccounts` import. **“Watch the node's on-chain wallet” is therefore unavailable on
Core Lightning.** The Settings view must show that reason and must not guess a descriptor from addresses or
keys. Removing the CLN node does not remove any independently configured wallet.

### 8. Minimum version

The chosen API floor is **v25.09.3**:

- clnrest, runes and invoice paging exist in v23.08; sendpay paging in v23.11;
  `listclosedchannels` in v23.05 ([release history](https://github.com/ElementsProject/lightning/blob/v26.06.10/CHANGELOG.md#L2030-L2048),
  [`listclosedchannels`](https://github.com/ElementsProject/lightning/blob/v26.06.10/CHANGELOG.md#L2222-L2242));
- the required close / sweep source, `listchainmoves`, arrived in v25.09
  ([changelog](https://github.com/ElementsProject/lightning/blob/v26.06.10/CHANGELOG.md#L783-L805));
  v25.09.1 fixed duplicate migrated entries and v25.09.2 fixed further bookkeeper and xpay issues
  ([point releases](https://github.com/ElementsProject/lightning/blob/v26.06.10/CHANGELOG.md#L700-L767));
  v25.09.3 is the complete 25.09 patch series.

The investigated alternative was **v26.06.10**, whose release notes also include rune / commando
security fixes. The API floor is v25.09.3; the guide recommends the current patched
CLN release operationally, so the floor is not advice to run an unpatched node.

### Choices

**Choice 1 — Transport: clnrest + the seven-method rune.** gRPC + mTLS was rejected: it adds
protobuf / HTTP/2 dependencies and a client key with unrestricted RPC authority, contrary to
this decision's least-privilege rule.

**Choice 2 — Node model: one node of either kind at a time.** Keep the current single
`lightning` slot, task, view and node-pubkey purge semantics. Running LND and CLN simultaneously
was rejected: it would require a new multi-node view, scheduling and history identity design
and is not justified by a second implementation alone.

**Choice 3 — Minimum CLN: v25.09.3**, the patched floor that includes every read above. Requiring
v26.06.10 was considered but not chosen. The guide recommends the current patched release
operationally; the floor is not advice to run an unpatched node.

**Choice 4 — Missing equivalents: show an unavailable reason.** The page
will explain unavailable graph sync, peer aliases without extra lookups, spontaneous keysend
receipts, raw sendonion amounts, deleted invoices' unknown final states, node-reported Taproot
type, and the on-chain wallet import. Dropping the affected feature or sub-feature was
rejected. The unavailable on-chain-wallet action is implemented rather than hidden silently.

**Choice 5 — CLN payment rows: (a), one row per payment.** CLN's
[`listpays` itself groups by `(payment_hash, groupid)`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/listpays.c#L15-L20)
and gives complete precedence over pending, then failed ([status output](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/listpays.c#L145-L191)).
B-Radar groups by `(payment_hash, groupid)` into one payment: succeeded if any part is
complete, else in flight if any part is pending, else failed. Amount and fee are the checked
sums of `amount_msat` and `amount_sent_msat - amount_msat` over the **complete** parts.

**Storage model (v14).** A CLN payment is one **head row** in `ln_payments` — the row the page
lists — plus, while the group is open, its parts in a new `ln_payment_parts` table keyed
`(node_pubkey, payment_hash, groupid, idx)`, and each part row carries its `payment_hash`. Every
group lookup is by `(node_pubkey, payment_hash, groupid)`, so two payments with the same small
`groupid` (legacy `sendpay` / `pay` reuse 0; xpay picks a random id) are never merged. Re-seeing
a stored part only re-upserts that one row. The head holds the group's earliest attempt as
`created`, its status, the checked `amount_msat` and fee sums over the complete parts, the
earliest complete `completed_at` as `settled` (CLN's `listpays` uses the lowest too), and the
destination. Each committed batch recomputes the head from the group's parts. LND rows stay in
`ln_payments` with `groupid` `NULL` and never use `ln_payment_parts` or `compacted`, exactly as
today. v14 adds `ln_payments.groupid`, `ln_payments.compacted` and `ln_payments.sealed_upto`,
creates `ln_payment_parts`, replaces `idx_ln_payments_hash` with
`(node_pubkey, payment_hash, groupid)` for the head lookup, and adds the `meta` cursor below.
Grouping is by the stored pair, never by hash alone. `ln_payment_parts` is purged with the
payment rows, and the cursor with them. Built with the payment-history work, with Choice 6 in the same
migration.

**Paging and updates.** Every part is discovered by created index, but a head is computed over
all of its group's parts, not one RPC page. Because parts of one group can be separated by other
payments' entries, a failed group stays provisional (shown in flight) until a forward page
shorter than asked proves there are no more parts, so a split group is not shown failed
prematurely. The newer pass adds later parts; the per-created-index reread updates pending
parts; every committed batch recomputes the touched heads. An open group keeps **at most one
failed part**: failed parts add nothing to amount or fee, so later ones are not stored and a
re-seen one changes nothing.

**Idempotence and compaction.** A group is compacted only when it is **final and has no pending
part left**. “No pending” means no part row with status in flight; the newer pass must also have
reached a forward page shorter than asked, which proves every part up to the end of the node's
list has been seen. Then:
- a **succeeded** group (any part complete) keeps the aggregate in its head, sets
  `compacted = 1`, and deletes its parts. xpay creates every part before the first can complete
  and adds none after success — `payment_succeeded` clears the command
  ([`xpay.c`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/xpay.c#L462-L490))
  — so every later entry for the pair is ignored: totals, status and row count never move.
- an **all-failed** group keeps its head with status failed and
  `sealed_upto = ln_cln_payments_seen` at the seal (every index of the group is at or below it,
  including failed attempts never stored), and deletes its parts. An entry with
  `idx <= sealed_upto` is ignored. xpay *may* retry a failed group — `injectpaymentonion_failed`
  asks for new routes
  ([`xpay.c`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/xpay.c#L1234-L1266))
  and the retry part gets a higher created index — so such a part is accepted, the head becomes
  in flight or succeeded, and a later seal moves `sealed_upto` on. Without this watermark a
  retry after the seal would be dropped and an honest payment shown failed forever.
Before compaction, re-seeing a part changes nothing: it re-upserts the same
`(payment_hash, groupid, idx)` row, and a failed part beyond the first is already ignored. After
it, the `compacted` / `sealed_upto` lookup makes a re-seen entry a no-op on both the newer and
the reread page.

**Forward position and newness (v14).** Compaction deletes indexes, so CLN's newer pass cannot
take its position from `MAX(idx)`. A `meta` key `ln_cln_payments_seen` records the highest
created index ever processed (not necessarily stored) and moves forward in the same transaction
as the page that produced it; it is a key in the existing `meta` table, not a new table, and is
deleted with the node's other `ln_` keys on rescan, node change or removal. The newer pass
starts from it, so compaction and eviction never move the position backwards. For CLN, **an
entry is new only when `idx > ln_cln_payments_seen`**: on any page, newer or reread, an entry at
or below the cursor whose group has no stored head is ignored. That is what stops a reread page
from an old in-flight head recreating groups the cap already evicted. The reread set for CLN is
the heads that are not compacted and can still change: status in flight, or succeeded and not
compacted (it may still have a pending part). A failed sealed head is not reread; a later retry
is picked up by the newer pass. Compacted and sealed groups met on a reread page are ignored by
the watermark rule above.

**Physical bounds.** `MAX_ROWS` (100,000) still bounds `ln_payments` rows (CLN heads and LND
payments). A new CLN group beyond it evicts the oldest succeeded or failed-sealed head, whole;
the evicted head's indexes are at or below the cursor, so the newness rule above stops any
reread page from recreating it — no tombstone is needed for an eviction. While no head can be
evicted — 100,000 open or tombstoned payments, which the part cap makes unreachable on an honest
node — the round reports history full and the new group is not stored, as at `MAX_ROWS` today.
A group is never shown with partial totals: if it would exceed `CLN_PARTS_PER_GROUP`, or is the
oldest open group when the part-row cap is reached, its parts are deleted and its head is kept
as an internal `not_stored` tombstone (`compacted = 1`, excluded from the page and from
`next_unfinished`). The tombstone remains necessary only for a group that can still receive
parts: every later part of that pair is ignored by the `compacted` lookup even when its index is
above the cursor, so it is neither fetched again nor reported every round.

- `CLN_PARTS_PER_GROUP = 4096`: the most **live** part rows kept for one open group (pending and
  complete parts; failed parts are capped at one, above). xpay sets six only for a destination
  missing from the gossip map
  ([`xpay.c`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/xpay.c#L2923-L2933));
  an announced destination is left to askrene, whose
  [`getroutes` default is 100 routes per call](https://github.com/ElementsProject/lightning/blob/v26.06.10/doc/schemas/getroutes.json#L77-L84).
  CLN's `max_concurrent_htlcs` is
  [483 by protocol, 30 by default](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/options.c#L988-L992),
  with the ceiling enforced at
  [options.c](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/options.c#L1126-L1130);
  4096 is more than eight full channels at the protocol maximum and more than forty askrene
  calls, so an honest large MPP on a personal node fits. A wider one is accounted as not stored,
  never with partial totals.

- `CLN_MAX_PART_ROWS = 100_000`: the hard cap on `ln_payment_parts` rows across all open groups.
  At rest it is zero: every succeeded or failed-sealed group has had its parts deleted.

**Cost, by size × frequency.** A `ln_payments` row measures about 690 bytes with the table and
its three indexes (100,000 = 69.3 MB); an `ln_payment_parts` row measures about 413 bytes with
its primary key (100,000 = 41.3 MB); measured in plain SQLite, SQLCipher adding a little. So the
two caps allow at most about **111 MB** (69 + 41), while the ordinary resting history of
100,000 payments is about **69 MB** — the same scale as LND's cap — because parts are gone once
a payment is final. At an ordinary 1–10 payments a day, one head per payment is 365–3,650 rows
a year, about 0.25–2.5 MB a year; a heavy 30 a day is about 7.6 MB a year. Grouping upserts each
part once and recomputes only the touched heads (at most 4096 live parts plus one failed part
each, usually a handful); compaction deletes that group's parts. A page is at most 500 entries
(about 125 KB) and is already fetched, so no node request is added; a steady state with no new
parts does no grouping or pruning work. The pathological worst page touches 500 groups of 4096
live parts each (2.05 M part rows) — bounded, and far outside ordinary use.

*(Alternatives considered and rejected: (b) hide failed parts of a hash that later succeeded —
conflates repeated payments' groups and still lists complete MPP parts separately; (c) keep one
row per part — the review's example, many Sent and Failed rows for one payment, and the cap
fills several times faster.)*

**Choice 6 — Deleted unpaid invoices: (a), a terminal unknown state.** When a checked CLN reread
page proves an open row absent, B-Radar stores `deleted_unknown`, never `canceled`. The
Lightning history shows **“Deleted on the node · final state unknown”** instead of open,
including after expiry; Activity Pending excludes it immediately because it is no longer
`open`, and its existing expiry filter remains correct. The reread stops as soon as the absence
is found, before or after expiry, because `next_unfinished` selects only `open`.

**Schema:** `deleted_unknown` is a new logical history status in the same `history.db` v14
migration as Choice 5, built with the payment-history work. Existing LND statuses and rows are unchanged
and every existing test name is kept.

*(Alternative considered and rejected: keep `open` with the `invoice_deletions` warning — the
history would say open forever and the reread would visit the row every round.)*

### Seams

- **Neutral node seams.** A node-kind / credential-kind seam sits outside `lnd.rs` / `macaroon.rs`;
  graph sync is optional; history direction and deletion behaviour are per backend; LND-only index
  and error wording is neutral. There is no generic multi-node abstraction.
- **Additive vault config.** Keep today's single `lightning` object and all existing LND fields
  byte-compatible. An optional `kind` defaults to `lnd`; CLN adds an optional rune field beside the
  existing macaroon field, with exactly one credential valid for the selected kind. This is an
  additive field with serde defaults, not a vault `FORMAT` bump and not a `history.db` schema
  migration. Onion, port, certificate pin, in-memory rules and per-kind credential checks stay as
  D45/D62 specify.
- **`FakeCln`.** Fixed clnrest POST routes, local TLS and the seven-method rune check; inclusive
  forward pages, gaps, MPP parts, deleted invoices and chain moves. No real node data.
- **Snapshot client.** `getinfo`, `listpeerchannels`, `listclosedchannels`; mainnet and optional
  graph-sync state; bounds, timeouts and certificate rules identical in spirit to LND.
- **History.** `listsendpays` discovery, `listinvoices` + `decode`, forward-only catch-up and no
  `cancel_absent` for CLN; Choices 5–6 for the payment head/parts model, compaction, the persisted
  cursor and the part-row bounds, and the deleted-invoice presentation. One `history.db` v14
  migration and the `ln_cln_payments_seen` cursor. One-node purge semantics remain.
- **Transactions and privacy.** Forward `listchainmoves` cursor, close / sweep facts, publicity,
  announced addresses and invoice hints; graph / Taproot-node fields unknown where applicable. No
  node-wallet import.
- **Settings.** The exact rune command, certificate and onion setup, node-kind wording and version
  floor; the on-chain-wallet action says "unavailable on Core Lightning" without guessing a
  descriptor. LND's setup remains unchanged.

## Alternatives considered

- **gRPC + mTLS instead of clnrest.** Rejected: it adds protobuf / HTTP/2 dependencies and a
  client key signed by the plugin's CA, which can call spending and node-changing RPCs. At this
  release there is no rune check, so it cannot meet the least-privilege rule.
- **The `readonly` rune shortcut.** Rejected: it permits almost every `list*` / `get*` method and
  `summary`, not just the seven reads.
- **Seven separate one-method restrictions.** Rejected: separate `&` restrictions are ANDed and
  would allow nothing; one restriction with seven OR alternatives is required.
- **`listpays` for the pages.** Rejected: its own schema warns that `start` / `limit` can make
  amounts and part counts partial, and it forwards those parameters to `listsendpays`.
- **LND-style reverse paging.** Rejected: CLN has no reverse parameter, and emulating it with an
  unbounded read would break the bounds; only the existing forward pass is used.
- **LND's absence-is-cancelled inference for CLN.** Rejected: a paid invoice can be deleted before
  a reread, so absence does not prove cancellation; CLN gets the terminal `deleted_unknown`
  state instead.
- **A failed part hidden once another part of the same hash succeeds.** Rejected: it conflates
  repeated payments' groups and still lists complete MPP parts separately.
- **One row per CLN part.** Rejected: many Sent and Failed rows for one payment, and the row cap
  fills several times faster.
- **Keeping a deleted invoice open with the `invoice_deletions` warning.** Rejected: the history
  would say open forever and the reread would visit the row every round.
- **Running LND and CLN at the same time.** Rejected: it would need a new multi-node view,
  scheduling and history identity design, not justified by a second implementation alone.
- **Requiring CLN v26.06.10.** Rejected: v25.09.3 already has every required read; the guide
  still recommends running the current patched release operationally.
- **Dropping the affected features instead of showing why they are unavailable.** Rejected: the
  unavailable graph sync, peer aliases, spontaneous keysend receipts, raw sendonion amounts,
  deleted invoices' unknown states, node-reported Taproot type and on-chain wallet import are
  explained instead.

## Consequences

The node slot, task, view and node-pubkey purge semantics stay single; LND and CLN are never
watched at once. The vault keeps its single `lightning` object and gains an optional kind and rune
field, byte-compatible with existing LND vaults; there is no vault format bump. The history gains
one v14 migration for CLN payments and invoices, with a head row per payment, staged parts while a
group is open, a persisted `ln_cln_payments_seen` cursor and the terminal `deleted_unknown`
status. LND rows keep `groupid NULL`, and every existing LND test name is kept.

A CLN payment is one row and one page entry, not one per route attempt or MPP part. Succeeded and
all-failed groups compact to their head and delete their parts; a failed group keeps a
`sealed_upto` watermark so a later retry is still accepted. The row caps allow at most about
111 MB for 100,000 payments and parts (about 69 MB at rest) and about 0.25–2.5 MB a year at 1–10
payments a day, 7.6 MB a year at 30 a day. A page is at most 500 entries (about 125 KB) and adds no
node request; grouping recomputes only the touched heads. The unavailable features are stated on
the page rather than guessed, and the on-chain wallet import stays LND-only because CLN has no
watch-only descriptor or xpub.

**Choices 1–4: clnrest + rune; one node of either kind at a time; CLN v25.09.3 minimum;
show unavailable reasons; the unavailable on-chain-wallet action is implemented. Choice 5: one head row per CLN payment,
grouped by `(payment_hash, groupid)`, with parts staged and a persisted high-water cursor; choice
6: a terminal `deleted_unknown` invoice status. These are one `history.db` v14 migration with `ln_payment_parts`, `compacted`, `sealed_upto`, `groupid`, the
`ln_cln_payments_seen` meta key and the `deleted_unknown` status; LND rows keep `groupid NULL` and
every existing LND test name is kept.**

## Amendments

**2026-12-20 — force-closed money: unlock height, amount, whose close and two-step sweeps.**
Core Lightning writes `delayed_to_us` only once the output has been spent
([`onchaind.c::record_coin_movements`](https://github.com/ElementsProject/lightning/blob/v26.06.10/onchaind/onchaind.c#L352),
called when an output is resolved), so an outstanding one never exists. For §3, when the other
side closed, nothing is time-locked for us. Our side closed the channel when both hold: the
`channel_close` event's `spending_txid` equals the channel's `scratch_txid`, and the channel's
`state_changes` never reached `CLOSINGD_SIGEXCHANGE` (from there on, `scratch_txid` can be the
cooperative close). `closer` is not used: it says who started the close, not whose transaction
confirmed. When our side closed, the time-locked amount is the channel's `to_us_msat` and its
unlock height is the `channel_close` event's `blockheight` plus `our_to_self_delay`; the amount is
approximate — fees and pending HTLCs are not counted — and the page marks it so. Otherwise, or
when a field is missing, no locked money is shown and the value is `None`, never a guess. The
cost is that if a cooperative close fails at the signing step and our node then forces the close,
the amount is not shown. `scratch_txid` is used only for that comparison and is never taken as
the closing transaction itself. This adds no request.

For §6, a transaction that spends the output of an HTLC transaction, itself a spend of the
channel's close transaction, is a sweep too. Both are in the same `listchainmoves` stream, so it
costs no request. Only that one step is followed.

**2026-12-21 — close cause is a reason, not a close type; incomplete channel facts stay visible.**
`listclosedchannels`'s `close_cause` is Core Lightning's `state_change` reason
([`lightningd/channel_state.h`](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/channel_state.h#L55-L75)),
not an LND close type: `remote` includes a cooperative close the peer started, `user` includes a
close that later times out into a unilateral close, and `protocol` is a bad-signature/protocol
error, not a breach. Map only what it states: `user` → `CLOSED_BY_YOU` ("Closed by you"),
`remote` → `CLOSED_BY_PEER` ("Closed by the peer"), `protocol` → `CLOSED_AFTER_PROTOCOL_ERROR`
("Closed after a protocol error"), `onchain` → `CLOSED_ONCHAIN` ("Closed on-chain while
offline"); `local`, `unknown` and any newer value → `CLOSED` ("Closed"). `closer` is not used.
A closed channel whose `channel_close` move is missing (a close from before chain moves were
kept, or one not reached yet) is still listed with its close height and closing txid unknown
(`None`), sorted last. A `listpeerchannels` state this version does not know is shown as a
pending channel of kind `unknown` with its state name, outside the open channels and the
balance sums, never refusing the channel lists. An opening entry with no funding point yet is
skipped in the pending list and adds nothing to the balance until its funding point is known;
a missing amount also adds nothing there rather than refusing the balance. Only `htlc_timeout` and `htlc_fulfill` transactions have their output followed one more
step as a sweep (the 2026-12-20 amendment's "HTLC transaction"); a `to_wallet` or `penalty`
sweep's output is not followed.

**2026-12-21 — a channel awaiting splice is an open channel.** In §3, `CHANNELD_AWAITING_SPLICE`
is read as an open channel like `CHANNELD_NORMAL`, not as `opening`. Core Lightning's
[`channel_state_can_add_htlc`](https://github.com/ElementsProject/lightning/blob/v26.06.10/lightningd/channel.h#L523-L544)
returns true for it: the channel still sends and receives HTLCs while the splice confirms. It
stays in Channels and its spendable / receivable balances stay in the balance totals; it is not
listed under Pending channels.

**2026-12-21 — built: payment groups, the persisted cursor and deleted invoices.** Choices 5–6
are built as schema **v16**, the next migration after v15 (the storage-model text above says v14
because that was the next version when it was written). `ln_payments` gains `groupid` (CLN's
unsigned 64-bit id as decimal text), `compacted` and `sealed_upto`, `ln_payment_parts` holds an
open group's parts keyed `(node_pubkey, payment_hash, groupid, idx)`, and `idx_ln_payments_hash`
becomes `(node_pubkey, payment_hash, groupid)`; LND rows keep `groupid` NULL, `compacted` 0 and
`sealed_upto` NULL, and every existing LND test name and behaviour is unchanged. `Cln::payments` reads `listsendpays`
forward-only (inclusive `start = offset + 1`) and maps D62 §3/§5 statuses; an entry without an
exact amount or fee (raw `sendonion`) is skipped, never zero, and the raw page size and highest
index still advance the cursor and decide short pages. `Cln::invoices` reads `listinvoices` and
decodes an entry for creation time and route hints (bounded by `MAX_INVOICE_TEXT_BYTES` = 64 KiB)
only when its created index is not already remembered: the client keeps a map of at most
`MAX_INVOICE_CACHE` (100,000) entries `index → (created, route_hints)`, seeded from stored
`ln_invoices` rows and filled on first decode; when full it drops the lowest created index first,
matching the store's eviction of the oldest invoices. The encoded string is dropped after its
call. A reread of stored invoices in the cache therefore issues no `decode` request; the worst
case is 5 pages × 500 = 2,500 `decode` requests in a catch-up round for genuinely new invoices
(one per new invoice, bounded by the 5-page catch-up budget, plus at most one reread page reaching
past the last new one), and each invoice read in the first catch-up decodes once. An ordinary
node with 1–10 invoices a day decodes 1–10 requests a day (≈ 1–2.5 KB each, a few KB a day).

`ln_cln_payments_seen` is the persisted high-water cursor (0 for a fresh node, purged with the
other `ln_` keys and `ln_payment_parts`). An entry at or below it with no stored head is
ignored, so a reread never resurrects a group evicted at the head cap; cursor updates take
`max(cursor, page highest)`. A group compacts only after the newer pass reached a forward page
shorter than asked: a succeeded group sets `compacted = 1` and deletes its parts; an all-failed
group becomes `failed` with `sealed_upto = cursor` and ignores entries at or below it, while a
retry above the watermark reopens it and keeps the old watermark until the next seal moves it.
An open group keeps at most one failed part. `CLN_PARTS_PER_GROUP` (4,096 live parts per group)
and `CLN_MAX_PART_ROWS` (100,000 part rows) tombstone the widest or oldest open group as an
internal `not_stored` head (`compacted = 1`, no parts), filtered from every list, count and
summary and ignored on later parts; a new group beyond `MAX_ROWS` evicts the oldest succeeded or
failed-sealed head, and only when none can be evicted is the new group refused and the history
reported full. Forward catch-up continues past the cap to a short page, so the newest groups
remain. An open invoice a checked reread proves absent is stored `deleted_unknown` — never
`canceled` — leaves `waiting` and `next_unfinished`, and is listed in Activity (the `All`
filter) at its creation time as `kind: "invoice"`, `status: "deleted_unknown"`; the page shows
*Deleted on the node · final state unknown*, with its own neutral note icon, muted and unsigned.

**2026-12-22 — early compaction during catch-up; skipped sendonion entries; decode cost bounded.**
Choices 5–6's short-page compaction rule is relaxed for one case: while the newer pass is
catching up, a succeeded group with no pending part left compacts as soon as a fetched page holds
an entry created strictly after the group's earliest `completed_at` (`settled`). xpay creates
every part before one can complete and Lightning releases the preimage only when every part has
arrived
([`xpay.c`](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/xpay/xpay.c#L462-L490)),
and created indexes follow creation time, so that entry proves every part of the group was read.
This lets a long first catch-up compact succeeded groups instead of filling `ln_payment_parts`.
The short-page rule still governs an all-failed group's seal and every reread: a reread page
compacts only when that page itself is short, so a full reread page that reaches entries created
after the newer pass cannot compact a fresh MPP group on only some of its parts. The per-group and
part-row caps remain a last resort; a part-cap tombstone marks the history capped. A raw
`sendonion` entry without `amount_msat` (or without `amount_sent_msat` for an exact fee) is
skipped instead of refusing its page, never stored as a zero or partial amount; reading
continues past it, the raw page size and highest created index still decide short pages and
advance the cursor. The fact is persisted with the history: when the raw page count exceeds the
kept rows, `store_cln_payments` writes `meta.ln_cln_payments_inexact` in the same transaction as
that page, and `HistorySummary.payments_inexact` reports it, so the page's line *some payments
have no exact amount and aren't listed* stays after a restart; the existing `ln_` purge (rescan,
node change or removal) removes it with the history. Invoices decoded in this task or already
stored with a creation time are remembered by created index with their route-hint count in a
cache of at most `MAX_INVOICE_CACHE` = 100,000 entries, seeded from `history.db` (and reseeded
after another node's rows are purged) and dropped with the task; when full, the cache drops the
lowest created index first, matching the store's eviction of the oldest invoices. `decode`
therefore runs only for invoices not already stored: a steady-state reread of stored invoices
costs one `listinvoices` page for an ordinary node (up to 5 if many open invoices rotate) and no
`decode` requests, and the worst case is 5 pages × 500 = 2,500 `decode` requests in a catch-up
round for genuinely new invoices (one per new invoice, bounded by the 5-page catch-up budget,
plus at most one reread page reaching past the last new one); a new task decodes only invoices
that are not stored yet. An ordinary node with 1–10 invoices a day decodes 1–10 requests a day
(each ≤ 64 KiB string and a few KB response).

**2026-12-22 — D50 on Core Lightning: closed-list publicity, stored hints, unavailable findings.**
For §6, `listclosedchannels`'s `private` records publicity on closed channels too. Core
Lightning's D50 invoice-hint count comes from the stored invoices' `route_hints`, the same as
LND (filled when §3's invoice history decodes each invoice); when the live invoices read is
unavailable and stored hints don't produce a finding, `ln_invoice_hints` is reported unavailable
with its reason. A D50 finding whose source is missing or not allowed is listed as unavailable,
never silently dropped as "nothing found" and never shown together with a finding from stored
data; Core Lightning's unknown Taproot type leaves the Taproot count out rather than reporting
zero. Chain-move facts are pruned only once the stream is caught up, so a follow-up sweep split
across pages or calls and out-of-order heights stays linked. These add no new credential
permission and no schema change.

**2026-12-26 — a Core Lightning payment in flight and an unknown failed amount.**
For choice 5, while no part of a group has succeeded, the head's `amount_msat` is the checked
sum of the **pending** parts (`in_flight`), never retried failed attempts; once any part is
complete it keeps the rule over the complete parts. A group with no pending part — an all-failed
group waiting for its seal or a failed head — has no amount the node gives: the Activity feed
sends `amount_msat: null` and the page leaves the amount blank, never 0. A real 0 (a pending
part of 0 msat) stays a known 0. The stored `ln_payments.amount_msat` stays `NOT NULL` and holds
0 only as the placeholder the list maps to `None` from the head's status, group id and
pending-part presence; there is no schema change and no new node request.

**2026-12-26 — Core Lightning shows its channels and balance before its history sync.**
`Poll::run` publishes the snapshot (node, balance, channels, pending, closed) after the snapshot
reads and `store_channel_txs`, before calling `history::sync`; the history summary and latest
movements keep the previous round's values (absent before the first sync) until the sync returns,
and the history-unavailable reasons stay until then. The snapshot update uses the same
generation gate as the final update, so a stale task publishes neither. If the sync then fails
(unreachable or refused), the state becomes `offline` or `refused` and the snapshot stays shown,
without reporting the history as synced. While a connected or syncing node has no history
summary yet and neither history list is reported unavailable, the page shows the existing
*Loading your history from your node…* line without counts; a summary's loading line adds the
counts. This changes when the page says `connected`, not the requests of the snapshot or the
sync.

**2026-12-26 — Core Lightning reads invoices in pages of 50.**
For §4, `HistoryMode` adds `invoice_page_max`: LND and every payment list keep `PAGE_MAX` = 500,
while Core Lightning's invoice sync starts at `CLN_INVOICE_PAGE_MAX` = 50 because it decodes each
new invoice with its own request; an answer over 2 MiB is still halved to `PAGE_MIN` = 25, and
`CATCH_UP_PAGES` = 5 stays the round bound. A Lock or task restart loses at most the current
page's 50 decoded invoices (instead of up to 500), and a catch-up round covers at most 250 new
invoices (5 × 50). Every new invoice is still decoded once. The cost includes the repeated
snapshot: each extra round adds 8 requests (3 of them `listpeerchannels`, whose answer grows with
the channel count) and the 2 s catch-up pause; measured on the fake until the first sync ends,
600 invoices went from 610 to 637 requests (+4.4%, 1 → 3 rounds, `listpeerchannels` 3 → 9) and
2,500 from 2,522 to 2,639 (+4.6%, 2 → 11 rounds, `listpeerchannels` 6 → 33), with `listinvoices`
2 → 13 and 6 → 51. In steady state stored invoices are not decoded: each round reads one newer
page and at most `REREAD_PAGES` = 5 reread pages of ≤ 50 entries (each entry carries its invoice
string, ordinarily 0.3–7 KB for BOLT11, bounded by `MAX_INVOICE_TEXT_BYTES` = 64 KiB; over 2 MiB
halves to `PAGE_MIN` = 25). A reread page covers 50 consecutive entries from the lowest open
invoice, paid and expired entries included. With `P` = the number of 50-entry pages needed to
reach every open invoice (`ceil(N/50)` for adjacent open invoices, up to `N` when consecutive
open invoices are more than 50 entries apart), each open invoice is checked every `floor(P/5) + 1`
minutes (the `+ 1` resets the rotation): 10 open invoices scattered every 210 entries in 2,100
need `P` = 10 and 3 minutes; 105 open every 20th entry need `P` = 35 and 8 minutes (with
500-entry pages, `P` = 5 and 2 minutes); 1,000 adjacent open need `P` = 20 and 5 minutes, so a
paid invoice can show later. In steady state a round reads one newer page plus the reread pages
it uses: no open invoices 1 a minute (1,440 a day), one reread page 2 a minute (2,880 a day),
100 adjacent open (`P` = 2) 3 a minute (4,320 a day), at most 6 a minute (8,640 a day) while all
five reread pages rotate. The page-size change adds no node request type and no schema change.

**2026-12-26 — Core Lightning payment-head lookups use the hash index.**
Choice 5's `store::cln_head` query orders by `+idx` instead of `idx`: the unary plus stops SQLite
from preferring the `(node_pubkey, idx)` primary key's order, so it searches
`idx_ln_payments_hash (node_pubkey, payment_hash, groupid)` for the exact group. The selected
row and the grouping behaviour are unchanged; no schema migration and no new node request. On
20,000 ordinary payments, a debug build's first-sync database time drops from about 29 s to
1.5 s and the slowest 500-entry page from 1.4 s to 45 ms. A query-plan test next to the invoice
memo-index check pins the index choice.

**2026-12-28 — one Core Lightning channel list a round.** `Cln::info`, the first call of a round,
clears a kept `listpeerchannels` answer; `channels`, `pending_channels` and `balance` share that
one read (the lock is never held across the request), so the three features see one state and
make one request, while a mapping error in one leaves the raw answer available to the others.
The answer stays in memory until the next `info`, bounded by the transport's response cap. The
steady-state snapshot is 5 requests, one of them `listpeerchannels`.

**2026-12-28 — no Core Lightning payment reread while catching up.** For choice 5, while the
newer pass still has pages to fetch, the Core Lightning payments reread is skipped: pages are
listed by created index, so the newer pages keep the groups first read during the catch-up
fresh while an older open group waits until a short newer page reaches the end. Once a short
newer page reaches the end, the reread runs from the saved offset and asks only through the last
unfinished head or pending part within one page plus one more entry (the rule in D46's
2026-12-28 amendment).

**2026-12-30 — the total counts what you hold, reserve included.** For §3, `ChannelBalance` gains
`owned`: over open channels the sum of `to_us_msat` less outgoing HTLCs (`to_us_msat` still holds
offered HTLCs until they are fulfilled), falling back to `spendable_msat` when a channel has no
`to_us_msat`, never refusing the balance. The channel reserve and, for a channel this node opened,
the commitment fee stay in `owned`, while `local` stays `spendable_msat` and "Can send"; LND's
`owned` is `local_balance`, which includes the reserve and leaves the commitment fee out. The
Overview total counts `owned`; Can send does not change. No new request and no schema change. The
fake Core Lightning node's open channels report realistic `spendable_msat` below `to_us_msat`
(reserve, offered HTLCs and a commitment fee).

**2026-12-30 — a subset rune without `listchainmoves` is never called.** For §2 and §3, the client
records whether the rune allows `listchainmoves` (`rune::allows_chain_moves`). When it does not,
`pending_channels` skips the chain-move read instead of sending a request the node would refuse:
a closing or force-closing channel stays listed without its closing transaction or locked money.
The closed list stays unavailable through the existing `ClosedChannels` permission
(`listclosedchannels + listchainmoves`). No new request and no schema change.

**2026-12-30 — an agreed cooperative close is force-closing when another transaction confirmed.**
For §3, a channel in `FUNDING_SPEND_SEEN` or `ONCHAIN` whose `state_changes` reached
`CLOSINGD_COMPLETE` is an agreed cooperative close: it maps to `closing` with `limbo` 0, no
blocks to maturity and `approximate` false, not `force_closing`, when the `channel_close` move
is unknown (no move yet, or a rune without `listchainmoves`) or its `spending_txid` equals the
channel's `scratch_txid`, while `closing_txid` still comes from the `channel_close` move. When
the move names a different spending transaction, a peer commitment confirmed after the
agreement and the channel stays `force_closing`, with no locked money. A close that reached only
`CLOSINGD_SIGEXCHANGE` (for example one that failed during signing and was then forced) keeps
`force_closing`, and a missing history or state stays `force_closing`; the free-text `status` is
not parsed. No new request and no schema change.

**2026-12-30 — a swept force close has no locked money.** For §3 and the 2026-12-20 locked-money
amendment, our force-closing channel shows no locked money once a non-HTLC chain move
(`to_wallet` or `penalty`) spends our closing transaction (the `channel_close` move's
`spending_txid`, which equals `scratch_txid` for our own close): the main output is swept, so
`limbo` is 0, `blocks_til_maturity` is `None` and `approximate` is false. An HTLC spend
(`htlc_timeout` / `htlc_fulfill`), an unknown tag or no recorded sweep leaves the locked money
and wait shown. No new request and no schema change.

**2026-12-31 — Core Lightning keysend receipts are recognized.** For §3, an entry of
`listinvoices` is a keysend receipt when its `label` has the form the `keysend` plugin writes,
`keysend-<seconds>.<nanoseconds>` with nine nanosecond digits
([keysend.c](https://github.com/ElementsProject/lightning/blob/v26.06.10/plugins/keysend.c#L519)):
`keysend` is true instead of false, and the plugin's `description` (`keysend`, or
`keysend: <text>`) becomes the sender's text in `memo` without the `keysend: ` prefix, cleaned
like any other memo (`None` for a bare `keysend`). A keysend receipt is therefore listed as
received, never as waiting to be paid, and is left out of the route-hint count (§6). Spontaneous
AMP receipts are still unavailable as §3 says; this replaces the earlier statements that
spontaneous keysend receipts are unavailable. Stored keysend receipts change only after a rescan
from scratch. No new request and no schema change.

**2027-01-02 — failed Core Lightning payments share the stored places by age, not result; the
part cap deletes all-failed groups.** For choice 5, the head cap (`MAX_ROWS`) now evicts the
oldest head with no pending (`in_flight`) part, whatever its provisional status (succeeded,
failed-sealed or provisional all-failed), whole and including its parts; a group with a pending
part is never evicted, and tombstoned heads are not evicted. When only heads with a pending part
or tombstoned heads remain, a new group is not stored and the round reports history full, as
before. This replaces the earlier rule that evicted only succeeded or failed-sealed heads. The
earlier statement that 100,000 open or tombstoned payments is "unreachable on an honest node" is
not true: a node whose payment attempts each use a new payment hash, such as a rebalancer
retrying failed routes while Core Lightning's failed-payment cleanup is unset, can exceed
100,000 provisional all-failed groups, and the old rule kept those while evicting the successful
ones. At the part-row cap (`CLN_MAX_PART_ROWS`), the oldest unsealed group whose stored parts are
all failed — other than the group receiving the part — is now deleted whole (head and parts)
instead of being tombstoned; when none exists the oldest open group is still tombstoned and its
parts deleted. Deleting it frees a head place instead of leaving a tombstone that takes a
`MAX_ROWS` place, and either outcome marks the history capped. An evicted group's old indexes are
at or below the `ln_cln_payments_seen` cursor, so a reread cannot bring it back; a later retry
above the cursor opens one new group with the right sums. No new request and no schema change;
the caps are unchanged.
