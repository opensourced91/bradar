# Architecture: Testing

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## Testing

**All the gates at once:** `tools/gates.sh` runs `cargo fmt --check`, `cargo clippy
--all-targets -- -D warnings`, `cargo test`, the page harness, the test count
(`cargo test -- --list`) and `cargo doc --no-deps` with no warnings, in that order, and prints one line per gate (passed / failed and its
count); a failing gate prints its output, and the script exits non-zero. The test gate builds the
test programs first (`cargo test --no-run`, a compile error shows its text) and runs them under a
15-minute limit (`GATES_TEST_LIMIT` overrides it in seconds); a hang stops the test program and
its children and names the tests still running first, then the usual bounded output (D65's
2026-12-31 amendment). `--shots` also runs
`tools/screenshots.sh`. It uses the caller's `$CARGO_TARGET_DIR` and `$TMPDIR` (else the repo's
`tmp/test-tmp`) and binds no port.

The count gate prints how many tests `cargo test -- --list` has; `cargo test` runs all of them
offline except three ignored (the writers of the on-disk fixtures, kept to show how they were
made). Besides unit tests per module:

**Where tests live** ([D54](../adr/0054-test-file-layout.md)): never inline in a production file, but in a file beside
the module (`foo.rs` → `foo/tests.rs`); the files per area and the shared fixtures
(`Config::for_tests`, `start_demo`, `history_fixture`, `node_session`) are in
[code-map](../code-map.md). In the table below a module stands for its tests file, and "`server`
tests" for `src/server/tests/`.

**Debug builds optimize the dependencies** (`[profile.dev.package."*"] opt-level = 3` in
`Cargo.toml`, D47): the work at unlock — age's scrypt at 2^18, SQLCipher's C code and its
OpenSSL, secp256k1, rustls — is all in dependencies: unoptimized, a debug unlock took 18.8 s; now
0.35 s, as in release. Our own crate stays a plain debug build, so an edit rebuilds as fast as
before (under a second for a small change); only a clean build is slower (about 1.5 min instead
of 45 s on an M4). `cargo run --release` stays the way to run
the app.

| Area | What is tested | Where |
|---|---|---|
| Fake Electrum node | the SOCKS5 + JSON-RPC test double itself, over real transactions | `testing/fake_electrum.rs` |
| Fake Core Lightning node (D62) | the clnrest test double over local TLS behind the shared SOCKS5 stub: the seven-method rune (missing and wrong refused), POST only and non-read methods refused, the forward created-index paging contract (inclusive start, gaps, limit; reversed, updated and other parameters refused), and the demo ledger: open, pending and closed channels (every `listpeerchannels` channel carries its `state_changes` history, ending in its state and starting only once CLN has saved the channel, at `DUALOPEND_OPEN_COMMITTED`; a closed channel's `closer` matches its close cause), payments and invoices of every status (MPP parts, BOLT11 and BOLT12), funding, close, sweep and delayed-output chain moves | `testing/fake_cln.rs` |
| End to end over the fake | catch-up builds the stored graph; `/api/transactions` handlers | `chain/sync.rs`, `chain/live.rs`, `server` tests |
| The live engine | catch-up, notifications, reorgs, hostile nodes, bounds, Stop, panics, pending txs | `chain/live.rs` tests |
| The HTTP layer | session gate, every 400/404, Lock, auto-lock, config-save restart, a config save cancelled, failing or locked mid-way, rescan, the event stream, the real router, `/api/wallet-id`, a stale labels import after a wallet removal | `server` tests |
| The page logic | the real `app.js` under JavaScriptCore with a DOM stand-in | `tests/page/` (`page_test.js`, `harness.js`, `sections/`) |
| Change found by its next spend (D53) | each of the five conditions true and false for your change and a payment; exactly one / two / none; unknown, busy and error answers; the position habit; coinjoins, self-transfers, single outputs, pending and unknown settings skipped; re-checks (a day, a spender below 6 confirmations, a mempool spender, no tip); the order of the questions; the reason through `change_identifiable`; the table's round trip; on the fake Electrum, counting every request: only what can matter is asked (a change not spent → none), each state stored, a busy address and the 8-candidate cap, the hourly budget, the setting off → zero, an error reply kept on the same connection, a mempool spender confirming and moving in a reorg, Lock, a rescan, a vanished spend, the purge; the page (sentence, quiet line, setting, Hide amounts, no red, the 0-of-N trait hidden) | `privacy/next_spend_tests.rs`, `chain/live/next_spend_tests.rs`, `tests/page/page_test.js` |
| Lightning privacy (D50) | every node finding firing and not (clearnet v4/v6, hybrid, onion only, nothing announced, leaf node edge cases, invoice hints, KYC funding by publicity); each coin note (public / maybe public / private funding change, a batch open, a close read from the chain — P2WSH classic, P2TR Taproot — or from the node, a sweep); the notes merged into the report (levels, order) and a coin's history; the advice and its levels; the JSON; the facts from a real store (KYC through a coin, address and tx label and a wallet default; hints; publicity); the uri kinds (malformed → other); commitment types by name and number; channel facts learnt and kept after the close; `invoice_hints`; a rescan refilling route hints; migration v13 and the v9 fixture; both endpoints with and without a node, gated, no address leaked; the page (section, notes, link, unavailable findings not shown as fine, unclassified announced addresses not shown as fine, stored findings never also Not checked, one item per name separated, Taproot unknown never zero, Hide amounts, escaping, no red) | `privacy/lightning_tests.rs`, `lightning/mod.rs`, `lightning/lnd.rs`, `lightning/channels.rs`, `lightning/store.rs`, `storage/store.rs`, `server` tests, `tests/page/page_test.js` |
| The node's wallet (D48) | the eight-call macaroon, seven- and five-call ones still valid; SLIP-132 keys → the same xpub (the BIP84 spec's zpub), test-network keys refused, garbage unreadable; each account type's descriptor, the origin rule, the hybrid account as two valid wallets only when used, already watched by address, the gap warning (with and without a known last used index); `ListAccounts` through the real client (the path, base64 fingerprint, hostile values); the endpoint end to end (asked only on request, nothing saved, the normal save adds the ticked wallets, removing the node keeps them, a seven-call macaroon says what's missing); channel txs from the lists (hostile values left out), upserts, tags and sweeps by spend, the txid index (`EXPLAIN QUERY PLAN`), the poll storing them, the purge; Activity tags, the filter by direction, the detail, the funding output never a coin; history steps; end to end over the fake Electrum chain and the fake LND behind one proxy (open, cooperative close, sweep, a pending open); migration v12 and the v9 fixture | `lightning/*.rs`, `lightning/channels.rs`, `wallet/transactions.rs`, `privacy/provenance_tests.rs`, `storage/store.rs`, `server` tests |
| Lightning payments (D46) | the seven-call and five-call macaroons, an extra call refused; the value rules and the paging contract; the real client against the fake LND's ledger (the documented query strings, base64 hashes, the destination, hostile values refusing the page, a 5,000-byte memo cut, a page over 2 MiB asked again smaller); the sync with an in-memory node (the first sync backwards across rounds, `loading`, new entries forwards, in flight → succeeded and open → settled, the row cap keeping the newest, a node that pages otherwise refused, a stale task can't write, another pubkey purges, a fresh task forgets and refetches); `lightning::store` (upserts, the cap, bind / forget / reconcile, the classification, cursor paging over both kinds at every size, strict parsing); the API end to end (filters, failed, cursors, waiting, 400s, the page key), removal after the vault write and reconcile, a rescan refetching; the page fixture's shape | `lightning/*.rs`, `lightning/store.rs`, `storage/access.rs`, `server` tests |
| Core Lightning settings and rune (D62) | the seven-method rune accepted and mapped to the app's calls; subsets with `getinfo` (`listpeerchannels` backing channels, pending and balance; closed channels needing `listclosedchannels` + `listchainmoves`; invoices needing `listinvoices` + `decode`); other restrictions narrowing (expiry, rate, prefix, not-equal) but not counting as the allowlist; `readonly`, unrestricted, mixed alternatives and missing `getinfo` refused with the create command and no echo of the rune; the numeric unique id first (missing, non-numeric, misplaced or mixed, version suffix); the CLN grammar (escapes, trailing `&`, malformed conditions and alternatives); short, non-UTF-8, NUL and oversized runes refused; URL-safe base64 with or without padding; every truncation and byte or text mutation of a valid rune never panics, and every accepted one keeps a pure method allowlist and grants no call outside the seven reads; exactly one credential of the selected kind; a Core Lightning node saved through the config route with the rune never in `GET /api/config`, `/api/lightning` or the accounts answer, kept on another section's save, switching kinds needing the new credential and dropping the other node's certificate pin; an LND vault written before the kind and rune fields opens and round-trips byte-identical | `lightning/rune.rs`, `lightning/rune/tests.rs`, `wallet/config/tests.rs`, `storage/vault/tests.rs`, `server/tests/lightning_routes.rs` |
| Core Lightning snapshot (D62) | the client against the fake Core Lightning node (SOCKS by name, a pin that matches or not, **a certificate without its key fails the handshake**, POST only on the fixed read paths with the rune header, one connection); info, announced-address counts, open/pending/closed/balance mapping (a channel awaiting splice is an open channel, not opening); opening entries without a funding point (`OPENINGD` with amounts, `DUALOPEND_OPEN_INIT` with none) leave the snapshot readable and add nothing to the balance, and the Opening totals equal the listed opening channels' sides; an unknown state is a pending channel with its name outside the balance; a closed channel with no close move is listed with unknown height and last; each close cause maps only to what it states; chain-move forward paging (bounded cursor, inclusive start, out-of-order pages refused) with close height, close txid and direct + HTLC follow-up sweeps (not from a `to_wallet` sweep); unknown tags and wallet/external moves dropped; a follow-up sweep split across pages/calls with backwards heights; every open/close/sweep tag on its transaction, closed-list `private` publicity; CLN node findings (announced, private, stored invoice hints) and a missing source reported unavailable, stored findings never also Not checked; every non-mainnet or missing network refused before another request; 3 MiB refused; a silent node timed out; malformed JSON and hostile values refused; D62's locked-money rule (our close vs the peer's, a missing close event, a passed height, a cooperative close, `closer` ignored, missing `scratch_txid` / delay / history); the history pages forward-only with inclusive starts and gaps, payment-part and invoice decoding/mapping (statuses, totals, hints, skipped raw sendonion entries advancing the raw cursor, persisting `meta.ln_cln_payments_inexact` on the skipped page so `HistorySummary.payments_inexact` survives a restart and clears with the node purge, unknown statuses unfinished, reversed refused), grouped payments compacted early during catch-up once an entry created after completion appears and at the end, a pending part reread until resolved, two in-flight parts that fail or one succeeds leaving no pending part, failed seal and retry after the seal, same groupid with different hashes kept apart, deleted invoices `deleted_unknown` never canceled and leaving the reread set, eviction not resurrected on reread, forward catch-up keeping the newest groups, a full reread page not compacting a fresh MPP group, stored invoice metadata avoiding decode on reread, a full invoice cache dropping its lowest index and keeping a new open invoice decoded once, the part cap marking the history capped; the poll loop over the real client; the page marks a Core Lightning force-close's locked amount approximate, shows a passed unlock height, the close-cause labels, *block unknown*, an unknown pending state, the deleted invoice's own neutral note icon, and the skipped-amount line on Activity and the Lightning tab | `lightning/cln.rs`, `lightning/cln/tests.rs`, `lightning/store/tests.rs`, `testing/fake_cln.rs`, `tests/page/sections/10-lightning.js` |
| Lightning (D45) | the macaroon check (exact list, subset, no `GetInfo`, admin, read-only, entity-level, extra `uri:`, third-party and first-party caveats, malformed shapes, oversized, every truncation and byte mutations); the verifier (onion only, pin byte-equal); the client against the fake LND (SOCKS by name, one connection for five GETs, the macaroon header, GET only, a pin that matches or not, **a certificate without its key fails the handshake**, denied vs refused, every non-mainnet or missing network refused before another request or node binding, 3 MiB refused, a silent node timed out); the poll loop with an in-memory `LightningNode` (offline and back, a subset skipping calls, refused, the generation gate); the config route (save, the secrets never in `GET /api/config` or `/api/lightning`, a Wallets-only or port-only save keeping them byte for byte, admin refused with nothing changed, remove), `event: lightning`, the page fixture's shape | `lightning/*.rs`, `server` tests |
| Multisig | Bitcoin Core v31.2.0 vectors through the app's real paths | `testing/multisig_vectors.rs` + `wallet/config/tests.rs`, `server/tests/receive.rs` |
| Which data opens (D38) | an old or newer `history.db`, an old-format or mid-migration vault, a stored config with a non-mainnet descriptor key or breaking D29, an orphan `history.db` at setup — each refused with its message and every file unchanged (SHA-256, size, mode, mtime); a v8 DB with a current vault opens | `storage/access.rs`, `storage/store.rs`, `storage/vault.rs` tests |
| The on-disk format | a schema-v9 `history.db` written by an older build (rusqlite 0.40.2, SQLCipher 4.14.0) opens with the normal open path and every row reads back — addresses with and without a status, two txs, their outputs and inputs, an emoji label, the pending-rescan mark; SQLCipher's major version is 4 | `storage/store/fixture_tests.rs` |
| Files age encrypted | a vault written by `vault::save` and a labels export written by `labels::encrypt` under age 0.12.1 (made-up passphrase, test work factor, fake contents) open through `vault::load` and the labels import's `decrypt`; a wrong passphrase is refused on both | `storage/vault/tests.rs`, `server/tests/label_routes.rs` |
| The receive QR | decoded with an independent reader | `wallet/receive.rs` tests |
| Coin privacy (D40) | the union-find (merges, union by size, path compression of a 10,000-deep chain); each linking rule (merged inputs, identifiable change only when right, sweep), no link across a coinjoin (no merged inputs, mixed outputs alone, toxic change linked); peel chains of 2 (nothing) and 3 (Caution); origin tags (whole word, any case, both = unknown) and their inheritance coin → address → tx; KYC links Exposed / Caution / none; the KYC + non-KYC merge finding (not in a coinjoin, not with an unknown origin); unknowns never a note; the unspent set; the JSON; public-key visibility (D66: Taproot, each hashed script type spent or not, a stored or pending spend, two coins at one address revealed by the next spend, unknown, levels and notes unchanged); KYC sources (D67 §3–4: one and two sources in a group, a spent known coin, named with unnamed, a coin without an address, a mixed coinjoin output, deposit and deposit change and wallet default reasons, a named wallet default source with tags still winning, the nearest directly known coin and its path, a source exactly when `kyc_linked` over the large fixture, each source's first and last tagged withdrawal or deposit — a deposit dated by its own tx, a pending tx and a wallet default giving none — and sources linked only to spent coins); the pipeline from a real store with a pending tx; end to end over the fake (gate, change, tags through the label route, the merge in its detail, a pending peel chain, the sources route gated · strict · 404, source dates and spent-only sources) | `privacy/coin_tests.rs`, `privacy/report_tests.rs`, `privacy/sources.rs`, `privacy/graph.rs`, `labels/mod.rs`, `server` tests |
| The Privacy tab (D41) | each link kind kept with its txid, one link per union (a spanning forest), the path between two coins in order, same address; letters A…Z, AA… by the oldest coin (block, then outpoint; pending last; never value; stable across loads); a group's origins over spent coins too; every advice rule firing and not firing (no *never mix* between two non-KYC groups, nor for unknown or mixed-origin ones; *keep apart* only for named groups not already never-mixed; dust, coinjoin change, mixed coins, same-address runs with dust left out), the order by level (stable), the JSON of the report and of every advice kind, an empty history; the summary with no link found (with and without a close-in-time pair); Who knows what (D67 §4: totals with a shared coin counted once, order by amount then name, Source not named, a source with no coins left last with its dates, Hide amounts — no amounts or shares and sorted by name before folding, no tag one sentence, zero balance, escaping, Show coins clearing the other Coins filters and focusing the heading); end to end over the fake (`GET /api/privacy`: group A's coins, oldest first, its links' txids, *keep apart*) | `privacy/report_tests.rs`, `server` tests, `tests/page/sections/07-privacy-tab.js` |
| Wallet fingerprint (D43) | each version; locktime 0 / within 100 below the height / outside / above / time / no height; sequence styles and RBF; BIP69 against BIP69's own vectors (inputs of 0a6a357e…, outputs and same-txid inputs of 28204cad…), the reversed-byte-order detail, a value tie by script, not applicable; low-R true / false from rust-bitcoin's public P2WPKH test tx, P2PKH, P2SH-P2WPKH, P2WSH / P2SH multisig, Taproot / unknown / unparseable → unknown; received, coinjoin and pre-v9 rows → no note; the change-position Caution at 5 (not 4, not when it moved), the reason only on the real change; the switch (two runs of ≥ 2, not back and forth); profile counts, report and advice JSON; no software names; v8 → v9 on a real file, a rescan re-storing pre-v9 rows (fake node), the detail's traits end to end | `privacy/fingerprint_tests.rs`, `storage/store.rs`, `storage/access.rs`, `chain/live.rs`, `server` tests |
| A coin's history (D42) | the main line follows the largest coin (tie: oldest, pending newest, then outpoint), side branches listed with their one step and never followed, the stop outside with origin and label, generic and Whirlpool coinjoins (gained, held change, toxic change), the cap at 50 and a 10,000-step chain (no stack overflow), spent and pending coins, not yours or unknown, each step's notes from its own tx (reuse on the funding, change on the payment, merged + KYC merge on the spend, peel chain from 3), the step kinds, the strict reference, the JSON; end to end over the fake (`GET /api/privacy/history`: kinds, pending steps, the branch, 401 · 400 · 404) | `privacy/provenance_tests.rs`, `server` tests |
| Privacy findings (D37) | every heuristic positive and negative on hand-built views (Whirlpool 5 × 5, WabiSabi-like, JoinMarket-like, a batch with 3 equal outputs, change heuristics pointing at the wrong output, unknown values), the replacement and ordering rules, the JSON shape, the `HistoryIndex` from a real store; end to end over the fake (a merged spend, dust, reuse, a Whirlpool-shaped join, stored and pending) | `privacy/tests.rs`, `server` tests |

<details>
<summary>The fake Electrum node — what it plays and which switches it has</summary>

- **Fake Electrum node** (`src/testing/fake_electrum.rs`, `cfg(test)` — never in the release binary).
  `FakeElectrum::start(chain)` listens on `127.0.0.1:0` and plays both hops: the **SOCKS5
  proxy** (no-auth, `CONNECT` by DOMAINNAME only — an IP target is refused, so tests prove the
  onion name goes to the proxy unresolved) and the **Electrum server** behind it
  (newline-delimited JSON-RPC, pipelined batches); it accepts any onion name, and test configs
  use `FAKE_ONION`, a syntactically valid v3 name (D29). Like ElectrumX since 1.19 (protocol
  1.6), each connection's first message must be `server.version`: any other is answered with
  `use server.version to identify client` and closed, and a second `server.version` is answered
  with `server.version already sent`. Its data is a `FakeChain` of **real**
  transactions built with the `bitcoin` crate for the public BIP84 test xpub (funding txs spend
  foreign coinbase parents, so sync must fetch them; `demo_chain()` adds a spend with change, a
  gap and a mempool coin); `get_history`, `get_balance`, `listunspent`, `transaction.get` (hex
  hashing to its txid), `block.header` (valid 80-byte headers stamped `block_time(h)`) and
  `headers.subscribe` all derive from it. Hostile switches: `substitute(asked, served)`,
  `trickle(delay)`, and on the handle `refuse_version(message)` (an error answer to
  `server.version`, then the connection closes). `hold_next(method)` holds the next reply of a
  method until the test releases it, so a test can wait for the client to reach a known state
  without a sleep.
- **A live fake** (D27). The chain can change while clients are connected — `pay(address, sats)`
  (a mempool tx, signalling RBF like every mempool tx the fake builds), `pay_many(address, sats,
  n)` (in one change), `spend_coin(address)` (a mempool tx spending a coin there, D30),
  `send_coin(from, to)` (the same, to any address: unconfirmed chains, D31), `send_from(inputs,
  outputs)` (a tx from parts: an address's next coin or a fresh foreign coin in, an address or a
  foreign payee out — merged spends and coinjoins, D37), `replace(txid)`
  (RBF: same coins, the first output paying `FEE` less — a new txid; the old tx and its
  descendants leave), `mine()`, `move_tx(txid, height)` / `reorg_last_block()` (re-mined
  elsewhere), `remove_tx(txid)` / `orphan_last_block()` (a tx and every descendant vanish) — and
  each subscriber is pushed the `headers.subscribe` / `scripthash.subscribe` notifications it is
  owed, exactly once per change. Statuses use the protocol rule with the fake's **own**
  implementation (`fake_status`, mempool heights 0 / -1), so a bug in the app's `status_of`
  can't cancel itself out. Hostile modes: `lie_about(scripthash)`, `chatter(n)` (notifications
  before subscribe replies, to overflow a queue), `flood(scripthash, n)` (one burst), `notify`;
  `drop_clients()`; `requests_of(method)`, `requests_for(method, param)`, `clients()` for
  assertions.
- **Round trips** (`FakeElectrum::round_trips`): when the server is about to answer the last
  request it has received and nothing else is waiting on the socket, it marks itself idle; the
  next request to arrive starts a new round trip (decided before replying, so it can't race the
  client). A pipelined chunk is one round trip; N sequential calls are N. The SOCKS5 handshake
  isn't counted.

</details>

<details>
<summary>End-to-end tests over the fake, and the live engine's tests</summary>

- **End-to-end tests over the fake** (client → SOCKS5 → JSON-RPC): the engine's catch-up builds
  the expected stored graph — fees, every `vsize` equal to the served tx's, `current_utxos`,
  `balance_over_time`; real-shaped P2WPKH / P2TR / P2PKH spends store 110 / 111 / 192 vB; after unlocking
  (the engine catches up), the `/api/transactions` handlers return exactly the demo chain's
  confirmed txs (all wallets, per wallet, paged by 2) and the spend's detail with its change
  (`server` tests, which also cover the session gate, every 400 and the 404).
- **The live engine** (`chain/live.rs` tests, fast `Timing`): catch-up stores the chain and saves
  statuses; a **second open with nothing changed fetches no history** but those of the addresses
  with mempool activity (request counts, D31); a payment is pending only (not stored, version
  grows), then stored on `mine` with the pending cleared and the tip followed; a reorg moving a
  tx updates its row (height + block time); a vanished tx is deleted with its child and the
  emptied addresses' rows; the gap window grows to exactly last-used + 20; a reconnect fetches
  only the changed address (and, D31, the one with mempool activity); a lying node gets exactly
  1 + 3 history fetches, then Offline with nothing stored; a burst of 500 notifications costs ≤ 2
  fetches; more changed addresses than the per-minute bound → paced, never Offline; a queue
  overflow → exactly one full re-check; Stop ends the thread within ~1 s and closes the
  connection; a panic → `Failed`, and a Rescan restarts it; a rescan re-reads every address and
  fetches every transaction again; a rescan while offline reports the error; a substituted tx or
  a trickling node → Offline with nothing stored; a closed write gate writes nothing.
- **D30 in `chain/live.rs`:** the catch-up's progress log is exactly walking 0/100/200/300/400 then
  processing 0/6, 6/6; views are published on the watch channel and Stop closes it;
  `last_contact` is set once Live and kept (with `retry_at` and the tip) when Offline; `pay` → a
  pending row + amount, `spend_coin` → a `spending` mark (amount negative), `mine` → both cleared
  and the txs stored (store version moves), a reorg still corrects; the portfolio fold shows the
  row and the mark; a second rescan is refused until the first is answered; a config breaking D29
  never contacts the node (`Failed` before any request; a rescan fails the same way).
- **D31 in `chain/live.rs`:** `pay` → a pending **Received** tx with its net, the tx fee (through the
  fetched parent), vsize, RBF, height 0, `pending_version` moved, nothing stored; `spend_coin` →
  **Sent** with its fee; a payment to receive 15 (never used, not in `addresses`) → yours; a
  two-tx unconfirmed chain → both listed, the child at -1 resolved through its parent in memory
  (the parent fetched once); `mine` → a checker thread doing what the HTTP layer does (DB lock,
  then the snapshot) never sees a tx in both places or in neither, and `store_version` /
  `pending_version` move; `replace` → old txid gone, new one listed with the higher fee;
  `remove_tx` (eviction) → gone; a 27-tx chain → depth ≤ 25 resolved, deeper unknown without
  error; 1 001 pending txs → Offline, unavailable; a reopen refetches exactly receive 4's and 5's
  histories (per-address request counts) and rebuilds both pending txs. Pure (`wallet/pending_tx.rs`):
  an unresolved external input never breaks a tx; spending an owned coin is Sent with change; the
  wallet filter and order; depths saturate. In the `server` tests: the first page's `pending` /
  `pending_available`, the wallet filter, no fields on later pages, the pending detail, and
  offline → `pending_available: false` with no list and a 404.
- **Pure units:** the correction rules (`sync::plan`), `needs_processing`, backoff, version
  bumps; the status hash against `shasum` vectors; line classification, interleaved replies,
  queue overflow, the idle wait (`chain/provider.rs`).

</details>

<details>
<summary>The HTTP layer, the event stream and the real router</summary>

- **In the `server` tests:** Lock and auto-lock (fake clock) stop the engine promptly; a config save
  restarts it with the config in force (also after a wrong passphrase); `/api/activity` resets
  the idle timer and GETs (and an event stream) don't; `POST /rescan` → 202 and the rescan runs,
  a second → 409 (engine stuck on a trickling node), no engine → 409.
- **The event stream** (handler-level, short timings): 401 without a session; first event at
  once (`id` = version, `retry: 3000`, every field present); 20 version bumps → exactly one event
  after the coalescing window, carrying the latest version; a real `pay` on the fake reaches the
  stream; heartbeats on silence; 4 streams per session then 429, a dropped one frees its slot,
  the global 8 on `StreamSlot`; Lock, logout and a new unlock each send `locked` and end the
  stream; an open stream is not activity and auto-lock (fake clock) ends it; a config-save
  restart keeps the stream, following the new engine.
- **The real router** on a free port: `GET /api/portfolio` and `POST /sync` → 404;
  `POST /rescan` 403 without Origin, 401 without session, 202; `/api/events` over real HTTP:
  `text/event-stream`, the unchanged CSP, the first `event: state`.
- **Config (D29):** v3 onions accepted (uppercase normalized), v2 / IPs / hostnames / one-short /
  non-base32 / with port refused; proxies on loopback with a port accepted, missing or 0 or 65536
  ports, LAN IPs, hostnames, `127.0.0.2`, bare `::1` refused.

</details>

**The page logic** has no browser in CI: `tests/page/page_test.js` runs the real `/app.js` (the
parts of `src/web/app/` joined in `parts.txt`'s order, the text the server sends) under macOS
JavaScriptCore with a small DOM stand-in, its `fetch` and `EventSource` answering with
responses captured from a fake-node run of the real binary (`tests/page/fixtures`, public
BIP84 test data only). `page_test.js` is the entry point; `harness.js` holds the DOM stand-in,
the browser globals, the fixtures, `boot()` and the check helpers, and `sections/NN-<area>.js`
the checks, by area. It evaluates the harness and the sections in order as one function body, so
a name a section sets is there for the next:

```sh
osascript -l JavaScript tests/page/page_test.js "$PWD"   # exit 0 = all checks passed
```

It covers routing (hash → tab, focus to the tab's `h1`, `aria-current`, one event stream), Hide
amounts (no amount left in any rendered view), the unit preference (persisted; working when
`localStorage` throws), the pending callout's states, the server-side filters, row expansion and
the detail's *yours (Wallet, chain/index)*, the Coins table, Receive (groups of four, copy
strings, Next, the multisig warning and its compare-more-than-one-address advice, the 409 text),
per-section settings saves (only that section's fields change; the forget-wallet confirmation
first, decided by wallet id), escaping of hostile wallet names and error texts, a blocked 403
told from a wrong passphrase, the pending wording per phase, the pill's *retrying now*, the
Coins search error and Add/Edit label, the Receive editor's counter and Remove label, the two
Hide-amounts masks and the import confirm's dropped count, and the privacy findings (every kind's
sentence, the level classes, no red, masked amounts, the empty state, an unknown kind ignored,
Settings → Privacy) and the coins' privacy (fetched on Coins only, the column and its badges,
no red, notes by badge and by row, the linked-coins filter and its clearing, the Privacy filter,
masked amounts, the empty and error states, the origin rules and the Origin selector's round
trip on Coins and Receive, *Group A · linked with…*, the key-visibility marker and detail line)
and the Privacy tab (the tab and its
route, one request, the summary's sentences, the visible-key total and its absence, the bar by
value and — amounts hidden — by count,
group cards, link lines and their Activity links, the *Not linked* card, the KYC + non-KYC tag,
origin letters, the advice items and their collapsibles, every advice kind, a coin's notes from
its row, masking, the empty and error states, no red, no roadmap words); its fixture
`privacy.json` is hand-built over the portfolio fixture's coins, in the shape the Rust tests pin. On an error it prints the checks done
so far, then the error. Not a browser: layout and the CSP
itself are checked by the Rust router test and a manual WebKit look.

**Multisig vectors from Bitcoin Core** (D35). `tests/vectors/multisig_core.json` holds, verbatim
with the commands that produced it, what Bitcoin Core v31.2.0 printed (`getdescriptorinfo`
checksum, `deriveaddresses [0,4]`) for five 2-of-3 descriptors over child keys of the public
BIP84 test xpub: `wsh(sortedmulti)`, `wsh(multi)` in the orders A,B,C and C,A,B,
`sh(wsh(sortedmulti))`, `tr(I, multi_a)`. `testing/multisig_vectors.rs` embeds it with `include_str!` (no
network, no run-time path). Checked against it: miniscript's checksums and `descriptor_address`
(`multisig_vectors`); `Config::validate` with and without `#checksum`, a changed checksum
refused, `wallet_kind`, `Wallet::first_address`, the multipath split into receive (= the vectors)
and change, and the overlap check refusing `multi` + `sortedmulti` over the same keys (`config`);
`GET /api/receive` at 0..4 and `GET /api/config`'s `kind` / `multisig` / `first_address`
(`server/tests/receive.rs` for both, `server/tests/config.rs` for the view). Key order:
`multi` with reordered keys differs at every index; `sortedmulti` gives Core's addresses for all
six key orders; `multi` and `sortedmulti` coincide at indexes 1 and 2
only — why one matching address proves nothing. Re-run the file's commands on any Bitcoin Core
node to regenerate it; never edit it by hand.

**The receive QR code** is decoded in `receive::tests` with an independent reader (`rqrr`,
dev-only) from the served SVG's own path data — the payload must be exactly the uppercase BIP21
URI.

**Temp files**: every test that creates a DB, vault or data dir holds a `util::TempPath` guard
whose `Drop` removes it (recursively, or with SQLite's `-journal`/`-wal`/`-shm` sidecars) — also
when the test panics.

### Screenshots

`tools/screenshots.sh` (macOS) captures every image for `docs/images/` from the real app, run
against the fake Electrum node (`examples/fake_electrum`), the fake LND (`examples/fake_lnd`) and
the fake Core Lightning node (`examples/fake_cln`), with the public BIP84 test keys only; the
pages are driven and captured by `tools/capture.js` (WKWebView via JXA), then downscaled with
`sips`. New and meaningfully changed images are installed; the rest stay untouched. Its guarantees:

- **Scratch in the repo's `tmp/`, never `/tmp` or `$TMPDIR`** (a reboot empties those): the
  script creates a fresh folder with `mktemp -d "<repo>/tmp/shots.XXXXXX"`, resolves it with
  `pwd -P`, and refuses to go on unless `tmp/` is the repo's own folder (not a link elsewhere)
  and the scratch path matches `<repo>/tmp/shots.??????`. The app's `--data-dir` is inside it,
  and the default data directories are refused by name.
- **Its own build dir**: `$CARGO_TARGET_DIR`, else `tmp/target-shots` — never `target/`, so it
  never rebuilds the binary a running copy of the app was started from.
- **Ports**: fixed 47610 (app), 47611 (fake Electrum), 47612 (fake LND) and 47613 (fake CLN).
  `APP_PORT` may be set only to 47610; any other value is refused, so the Settings images do not
  depend on the runner. Because the ports are fixed, captures from every worktree queue on one
  lock in the main checkout's `tmp/` (`screenshots.lock`, beside the git common dir): builds still
  run in parallel, and a second capture prints the holder's PID and worktree and waits for the
  first (up to `LOCK_WAIT`, 1800 s) instead of failing on an occupied port. A lock whose PID is not
  a running `screenshots.sh` is stale and is taken over; so is one with no PID file older than the
  wait limit. Once the lock is held, an occupied canonical port still fails at once, because
  something else is on the ports. The fake LND (`examples/fake_lnd`) is reached through the fake
  node's proxy (its `forward 8080 127.0.0.1:<port>` command), so the app's one Tor proxy setting
  reaches both; the fake CLN (`examples/fake_cln`) joins the same proxy on its fixed port
  (`forward 3010 127.0.0.1:<port>`), and the Lightning tab and Activity's Lightning rows are
  captured with a Core Lightning node before the fake LND is put back for the LND-backed
  images. Settings → Node's Core Lightning setup (`settings-node-setup-cln`), the connected
  CLN summary (`settings-node-cln`) and the unavailable on-chain-wallet note
  (`settings-wallets-cln`) are captured alongside the LND ones.
- **Channel transactions** (D48): the script builds an open, a cooperative close and a sweep on
  the fake chain, reads their txids back from the app, and starts the fake LND with a JSON file
  of answers (`fake_lnd <port> <cert> <answers.json>`) whose channel points are those txids — so
  Activity, the coin history and the import dialog show real tags over made-up data.
- **Deterministic fake data**: the fake chain uses fixed block times, and the standalone fake LND
  anchors its demo payments and invoices at 2026-11-29 00:00:00 UTC (`Ledger::demo_at`); the
  standalone fake CLN anchors its demo ledger at the same instant. Repeated runs show the same
  transaction ids, block heights and Lightning dates. After Live, the scenario
  uses the page's `BT.route` test hook to re-read recent activity and waits for both pending
  transactions to render before any Overview shot. `addr`/`chg` refuse an index
  already handed out in the run, so two plans can't pay one address by accident.
- **UTC, not the machine's timezone**: the page shows times in the browser's timezone, which is
  right for its user, but an image must not depend on where it was captured (`TZ=UTC` does not
  reach WKWebView, which follows the system timezone). `capture.js` injects a `WKUserScript` at
  document start, before any page script runs: it makes `Date`'s local getters report the UTC
  values and pins every `toLocale…` formatter to `timeZone: "UTC"`, so the demo ledger's midnight
  anchor is 12:00 AM in every image. Before every shot the page formats that anchor and reads its
  local getters; anything but UTC fails the run, naming the shot.
- **Deterministic rendering** (public AppKit/WebKit API only): the off-screen window is an
  `NSWindow` subclass whose `backingScaleFactor` returns `2.0`, so WebKit's `devicePixelRatio` and
  raw snapshot pixels are always 2× the CSS window even on a 1× screen; normal shots are
  downscaled to 1280 px when wider, and the pills and phone shots stay at 2×. The window's
  `colorSpace` is sRGB, every snapshot's `snapshotWidth` is set explicitly to its rectangle's
  width in points, and `document.fonts.ready` is awaited (bounded to 5 s) before every snapshot.
  `screenshots.sh` invokes `osascript` with the per-process `NSUserDefaults` argument
  `-AppleShowScrollBars Always` (never a change to the user's preference), so WebKit always
  reserves the 17 px legacy scrollbar gutter whatever the system "Show scroll bars" setting or
  pointing devices are; `capture.js` refuses to run unless that legacy style is active. That
  gutter was the rendering that used to alternate between runs: without it (overlay scrollbars)
  the page lays out 17 px wider, about 24 text-heavy images differ, and `coin-history.png` is
  2650 px tall instead of 2667 px. `PIXEL_TOLERANCE` stays at 8000: the remaining differences
  between two captures of the same code are clock-derived text (pending first-seen times,
  `Saved at`, last contact and the balance chart's date ticks), up to about 6,200 pixels, so the
  tolerance cannot be lowered without freezing the clock.
- **The right state, the whole element**: a shot of a short-lived state (the Offline and
  Catching-up pills) carries its condition, checked just before and just after the snapshot;
  an image taken while the state changed is thrown away and retaken, bounded by the shot's
  timeout, so a wrong state is never saved. The Offline plan waits for its *a few seconds* countdown,
  keeping the clipped pill's text and width stable. A clipped shot grows the window immediately before
  every snapshot until the whole element fits.
- **Output**: `docs/images/`, or `SHOTS_OUT` for a trial run: a folder under the repo's `tmp/`,
  checked by its path before it is created and again once resolved (`pwd -P`); any other path
  is refused, so a trial never rewrites `docs/images/`. `tools/pngdiff.py` (Python's standard
  library, no package) compares each downscaled capture with the installed PNG. Only a new image,
  a dimension change, more than `PIXEL_TOLERANCE` differing RGB pixels, or a filename in the
  space-separated `SHOTS_FORCE` list is copied into place; the other installed files keep their
  bytes and modification times. The summary lists installed filenames and every kept difference
  with its pixel count. Fresh kept-different captures are copied to `tmp/shots-review/`, replaced
  only after a fully successful run, so whoever reviews the run can inspect changes the tolerance
  did not install, and then deletes that folder. The comparison fails closed on an unsupported or
  malformed PNG.
- **Cleanup**: a `trap` on `EXIT` (and `INT`/`TERM`) stops the app and both fakes, deletes the
  scratch folder — only when its path still matches the pattern — and reports a port left
  listening as a failure.

### Dev end-to-end with the real binary

No Tor, no node, never your real data:

```sh
cargo run --example fake_electrum -- 39050        # prints tor_proxy + two test descriptors
/path/to/target/debug/bradar --data-dir /tmp/bt/data --port 39123   # a scratch data dir
```

In setup enter `tor_proxy = 127.0.0.1:39050`, the printed v3 `….onion` name, any port, and the
printed descriptors — or drive it with `curl`. Non-GET requests need
`-H 'Origin: http://127.0.0.1:39123'`. `POST /setup` (JSON) and `POST /unlock` (form) each set
the session cookie and return the page key as `.key` in their JSON response. Save the cookie with
`curl -c cookies.txt …` and the response as `session.json`, then send both credentials:

```sh
BT_KEY=$(python3 -c 'import json,sys; print(json.load(sys.stdin)["key"])' < session.json)
curl -b cookies.txt -H "X-BT-Key: $BT_KEY" http://127.0.0.1:39123/api/live
curl -N -b cookies.txt "http://127.0.0.1:39123/api/events?k=$BT_KEY"
```

Every gated route needs the session cookie and `X-BT-Key`; only the event stream takes the key
as `?k=` instead, because `EventSource` cannot send the header. The routes are `GET /api/live`,
`curl -N … /api/events`, `POST /rescan`, `GET /api/portfolio/stored`, `GET /api/history`,
`GET /api/transactions[?wallet=…&type=…&limit=…&before=…]`, `GET /api/transactions/<txid>`,
`GET /api/receive?wallet=…[&index=…]`, `GET /api/receive/qr?wallet=…[&index=…]`, `GET /app.js`,
`POST /api/activity`, `POST /logout`.

The example reads commands on stdin to change its chain while the app watches: `pay <address>
<sats>`, `spend <address>`, `tx <inputs> <outputs>` (comma-separated; `ext:<sats>` = someone
else's coin or payee), `replace <txid>`, `block`, `reorg`, `orphan`, `drop`, `clients`,
`tip`, `address <chain> <index>`, `count <method>` (e.g. pipe `tail -f cmds.txt` into it and
append lines). **Always** pass a scratch `--data-dir` and a port other than your real
dashboard's, so the run can't touch your real vault or history.

---

## Measuring

`examples/measure_large.rs` is the opt-in, measurement-only counterpart of the tests. It compiles
the production modules into an example, replacing only `util::locked` with a timing guard; the app
binary and its behaviour are unchanged. Everything is synthetic: the public BIP84 test xpub,
made-up Lightning keys and hashes, loopback fakes, and fresh SQLCipher DBs under `$TMPDIR`. The
scratch directories are deleted on drop; port 3000 and the real data directory are never used.

```sh
mkdir -p tmp/test-tmp
CARGO_TARGET_DIR="$PWD/tmp/target-measure" TMPDIR="$PWD/tmp/test-tmp" \
  cargo run --release --example measure_large -- S   # or M, or L
```

Use one process per tier and save standard output. `sync-only` runs the catch-up and Lightning
backfill at all three concurrencies and skips HTTP. `http-only` performs the one-session catch-up
and backfill needed to prepare the DB, then measures only the HTTP workloads. The default runs
both parts. A run prints self-describing `RESULT` rows, one `FIXTURE` row and, for the HTTP
session, one `DBROWS` row.

### Honest histories

`testing/large_fixtures.rs` has no clock, random number generator, filesystem or network input.
Every tier therefore has byte-for-byte stable transaction ids and Lightning JSON across runs.

| Tier | Wallet txs | Independent groups | Spends per group | Payments and invoices (each) | Closed channels |
|---|---:|---:|---:|---:|---:|
| S | 1,000 | 10 | 99 | 2,000 | 300 |
| M | 9,500 | 50 | 189 | 10,000 | 300 |
| L | 95,000 | 250 | 379 | 40,000 | 300 |

A group is one funded coin followed by a confirmed peel chain whose change returns to that
group's address. Groups never spend one another's coins, so their privacy graph components stay
separate. Spend rounds are seven blocks apart and every group spends in the same round: each
round therefore puts all 10/50/250 groups in one six-block privacy window. The foreign coinbase
parents of the initial funding transactions are served by Electrum but are not counted as wallet
transactions. Lightning timestamps describe a long-lived node; the last payment is still in
flight, and every 997th payment/invoice is failed/canceled. Closed channels have unique channel
points and close txids; every tenth has a sweep resolution. Every 997th wallet tx receives a
`measurement-mark-N` label so the `q` workload has real sparse matches.

### Workloads and meaning of the columns

Catch-up and backfill concurrency means **independent sessions with independent DBs**, not a
second rescan of one session. Each session contributes one latency. C1 is the single-user sync
measurement. C4/C16 are stress measurements: their catch-ups share one `FakeElectrum`, whose
connection threads serialise on one `Mutex<Node>`, so fake lock and CPU contention is included in
those wall times. The HTTP workloads use one app session and the real router, session cookie and
`X-BT-Key`, with one uncounted warm-up on a newly unlocked SQLCipher connection, then two waves at
each of 1, 4 and 16 concurrent requests. Large response bodies are counted and discarded rather
than retained. The endpoints are `/api/privacy`, `/api/privacy/history?coin=…`,
`/api/privacy/sources?coin=…`, `/api/transactions/{txid}`, `/api/transactions` (with no query
and with `q=measurement-mark`), `/api/portfolio/stored` and `/api/history`.

- **p50 / p95:** nearest-rank percentiles of request latency in milliseconds. The one-session
  catch-up/backfill rows have one sample; HTTP has `2 × concurrency` samples per row.
- **Start / sampled peak / growth RSS:** start is the whole-process RSS read when the workload's
  sampler resets; peak is the highest whole-process RSS seen by the 50 ms `ps` sampler, in MiB;
  growth is `max(0, peak − start)`. Start and peak include the fixture, fakes, HTTP client and
  server. Growth is the workload's sampled contribution, not an OS high-water mark or a measure of
  memory retained by the fixture.
- **DB wait / hold:** exact aggregate total and maximum across every `Mutex<Connection>` guard
  in the workload. Wait ends when the guard is acquired; hold ends after it is released. The
  counters also print the number of critical sections. Concurrent sync sessions have independent
  mutexes; HTTP sessions share one. HTTP rows include any steady-state background poll.
- **RPC:** Electrum and LND request-count deltas over the whole workload, read from the fakes.
- **Backfill pacing:** production waits `Timing::catch_up` (2 s) between rounds that have more to
  fetch. At `PAGE_MAX` 500 and `CATCH_UP_PAGES` 5, each kind advances at most 2,500 entries per
  round, so S/M/L need 1/4/16 rounds and roughly 0/8/32 s of each backfill latency is deliberate
  pacing. Assess backfill work as **wall time minus pacing**, leaving the pacing itself unchanged.
- **SQL:** `DBROWS` cheaply counts stored txs, inputs, outputs, payments, invoices, channel txs
  and labels as a scale sanity check. Per-request statement and row-read counters are omitted:
  the enabled rusqlite features have no safe trace hook, and adding one would change the
  dependency configuration, outside a measurement-only change.

The runner is bounded without imposing a production wallet cap: `CONCURRENCIES` is exactly
1/4/16, `WAVES` is 2, a stuck sync fails after `SYNC_DEADLINE` (30 min), HTTP readiness after
`HTTP_READY_DEADLINE` (10 min), and teardown allows `ENGINE_STOP_WAIT` (130 s: the 120 s Electrum
call deadline plus margin). Only small readiness/unlock bodies are retained, capped by
`MAX_SMALL_BODY` (1 MiB); measured response bytes are streamed and counted. These are measurement
limits, not reasons to reject an honest larger wallet.
