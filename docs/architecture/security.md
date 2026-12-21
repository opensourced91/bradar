# Architecture: Security

[The architecture](../architecture.md) — the overview, the module map and where to look next.

## Security model

Threat model: a single user on their own machine; adversaries are the network, other machines on
the LAN, malicious web pages in the same browser, **other web servers on this machine that the
browser visits** (they receive the session cookie — not the page key, D44), local processes
that send requests without a session, a hostile or broken Electrum peer, and anyone who obtains
the data files.

**Assumption: a single-user machine.** Another account on the same computer is not in the
model: while Tor isn't running it could listen on the Tor proxy's port (an unprivileged one) and
see which onion you use and every query, or answer them with fake histories; while the app
isn't running it could listen on the dashboard's port and show a look-alike unlock page that
collects the passphrase (useless without the 0700 data folder, but still a credential). Run the
app on an account and a machine that only you use.

### The request rule (D51)

**Every request from a page to a gated route goes through `api()`** (`app.js`), which adds the
page key header (`X-BT-Key`). The one exception is the event stream: `EventSource` can't send
headers, so `/api/events` alone takes the key as `?k=` (`EVENTS_PATH`). Anything else that makes
the browser fetch by itself — an `<img src>`, a link, a form, a bare `fetch`, `new Image` —
sends the cookie but not the key, and gets a **401**. That is how the Receive QR code broke
after D44, unnoticed: the page harness answered from fixtures without a gate, the Rust tests send
the header themselves, and the screenshots were taken with the broken image. An image the
server makes is therefore fetched through `api()`, its `Content-Type` checked
(`image/svg+xml`), and shown from `URL.createObjectURL` of the answer; the object URL is revoked
when it is replaced, when Receive is left and at Lock, and a late answer (Next address clicked
fast, a wallet switched) is revoked and dropped — the image is only ever the shown address's.

**`img-src blob:` is safe.** It is the only CSP change: `script-src`, `style-src` and
`connect-src` are untouched. An SVG loaded by `<img>` runs no script and fetches nothing (the
browser renders it as a static image, external references ignored), and the blob is our own
server's answer to our own `api()` request — no other origin can mint a `blob:` URL this page
can load.

Four guards keep the rule:

| Guard | What it checks | Blind spots |
|---|---|---|
| Page harness (`tests/page/page_test.js`) | Its DOM stand-in records every `src`/`href` the page sets (property, attribute or `innerHTML` markup), every `new Image` and `EventSource` URL, and every `fetch` without `X-BT-Key`; the last check of the run fails if any went to a gated route (`/api/…` other than the event stream with `?k=`, `/config`, `/passphrase`, `/rescan`) — over every tab and page the harness drives. A self-test proves the recorder notices each way. | Only the paths the harness drives; CSS `url()` isn't recorded (the static check covers it). |
| Static check (`server::tests::assets::pages_reach_gated_routes_only_through_api`) | Over `app.js` (part by part: a finding names the part and its line), `unlock.js`, `setup.js`, the three HTML pages and both stylesheets, comments blanked: a gated URL appears only right after `api(` and a quote, or as the event stream's `?k=` line; a bare `fetch(` only in `api()` itself or to the pre-unlock routes `/unlock` and `/setup` (ungated: no key exists yet); no `new Image(`; and every route of the gated router — read from the sources of `server/` (the one file that holds it; a `.route(` anywhere else fails) and compared both ways with `GATED_ROUTES` — is fetched through `api()` somewhere, or is the event stream. Fails naming the file, the line and the rule. | It reads text, it doesn't run it: a URL glued from pieces, or a URL that came from an `api(` literal and is later handed to an `<img>`; a `//` comment is told apart by the character before it. |
| Screenshot run (`tools/capture.js`, `tools/screenshots.sh`) | Before every shot, the real WebKit page: any `<img>` on screen that is `complete` with `naturalWidth` 0 fails the run, naming it, and a clock check formats the demo anchor and reads its local getters, so a page not in UTC fails naming the shot; after each capture, any `session: refused …` line in the app's log fails it. | Only the screens it shoots. |
| Gate test (`every_session_route_needs_the_cookie_and_the_page_key`) | Every gated route, `/api/receive/qr` named explicitly, refuses nothing / the cookie alone / the key alone / a previous key; and the QR route refuses exactly what an `<img src>` sends (this session's cookie, no key). | — |

### Threats and mitigations

| Threat | Mitigation | Where |
|--------|------------|-------|
| Other machines reaching the dashboard. | **Loopback bind** `127.0.0.1:<port>` (D14; `--port` changes only the port). | `main` |
| DNS-rebinding pages in the user's browser. | **Host guard** — exactly `127.0.0.1`, `localhost` or `[::1]` **with the bound port** (missing Host or port, other port → 403). | `server::gate::guard_host`, `Loopback` |
| Cross-site requests acting on the session or clobbering the vault. | **Session cookie** `HttpOnly` + `SameSite=Strict`; `/setup` refuses to overwrite a vault. | `main` |
| Another local web server (any port of 127.0.0.1) receiving the session cookie and replaying it from a plain client — reading every descriptor, rewriting labels; another app's `session` cookie overwriting ours. | **Two credentials** (D44) — every session route needs the cookie **and** the page key (`X-BT-Key`, kept in this origin's `localStorage`, never in a cookie), checked by one layer before any handler; the cookie is named `bt_session_<port>`. The page sends it through `api()` only — never in a URL but the event stream's (see [the request rule](#the-request-rule-d51)). | `server::gate::Creds`, `require_session`, `app.js` `api()` |
| A local process holding sockets open with partial requests, opening enough of them to exhaust server memory and tasks, or aborting a connection at accept. | **Connection and read bounds** — ≤64 accepted connections; headers must finish within 10 s; every request-body frame has a 30 s idle deadline. Queued connections start only when a slot frees; a timed-out or malformed connection ends its own task. Accept errors never end the server: refused/aborted/reset is skipped, other errors log only their `ErrorKind` and retry after 1 s. `/api/events` has no response deadline. | `server::serve`, `server::accept_error_action`, `server::body_idle_deadline`, hyper HTTP/1 |
| A local process with no session stalling the server or filling memory (setup's validation on a runtime worker; 10 MiB bodies buffered before the session check). | **Cheap refusals first** (D44) — setup answers 409 on an existing vault before parsing, then holds the KDF slot throughout blocking-pool validation and creation (a concurrent setup gets 429); ≤ 50 wallets and ≤ 4 096-byte descriptors; session routes refuse before reading a body; 256 KiB for `/setup` and `/config`. | `server::session::setup`, `require_session`, `Config::validate` |
| A vault written cheaper to guess (scrypt cost calibrated on a busy or slow machine, or a debug build); a correct passphrase reported wrong when the calibration at unlock runs slow. | **Pinned scrypt cost** (D44) — every save at 2^18, every load accepts up to 2^22 (a fixed ceiling); above it a 409 of its own, never "wrong passphrase". | `vault::encrypt`, `vault::decrypt`, `access::HEAVY_VAULT_MSG` |
| Two instances on one data folder: two engines writing one `history.db`, one instance's vault save silently undoing the other's. | **One instance per data folder** (D44) — an exclusive `flock` on `<data-dir>/.lock` (0600), taken before the vault or the DB is touched and held for the process's life (released by the OS however it ends). The file is emptied when the lock is taken and holds the bound port after bind for a second `--open` (D22); reading it is bounded to 6 bytes and accepts only a decimal port 1–65535. | `paths::lock_data_dir`, `paths::write_lock_port`, `paths::read_lock_port`, `main` |
| A browser opener that inherits the terminal, is waited on by the server, or receives anything but the loopback URL. | **Detached opener** (D22) — only with `--open`: the system's opener (`open` on macOS, `xdg-open` on Linux) with `Loopback::url()` as its only argument, never a shell; its own process group, stdin/stdout/stderr on `/dev/null`, reaped in the background. An opener that cannot be started is reported with the address: the first start keeps serving, a second start prints the running address and exits non-zero; a started opener's exit is not observed. Unsupported systems have no opener. | `browser::open`, `opener_command`, `main` |
| Other sites (or a `null`-origin sandbox) posting to setup/unlock/rescan/config/logout/labels. | **Origin guard (CSRF)** — non-GET/HEAD needs an exact loopback `Origin`; `/logout` needs a session. | `server::gate::guard_origin`, `logout` |
| Injected markup running script or restyling the page (XSS defence in depth: even an escaping bug can't execute), clickjacking, external loads/exfiltration, MIME sniffing, balances in the disk cache. | **Security headers** — CSP `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; img-src 'self' data: blob:; form-action 'self'; frame-ancestors 'none'; base-uri 'none'` (D32: **no `'unsafe-inline'`** — before, `script-src`/`style-src` were `'unsafe-inline'`), `X-Frame-Options: DENY`, `nosniff`, `no-referrer`, `Cache-Control: no-store` — on every response, assets and the QR code included. | `server::gate::security_headers`, `ASSETS` |
| Parallel authenticated whole-history requests multiplying DB snapshots, analysis memory and blocking-pool latency. | **Whole-history work slots** — at most four privacy, coin-history, transaction-detail, portfolio or label-import-preview jobs run; extras queue asynchronously before entering the blocking pool. Four leaves the measurement's normal C4 wave unqueued; the permit stays with work even if its client disconnects. Small DB reads do not queue behind these jobs. | `server::blocking::run_history`, the named handlers |
| CPU exhaustion by request floods; fast online passphrase guessing; weak new passphrases. | **KDF single-flight + throttle** — one scrypt job at a time (429), +1 s after a wrong passphrase (unlock, save config, change passphrase, labels export and `.age` import); minimum 12-char passphrase at setup and when changing it. | `main` (`kdf_permit`, `run_blocking`, `throttle`), `access::check_new_passphrase` |
| Offline brute force of `history.db` via SQLCipher's cheaper KDF; the key leaking to the browser. | **Key hierarchy** — `history.db` keyed by a random 256-bit raw key held only in the vault (no PBKDF2; never in `AppState`, `Config` or `/api/config`); passphrase change re-encrypts only the vault. | `access`, `db_key`, `vault` (D23) |
| Data from another version damaged by an open this app can't do safely — an old schema migrated half-way, a newer one written without knowing its columns, an old-format vault rewritten. | **Refusal guard** (D38) — an existing `history.db` opens only at schema 8 up to the latest; the version is read through a read-only connection first; an old-format vault, a stored config with a non-mainnet descriptor key or breaking D29 and an orphan `history.db` at setup are refused too — every refusal a 409 that says what to do, with the files byte-identical (tested by hash, size, mode and time). | `store::check_version`, `SchemaRefusal`, `vault::OldFormat`, `access::open` / `create` |
| Racing setups; a half-created vault; a truncated vault after a crash. | **Atomic setup + atomic vault write.** | `access::create`, `vault::write_atomic` |
| Unscannable descriptors and absurd gap limits reaching the vault. | **Config validation** (400). | `Config::validate` |
| A clearnet host reached through a Tor **exit node** that can read and alter the plain-text Electrum traffic (addresses, balances, fake histories); a proxy elsewhere on the LAN seeing — and carrying in clear over the LAN — which server we use and every query. | **Onion-only Electrum host + loopback-only Tor proxy** (D29) — the host must be a v3 onion (56 base32 chars + `.onion`, lowercased) with Electrum port 1–65535; the proxy `127.0.0.1` / `localhost` / `[::1]` with a port; checked at setup and config save (400), on the stored config at unlock (409, D38), and again before the engine connects (a breach panics into `Failed`, nothing sent). At connect time, `socks5::connect_proxy` skips non-loopback resolution answers and refuses a response with no loopback address before any TCP connection; Electrum and both Lightning node kinds use it. | `config::normalize_onion`, `check_tor_proxy`, `Config::check_connection`, `access::open`, `live::Worker::run`, `socks5::connect_proxy` |
| Timing side channel on the session token (and the import token). | **Constant-time token compare** (`subtle`). | `server::gate::token_eq` |
| Decrypted history in process memory while unlocked. | **Bounded to the session** — the DB's page cache (64 MiB at most, D47) holds decrypted pages, as the app's own structures hold the data they read; both exist only while unlocked: the connection — and its cache — closes at Lock, auto-lock and a new unlock. SQLCipher's `cipher_memory_security` setting is unchanged. Nothing decrypted is written to disk (the journal holds encrypted pages). | `store::finish_open`, `server::session::lock_session` |
| Secrets lingering in our heap after use (best effort: upstream serde/HTTP buffers and copies inside `age`/`toml`/SQLCipher are out of reach). | **Zeroized secrets** — passphrases wrapped in `Zeroizing` on arrival (both of `/passphrase`'s, the export's, the import header's), passed on as `&str`; the DB key, its hex, the `PRAGMA key` SQL, the vault plaintext and label exports/imports in `Zeroizing` buffers. | `main` (setup, unlock, save_config, change_passphrase), `server::routes::labels`, `db_key`, `vault`, `store` |
| A local oversized vault file or encrypted payload exhausting memory before the passphrase or format can be checked. | **Vault read bound** — ciphertext and decrypted plaintext are each ≤1 MiB; metadata refuses an oversized file before reading, a take bound covers a file growing during the read, and age's plaintext reader is bounded too. | `storage::vault::load`, `storage::vault::decrypt` |
| Stolen, backed-up or synced files. | **Encryption at rest** — `age` vault + SQLCipher DB, `0600`. | `vault`, `store` |
| Other local users reading the files; a vault scattered across launch folders. | **Private data directory** — fixed per-user dir, `0700` (tightened if loose), never the launch folder. | `paths` (D22) |
| A removed wallet's history (and labels) lingering in the file or its free pages; labels lost to a vault write that failed after the purge. | **Real erasure on wallet removal** — `secure_delete` on every open, purge in one transaction after the passphrase check **and the vault write** (D44: a failed write deletes nothing), then `VACUUM` (best effort); self-heal at unlock. | `access::save_config`, `store::forget_wallets`, `ownership::reconcile` (D21) |
| Coins counted twice or attributed to the wrong wallet. | **One owner per address** — duplicate/overlap validation, `AddressConflict` at discovery. | `Config::validate`, `store::record_addresses` (D21) |
| Third-party leaks (an explorer or a QR service learning your addresses); XSS from node- or user-supplied strings (wallet names, error texts, labels). | **Self-contained frontend** — same-origin script/style files only (no inline code, handlers or `style` attributes: events via `addEventListener`, dynamic geometry via SVG attributes or CSSOM), no external requests and no links to external sites (no block explorers, D25), the receive QR drawn server-side; server and user text rendered via `textContent`/`esc()`. | `app.js`, `setup.js`, `unlock.js`, `*.html`; asserted by `assets_are_served_with_their_type_and_the_strict_csp` |
| Payments to addresses a sync (or a restored wallet) would never find; the QR endpoint used to render arbitrary data. | **Receive addresses within the gap limit** (D32) — never hands out an address past last used + `gap_limit`; strict `wallet`/`index` checks; the QR encodes only a server-derived address. | `receive`, `server::routes::receive::receive_pick` |
| Shoulder-surfing; showing your balance to a payer. | **Hide amounts** (D32) — one switch masks every amount (and label) on every tab; Receive never shows a balance. | `app.js` |
| Malformed or oversized requests; SQL injection; a request making one page cost the whole history. | **Strict read-API input checks** — txid 64 lowercase hex, cursor `height:txid`, `limit` 1..=200, wallet id from the config, `type` one of three words, receive `index` digits ≤ 100 000, label search ≤ 255 chars, all → 400; bound parameters only; pages bounded by `LIMIT`. | `transactions` (D25), `receive`, `labels` |
| Network observers linking you to your addresses. | **Tor-only node access**, to a v3 onion only (D29). | `provider`, `config` |
| A hostile peer exhausting memory with a huge/unterminated line or retaining an enormous diagnostic in live state and every event it publishes. | **Bounded reads and diagnostics** — each reply capped at 16 MiB via `Read::take`; remote error text keeps at most 4 KiB on a UTF-8 boundary before retention, `/api/live` or SSE. | `provider::read_capped_line`, `provider::truncate_remote_error`, `live::Worker::run`, `LiveState::view` |
| A stalled circuit or a trickling peer hanging sync forever. | **Deadlines** — 120 s per call/chunk (checked before every read/write), 60 s/30 s socket timeouts, bounded proxy connect + SOCKS5 handshake. | `provider::DeadlineStream`, `socks5` |
| A peer making us read, fetch or walk without end. | **Hostile-server caps** — ≤ 1000 unrelated lines per call, batches of 100, ≤ 100 000 new txs per round, address walks ≤ index 100 000. | `provider`, `sync`, `derivation::advance_index` |
| A node flooding us with notifications, announcing endless changes, or lying about histories. | **Live-engine bounds** (D27) — bounded notification queue with an overflow flag (never a silent drop), ≤ 600 history fetches/min, ≤ 20 000 watched addresses, ≤ 3 overflow re-checks/min, every history checked against its announced status (3 retries, then "misbehaving"), pending caps (D31), reconnect backoff 5 s → 5 min with jitter. | `provider`, `live` |
| A config save cut short — a dropped request (the browser closed mid-save) or a failure half-way — leaving the session (config, engine, waiting labels import) out of step with the vault and the DB. | **Uncancellable config save** — the whole sequence runs in a spawned task that owns the KDF permit, the request only awaits it; the config in force is always the vault's; an unknown outcome (a panic) locks the session; a Lock meanwhile is never undone (`Arc::ptr_eq`). | `server::routes::config::save_config`, `ConfigSave::commit`, `supervise_save` |
| A slow or stuck engine writing after a Lock or during a purge; a detached engine still fetching (and holding the keyed DB open) long after a Lock; a panic killing the thread or hanging a response. | **Engine write gate + bounded stop** — every engine write checks the stop flag under the DB lock; the Electrum client checks the same flag between replies and chunks (D44), so a batch ends within one reply; Lock/auto-lock/config save wait ≤ 5 s, then detach; panics caught → `Failed`. | `live`, `provider::ElectrumClient::with_stop` |
| An unlocked dashboard left open on an unattended machine. | **Idle auto-lock** (D28) — after 1..=720 min (default 15) without human activity (GETs and event streams never count), exactly the Lock path. | `server::session::auto_lock_tick`, `app.js` heartbeat |
| A page (or many tabs) holding unbounded connections or memory; a slow reader making the server queue events; a stream outliving a Lock; coin or address data leaking through a push channel. | **Event-stream bounds** (D30) — session-gated; ≤ 4 streams per session and ≤ 8 in all (429; a slot is given back the moment a client goes); ≤ 1 event per 500 ms; a `watch` channel (latest value only — no per-client queue); the stream ends deterministically when the session ends (its `alive` signal is dropped); payload = the `/api/live` view only. | `server::events::events`, `StreamSlot`, `EventStream`, `live::update_state` |
| A server planting fabricated transactions/values, or crashing us with odd data. | **Untrusted-data checks** — every fetched tx must hash to its txid (new txs, parents, pending txs); checked sums and conversions; no indexing panics. | `sync::parse_verified_tx`, `build_record` |
| Half-stored txs, or a status saved without its changes (progress lost or faked) after an error. | **Atomic writes** — each engine round (inserts, moves, deletes, statuses) is one transaction. | `store::apply_changes` |
| Repeated clicks multiplying full re-checks over Tor; a rescan while offline reconnecting in a tight loop. | **Single-flight rescan** (409) — one unanswered rescan at a time; a rescan answered with a connect error is no longer pending, so the backoff applies (D44). | `live::Engine::rescan`, `live::Worker::run` |
| Trojan-Source / injected markup in labels, a hostile file exhausting CPU/RAM or flooding the DB, a stale or replayed import, a readable copy of your labels on disk, labels on screen, source names on screen or in suggestions, an xpub in a shared export. | **Labels** (D34, D67) — sanitized on every write; only provably-yours records; imports bounded (10 MiB, 100 000 lines, strict JSON, scrypt ≤ 2^18 in the KDF slot) and two-step (single-use, expiring, in-session token); exports passphrase-gated, age-encrypted by default, `attachment` + `no-store`, never on disk; an export's `origin` carries no key and fails closed to the script type (D44); escaped + `<bdi>` on the page, source names escaped in the Source field and its suggestions; masked with *Hide amounts*, the import preview included. | `labels`, `bip329`, `labels::store`, `server::routes::labels`, `app.js` |
| Privacy findings revealing your coins to someone else; a finding that gets you wrong. | **Local, on-request findings** (D37, D40 for the coins, D41 for the groups and advice) — computed in the detail request (or the privacy request) from the local store and the config, never persisted, never logged, no network request; shown only to the session; amounts masked by *Hide amounts*; a rule that would need an unknown value abstains, and change is reported only when the observer's guess would be right. | `privacy`, `server::routes::activity::transaction_detail`, `app.js` |
| Holdings leaking via terminal scrollback or captured logs. | **Count-only logs** (see [the log lines](sync.md#errors-logs-and-known-limits)). | `sync`, `live`, `main` |
| One panicking thread wedging every later request. | **Poison-tolerant locking.** | `util::locked` |
| A Lightning macaroon that can spend, create invoices or read the node's wallet, sitting in the vault; an Umbrel `lndconnect` link handing the app the admin macaroon. | **The macaroon check** (D45, D46) — only `uri:` permissions for the eight reads (D48: + `ListAccounts`, public account keys only) (a subset with `GetInfo`); admin, read-only, entity-level, extra calls and third-party caveats refused with the bake command. The `lndconnect` link is parsed in the page: its macaroon is never read or sent, the field is cleared. | `lightning/macaroon.rs`, `app.js` |
| A Core Lightning rune that can spend, change the node or call anything beyond the seven reads. | **The rune check** (D62 §2) — URL-safe base64 bounded in encoded and decoded size; the 32-byte hash prefix and the restrictions are parsed as CLN does; requires the numeric unique id `=<n>` first, one restriction whose every alternative is an exact `method=<one of the seven reads>`, and `getinfo`; `readonly`, unrestricted runes, prefix/contains/not-equal rules and mixed alternatives are refused with the create command. | `lightning/rune.rs` |
| A node (or something in front of it) answering hostile payment data — a negative or absurd amount, bad hex, an impossible time, a huge memo, pages that repeat or skip — or a removed node's rows surviving. | **Checked pages, one node, a gated DB** (D46) — every value through `history`'s rules and every page through the paging contract, all or nothing; memos cleaned, capped and escaped by the page; rows keyed by the node, purged on another pubkey, on removal (after the vault write) and at unlock if no node; the task's generation checked under the DB lock. Never stored: preimages, payment requests. | `lightning/history.rs`, `lightning/lnd.rs`, `lightning/store.rs` |
| A malformed or hostile macaroon or rune crashing or hanging the decoder. | **Bounds-checked decoding** — every length checked before use, varints ≤ 10 bytes, caps on size and counts, no panicking index; tested with every truncation and single-byte mutations. The rune parser bounds the text and the decoded bytes, admits only URL-safe base64 and never echoes the input in a refusal. | `lightning/macaroon.rs`, `lightning/rune.rs` |
| Someone between the app and the node (a man in the middle on the Lightning link). | **Onion only + TLS** — the node's host must be a v3 onion (the address authenticates the service); a pinned certificate must match byte for byte; handshake signatures always verified. | `lightning/tls.rs`, `lightning/transport.rs`, `wallet/config.rs` |
| The credential (macaroon or rune) or certificate leaking to the page (or a log). | **Never sent back** — `GET /api/config` shows only the kind, the allowed calls in the kind's names and whether a certificate is pinned; `GET /api/lightning` carries no secret; a save keeps the same kind's stored ones when absent. Held in `Zeroizing`; the header value marked sensitive. | `server/routes/config.rs`, `wallet/config.rs`, `lightning/lnd.rs`, `lightning/cln.rs`, `lightning/rune.rs` |
| A hostile or broken node answering huge, endless or odd data; the app writing anything to it. | **Fixed read requests** (an enum), bodies ≤ 2 MiB, 90 s per request, strict decoding, node text ≤ 200 characters. LND: GET only, eight paths. Core Lightning: POST only, four fixed read paths; every snapshot value checked (pubkey, channel point, amounts, txids) and chain moves paged forwards within a named cap. Channel and balance snapshots stay in memory; checked payments, invoices and channel transactions are stored encrypted in `history.db`. | `lightning/lnd.rs`, `lightning/cln.rs` |
| A Lightning task outliving its session or a config change and publishing stale data. | **Abort + generation gate** — the task is aborted on Lock and on a change; a write from an older generation is dropped. | `lightning/mod.rs` |
| The next-spend checks (D53) telling a server more than it knows, hammering it, or outliving a Lock. | **Your own server only, through the engine's connection over Tor**; only the addresses you paid (already in your own transactions) are looked up; at most one history and ≤ 8 txs per quiet poll, 100 checks an hour, the per-minute history bound shared; each fetched tx verified against its txid, only its settings kept; the stop flag and the write gate; the setting off → no request. | `live::Worker::next_spend_step`, `privacy::next_spend` |
| Memory-safety bugs in our own code. | **No `unsafe`.** | `Cargo.toml` `[lints.rust]` |
| Stolen keys. | **Watch-only** (D1) — there are no keys to steal. | whole design |

### Dependencies (`cargo audit`)

Every dependency change is checked with `cargo audit` (the RustSec advisory DB), which must exit
0. It is its own command, not one of `tools/gates.sh`'s gates: run it on a dependency change and
before a release. An advisory is fixed by an upgrade where one exists; one that can't be fixed and doesn't
reach this app is accepted in `.cargo/audit.toml`, each with its reason there. Accepted now —
one comes in through `age` 0.13.0 and is rechecked when `age` updates.
The Lightning client's dependencies (D45: `hyper` client, `hyper-util`, `http-body-util`,
`rustls` with the `ring` provider, `tokio-rustls`; `rcgen` for tests) added none, and neither
did D46's (`base64` 0.22, declared directly because `age` 0.13 uses base64 0.23; rusqlite's
`fallible_uint` feature):

| Advisory | Crate | Why it doesn't reach us |
|---|---|---|
| RUSTSEC-2026-0374 — unmaintained (no vulnerability) | `basic-toml` 0.1.10, via `age` → `i18n-embed-fl` | A proc-macro reading age's translation config at **compile time**: it never runs in the app and never sees its data. |

### Out of scope

By design: protection while unlocked from someone using the same browser or user account (the
idle auto-lock narrows that window; it can't close it), from another user account on the same
machine (see the single-user assumption above), and from a malicious Electrum server you
configured yourself (it sees your addresses — which is why it must be your own).

---

## Limits and caps

Every bound in one place. Values are the production ones unless a row names the screenshot
tooling; tests shrink the engine's `Timing`.
A node that exceeds a node-facing bound is treated as **misbehaving**: the engine disconnects,
goes Offline and backs off.

| Constant | Value | Defined in | Why |
|---|---|---|---|
| `ACCEPT_ERROR_BACKOFF` | 1 s | `server/mod.rs` | Delay after a non-connection accept error (for example file-descriptor exhaustion), matching axum's listener policy. Connection refused/aborted/reset is skipped immediately; every accept error path drops the connection permit and keeps the server running. |
| `MAX_CONNECTIONS` / `HEADER_READ_TIMEOUT` / `BODY_IDLE_TIMEOUT` | 64 connections / 10 s / 30 s | `server/mod.rs` | Accepted TCP connections; hyper's header-read deadline; each request-body frame's idle deadline. Eight event streams plus the large-history measurement's 16-request stress wave fit with >2× headroom. Loopback headers and bodies (≤10 MiB) normally arrive immediately; the event stream has no response deadline. |
| `DEFAULT_PORT` | 3000 | `cli.rs` | The dashboard's port unless `--port` says otherwise; the IP is always 127.0.0.1. |
| `MAX_LOCK_PORT_BYTES` | 6 bytes | `storage/paths.rs` | Read bound for the port in `<data-dir>/.lock`: a decimal port is at most five digits; the sixth byte refuses longer text instead of cutting it down to a valid-looking prefix. |
| `MIN_PASSPHRASE_CHARS` | 12 | `storage/access.rs` | A floor for new passphrases (setup, change). |
| `MAX_VAULT_BYTES` | 1 MiB ciphertext and plaintext | `storage/vault.rs` | Refused from metadata before a file is read, with a take bound against growth and the same bound on age's plaintext reader. Fifty 4,096-byte descriptors need about 200 KiB; the rest of the config and age overhead fit with ample margin. |
| `MAX_REMOTE_ERROR_BYTES` | 4 KiB + `…` when cut | `chain/provider.rs` | Remote diagnostic text retained by Electrum errors and the live engine or published to `/api/live` and SSE; ordinary errors are a short line. Truncation backs up to a UTF-8 boundary. |
| `VAULT_WORK_FACTOR` / `VAULT_MAX_WORK_FACTOR` | 2^18 / 2^22 (save 2^10 under `cfg(test)`) | `storage/vault.rs` | Every vault save's scrypt cost, pinned (D44: never calibrated from a timing sample); the most a vault may ask at unlock — 16× the pinned cost, so every vault an earlier calibrating version wrote still opens. |
| `MAX_WALLETS` / `MAX_DESCRIPTOR_LEN` | 50 / 4 096 bytes | `wallet/config.rs` | Bounds the work `Config::validate` does (D44); 4 096 ≈ 8× the longest multisig test vector (~500 characters). |
| `CONFIG_BODY_LIMIT` | 256 KiB | `server/mod.rs` | `/setup` and `/config` bodies (50 × 4 KiB fits). |
| `MAX_HISTORY_WORK` | 4 concurrent jobs | `server/blocking.rs` | Whole-history privacy, coin history, transaction detail, portfolio and label-import-preview jobs; extras wait before entering the blocking pool. The measurement's L privacy request grew RSS by 325.5 MiB at C4 and 474.1 MiB at C16 (p95 7.48 / 20.02 s), so four preserves the normal multi-tab wave while bounding excess copies. |
| `FAILED_PASSPHRASE_DELAY` | 1 s | `server/blocking.rs` | The KDF slot stays closed after a wrong passphrase: ~1 guess per 2 s. |
| `GAP_LIMIT` | 20 | `wallet/config.rs` | Default gap limit (BIP44). |
| `MAX_GAP_LIMIT` | 1 000 | `wallet/config.rs` | A typo can't turn a walk into a near-endless one. |
| `OVERLAP_CHECK_DEPTH` | 20 | `wallet/config.rs` | Indices per chain checked for two wallets sharing an address. |
| `AUTO_LOCK_MINUTES` / `MAX_AUTO_LOCK_MINUTES` | 15 / 720 | `wallet/config.rs` | Idle auto-lock default and ceiling (D28); 1 is the floor. |
| `MAX_MACAROON_BYTES` (`MAX_MACAROON_HEX`) | 4 096 bytes (8 192 hex) | `lightning/macaroon.rs` | An eight-call macaroon is ~330 bytes; refuses absurd input before decoding (D45). |
| `MAX_RUNE_BASE64` / `MAX_RUNE_BYTES` | 4 096 chars / 3 072 bytes | `lightning/rune.rs` | The seven-method rune `createrune` makes is 236 characters; 4 KiB leaves room for added expiry, rate or peer restrictions while refusing absurd input before decoding (CLN's own limit is 64 KiB). 3,072 bytes is the most 4,096 base64 characters decode to. |
| `MAX_CAVEATS` / `MAX_OPS` / `MAX_ACTIONS` | 64 each | `lightning/macaroon.rs` | Bounds the decoder's loops and allocations. |
| `MAX_CERT_BYTES` / `MAX_CERT_PEM` | 8 192 / 16 384 bytes | `lightning/tls.rs` | LND's certificate is ~700 bytes. |
| `MAX_ACCOUNTS` / `MAX_NAME_CHARS` / `MAX_KEY_CHARS` | 64 / 64 / 120 | `lightning/accounts.rs` | One `ListAccounts` answer (a node has a handful of accounts); an account's name is cleaned and cut; an extended key is 111 characters, so longer key text is unreadable. |
| `MAX_PATH_CHARS` / `MAX_NODE_MESSAGE` | 64 / 200 | `lightning/lnd.rs`, `lightning/transport.rs` | An account's derivation path as text (e.g. `m/84'/0'/0'`); node error text kept for the page, the rest dropped. |
| `MAX_RESPONSE_BYTES` | 2 MiB | `lightning/transport.rs` | Each answer of the node (`http_body_util::Limited`), for every node kind. |
| `REQUEST_TIMEOUT` | 90 s | `lightning/transport.rs` | One Lightning request, connect included (Tor answers take 3–9 s, a new circuit longer). Also the absolute wall-clock deadline enforced inside TCP/SOCKS/TLS/HTTP setup. |
| `PROXY_CONNECT_TIMEOUT` / `SOCKS_IO_TIMEOUT` | 10 s / 60 s | `lightning/transport.rs` | Secondary connection-setup guards: all TCP candidates share the smaller of 10 s and the time left; each SOCKS read/write gets the smaller of 60 s and the time left. |
| `IDLE_REUSE` | 30 s | `lightning/transport.rs` | A connection idle longer is not reused. |
| `PAGE_MAX` / `PAGE_MIN` | 500 / 25 entries | `lightning/history.rs` | A page of payments or invoices; halved while an answer is over 2 MiB (D46). Core Lightning's forward chain-move pages use `PAGE_MAX` (`lightning/cln.rs`). |
| `CHAIN_MOVE_PAGES` | 5 pages per snapshot call | `lightning/cln.rs` | Most pages of `listchainmoves` read in one `pending_channels` / `closed_channels` call while the cursor catches up (5 × 500 entries, ~300 bytes each, ≤ 750 KiB of JSON); the rest comes in later calls. An ordinary node's list is one short page, and after the cursor is caught up each call asks only for newer entries, getting an empty/short page: two small requests a minute, about 0.5 MiB a day. |
| `CATCH_UP_PAGES` / `REREAD_PAGES` | 5 / 5 per kind and round | `lightning/history.rs` | Bounds a round's requests over Tor; the rest comes in the next rounds. |
| `CANCELED_TOP_PAGE` | 25 invoices per canceled-top round | `lightning/history.rs` | One reversed top page while the highest stored invoice is canceled. Deleted indexes do not consume entries, so any deleted run length fits; up to 25 replacements between rounds are covered. Bounds repeated reads and upserts when an expired invoice leaves a canceled top. |
| `MAX_ROWS` | 100 000 per kind | `lightning/history.rs` | Stored payments / invoices; the newest are kept. Rereads fill remaining room; at the cap they update known rows, log and ignore fresh ones, and mark the history capped. |
| `MAX_MEMO_BYTES` | 1 024 bytes | `lightning/history.rs` | An invoice's memo as stored (cut on a character boundary). |
| `MAX_MSAT` / `MAX_INDEX` / `MIN_TIME` | 21 M BTC in msat / 2^53 / 2009-01-03 | `lightning/history.rs` | Values out of these ranges refuse the page. |
| `lightning::store::MAX_WAITING` | 50 | `lightning/store.rs` | The waiting (unpaid) invoices listed. |
| `Timing` (Lightning) | refresh 60 s · catch-up 2 s · offline 15 s → 5 min · refused 10 min | `lightning/mod.rs` | The poll loop's pace (tests shrink it). |
| `DUST_THRESHOLD_SATS` / `MAX_DUST_THRESHOLD_SATS` | 1 000 / 100 000 sats | `wallet/config.rs` | Possible-dust threshold of the privacy findings (D37): default and ceiling; 1 is the floor. |
| `ROUND_SATS` | 10 000 sats | `privacy/heuristics.rs` | A "round" payment amount (0.0001 BTC multiples), D39. |
| `WHIRLPOOL_POOLS` | 100 000 · 1 000 000 · 5 000 000 · 50 000 000 sats | `privacy/heuristics.rs` | Whirlpool's pool denominations (5 inputs × 5 outputs), D39. |
| `WABISABI_MIN_COINS` | 50 (+ ≥ 5 values repeated ≥ 3 ×) | `privacy/heuristics.rs` | A WabiSabi round's minimum size, D39. |
| `COINJOIN_MIN_EQUAL` | 3 | `privacy/heuristics.rs` | Equal outputs (with as many inputs) for a generic coinjoin, D39. |
| `MAX_CLOSE_IN_TIME_COMPARISONS` / `MAX_CLOSE_IN_TIME_PAIRS` | 12 000 000 comparisons / 32 000 unordered pairs per privacy report | `privacy/groups.rs` | Bounds the six-block sweep and its output (at most two directed views per pair). The large-history measurement's honest fixture needs 11 796 375 comparisons and 31 125 pairs, so it is complete; a larger same-window history gets the rest of its report plus `close_in_time_truncated: true`. |
| `PEEL_CHAIN_MIN` | 3 payments | `privacy/coins.rs` | The shortest peel chain worth a coin note (Caution), D40. |
| `MAX_STEPS` | 50 steps | `privacy/provenance.rs` | The longest main line a coin's history shows; older steps are left out and the page says so, D42. |
| `MAX_HISTORY` / `MAX_CANDIDATES` | 50 / 8 | `privacy/next_spend.rs` | The next-spend checks (D53): a payment address whose history is longer is *busy* (most likely an exchange or service), recorded and never asked again; at most 8 candidate txs are fetched per payment output, and a spender not among them is *busy* too. |
| `MAX_CHECKS_PER_HOUR` / `RECHECK_BLOCKS` / `FINAL_CONFIRMATIONS` | 100 checks an hour / 144 blocks / 6 confirmations | `privacy/next_spend.rs` | Payment outputs checked per unlocked session (a first catch-up and its re-checks share the budget); an answer *not spent* or an error is asked again once the chain has grown 144 blocks (about a day); a spender with fewer than 6 confirmations is asked again (a reorg could move or replace it), at 6 or more it is final. |
| `ONION_V3_LEN` | 56 | `wallet/config.rs` | Base32 characters of a v3 onion label (D29). |
| `AUTO_LOCK_CHECK` | 30 s | `server/session.rs` | How often the auto-lock task looks. |
| `ACTIVITY_GRACE` | 60 s | `server/session.rs` | The page reports activity at most once a minute. |
| `ENGINE_STOP_WAIT` | 5 s | `server/session.rs` | Lock / config save wait this long for the engine, then detach. |
| `MAX_STREAMS_PER_SESSION` / `MAX_STREAMS` | 4 / 8 | `server/events.rs` | Open event streams (a few tabs), then 429. |
| `SSE_TIMING` | coalesce 500 ms · heartbeat 15 s · resubscribe 200 ms | `server/events.rs` | ≤ 1 event per window; a dead client is noticed; a restarted engine is found. |
| `SSE_RETRY` | 3 000 ms | `server/events.rs` | The browser's reconnect delay (`retry:`). |
| `MAX_ADDRESS_INDEX` | 100 000 | `wallet/derivation.rs` | No walk or receive index goes past it; reaching it is an error, never a silent stop. |
| `MAX_RESPONSE_BYTES` | 16 MiB | `chain/provider.rs` | Per reply line: a hostile peer can't exhaust memory. |
| `READ_TIMEOUT` / `WRITE_TIMEOUT` | 60 s / 30 s | `chain/provider.rs` | Per socket op, the secondary guard. |
| `CALL_DEADLINE` | 120 s | `chain/provider.rs` | Per call or batch chunk, checked before every read/write. |
| `PROXY_CONNECT_TIMEOUT` / `HANDSHAKE_DEADLINE` | 10 s / 120 s | `chain/provider.rs` | TCP to the proxy; the whole SOCKS5 handshake incl. the Tor circuit. |
| `MAX_SKIPPED_LINES` | 1 000 | `chain/provider.rs` | Unrelated lines per call before giving up. |
| `NOTIFICATION_QUEUE` | 10 000 | `chain/provider.rs` | Queued notifications; when full, the overflow flag → a full re-check. |
| `BATCH_CHUNK` / `WALK_WINDOW` | 100 / 100 | `chain/provider.rs` | Requests per pipelined chunk; addresses per walk window (one round-trip). |
| `BATCH_REPLY_BYTES` / `BATCH_REPLY_ITEMS` | 256 MiB / 3 000 000 | `chain/provider.rs` | Aggregate raw bytes / top-level entries or replies in one standalone batch, charged before parsing/retention. The item ceiling is 256 MiB / ~90 bytes per smallest history entry, rounded up, so honest-shaped replies hit bytes first. |
| `CATCH_UP_REPLY_BYTES` / `CATCH_UP_REPLY_ITEMS` | 256 MiB / 3 000 000 | `chain/provider.rs` | One 100-address round: verified histories and retries, new txs, parents and block times share the budget. Items use the same ~90-byte derivation, so every `MAX_NEW_TXS`-admitted round hits bytes before items. B-Radar keeps 256 MiB although 100,000 new txs with two foreign parents each at ~1 KiB of hex apiece charge ~293 MiB before histories/block times: that round stays failed, choosing bounded memory over avoiding lockout. |
| `PENDING_REPLY_BYTES` / `PENDING_REPLY_ITEMS` | 64 MiB / 750 000 | `chain/provider.rs` | One pending seed/refresh: balances, listunspent, histories, pending txs and every fetched parent share the budget. Items are 64 MiB / ~90 bytes per smallest history entry, rounded up, so honest-shaped replies hit bytes first. |
| `STATUS_RETRIES` | 3 | `chain/live.rs` | A history that doesn't hash to its status, re-read this often, then "misbehaving". |
| `MAX_HISTORY_FETCHES_PER_MINUTE` | 600 (sliding window) | `chain/live.rs` | Hard ceiling on the live loop and overflow re-checks (not the session's first catch-up or a rescan, which the walk bounds). Surplus changed addresses are deduplicated and deferred in a work set bounded by `MAX_SUBSCRIPTIONS`; waiting does not go Offline or change phase. |
| `MAX_SUBSCRIPTIONS` | 20 000 | `chain/live.rs` | Watched addresses, catch-up and gap extension: used addresses plus the unused ones walked past each chain's last used (19,000 used over 10 chains fit, one more doesn't). Reaching it stops the engine in `too_many_addresses` — no retries; the pill and Settings → Wallets say so (D47). |
| `MAX_RECHECKS_PER_MINUTE` | 3 | `chain/live.rs` | Overflow re-checks in the live loop. |
| `MAX_OVERLAY_OUTPUTS` | 10 000 | `chain/live.rs` | `listunspent` entries at addresses with mempool activity, per overlay update. |
| `MAX_SEED_OUTPUTS` | 100 000 | `chain/live.rs` | `listunspent` entries over every used address, the catch-up's seed (D31). |
| `MAX_PENDING_TXS` / `MAX_PENDING_BYTES` / `MAX_PENDING_INPUTS` | 1 000 / 8 MiB / 10 000 | `chain/live.rs` | Pending txs tracked; their serialized size; inputs to resolve per update (D31). |
| `Timing::default()` | poll 1 s · coalesce 1 s · ping after 60 s · backoff 5 s → 300 s (±20 % jitter) | `chain/live.rs` | Stop seen within ~1 s idle; notification bursts become one round; reconnects back off. |
| `MAX_UNCONFIRMED_DEPTH` | 25 | `wallet/pending_tx.rs` | Bitcoin Core's ancestor limit: deeper coins stay unresolved. |
| `BLOCK_TIME_RETRIES` | 3 | `chain/sync.rs` | The whole block-time batch is retried, then the round fails (D18). |
| `MAX_NEW_TXS` | 100 000 | `chain/sync.rs` | New txs one round takes on. |
| `DEFAULT_LIMIT` / `MAX_LIMIT` | 50 / 200 | `wallet/transactions.rs` | The Activity feed's page size (each source reads at most this many, D58). |
| `feed::MAX_CURSOR_LEN` | 160 bytes | `wallet/feed.rs` | The feed's cursor text (D58). |
| `FILTER_BATCH` | 100 | `wallet/transactions.rs` | Candidates read per batch under a type filter. |
| `LOAD_TXS_MAX` | 500 txids per query (8 under `cfg(test)`) | `wallet/transactions.rs` | Placeholders per `load_txs` bulk load: three statements per chunk instead of three per transaction. An ordinary page loads at most `MAX_LIMIT + 1` = 201 txs, so one chunk covers it; 500 bound values stay well below SQLite's limit. `matched_page` reads its candidates in chunks of `limit + 1` (one row past the page) and its cache holds at most `LOAD_TXS_MAX` txs; `count_matching` loads the rest in chunks of that size, so memory stays O(chunk), not O(matches). |
| `QR_MODULE_PX` | 8 | `wallet/receive.rs` | Intrinsic pixels per QR module (the page scales it). |
| `MAX_LABEL_CHARS` / `MAX_QUERY_CHARS` | 255 / 255 | `labels/mod.rs` | Unicode scalar values per label and per search. |
| `MAX_SOURCE_NAME_CHARS` | 32 | `labels/mod.rs` | The longest KYC source name in a `#kyc:<name>` tag (D67 §1), in ASCII characters: 1 to 32 letters, digits, `-` or `_`. Long enough for a source's name, short enough to stay a small word inside the 255-character label. |
| `MAX_IMPORT_BYTES` | 10 MiB (10 × 1024 × 1024) | `labels/bip329.rs` | Import body and decrypted plaintext. |
| `MAX_IMPORT_LINES` | 100 000 | `labels/bip329.rs` | Lines per import, blank ones included. |
| `MAX_ORIGIN_LEN` | 512 bytes | `labels/bip329.rs` | A longer `origin` is dropped (the label is still imported). |
| `SMALL_BODY_LIMIT` | 16 KiB | `server/routes/labels.rs` | The small label POSTs, `/api/wallet-id`, `/unlock`, `/passphrase`. |
| `IMPORT_TTL` | 10 min | `server/routes/labels.rs` | A previewed import waits this long for its confirm. |
| `EXPORT_WORK_FACTOR` / `MAX_IMPORT_WORK_FACTOR` | 2^18 / 2^18 (export 2^10 under `cfg(test)`) | `server/routes/labels.rs` | Export encryption cost (`age -p`'s default); the most an `.age` import may ask. |
| `MAX_REPLACEMENTS_SHOWN` | 50 | `server/routes/labels.rs` | "old → new" lines in a preview (counts stay complete). |
| `KEY_BYTES` | 32 | `storage/db_key.rs` | The DB key: 256 bits. |
| `CACHE_KIB` | 65 536 (64 MiB) | `storage/store.rs` | SQLite's page cache per connection (D47): decrypted pages kept while unlocked, so whole-history queries don't decrypt the same pages again; filled only as pages are read, freed at Lock. |
| `SPENT_OUTPUTS_MAX` | 500 outpoints per query | `storage/store.rs` | One batched spent-output lookup: 1,000 bound values, keeping one statement's text small while a 10,000-input round is 20 queries instead of 10,000. A longer round is chunked, so this is not a limit on a catch-up. |
| `FORMAT` | 2 | `storage/vault.rs` | The vault format this app writes. |
| axum default body limit | 2 MiB | axum | Every route without its own limit (only bodiless ones are left). |
| Screenshot `PIXEL_TOLERANCE` | 8 000 pixels | `tools/screenshots.sh` | The largest clock-only residual in the final two-run comparisons was 6 201 pixels; the threshold leaves 29% headroom. A dimension change always installs, and `SHOTS_FORCE` names intentional smaller changes. |
| Screenshot `LOCK_WAIT` | 1 800 s | `tools/screenshots.sh` | How long a second capture waits for the first before it stops and names the holder. Two measured capture phases took 283 s and 400 s; 1 800 s leaves 4.5× headroom over the longer. `SHOTS_LOCK_WAIT` shortens it only to test the timeout. |
| Screenshot `MAX_FILE_BYTES` / `MAX_PIXELS` | 16 MiB / 10 000 000 pixels | `tools/pngdiff.py` | Bounds local PNG reads and decoded allocations. The largest current image is under 1 MiB and 780×6 690 (5 218 200 pixels), so the pixel bound leaves room for a page almost twice as tall. |
