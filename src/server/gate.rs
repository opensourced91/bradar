//! The guards: loopback `Host` (D14), `Origin`, security headers, and the session gate
//! (cookie + page key, D44) with the tokens it checks.

use crate::BIND_IP;
use crate::server::assets::SECURITY_HEADERS;
use crate::server::session::{Moment, auto_lock_tick};
use crate::server::{AppError, AppState, Unlocked};
use crate::util::locked;
use crate::wallet::config::Config;
use crate::{chain, lightning};
use axum::{
    extract::{FromRequestParts, MatchedPath, Query, Request, State},
    http::{HeaderValue, Method, StatusCode, header, request::Parts},
    middleware::Next,
    response::{IntoResponse, Response},
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::AtomicUsize;
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
use tokio::sync::watch;

/// Hostnames a browser may legitimately use to reach the loopback server.
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

/// The loopback endpoint we are bound to, and what a request must name to reach it: the exact
/// `Host` values and `Origin`s, all built once from the ACTUAL port — nothing hard-coded, so
/// changing the port can't silently break (or loosen) the guards. Shared with the guard
/// middlewares as their state.
pub(crate) struct Loopback {
    /// The bound port.
    port: u16,
    /// `Host` header values that name us: `{loopback host}:{port}`.
    hosts: Vec<String>,
    /// `Origin` values of our own pages: `http://{loopback host}:{port}`.
    pub(super) origins: Vec<String>,
}

impl Loopback {
    /// Build the allowlists for `port`. Browsers leave HTTP's default port 80 out of both the
    /// `Host` header and the `Origin`, so for port 80 the bare host forms are what they send.
    pub(crate) fn new(port: u16) -> Self {
        let mut hosts = Vec::new();
        let mut origins = Vec::new();
        for host in LOOPBACK_HOSTS {
            hosts.push(format!("{host}:{port}"));
            if port == 80 {
                hosts.push(host.to_string());
                origins.push(format!("http://{host}")); // the URL standard drops the default port
            } else {
                origins.push(format!("http://{host}:{port}"));
            }
        }
        Loopback {
            port,
            hosts,
            origins,
        }
    }

    /// The socket address to bind: `127.0.0.1:{port}`, never another interface.
    pub(crate) fn bind_addr(&self) -> SocketAddr {
        SocketAddr::from((BIND_IP, self.port))
    }

    /// The dashboard's URL, as printed at startup (the first allowed origin: `127.0.0.1`).
    pub(crate) fn url(&self) -> &str {
        &self.origins[0]
    }

    /// Does this `Host` header name us — a loopback hostname AND our port? Exact match against
    /// [`Loopback::hosts`]: a missing port (except for 80, see [`Loopback::new`]), another port,
    /// or any other name is refused; so is a missing header.
    pub(super) fn host_allowed(&self, host: Option<&str>) -> bool {
        host.is_some_and(|h| self.hosts.iter().any(|ok| ok == h))
    }

    /// Is `origin` exactly one of our own [`Loopback::origins`]? Exact match: no prefix or
    /// suffix tricks (`http://127.0.0.1:3000.evil.com`), no other port, no `https`, no `null`.
    pub(super) fn origin_allowed(&self, origin: Option<&str>) -> bool {
        origin.is_some_and(|o| self.origins.iter().any(|ok| ok == o))
    }
}

/// 403 body of the CSRF guard ([`guard_origin`]). The page compares a 403's body with this exact
/// text (`app.js` `ORIGIN_REFUSED`): a wrong passphrase inside a session is a 403 too, and the
/// page must never call a blocked request a wrong passphrase.
pub(super) const ORIGIN_REFUSED: &str = "forbidden: request origin not allowed";

/// Reject requests whose `Host` header isn't a loopback name on our port. Binding to 127.0.0.1
/// stops other machines, but not a DNS-rebinding page in the user's own browser — the browser
/// still sends the attacker's hostname in `Host`, which it can't forge to a loopback name. The
/// port must match too ([`Loopback::host_allowed`]): fail closed on anything unexpected. A
/// missing Host (HTTP/1.0-style) is rejected too: our own browser always sends one.
pub(super) async fn guard_host(
    State(loopback): State<Arc<Loopback>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok());
    if loopback.host_allowed(host) {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::FORBIDDEN)
    }
}

/// CSRF guard: every request that can change state (anything but GET/HEAD) must carry an
/// `Origin` header naming our own loopback origin. Browsers set `Origin` themselves and a page
/// can't forge it, so a malicious site's form or `fetch` aimed at us is refused with 403 — on top
/// of the `SameSite=Strict` cookie, and also covering the session-less routes (`/setup`,
/// `/unlock`). A missing Origin is refused too: our own pages always send one.
pub(super) async fn guard_origin(
    State(loopback): State<Arc<Loopback>>,
    req: Request,
    next: Next,
) -> Response {
    let read_only = matches!(*req.method(), Method::GET | Method::HEAD);
    let origin = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok());
    if read_only || loopback.origin_allowed(origin) {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, ORIGIN_REFUSED).into_response()
    }
}

/// Add [`SECURITY_HEADERS`] to every response.
pub(super) async fn security_headers(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    for (name, value) in SECURITY_HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    res
}

/// The name of the session cookie for `port` (D44): `bt_session_<port>`. Cookies are not
/// isolated by port, so a per-port, app-specific name keeps another local app's `session`
/// cookie (Flask's default name) — or a second B-Radar on another port — from overwriting
/// ours.
pub(crate) fn cookie_name(port: u16) -> String {
    format!("bt_session_{port}")
}

/// The request header carrying the page key (D44).
const KEY_HEADER: &str = "x-bt-key";

/// The one route that takes the page key from its query (`?k=`) instead: `EventSource` can't
/// send headers.
pub(super) const EVENTS_PATH: &str = "/api/events";

/// What a request presents as its session (D44): the session cookie's token and the page key.
/// A session needs BOTH. The browser sends the cookie to every port of 127.0.0.1, so any other
/// local web server the user opens gets it; the page key lives only in this origin's
/// `localStorage` (scheme + host + **port**) and travels in the [`KEY_HEADER`] header, which a
/// browser never adds by itself. An extractor that never fails: an absent credential is `None`,
/// and the check is [`Creds::matches`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Creds {
    pub(super) token: Option<String>,
    pub(super) key: Option<String>,
}

impl Creds {
    /// Read both credentials from a request's head: the cookie named `cookie_name`, and the
    /// key from [`KEY_HEADER`] — or, on [`EVENTS_PATH`] only, from the `k` query parameter.
    fn from_parts(parts: &Parts, cookie_name: &str) -> Self {
        let jar = CookieJar::from_headers(&parts.headers);
        let token = jar.get(cookie_name).map(|c| c.value().to_string());
        let header = parts
            .headers
            .get(KEY_HEADER)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string);
        let key = header.or_else(|| {
            if parts.uri.path() != EVENTS_PATH {
                return None;
            }
            Query::<EventsKey>::try_from_uri(&parts.uri)
                .ok()
                .map(|Query(q)| q.k)
        });
        Creds { token, key }
    }

    /// Do both credentials belong to the session `u`? Each compared in constant time, and both
    /// always compared (`&`, not `&&`), so the timing doesn't tell which one was wrong.
    pub(super) fn matches(&self, u: &Unlocked) -> bool {
        match (&self.token, &self.key) {
            (Some(token), Some(key)) => token_eq(token, &u.token) & token_eq(key, &u.page_key),
            _ => false,
        }
    }
}

/// `?k=` of [`EVENTS_PATH`].
#[derive(Deserialize)]
struct EventsKey {
    k: String,
}

impl FromRequestParts<Arc<AppState>> for Creds {
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &Arc<AppState>,
    ) -> Result<Self, Self::Rejection> {
        Ok(Creds::from_parts(parts, &state.cookie_name))
    }
}

/// `POST /setup`'s and `POST /unlock`'s answer (D44): the page key of the new session. The page
/// keeps it in `localStorage` and sends it with every request; it is never in a cookie.
#[derive(Serialize)]
pub(super) struct SessionKey {
    pub(super) key: String,
}

/// Return the unlocked config and its revision IF the request presents this session's cookie
/// AND page key.
pub(super) fn session_config_revision(
    state: &AppState,
    creds: &Creds,
) -> Option<(Arc<Config>, u64)> {
    let guard = locked(&state.unlocked);
    let u = guard.as_ref()?;
    creds
        .matches(u)
        .then(|| (u.config.clone(), u.config_revision))
}

/// Return the unlocked config IF the request presents this session's cookie AND page key.
pub(super) fn session_config(state: &AppState, creds: &Creds) -> Option<Arc<Config>> {
    session_config_revision(state, creds).map(|(config, _)| config)
}

/// Config + DB handle + revision IF the request holds a valid session (cookie AND page key).
pub(super) fn session_full_revision(
    state: &AppState,
    creds: &Creds,
) -> Option<(Arc<Config>, Arc<Mutex<Connection>>, u64)> {
    let guard = locked(&state.unlocked);
    let u = guard.as_ref()?;
    creds
        .matches(u)
        .then(|| (u.config.clone(), u.db.clone(), u.config_revision))
}

/// Config + DB handle IF the request holds a valid session (cookie AND page key).
pub(super) fn session_full(
    state: &AppState,
    creds: &Creds,
) -> Option<(Arc<Config>, Arc<Mutex<Connection>>)> {
    session_full_revision(state, creds).map(|(config, db, _)| (config, db))
}

/// Does the cookie alone match the session? Only for `GET /`, which picks which static page to
/// serve: a navigation can't carry the page key.
pub(super) fn cookie_matches(state: &AppState, creds: &Creds) -> bool {
    let guard = locked(&state.unlocked);
    match (guard.as_ref(), &creds.token) {
        (Some(u), Some(token)) => token_eq(token, &u.token),
        _ => false,
    }
}

/// Every session route sits behind this layer (D44): a request without this session's cookie
/// AND page key is answered 401 here — before its handler runs, so before a large body (a 10 MB
/// import, a config) is read into memory. The handlers check again when they take the session,
/// since it may have ended in between.
///
/// First, one [`auto_lock_tick`] at the present [`Moment`] locks a session already past its
/// idle limit, through the same Lock path as the auto-lock task — so the first request after a
/// sleep cannot renew it.
///
/// Each refusal is one line on stderr (D51) — the route's pattern only, never its query or a
/// path value (no txid, wallet or key): a page left open after Lock says it once or twice; a
/// page that reaches a gated route without the header (an `<img src>`) shows up at once, and
/// the screenshot run fails on any such line.
pub(super) async fn require_session(
    State(state): State<Arc<AppState>>,
    creds: Creds,
    req: Request,
    next: Next,
) -> Response {
    auto_lock_tick(&state, Moment::now()).await;
    if session_config(&state, &creds).is_some() {
        next.run(req).await
    } else {
        let route = req
            .extensions()
            .get::<MatchedPath>()
            .map(MatchedPath::as_str);
        eprintln!("{}", refusal_line(req.method(), route));
        AppError::locked().into_response()
    }
}

/// The stderr line of a request [`require_session`] refused: method and route pattern.
pub(super) fn refusal_line(method: &Method, route: Option<&str>) -> String {
    format!(
        "session: refused {method} {} (401: no session, or not both its cookie and page key)",
        route.unwrap_or("?")
    )
}

/// Store the decrypted config in memory, start the live engine (D27) and the Lightning task if a
/// node is configured (D45), mint a session token and
/// a page key (D44), set the cookie; hand back the jar and the page key. A session that was
/// still open (a second unlock) is replaced: its event streams get `locked` (D30) and its engine
/// is signalled to stop as its handle drops.
pub(super) fn open_session(
    state: &AppState,
    config: Config,
    db: Connection,
    jar: CookieJar,
) -> (CookieJar, String) {
    let token = new_token();
    let page_key = new_token();
    let config = Arc::new(config);
    let db = Arc::new(Mutex::new(db));
    let engine = chain::live::Engine::start(Arc::clone(&config), Arc::clone(&db));
    let lightning = lightning::Lightning::start(&config, Arc::clone(&db));
    *locked(&state.unlocked) = Some(Unlocked {
        alive: watch::channel(()).0,
        streams: Arc::new(AtomicUsize::new(0)),
        config,
        config_revision: 0,
        db,
        token: token.clone(),
        page_key: page_key.clone(),
        engine: Some(engine),
        lightning,
        pending_import: None,
    });
    let mut cookie = Cookie::new(state.cookie_name.clone(), token);
    cookie.set_http_only(true);
    cookie.set_same_site(SameSite::Strict);
    cookie.set_path("/");
    (jar.add(cookie), page_key)
}

/// A fresh 32-byte random session token, hex-encoded (64 chars).
pub(super) fn new_token() -> String {
    (0..32)
        .map(|_| format!("{:02x}", rand::random::<u8>()))
        .collect()
}

/// Compare a session token in CONSTANT TIME. Plain `==` on `&str` short-circuits at the first
/// differing byte, so response timing leaks a prefix-match length — enough to reconstruct the token
/// byte by byte. `ct_eq` always inspects every byte and folds the result into a branch-free
/// `Choice`. Tokens are fixed-length 64-char hex, so comparing their bytes directly is sound (the
/// only length that reaches here is the real one). Defense-in-depth given D14 loopback-only.
pub(super) fn token_eq(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}
