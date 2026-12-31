# Code map

Where things are: one line per file, then where to start for common changes. What a module does
and what must hold in it is its `//!` header; how the pieces fit is
[`architecture.md`](architecture.md) and its parts under `docs/architecture/`; why is the ADR
for it in [`docs/adr/`](adr/README.md) (one file per decision; D44 is `0044-hardening.md`).

## `src/` (the root)

- `main.rs` — startup only: command line → data directory → lock → `server::router` → `server::serve` on loopback; `--open` after bind or for a running instance.
- `cli.rs` — `parse_args` → `Cli`, `Options`; `DEFAULT_PORT`, `USAGE`, `VERSION`.
- `browser.rs` — `open` (the `--open` browser opener: `open`/`xdg-open`, own process group, reaped off the server path), `opener_command`.
- `util.rs` — `locked` (poison-tolerant `Mutex` lock), `is_txid`, `parse_port_text`; test-only `TempPath`.
- Tests: `cli/tests.rs`, `browser/tests.rs`, `util/tests.rs`.

## `src/server/` — the HTTP layer

- `mod.rs` — `AppState`, `Unlocked`, `router` (every route, the middleware layers),
  `serve` / `serve_with_limits` / `body_idle_deadline` (bounded HTTP/1 connections and reads),
  `HttpLimits`, `AcceptErrorAction`, `accept_error_action`, `ACCEPT_ERROR_BACKOFF`,
  `GATED_ROUTES`, `AppError` (`locked`, `bad`, `internal`); test-only save
  interleaving seams `SavePause`, `save_paused`, `save_validation_paused`,
  `setup_validation_paused`.
- `gate.rs` — the guards: `guard_host`, `guard_origin`, `security_headers`, `require_session`,
  `open_session`, `Loopback`, `Creds`.
- `blocking.rs` — `read_db`, `run_blocking`, `run_history`, `kdf_permit`,
  `throttle`, `MAX_HISTORY_WORK`.
- `session.rs` — `setup`, `unlock`, `logout`, `lock_session`, `restart_engine`,
  `reconcile_ownership`, `auto_lock_task`, `Moment`.
- `events.rs` — `events` (the SSE stream, D30), `StreamSlot`, `MAX_STREAMS_PER_SESSION`.
- `assets.rs` — `ASSETS`, `APP_JS` (the parts of `web/app/` joined), `SECURITY_HEADERS`.
- Tests: `server/tests/` — `mod.rs` the shared helpers, one file per area (`gate.rs`,
  `session.rs`, `config.rs`, `activity.rs`, `receive.rs`, `events.rs`, `assets.rs`,
  `label_routes.rs`, `privacy_routes.rs`, `lightning_routes.rs` with `node_session`).

## `src/server/routes/` — the handlers, one file per area

- `config.rs` — `get_config`, `save_config`, `wallet_id_of`, `change_passphrase`;
  `ConfigPayload`, `ConfigView`.
- `activity.rs` — `portfolio_stored`, `history`, `transactions_page` (the Activity feed, D58),
  `transaction_detail`,
  `rescan_now`, `live_status`.
- `receive.rs` — `receive_address`, `receive_qr`.
- `privacy.rs` — `privacy_report`, `coin_history`, `coin_sources`.
- `lightning.rs` — `lightning_status`, `lightning_accounts` (payments: the Activity feed).
- `labels.rs` — `save`, `search_coins`, `sources`, `export`, `import_preview`, `import_confirm`;
  `PendingImport`. Tests: `labels/tests.rs`.

## `src/storage/` — data at rest

- `store.rs` — the SQLCipher history DB: `open`, `insert_tx_atomic`, `apply_changes`,
  `current_utxos`, `spent_outputs` (`SPENT_OUTPUTS_MAX`), `forget_wallets`, `pending_forget`,
  `set_pending_forget`, `FORGET_LIGHTNING`, `listing_at`, `listing_in`, `Listing`,
  `BASELINE_VERSION`.
- `store/migrations.rs` — `MIGRATIONS`, the schema, in order.
- `vault.rs` — `VaultContents`, `save`, `load`, `encrypt_with_work_factor`, `VAULT_WORK_FACTOR`,
  `MAX_VAULT_BYTES`.
- `db_key.rs` — `DbKey` (`generate`, `sqlcipher_literal`).
- `access.rs` — passphrase → data: `create`, `open`, `save_config`, `check_listed`,
  `change_passphrase`, `AccessError`.
- `paths.rs` — `Paths`, `default_base`, `move_legacy_dir` (`DirMove`, `MoveError`),
  `ensure_private_dir`, `lock_data_dir`, `write_lock_port`, `read_lock_port`,
  `MAX_LOCK_PORT_BYTES`.
- `ownership.rs` — `forgotten_ids`, `reconcile`, `align_chains`.
- Tests: `<file>/tests.rs` beside each; `store/fixture_tests.rs` opens
  `tests/vectors/history_v9_sqlcipher.db` and `vault/tests.rs` opens
  `tests/vectors/vault_age_0_12.age`.

## `src/wallet/` — what you watch and what it means (pure)

- `config.rs` — `Config` (`validate`, `check_connection`, `for_tests`), `Wallet` (`chains`,
  `id`, `origin_source_name`), `LightningConfig`, `chains_of`, `check_mainnet_keys`; the limits
  `GAP_LIMIT`, `MAX_WALLETS`.
- `derivation.rs` — `descriptor_address`, `scripthash`, `MAX_ADDRESS_INDEX`.
- `classify.rs` — `classify` → `Classification`, `TxType`.
- `pending_tx.rs` — `PendingTx`, `assemble`, `depths`, `summaries`, `detail`.
- `portfolio.rs` — `portfolio_from_stored` → `Portfolio`, `WalletSummary`, `Utxo`.
- `receive.rs` — `pick` → `Pick`, `qr_svg`, `qr_uri`, `ReceiveAddress`.
- `transactions.rs` — `parse_list_query`, `list`, `detail`, `count_matching`; `TxSummary`,
  `TxDetail`, `Cursor`.
- `feed.rs` — the Activity feed (D58): `parse_query` → `FeedQuery`, `list`, `merge`,
  `assemble`; `FeedCursor`, `Position`, `FeedItem`, `Source`, `ln_filter`.
- Tests: `<file>/tests.rs` beside each.

## `src/chain/` — your node, and the store as a mirror of it

- `provider.rs` — `ElectrumClient` (`connect`, `identify`, `call_batch`, `map_replies`,
  `wait_notification`, `histories`), `ReplyBudget`, `status_of`, `truncate_remote_error`,
  `MAX_REMOTE_ERROR_BYTES`, `BATCH_CHUNK`, `WALK_WINDOW`.
- `socks5.rs` — `connect_proxy`, `connect_resolved` (the resolved-address loopback filter),
  `DeadlineStream`, `handshake`.
- `gap_walk.rs` — `walk`, `AddressUse`, `Found`.
- `sync.rs` — `plan` (the correction rules), `apply_histories`, `WriteGate`, `fetch_txs`.
- `live.rs` — the live engine's types: `Engine` (`start`, `view`, `subscribe`, `rescan`,
  `stop`), `LiveState`, `LiveView`, `Phase`, `Timing`, `Command`, `supervise`.
- `live/worker.rs` — `Worker::run`, `Worker::session`, `Worker::follow`, `Worker::live_loop`,
  `Worker::write` (the write gate).
- `live/catch_up.rs` — `Worker::catch_up`, `Worker::refresh`.
- `live/pending.rs` — `Worker::seed_pending`, `Worker::update_pending`.
- `live/next_spend_step.rs` — `Worker::next_spend_step`.
- Tests: `live/tests.rs` (`start_demo`), `live/next_spend_tests.rs`, `<file>/tests.rs`.

## `src/labels/` — your labels (D34)

- `mod.rs` — the pure part: `LabelType`, `sanitize`, `normalize_ref`, `LabelIndex`, `Origin`,
  `OriginTags`, `origin_tag`, `origin_tags`, `source_name`, `source_names`, `fold`.
- `store.rs` — the `labels` table: `save`, `import`, `export`, `index`, `LabelPurge`.
- `bip329.rs` — the file format: `parse`, `ExportRecord`, `child_path`, `MAX_IMPORT_BYTES`, `MAX_IMPORT_LINES`.
- Tests: `labels/tests.rs`, `store/tests.rs`, `bip329/tests.rs`.

## `src/lightning/` — your Lightning node, read-only

- `mod.rs` — `LightningNode` (the trait, with `payments_page`, `seed_invoice_metadata` and
  `caches_invoice_metadata`), `LightningView`, `Hub`, `Lightning`, `Poll`,
  `ClosedChannel.private`; test-only `Lightning::history_db` and `Lightning::hub_weak` for
  teardown interleavings and idle-task release checks.
- `kind.rs` — the neutral node-kind / credential seam (D62): `NodeKind` (`lnd`, `cln`; the
  config's kind), `Call`, `Allowed` (what a credential allows, with its kind's own names and
  error words), `AccountsError`; the kind's match picks the credential check, the poll task and
  the accounts read.
- `lnd.rs` — `Lnd` (the real LND node over Tor), `Endpoint`, the LND arm of the seam (credential
  check and normalization, call names, accounts, poll construction).
- `cln.rs` — `Cln` (the Core Lightning node over Tor, D62 §3), `Endpoint` (the seven fixed
  reads: the four snapshot reads, `listsendpays`, `listinvoices`, `decode`), `PIN_MISMATCH`,
  `CHAIN_MOVE_PAGES`, `MAX_INVOICE_TEXT_BYTES`, `MAX_INVOICE_CACHE`; the Core Lightning
  snapshot, payment-part and invoice mapping, the forward chain-move cursor and the locked-money
  rule of D62's amendment.
- `transport.rs` — `Transport` (the Tor HTTPS client the node kinds share: SOCKS5 by name, TLS,
  one keep-alive HTTP/1.1 connection), `MAX_RESPONSE_BYTES`, `REQUEST_TIMEOUT`, `IDLE_REUSE`,
  `MAX_NODE_MESSAGE`.
- `macaroon.rs` — `check` → `Allowed` / `Refusal`; `CALLS`, `BAKE_COMMAND`, `MAX_MACAROON_BYTES`
  (`MAX_MACAROON_HEX`).
- `rune.rs` — the Core Lightning arm of the seam (D62 §2): `check` → `Allowed` / `Refusal`,
  `allows_chain_moves`, `normalize_credential`, `allowed`, `call_name`, `METHODS`,
  `CREATE_COMMAND`, `MAX_RUNE_BASE64`, `MAX_RUNE_BYTES`.
- `tls.rs` — `client_config`, `NodeVerifier`, `cert_from_pem`.
- `history.rs` — `Payment`, `PaymentPage`, `Invoice`, `HistoryMode`, `HistorySummary`,
  `HistoryDb`, `SyncState` (`node_was_away`), `sync`, `check_numbering`, `check_page`,
  `CANCELED_TOP_PAGE`, `CLN_INVOICE_PAGE_MAX`, `NUMBERING_ROUNDS`.
- `store.rs` — payments and invoices in `history.db`: `store`, `stored_indexes`, `next_unfinished`,
  `last_unfinished`, `top_invoice_canceled`, `top_payment_failed`, `cancel_absent`,
  `deleted_absent`, `fail_retried`, `Numbering`, `highest_done`, `same_numbering`,
  `same_cln_payments`, `has_finished`, `store_cln_payments`, `seal_cln_payments`,
  `next_unfinished_cln_payments`,
  `last_unfinished_cln_payments`, `cln_payments_seen`,
  `CLN_PAYMENTS_INEXACT_KEY`, `ClnProgress`, `invoice_metadata`, `CLN_PAYMENTS_SEEN_KEY`,
  `CLN_PARTS_PER_GROUP`, `CLN_MAX_PART_ROWS`, `list` (the feed's Lightning part), `waiting`,
  `LnCursor`, `bind_node`, `invoice_hints`, `has_rows`, `forget`, `reconcile`.
- `channels.rs` — `ChannelTx`, `from_node`, `tag_of`, `ChannelIndex`.
- `accounts.rs` — `NodeAccount`, `mainnet_xpub`, `propose` → `Proposal`.
- Tests: `lightning/tests.rs` (`history_fixture`), `<file>/tests.rs` beside each.

## `src/privacy/` — what an observer could learn (pure, except `history.rs`)

- `mod.rs` — `Finding`, `FindingKind`, `Level`, `TxView`, `HistoryIndex`, `WalletDefault`,
  `is_deposit`, `HEURISTICS`, `analyze`, `report_with`.
- `heuristics.rs` — one `fn` per rule: `address_reuse`, `change_identifiable`, `coinjoin`,
  `sources_together`, `non_kyc_deposit`, …
- `history.rs` — the only SQL: `index`, `load`, `views`, `fundings`, `lightning_facts`;
  `wallet_origins`.
- `graph.rs` — `UnionFind`, `build` → `Graph`, `Link`, `LinkKind`.
- `coins.rs` — `analyze_with` → (`CoinPrivacy`, `sources::ReportSources`), `CoinNote`, `KeyVisible`.
- `sources.rs` — `Knows`, `KnownSource`, `sorted_names`, `SourceInfo`, `ReportSources`, `SourceTable`, `reasons` → `CoinSources`, `SourceReason`.
- `groups.rs` — `build` → `GroupAnalysis`, `Group`, one-direction `ClosePair`, emitted `CloseInTime`.
- `advice.rs` — `advice` → `Advice`, `AdviceKind`, `SourceGroups`.
- `fingerprint.rs` — `traits`, `profiles` → `WalletProfile`, `wallet_fingerprint`.
- `selection.rs` — `oldest_first`.
- `next_spend.rs` — `assess` → `Assessment`, `NextSpendIndex`, `load`, `save`.
- `provenance.rs` — `history` (a worklist over the arena, D58) → `CoinHistory`, `Step`
  (`parents`, `end`), `largest_first`, `parse_coin`.
- `lightning.rs` — `NodeFacts`, `NodeFindingKind`, `NodeFindingKind::tag`, `UnavailableFinding`,
  `ChannelCounts`, `node_findings`, `coin_notes`, `report`.
- Tests: `privacy/tests.rs` (the heuristics), `coin_tests.rs`, `report_tests.rs`,
  `provenance_tests.rs`, `fingerprint_tests.rs`, `lightning_tests.rs`, `next_spend_tests.rs`,
  `graph/tests.rs`.

## `src/testing/` and `examples/` — test-only

- `testing/fake_electrum.rs` — `FakeElectrum`, `FakeChain`, `demo_chain`, `FAKE_ONION`.
- `testing/fake_lnd.rs` — `FakeLnd`, `Ledger`, `Ledger::demo_at`, `DEMO_NOW`, `bake`, `app_macaroon`.
- `testing/fake_cln.rs` — `FakeCln`, `Ledger`, `Ledger::demo_at`, `DEMO_NOW`, `APP_METHODS`,
  `app_rune`, `payment_json`, `invoice_json`, `chain_move_json`.
- `testing/large_fixtures.rs` — `Tier`, `HonestFixture`, `fixture`, `lightning_ledger`,
  `closed_channels_json`: deterministic S/M/L wallet, Lightning and same-window privacy histories.
- `testing/measurement.rs` — `MeasuredGuard`, `DbMetrics`, `RssSampler`, `ScratchDir`, `percentile`:
  support used by the measurement example (the ordinary app never links it).
- `testing/multisig_vectors.rs` — `CoreVectors` (from `tests/vectors/multisig_core.json`).
- `examples/fake_electrum.rs`, `examples/fake_lnd.rs`, `examples/fake_cln.rs` — the fakes as
  programs, for manual runs.
- `examples/measure_large.rs` — the release-mode S/M/L runner: 1/4/16 concurrency, latency, RSS,
  DB wait/hold and fake-node request counts (see `architecture/testing.md` § Measuring).

## `src/web/` — what the browser gets (compiled in)

- `index.html`, `setup.html`, `unlock.html` — slim shells, markup only.
- `setup.js`, `unlock.js`, `auth.css` — the setup and unlock pages.
- `icon.svg` — the browser tab's icon (D60), linked by all three pages.
- `app.css` — the dashboard's styles.
- `app/parts.txt` — the order of the parts of `/app.js`:
  `head.js` (opens the IIFE: `api`, state), `format.js` (`amt`, masks, `foldMore` / `foldRuns` /
  `toggleFold` — the long lists, D58; `detailsHTML` / `onDetailToggle` — open disclosures kept
  across a redraw; `sourceListHTML` — source names in a sentence, folded when
  long; `msatText`; `satsAmt` — Lightning outside Activity), `router.js`
  (`parseHash`, `route`, `showTab`, `activityHref`, `oneAtATime`; `keepFocus` / `focusSoon` —
  focus and caret across a redraw), `overview.js` (`totalSplitHTML`,
  `totalMovingHTML`, `chartTitle`, `chartText` — the total's parts and age, moving channel money,
  the chart's title and text), `activity.js` (`FINDINGS`, `ioListHTML`,
  `lnTxRowHTML`, `waitingRowHTML`, `setTxSource` — the feed's Lightning rows, D58), `coins.js` (`coinRows`, `coinDetailHTML`,
  `keyMark` — the key-visibility marker, D66, `coinSourcesHTML`, `loadPrivacy`, `parseSource`, `showCoinsFor`), `privacy-tab.js` (`privacyTabHTML`, `ADVICE`, `adviceIndex`, `shareText`, `whoKnowsHTML`, `whoRowHTML`, `whoDatesText`), `coin-history.js`
  (`historyHTML`, `treeHTML`, `forkColumns`, `setZoom` / `fitZoom` — the tree and its zoom, D58), `receive.js`
  (`renderReceive`, `receiveEditorOpen`, `loadReceive`, `recheckReceive` — the fresh address and its live checks), `labels.js`, `lightning.js` (`lightningHTML`, `lnPaymentsLineHTML`), `settings.js`
  (`sectionPayload`, `SECTION_IDS`, `openAsk` — the passphrase asked on Save), `live.js`
  (`connectEvents`, `planReload`, `pillModel`, `asOfText`), `wire.js` (the event wiring,
  `window.BT`; closes the IIFE).

## `tests/` and `tools/`

- `tests/page/page_test.js` — the page harness (one command); `harness.js` the DOM stand-in
  and `boot`; `fixtures/` the captured answers.
- `tests/cli.rs` — start-up tests against the built binary: `--version` touches no data folder;
  `--open` with a missing opener, a second start printing and opening the lock file's port (even
  when the opener exits with an error), no browser on a start without `--open`, and today's
  already-running error without `--open` or with an empty/malformed port.
- `tests/page/sections/` — the checks by area: `01-tabs.js`, `02-settings-and-inputs.js`,
  `03-labels.js`, `04-audit-fixes.js`, `05-privacy-findings.js`, `06-coin-privacy.js`,
  `07-privacy-tab.js`, `08-coin-history.js`, `09-fingerprint.js`, `10-lightning.js`,
  `11-settings-lightning.js`, `12-node-wallet.js`, `13-lightning-privacy.js`, `14-url-rule.js`,
  `15-long-lists.js`, `16-money-saves-live.js`.
- `tests/vectors/` — `multisig_core.json`, `history_v9_sqlcipher.db`, `vault_age_0_12.age`,
  `labels_age_0_12.age` (public test data).
- `tools/gates.sh` — every Definition-of-Done gate, one line each (`--shots` for screenshots).
- `tools/screenshots.sh` + `tools/capture.js` + `tools/pngdiff.py` — capture the pages against the
  fakes and install the changed `docs/images/` files.
- `tools/third-party-licenses.py` — writes a release archive's `THIRD-PARTY-LICENSES` from
  `cargo metadata` for one target, the licence files in the downloaded crates, including bundled
  SQLCipher and OpenSSL, and the Rust standard library's copyright notice from the toolchain, with
  explicit pinned sources for crates that ship none.

## The repository root

- `AGENTS.md` — the short guide for coding agents: the rules are in `CONTRIBUTING.md`.
- `README.md` — what the app is, how to install and run it, the design notes.
- `CONTRIBUTING.md` — the rules every change follows: scope, test data, security, tests, docs,
  UI, gates and commits.
- `LICENSE` — the GNU AGPL v3 text (the crate is `AGPL-3.0-or-later`).
- `SECURITY.md` — how to report a vulnerability privately, and what is in scope.

## `.github/`

- `workflows/ci.yml` — the hosted CI: `tools/gates.sh` on macOS, and clippy plus `cargo test` on
  Linux, for a push to `master`, a pull request and a manual run.
- `workflows/release.yml` — the manual release build: checks the branch, version, tag and release;
  builds, starts and packages four native archives; attests them and creates a draft release
  (D68).
- `pull_request_template.md` — what changed and why, tests, gates and docs.
- `ISSUE_TEMPLATE/` — the bug-report and feature-request forms; both say never to paste real
  wallet data, and a vulnerability goes to `SECURITY.md`.

## Reading the code for the first time

1. `src/main.rs`, then `src/server/mod.rs::router` (every route and its layers) and
   `AppState` / `Unlocked` (the whole server state); a session starts in
   `src/server/gate.rs::open_session` and ends in `src/server/session.rs::lock_session`.
2. `src/storage/access.rs` → `vault.rs`, `db_key.rs`, `store.rs::open` and
   `store/migrations.rs::MIGRATIONS` — how a passphrase becomes an open database.
3. `src/chain/live.rs` (its header), then `Worker::follow` and `Worker::live_loop`
   (`live/worker.rs`), `Worker::catch_up` and `Worker::refresh` (`live/catch_up.rs`).
4. `src/chain/sync.rs::plan` (the pure correction rules) and `apply_histories` (read, fetch,
   one write).
5. `src/chain/provider.rs::call_batch` and `wait_notification` — the two halves of the
   connection to the node.
6. `src/wallet/transactions.rs` + `classify.rs` — the Activity tab's read model; `src/privacy/`
   — the findings, per transaction, per coin and on the Privacy tab.
7. `src/web/app/live.js::connectEvents`, `planReload`, `pillModel`, then each view.
8. `src/testing/fake_electrum.rs` — the node every end-to-end test runs against.

## Where to start for X

**A Settings field**
- `src/wallet/config.rs::Config` (the field, its default, `validate`), `Config::for_tests`
- `src/server/routes/config.rs::{ConfigPayload, ConfigView}`
- `src/web/app/settings.js::{sectionPayload, SECTION_IDS}`
- Tests: `src/wallet/config/tests.rs`, `src/server/tests/config.rs`,
  `tests/page/sections/02-settings-and-inputs.js`

**A privacy finding**
- `src/privacy/mod.rs::{FindingKind, HEURISTICS}`, the rule in `src/privacy/heuristics.rs`
  (or a new file of `src/privacy/`)
- `src/web/app/activity.js::FINDINGS` (the words; the server sends data only)
- Tests: `src/privacy/tests.rs`, `tests/page/sections/05-privacy-findings.js`

**A Lightning endpoint** (a new read from the node)
- `src/lightning/kind.rs::{Call, NodeKind}` (the neutral call), `src/lightning/macaroon.rs::{CALLS, BAKE_COMMAND}` (LND: the macaroon must allow it), `src/lightning/rune.rs::{METHODS, CREATE_COMMAND}` (Core Lightning: the rune must allow it)
- `src/lightning/mod.rs::LightningNode`, `src/lightning/lnd.rs::Endpoint`,
  `src/lightning/cln.rs::Endpoint`
- `src/testing/fake_lnd.rs::FakeLnd`, `src/testing/fake_cln.rs::FakeCln`,
  `src/server/routes/lightning.rs::lightning_status`
- Tests: `src/lightning/macaroon/tests.rs`, `src/lightning/rune/tests.rs`,
  `src/lightning/lnd/tests.rs`, `src/lightning/cln/tests.rs`,
  `src/server/tests/lightning_routes.rs`, `tests/page/sections/10-lightning.js`

**A schema change**
- `src/storage/store/migrations.rs::MIGRATIONS` (read its rules), `src/storage/store.rs::open`
- Tests: `src/storage/store/tests.rs`, `src/storage/store/fixture_tests.rs`

**A filter of the Activity feed**
- `src/wallet/feed.rs::{parse_query, FeedQuery, list}`, `src/server/routes/activity.rs::TxListParams`
- `src/wallet/transactions.rs::list` (on-chain), `src/lightning/store.rs::list` (Lightning)
- `src/web/app/activity.js::{txQuery, renderActivity}`
- Tests: `src/wallet/feed/tests.rs`, `src/server/tests/activity.rs`,
  `src/server/tests/lightning_routes.rs`, `tests/page/sections/10-lightning.js`

**A route**
- `src/server/mod.rs::{router, GATED_ROUTES}`, the handler in `src/server/routes/`
- `src/web/app/head.js::api` (the page calls a gated route only through it)
- Tests: `src/server/tests/gate.rs`, `src/server/tests/assets.rs`, the area's file in
  `src/server/tests/`

**A page section**
- the part in `src/web/app/` (`parts.txt` gives the order), its markup in `src/web/index.html`
- `src/server/assets.rs::APP_JS` (only when a part is added: the `include_str!` list)
- Tests: `tests/page/sections/` (the area's file, or a new `NN-<area>.js`),
  `src/server/tests/assets.rs`

**A live-engine step**
- `src/chain/live/worker.rs::{follow, live_loop}`, or the job's file in `src/chain/live/`
- `src/chain/live.rs::{LiveState, LiveView, Timing}`
- `src/testing/fake_electrum.rs::FakeElectrum`
- Tests: `src/chain/live/tests.rs` (`start_demo`), `src/chain/live/next_spend_tests.rs`
