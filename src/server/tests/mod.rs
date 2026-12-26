//! The HTTP layer's tests, by area (one file each); this file holds the helpers they share.

/// Both clocks moved together, for the fake-clock tests.
impl std::ops::Add<Duration> for Moment {
    type Output = Moment;
    fn add(self, d: Duration) -> Moment {
        Moment {
            uptime: self.uptime + d,
            wall: self.wall + d,
        }
    }
}
impl std::ops::Sub<Duration> for Moment {
    type Output = Moment;
    fn sub(self, d: Duration) -> Moment {
        Moment {
            uptime: self.uptime - d,
            wall: self.wall - d,
        }
    }
}

use super::routes::{activity::*, config::*, privacy::*, receive::*};
use super::{assets::*, blocking::*, events::*, gate::*, session::*, *};
use crate::storage::paths::Paths;
use crate::util::locked;
use crate::wallet::config::{Config, LightningConfig, Wallet};
use crate::wallet::transactions::{Page, TxDetail};
use crate::*;
use axum::{
    Form, Json,
    extract::{Path, Query, State},
    http::{Method, StatusCode, header},
};
use axum_extra::extract::cookie::CookieJar;
use rusqlite::Connection;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;
use zeroize::Zeroizing;

mod activity;
mod assets;
mod config;
mod events;
mod gate;
mod label_routes;
mod lightning_routes;
mod privacy_routes;
mod receive;
mod session;

fn test_state() -> AppState {
    AppState {
        unlocked: Mutex::new(None),
        kdf: Arc::new(Semaphore::new(1)),
        history_work: Arc::new(Semaphore::new(MAX_HISTORY_WORK)),
        // Never read or written by these tests; a scratch path, never the real data dir.
        paths: Paths::in_dir(std::env::temp_dir().join("bradar_main_tests_unused")),
        last_activity: Mutex::new(Moment::now()),
        streams: Arc::new(AtomicUsize::new(0)),
        sse: SSE_TIMING,
        cookie_name: cookie_name(47000),
        ln_accounts: Arc::new(Semaphore::new(1)),
        save_pause: Mutex::new(None),
        save_validation_pause: Mutex::new(None),
        setup_validation_pause: Mutex::new(None),
    }
}

use crate::testing::fake_electrum::{self as fake, FakeElectrum};
use crate::util::TempPath;
use crate::wallet::transactions::TxSummary;

/// An unlocked state over the DB at `path` with `config`, and the session's credentials.
fn unlocked(config: Config, path: &TempPath) -> (Arc<AppState>, Creds) {
    let state = Arc::new(test_state());
    let db = storage::store::open(path, &storage::db_key::DbKey::test()).unwrap();
    let creds = test_session(&state, config, db);
    (state, creds)
}

/// Open a session and return its credentials: the cookie's token and the page key (D44).
fn test_session(state: &AppState, config: Config, db: Connection) -> Creds {
    let (jar, key) = open_session(state, config, db, CookieJar::new());
    creds_of(state, &jar, key)
}

/// The credentials a browser holding `jar` and the page key `key` presents.
fn creds_of(state: &AppState, jar: &CookieJar, key: String) -> Creds {
    Creds {
        token: jar.get(&state.cookie_name).map(|c| c.value().to_string()),
        key: Some(key),
    }
}

/// The request headers a signed-in page sends: the session cookie and the page key (D44).
fn session_headers(state: &AppState, creds: &Creds) -> String {
    format!(
        "Cookie: {}={}\r\nX-BT-Key: {}\r\n",
        state.cookie_name,
        creds.token.as_deref().unwrap(),
        creds.key.as_deref().unwrap()
    )
}

/// Credentials of no session: a well-formed cookie and key that match nothing.
fn stranger() -> Creds {
    Creds {
        token: Some("0".repeat(64)),
        key: Some("0".repeat(64)),
    }
}

fn params(wallet: Option<&str>, before: Option<&str>, limit: Option<&str>) -> TxListParams {
    TxListParams {
        wallet: wallet.map(str::to_string),
        tx_type: None,
        before: before.map(str::to_string),
        limit: limit.map(str::to_string),
        q: None,
        source: None,
        failed: None,
    }
}

/// [`params`] with a type filter.
fn typed(tx_type: &str, wallet: Option<&str>, before: Option<&str>) -> TxListParams {
    TxListParams {
        tx_type: Some(tx_type.to_string()),
        ..params(wallet, before, None)
    }
}

async fn body(state: &Arc<AppState>, jar: &Creds, p: TxListParams) -> Result<TxListBody, AppError> {
    transactions_page(State(Arc::clone(state)), jar.clone(), Ok(Query(p)))
        .await
        .map(|Json(body)| body)
}

/// A feed page's on-chain rows and its cursor (these sessions have no Lightning node).
async fn page(state: &Arc<AppState>, jar: &Creds, p: TxListParams) -> Result<Page, AppError> {
    body(state, jar, p).await.map(|b| Page {
        items: txs(&b).into_iter().cloned().collect(),
        next_cursor: b.page.next_cursor,
        candidates: Default::default(),
    })
}

/// The on-chain rows of a feed page, borrowed from it.
fn txs(b: &TxListBody) -> Vec<&TxSummary> {
    b.page
        .items
        .iter()
        .filter_map(|i| match i {
            wallet::feed::FeedItem::Onchain(t) => Some(t),
            wallet::feed::FeedItem::Lightning(_) => None,
        })
        .collect()
}

async fn any_detail(
    state: &Arc<AppState>,
    jar: &Creds,
    txid: &str,
) -> Result<AnyTxDetail, AppError> {
    transaction_detail(
        State(Arc::clone(state)),
        jar.clone(),
        Path(txid.to_string()),
    )
    .await
    .map(|Json(d)| d.detail)
}

async fn detail(state: &Arc<AppState>, jar: &Creds, txid: &str) -> Result<TxDetail, AppError> {
    match any_detail(state, jar, txid).await? {
        AnyTxDetail::Stored(d) => Ok(d),
        AnyTxDetail::Pending(p) => panic!("expected a stored tx, got pending {}", p.txid),
    }
}

fn status<T>(r: Result<T, AppError>) -> StatusCode {
    match r {
        Ok(_) => StatusCode::OK,
        Err(AppError(code, _)) => code,
    }
}

/// The two demo wallets, reaching the node through `proxy`.
fn demo_config(proxy: String) -> Config {
    Config {
        tor_proxy: proxy,
        ..Config::for_tests(vec![
            Wallet {
                name: "Segwit".into(),
                descriptor: fake::segwit_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
            Wallet {
                name: "Taproot".into(),
                descriptor: fake::taproot_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
        ])
    }
}

/// The session's live engine view (or `None` when locked / restarting).
fn live_view(state: &AppState) -> Option<chain::live::LiveView> {
    locked(&state.unlocked)
        .as_ref()
        .and_then(|u| u.engine.as_ref().map(chain::live::Engine::view))
}

/// Wait until the session's live engine view satisfies `ready` (or fail after 20 s).
async fn wait_view(
    state: &AppState,
    what: &str,
    ready: impl Fn(&chain::live::LiveView) -> bool,
) -> chain::live::LiveView {
    for _ in 0..1000 {
        if let Some(view) = live_view(state).filter(|v| ready(v)) {
            return view;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}: {:?}", live_view(state));
}

/// `GET /api/privacy` as JSON (D40, D41).
async fn coins_privacy_json(state: &Arc<AppState>, jar: &Creds) -> Value {
    let Json(body) = privacy_report(State(Arc::clone(state)), jar.clone())
        .await
        .ok()
        .unwrap();
    serde_json::to_value(&body).unwrap()
}

/// `GET /api/privacy/history?coin=<coin>` as JSON, or its error status (D42).
async fn coin_history_json(
    state: &Arc<AppState>,
    jar: &Creds,
    coin: &str,
) -> Result<Value, StatusCode> {
    let params = CoinHistoryParams {
        coin: Some(coin.to_string()),
    };
    match coin_history(State(Arc::clone(state)), jar.clone(), Ok(Query(params))).await {
        Ok(Json(body)) => Ok(serde_json::to_value(&body).unwrap()),
        Err(AppError(code, _)) => Err(code),
    }
}

/// `GET /api/privacy/sources?coin=<coin>` as JSON, or its error status (D67 §3).
async fn coin_sources_json(
    state: &Arc<AppState>,
    jar: &Creds,
    coin: &str,
) -> Result<Value, StatusCode> {
    let params = CoinSourcesParams {
        coin: Some(coin.to_string()),
    };
    match coin_sources(State(Arc::clone(state)), jar.clone(), Ok(Query(params))).await {
        Ok(Json(body)) => Ok(serde_json::to_value(&body).unwrap()),
        Err(AppError(code, _)) => Err(code),
    }
}

fn rparams(wallet: Option<&str>, index: Option<&str>) -> ReceiveParams {
    ReceiveParams {
        wallet: wallet.map(str::to_string),
        index: index.map(str::to_string),
    }
}

async fn receive(
    state: &Arc<AppState>,
    jar: &Creds,
    p: ReceiveParams,
) -> Result<wallet::receive::ReceiveAddress, AppError> {
    receive_address(State(Arc::clone(state)), jar.clone(), Ok(Query(p)))
        .await
        .map(|Json(r)| r)
}

/// Wait until the fake node has no client connected (the engine's connection closed).
async fn wait_no_clients(node: &FakeElectrum) {
    for _ in 0..250 {
        if node.clients() == 0 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the engine's connection stayed open");
}

/// The status a handler answering a bare `StatusCode` returned.
fn code(r: Result<StatusCode, AppError>) -> StatusCode {
    r.unwrap_or_else(|AppError(code, _)| code)
}

use axum::body::BodyDataStream;
use futures_util::StreamExt;

/// Fast timings for the stream tests.
fn sse_timing(coalesce_ms: u64, heartbeat_ms: u64) -> SseTiming {
    SseTiming {
        coalesce: Duration::from_millis(coalesce_ms),
        heartbeat: Duration::from_millis(heartbeat_ms),
        resubscribe: Duration::from_millis(20),
    }
}

/// Open an event stream as the handler does; its body, or the error status.
async fn open_events(state: &Arc<AppState>, jar: &Creds) -> Result<BodyDataStream, StatusCode> {
    match events(State(Arc::clone(state)), jar.clone()).await {
        Ok(response) => {
            assert_eq!(
                response.headers()[header::CONTENT_TYPE],
                "text/event-stream"
            );
            Ok(response.into_body().into_data_stream())
        }
        Err(AppError(code, _)) => Err(code),
    }
}

/// The next event (one frame) within `wait`; `None` on timeout; `"<end>"` when it ended.
async fn next_event(body: &mut BodyDataStream, wait: Duration) -> Option<String> {
    match tokio::time::timeout(wait, body.next()).await {
        Err(_) => None,
        Ok(None) => Some("<end>".into()),
        Ok(Some(frame)) => Some(String::from_utf8(frame.unwrap().to_vec()).unwrap()),
    }
}

/// A field of an event (`event`, `id`, `data`, …).
fn field<'a>(event: &'a str, name: &str) -> Option<&'a str> {
    event
        .lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))
        .map(str::trim_start)
}

/// Read until the `locked` event, then the stream must end.
async fn expect_locked(body: &mut BodyDataStream) {
    loop {
        let event = next_event(body, Duration::from_secs(10))
            .await
            .expect("an event before the deadline");
        assert_ne!(event, "<end>", "ended without `locked`");
        if field(&event, "event") == Some("locked") {
            break;
        }
    }
    assert_eq!(
        next_event(body, Duration::from_secs(5)).await.as_deref(),
        Some("<end>")
    );
}

/// Serve the real router on a free loopback port (never 3000).
async fn serve(state: Arc<AppState>) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state, Arc::new(Loopback::new(addr.port())));
    tokio::spawn(async move { server::serve(listener, app).await });
    addr
}

/// One raw HTTP/1.1 request; the response head + body read until `until` appears (or EOF).
async fn http(addr: SocketAddr, request: &str, until: &str) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    let deadline = Instant::now() + Duration::from_secs(10);
    while !String::from_utf8_lossy(&out).contains(until) && Instant::now() < deadline {
        match tokio::time::timeout(Duration::from_secs(10), stream.read(&mut buf)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
            Ok(Ok(n)) => out.extend_from_slice(&buf[..n]),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

use serde_json::{Value, json};

/// `POST /api/labels` as the handler; the stored label, or the error status.
async fn put_label(
    state: &Arc<AppState>,
    jar: &Creds,
    kind: &str,
    reference: &str,
    label: &str,
) -> Result<Option<String>, StatusCode> {
    let body =
        serde_json::from_value(json!({ "type": kind, "ref": reference, "label": label })).unwrap();
    match server::routes::labels::save(State(Arc::clone(state)), jar.clone(), Ok(Json(body))).await
    {
        Ok(Json(saved)) => Ok(serde_json::to_value(&saved).unwrap()["label"]
            .as_str()
            .map(str::to_string)),
        Err(AppError(code, _)) => Err(code),
    }
}

/// The detail as JSON (labels included).
async fn any_detail_json(state: &Arc<AppState>, jar: &Creds, txid: &str) -> Value {
    let Json(d) = transaction_detail(
        State(Arc::clone(state)),
        jar.clone(),
        Path(txid.to_string()),
    )
    .await
    .ok()
    .unwrap();
    serde_json::to_value(&d).unwrap()
}

const PASS: &str = "correct horse battery staple";

/// An unlocked session over a real vault + DB in a scratch data dir (for the passphrase
/// checks), synced from `node`.
async fn vault_session(node: &FakeElectrum, dir: &TempPath) -> (Arc<AppState>, Creds, Paths) {
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let cfg = demo_config(node.proxy());
    let (config, db) = {
        let paths = paths.clone();
        tokio::task::spawn_blocking(move || storage::access::create(&paths, cfg, PASS))
            .await
            .unwrap()
            .ok()
            .unwrap()
    };
    let jar = test_session(&state, config, db);
    wait_view(&state, "live", |v| v.phase == "live").await;
    (state, jar, paths)
}

/// `POST /api/labels/import` as the handler: the preview JSON, or (status, message).
async fn preview(
    state: &Arc<AppState>,
    jar: &Creds,
    file: Vec<u8>,
    pass: Option<&str>,
) -> Result<Value, (StatusCode, String)> {
    let mut headers = axum::http::HeaderMap::new();
    if let Some(p) = pass {
        let encoded: String = p.bytes().map(|b| format!("%{b:02X}")).collect();
        headers.insert(
            server::routes::labels::PASSPHRASE_HEADER,
            encoded.parse().unwrap(),
        );
    }
    server::routes::labels::import_preview(
        State(Arc::clone(state)),
        jar.clone(),
        headers,
        file.into(),
    )
    .await
    .map(|Json(p)| serde_json::to_value(&p).unwrap())
    .map_err(|AppError(code, m)| (code, m))
}

/// A save based on the settings in force when it starts: the revision `GET /api/config`
/// returns now, as the page sends it. Tests of a missing or stale revision call
/// `server::routes::config::save_config` directly.
async fn save_config_current(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    Json(mut payload): Json<ConfigPayload>,
) -> Result<StatusCode, AppError> {
    payload.revision = session_config_revision(&state, &creds).map(|(_, revision)| revision);
    server::routes::config::save_config(State(state), creds, Json(payload)).await
}

/// A save as the page sends it (`sectionPayload`): everything from `loaded` (with its
/// revision), `change` on top; the wallet display fields are dropped and `lightning` is sent
/// by its own section only.
async fn page_save(
    state: &Arc<AppState>,
    creds: &Creds,
    loaded: &Value,
    change: Value,
) -> Result<StatusCode, AppError> {
    let mut body = loaded.clone();
    let o = body.as_object_mut().unwrap();
    o.remove("lightning");
    for w in o["wallets"].as_array_mut().unwrap() {
        w.as_object_mut().unwrap().retain(|k, _| {
            [
                "name",
                "descriptor",
                "origin",
                "origin_source",
                "source",
                "chain",
            ]
            .contains(&k.as_str())
        });
    }
    o.insert("passphrase".into(), json!(PASS));
    for (k, v) in change.as_object().unwrap() {
        o.insert(k.clone(), v.clone());
    }
    server::routes::config::save_config(
        State(Arc::clone(state)),
        creds.clone(),
        Json(serde_json::from_value(body).unwrap()),
    )
    .await
}

/// The demo config with the segwit wallet removed (a save that purges), as a payload.
fn taproot_only(node: &FakeElectrum, passphrase: &str) -> ConfigPayload {
    let cfg = demo_config(node.proxy());
    ConfigPayload {
        passphrase: passphrase.into(),
        wallets: vec![cfg.wallets[1].clone()],
        tor_proxy: cfg.tor_proxy,
        electrum_onion: cfg.electrum_onion,
        electrum_port: cfg.electrum_port,
        gap_limit: cfg.gap_limit,
        auto_lock_minutes: cfg.auto_lock_minutes,
        dust_threshold_sats: cfg.dust_threshold_sats,
        check_next_spends: cfg.check_next_spends,
        lightning: None,
        revision: None,
    }
}

/// Send `head` then `body` over one connection, reading the reply at the same time (the
/// server may answer before it has read the whole body).
async fn http_with_body(addr: SocketAddr, head: String, body: Vec<u8>) -> String {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let (mut rd, mut wr) = stream.into_split();
    let writer = tokio::spawn(async move {
        let _ = wr.write_all(head.as_bytes()).await;
        let _ = wr.write_all(&body).await;
        wr
    });
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while !String::from_utf8_lossy(&out).contains("\r\n\r\n") {
        match tokio::time::timeout(Duration::from_secs(20), rd.read(&mut buf)).await {
            Ok(Ok(0)) | Err(_) | Ok(Err(_)) => break,
            Ok(Ok(n)) => out.extend_from_slice(&buf[..n]),
        }
    }
    drop(writer);
    String::from_utf8_lossy(&out).into_owned()
}

use crate::testing::fake_lnd::{FakeLnd, Mode, TestCert};

/// `GET /api/lightning/accounts`, as JSON (or the error).
async fn ln_accounts(state: &Arc<AppState>, creds: &Creds) -> Result<Value, AppError> {
    lightning_accounts(State(Arc::clone(state)), creds.clone())
        .await
        .map(|Json(body)| serde_json::to_value(&body).unwrap())
}
