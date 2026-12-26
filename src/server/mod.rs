//! The HTTP layer: the session state, the bounded HTTP/1 server, the router and the error every
//! handler returns.
//!
//! - `gate` — the guards every request passes: loopback `Host`, `Origin`, security headers, the
//!   session (cookie + page key), and the session's tokens.
//! - `blocking` — running SQLite and the KDF off the async runtime; the one-at-a-time slots.
//! - `session` — setup, unlock, logout; the live engine's lifecycle; auto-lock.
//! - `events` — the live updates, as Server-Sent Events (D30).
//! - `assets` — the pages and static files, compiled in (`include_str!`).
//! - `routes` — the handlers, one file per area.

pub(crate) mod assets;
pub(crate) mod blocking;
pub(crate) mod events;
pub(crate) mod gate;
pub(crate) mod routes;
pub(crate) mod session;

use crate::server::assets::{ASSETS, asset, index, unlock_page};
use crate::server::events::{SseTiming, events};
use crate::server::gate::{
    EVENTS_PATH, Loopback, guard_host, guard_origin, require_session, security_headers,
};
use crate::server::routes::activity::{
    history, live_status, portfolio_stored, rescan_now, transaction_detail, transactions_page,
};
use crate::server::routes::config::{change_passphrase, get_config, save_config, wallet_id_of};
use crate::server::routes::lightning::{lightning_accounts, lightning_status};
use crate::server::routes::privacy::{coin_history, coin_sources, privacy_report};
use crate::server::routes::receive::{receive_address, receive_qr};
use crate::server::session::{activity, logout, setup, unlock};
use crate::storage::access::AccessError;
use crate::storage::paths::Paths;
#[cfg(test)]
use crate::util::locked;
use crate::wallet::config::Config;
use crate::wallet::transactions::BadRequest;
use crate::{chain, labels, lightning, server};
use axum::{
    Router,
    body::Body,
    extract::{DefaultBodyLimit, Request, State},
    http::StatusCode,
    middleware::{self},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use futures_util::{StreamExt, stream};
use http_body_util::{BodyStream, StreamBody};
use hyper_util::{rt::TokioIo, service::TowerToHyperService};
use rusqlite::Connection;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{Semaphore, watch};

/// Server state. `unlocked` is `None` when locked; `Some` holds the decrypted config
/// (in memory only) and the current session token.
pub(super) struct AppState {
    pub(super) unlocked: Mutex<Option<Unlocked>>,
    /// Single-flight for passphrase work: at most ONE scrypt KDF job (setup, unlock, save
    /// config, change passphrase, the labels export's vault check and an `.age` import's
    /// decryption, D34) runs at a time, so a flood of requests can't pin every CPU core. In an `Arc`
    /// so a permit can be *owned* and moved into the blocking task that does the work.
    pub(super) kdf: Arc<Semaphore>,
    /// Whole-history blocking jobs allowed at once; extra requests wait before entering the
    /// blocking pool ([`MAX_HISTORY_WORK`](blocking::MAX_HISTORY_WORK)).
    pub(super) history_work: Arc<Semaphore>,
    /// Where the vault and history DB live (D22), resolved once at startup.
    pub(super) paths: Paths,
    /// When the user last did something (D28): `POST /api/activity` and the user-initiated
    /// POSTs set it; GETs never do (a page polling in the background isn't a human), and
    /// neither does an open event stream (D30).
    pub(super) last_activity: Mutex<Instant>,
    /// Event streams open right now, all sessions together (≤ [`MAX_STREAMS`](events::MAX_STREAMS)).
    pub(super) streams: Arc<AtomicUsize>,
    /// The event stream's timings.
    pub(super) sse: SseTiming,
    /// The session cookie's name, `bt_session_<port>` ([`cookie_name`](gate::cookie_name), D44).
    pub(super) cookie_name: String,
    /// One `GET /api/lightning/accounts` at a time (D48): each one is a request to your node
    /// over Tor; a second one while it runs is answered 429.
    pub(super) ln_accounts: Arc<Semaphore>,
    /// Test seam: makes the next config save wait between its vault write and the config swap
    /// ([`save_paused`]).
    #[cfg(test)]
    pub(super) save_pause: Mutex<Option<SavePause>>,
    /// Test seam: makes the next config save wait after validation, before taking the KDF slot.
    #[cfg(test)]
    pub(super) save_validation_pause: Mutex<Option<SavePause>>,
    /// Test seam: makes the next setup wait immediately before validation.
    #[cfg(test)]
    pub(super) setup_validation_pause: Mutex<Option<SavePause>>,
}

/// Test seam for a config save's critical moment: the save says it `reached` the point right
/// after its vault write, then waits for `release`. Dropping `release`'s sender instead makes
/// the save panic there (the test of an unexpected failure mid-sequence).
#[cfg(test)]
pub(super) struct SavePause {
    reached: tokio::sync::oneshot::Sender<()>,
    release: tokio::sync::oneshot::Receiver<()>,
}

/// The pause point of [`SavePause`], taken once: a no-op unless a test armed it.
#[cfg(test)]
async fn save_paused(state: &AppState) {
    let pause = locked(&state.save_pause).take();
    if let Some(SavePause { reached, release }) = pause {
        let _ = reached.send(());
        if release.await.is_err() {
            panic!("test: the config save was told to fail after its vault write");
        }
    }
}

/// Pause after validation, before the KDF slot, so a test can replace the save's session.
#[cfg(test)]
async fn save_validation_paused(state: &AppState) {
    let pause = locked(&state.save_validation_pause).take();
    if let Some(SavePause { reached, release }) = pause {
        let _ = reached.send(());
        if release.await.is_err() {
            panic!("test: the config save was told to fail after validation");
        }
    }
}

/// Pause immediately before setup validation, with the KDF slot held.
#[cfg(test)]
async fn setup_validation_paused(state: &AppState) {
    let pause = locked(&state.setup_validation_pause).take();
    if let Some(SavePause { reached, release }) = pause {
        let _ = reached.send(());
        if release.await.is_err() {
            panic!("test: setup validation was told to fail");
        }
    }
}

/// What exists only while unlocked: the decrypted config, the open (keyed) history DB, the
/// session token the browser's cookie must match, the live engine, the session's event-stream
/// count and its `alive` signal, and a previewed labels import. Deliberately NOT the DB key (D23): operations
/// that rewrite the vault decrypt it anyway to verify the passphrase, and take the key from there.
pub(super) struct Unlocked {
    /// Never sent on: DROPPED with the session (Lock, logout, auto-lock, a new unlock), which
    /// closes every receiver — the deterministic end of this session's event streams (D30).
    /// First field, so it goes first when the struct drops.
    alive: watch::Sender<()>,
    /// This session's open event streams (≤ [`MAX_STREAMS_PER_SESSION`](events::MAX_STREAMS_PER_SESSION)).
    streams: Arc<AtomicUsize>,
    config: Arc<Config>,
    /// The session's config revision, raised whenever `restart_engine` puts a different config
    /// in force (a failed save puts the same `Arc` back, keeping it). `GET /api/config` returns
    /// it and a save sends it back, so a save based on older settings is refused instead of
    /// undoing newer ones. In memory only: never written to the vault or the database.
    config_revision: u64,
    db: Arc<Mutex<Connection>>,
    token: String,
    /// The page key (D44): the second credential, sent in the `X-BT-Key` header. Minted with the
    /// token, so it is useless after Lock or a restart.
    page_key: String,
    /// The live engine (D27); `None` only while a config save restarts it.
    engine: Option<chain::live::Engine>,
    /// Your Lightning node (D45): its snapshot (in memory only) and its poll task, restarted by
    /// a config save that changes its settings.
    lightning: lightning::Lightning,
    /// A previewed labels import waiting for its confirm (D34): one at a time, gone with the
    /// session.
    pending_import: Option<server::routes::labels::PendingImport>,
}

/// Body limit of `/setup` and `/config` (D44): 256 KiB — room for [`MAX_WALLETS`](crate::wallet::config::MAX_WALLETS)
/// descriptors of [`MAX_DESCRIPTOR_LEN`](crate::wallet::config::MAX_DESCRIPTOR_LEN).
const CONFIG_BODY_LIMIT: usize = 256 * 1024;

/// The routes that take a session, as `(method, path)` — every one behind [`require_session`]
/// (D44). The router is built from the same handlers; a test walks this list.
#[cfg(test)]
const GATED_ROUTES: &[(&str, &str)] = &[
    ("GET", "/api/portfolio/stored"),
    ("GET", "/api/config"),
    ("POST", "/config"),
    ("POST", "/api/wallet-id"),
    ("POST", "/passphrase"),
    ("POST", "/rescan"),
    ("GET", "/api/live"),
    ("GET", "/api/lightning"),
    ("GET", "/api/lightning/accounts"),
    ("GET", "/api/events"),
    ("POST", "/api/activity"),
    ("GET", "/api/history"),
    ("GET", "/api/transactions"),
    ("GET", "/api/transactions/00"),
    ("GET", "/api/privacy"),
    ("GET", "/api/privacy/history"),
    ("GET", "/api/privacy/sources"),
    ("GET", "/api/receive"),
    ("GET", "/api/receive/qr"),
    ("GET", "/api/labels"),
    ("POST", "/api/labels"),
    ("GET", "/api/labels/coins"),
    ("GET", "/api/labels/sources"),
    ("GET", "/api/labels/forget-preview"),
    ("POST", "/api/labels/export"),
    ("POST", "/api/labels/import"),
    ("POST", "/api/labels/import/confirm"),
    ("POST", "/api/labels/import/cancel"),
];

/// How many TCP connections the HTTP server accepts at once. Eight event streams and the
/// large-history measurement's sixteen-request stress wave fit together with more than 2× headroom.
const MAX_CONNECTIONS: usize = 64;

/// How long a connection may take to finish its request headers. Ordinary loopback headers
/// arrive immediately; ten seconds leaves ample room for a busy machine.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a request body may make no progress. Bodies are at most 10 MiB on loopback;
/// thirty seconds leaves ample room for a busy machine without holding a slot indefinitely.
const BODY_IDLE_TIMEOUT: Duration = Duration::from_secs(30);

/// The HTTP server's resource bounds, shrunk by tests that exercise the deadlines.
#[derive(Clone, Copy)]
struct HttpLimits {
    max_connections: usize,
    header_read_timeout: Duration,
    body_idle_timeout: Duration,
}

const HTTP_LIMITS: HttpLimits = HttpLimits {
    max_connections: MAX_CONNECTIONS,
    header_read_timeout: HEADER_READ_TIMEOUT,
    body_idle_timeout: BODY_IDLE_TIMEOUT,
};

/// Give every incoming request-body frame its own idle deadline. The event stream is excluded:
/// its response is deliberately long-lived, and this layer never imposes a response deadline.
async fn body_idle_deadline(
    State(idle): State<Duration>,
    request: Request,
    next: middleware::Next,
) -> Response {
    if request.uri().path() == EVENTS_PATH {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let body = stream::unfold(
        (BodyStream::new(body), false),
        move |(mut body, ended)| async move {
            if ended {
                return None;
            }
            match tokio::time::timeout(idle, body.next()).await {
                Ok(Some(Ok(frame))) => Some((Ok(frame), (body, false))),
                Ok(Some(Err(e))) => Some((Err(std::io::Error::other(e)), (body, true))),
                Ok(None) => None,
                Err(_) => Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        "request body idle timeout",
                    )),
                    (body, true),
                )),
            }
        },
    );
    next.run(Request::from_parts(parts, Body::new(StreamBody::new(body))))
        .await
}

/// Delay after a non-connection accept error, matching axum's listener retry policy. This avoids
/// spinning while the process is short of file descriptors or another accept resource.
const ACCEPT_ERROR_BACKOFF: Duration = Duration::from_secs(1);

/// What the accept loop does after an accept error.
#[derive(Debug)]
enum AcceptErrorAction {
    /// A client disappeared before acceptance; skip it and accept the next connection.
    Skip,
    /// Retry after [`ACCEPT_ERROR_BACKOFF`].
    Backoff,
}

/// Classify an accept error without including a peer address in the log.
fn accept_error_action(error: &std::io::Error) -> AcceptErrorAction {
    match error.kind() {
        std::io::ErrorKind::ConnectionRefused
        | std::io::ErrorKind::ConnectionAborted
        | std::io::ErrorKind::ConnectionReset => AcceptErrorAction::Skip,
        _ => AcceptErrorAction::Backoff,
    }
}

/// Serve the real router on loopback with bounded connections and request-read deadlines.
pub(super) async fn serve(listener: tokio::net::TcpListener, app: Router) -> std::io::Result<()> {
    serve_with_limits(listener, app, HTTP_LIMITS).await
}

/// Serve with explicit limits so tests can shrink the timeouts and connection bound. Accept
/// errors never end the server: per-connection failures are skipped, others are logged by kind
/// and retried after [`ACCEPT_ERROR_BACKOFF`].
async fn serve_with_limits(
    listener: tokio::net::TcpListener,
    app: Router,
    limits: HttpLimits,
) -> std::io::Result<()> {
    let app = app.layer(middleware::from_fn_with_state(
        limits.body_idle_timeout,
        body_idle_deadline,
    ));
    let slots = Arc::new(Semaphore::new(limits.max_connections));
    loop {
        let permit = Arc::clone(&slots)
            .acquire_owned()
            .await
            .map_err(|e| std::io::Error::other(format!("connection limiter closed: {e}")))?;
        let (stream, _) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(error) => {
                // The permit was acquired before accept: never retain it on an error path.
                drop(permit);
                match accept_error_action(&error) {
                    AcceptErrorAction::Skip => continue,
                    AcceptErrorAction::Backoff => {
                        eprintln!(
                            "server: accept failed ({:?}); retrying in {} s",
                            error.kind(),
                            ACCEPT_ERROR_BACKOFF.as_secs()
                        );
                        tokio::time::sleep(ACCEPT_ERROR_BACKOFF).await;
                        continue;
                    }
                }
            }
        };
        let service = TowerToHyperService::new(app.clone());
        tokio::spawn(async move {
            let _permit = permit;
            let io = TokioIo::new(stream);
            let connection = hyper::server::conn::http1::Builder::new()
                .timer(hyper_util::rt::TokioTimer::new())
                .header_read_timeout(limits.header_read_timeout)
                .serve_connection(io, service);
            // A malformed request, a deadline or a disconnected client ends only this task.
            let _ = connection.await;
        });
    }
}

/// Every route, behind the guards. Order of a request:
/// security_headers → guard_host → guard_origin → (session routes: require_session) → handler.
pub(super) fn router(state: Arc<AppState>, loopback: Arc<Loopback>) -> Router {
    let mut open = Router::new();
    for (path, content_type, body) in ASSETS {
        open = open.route(path, get(move || async move { asset(content_type, body) }));
    }
    // No session needed: the page picker, setup, unlock (and its page), and logout — which
    // changes nothing without a session and answers with a redirect either way.
    let open = open
        .route("/", get(index))
        .route(
            "/setup",
            post(setup).layer(DefaultBodyLimit::max(CONFIG_BODY_LIMIT)),
        )
        .route(
            "/unlock",
            get(unlock_page).post(unlock).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route("/logout", post(logout));
    // Every route that takes the session (D44): cookie AND page key, checked by one layer before
    // any handler (or body) — a route added here can't forget it.
    let gated = Router::new()
        .route("/api/portfolio/stored", get(portfolio_stored))
        .route("/api/config", get(get_config))
        .route(
            "/config",
            post(save_config).layer(DefaultBodyLimit::max(CONFIG_BODY_LIMIT)),
        )
        .route(
            "/api/wallet-id",
            post(wallet_id_of).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route(
            "/passphrase",
            post(change_passphrase).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route("/rescan", post(rescan_now))
        .route("/api/live", get(live_status))
        .route("/api/lightning", get(lightning_status))
        .route("/api/lightning/accounts", get(lightning_accounts))
        .route(EVENTS_PATH, get(events))
        .route("/api/activity", post(activity))
        .route("/api/history", get(history))
        .route("/api/transactions", get(transactions_page))
        .route("/api/transactions/{txid}", get(transaction_detail))
        .route("/api/privacy", get(privacy_report))
        .route("/api/privacy/history", get(coin_history))
        .route("/api/privacy/sources", get(coin_sources))
        .route("/api/receive", get(receive_address))
        .route("/api/receive/qr", get(receive_qr))
        // Labels (D34): small JSON bodies, except the import (the file itself, ≤ 10 MB).
        .route(
            "/api/labels",
            get(server::routes::labels::counts)
                .post(server::routes::labels::save)
                .layer(DefaultBodyLimit::max(
                    server::routes::labels::SMALL_BODY_LIMIT,
                )),
        )
        .route(
            "/api/labels/coins",
            get(server::routes::labels::search_coins),
        )
        .route("/api/labels/sources", get(server::routes::labels::sources))
        .route(
            "/api/labels/forget-preview",
            get(server::routes::labels::forget_preview),
        )
        .route(
            "/api/labels/export",
            post(server::routes::labels::export).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route(
            "/api/labels/import",
            post(server::routes::labels::import_preview)
                .layer(DefaultBodyLimit::max(labels::bip329::MAX_IMPORT_BYTES)),
        )
        .route(
            "/api/labels/import/confirm",
            post(server::routes::labels::import_confirm).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route(
            "/api/labels/import/cancel",
            post(server::routes::labels::import_cancel).layer(DefaultBodyLimit::max(
                server::routes::labels::SMALL_BODY_LIMIT,
            )),
        )
        .route_layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            require_session,
        ));
    open.merge(gated)
        // Layers wrap outward: the last added runs first.
        // State-changing requests must come from our own page (CSRF).
        .layer(middleware::from_fn_with_state(
            Arc::clone(&loopback),
            guard_origin,
        ))
        // D14 defense-in-depth: reject any request whose Host isn't loopback on our port, so a
        // DNS-rebinding page (Host: evil.com → 127.0.0.1) can't reach us.
        .layer(middleware::from_fn_with_state(loopback, guard_host))
        // Outermost, so even the guards' 403s carry the headers.
        .layer(middleware::from_fn(security_headers))
        .with_state(state)
}

/// Error → HTTP status + message.
pub(super) struct AppError(StatusCode, String);

impl AppError {
    /// "locked" (401): no session, as everywhere in the app.
    fn locked() -> Self {
        AppError(StatusCode::UNAUTHORIZED, "locked".into())
    }

    /// A 400 whose message is shown to the user as-is.
    fn bad(message: impl Into<String>) -> Self {
        AppError(StatusCode::BAD_REQUEST, message.into())
    }

    /// A 500 carrying the error's text.
    fn internal(e: impl std::fmt::Display) -> Self {
        AppError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
    }

    /// Map an [`AccessError`] to its status. A wrong passphrase reads as 401 here; the
    /// signed-in routes turn it into 403 themselves ([`signed_in_failure`](session::signed_in_failure)).
    fn from_access(e: AccessError) -> Self {
        match e {
            AccessError::WrongPassphrase => {
                AppError(StatusCode::UNAUTHORIZED, "wrong passphrase".into())
            }
            AccessError::Invalid(m) => AppError(StatusCode::BAD_REQUEST, m),
            AccessError::Conflict(m) => AppError(StatusCode::CONFLICT, m),
            AccessError::Unlisted(m) => AppError(StatusCode::PRECONDITION_REQUIRED, m),
            AccessError::Failed(m) => AppError(StatusCode::INTERNAL_SERVER_ERROR, m),
        }
    }
}

impl From<BadRequest> for AppError {
    fn from(BadRequest(message): BadRequest) -> Self {
        AppError(StatusCode::BAD_REQUEST, message)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, self.1).into_response()
    }
}

#[cfg(test)]
mod tests;
