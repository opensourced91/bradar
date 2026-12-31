//! The pages and static files, compiled into the binary (`include_str!`), with their headers.

use crate::server::AppState;
use crate::server::gate::{Creds, cookie_matches};
use crate::storage;
use axum::{
    extract::State,
    http::header,
    response::{Html, IntoResponse, Response},
};
use std::sync::Arc;

/// Security headers on every response. The CSP (D32): scripts and styles **only from our
/// own origin** (`/app.js`, `/app.css`, …) — no inline `<script>`, no inline event handlers, no
/// `style` attributes or `<style>` blocks, so an injected string can never run or restyle the
/// page; `fetch`/`EventSource` and images from our own origin only; no external anything. Images
/// may also be `blob:` (D51): the receive QR code is fetched with the page key and shown from an
/// object URL of our own server's answer — an SVG in an `<img>` runs no script and loads
/// nothing. `frame-ancestors`/`X-Frame-Options` stop clickjacking; `no-store` keeps balances and
/// config out of the browser's disk cache.
pub(super) const SECURITY_HEADERS: [(&str, &str); 5] = [
    ("cache-control", "no-store"),
    ("x-frame-options", "DENY"),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
    (
        "content-security-policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; \
         connect-src 'self'; img-src 'self' data: blob:; form-action 'self'; \
         frame-ancestors 'none'; base-uri 'none'",
    ),
];

/// The page's static assets (D32): JavaScript and CSS split out of the HTML so the CSP can say
/// `'self'` instead of `'unsafe-inline'`, and the tab's SVG icon. Compiled into the binary
/// (`include_str!`), served same-origin with their exact `Content-Type` (and `nosniff`). Public:
/// no session needed — they hold no data — but the Host/Origin guards and every security header
/// apply as to any response.
pub(super) const ASSETS: [(&str, &str, &str); 6] = [
    ("/app.js", JS, APP_JS),
    ("/app.css", CSS, include_str!("../web/app.css")),
    ("/setup.js", JS, include_str!("../web/setup.js")),
    ("/unlock.js", JS, include_str!("../web/unlock.js")),
    ("/auth.css", CSS, include_str!("../web/auth.css")),
    ("/icon.svg", SVG, include_str!("../web/icon.svg")),
];

/// The dashboard's script, `/app.js` (D56): assembled at compile time from its parts in
/// `src/web/app/`, in the order `src/web/app/parts.txt` lists them, so the browser gets one file
/// and one IIFE — it opens in `head.js` and closes in `wire.js`. A part is not a script on its
/// own: it uses names from the parts before it.
pub(super) const APP_JS: &str = concat!(
    include_str!("../web/app/head.js"),
    include_str!("../web/app/format.js"),
    include_str!("../web/app/router.js"),
    include_str!("../web/app/overview.js"),
    include_str!("../web/app/activity.js"),
    include_str!("../web/app/coins.js"),
    include_str!("../web/app/privacy-tab.js"),
    include_str!("../web/app/coin-history.js"),
    include_str!("../web/app/receive.js"),
    include_str!("../web/app/labels.js"),
    include_str!("../web/app/lightning.js"),
    include_str!("../web/app/settings.js"),
    include_str!("../web/app/live.js"),
    include_str!("../web/app/wire.js"),
);

/// `Content-Type` of the JavaScript assets.
const JS: &str = "text/javascript; charset=utf-8";

/// `Content-Type` of the stylesheets.
const CSS: &str = "text/css; charset=utf-8";

/// `Content-Type` of the SVG assets: the receive QR code and the tab icon.
pub(super) const SVG: &str = "image/svg+xml";

/// One static asset ([`ASSETS`]) with its `Content-Type`.
pub(super) fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, content_type)], body).into_response()
}

/// Route on state: unlocked → dashboard; vault exists but locked → unlock; no vault → setup.
pub(super) async fn index(State(state): State<Arc<AppState>>, creds: Creds) -> Html<&'static str> {
    // A page navigation can't carry the page key, so the cookie alone picks the page here: the
    // dashboard is static HTML, and every request it makes needs the key too (D44).
    if cookie_matches(&state, &creds) {
        Html(include_str!("../web/index.html"))
    } else if storage::vault::exists(&state.paths.vault) {
        Html(include_str!("../web/unlock.html"))
    } else {
        Html(include_str!("../web/setup.html"))
    }
}

/// `GET /unlock`: the unlock page whenever a vault exists, even while a session is open — where
/// the dashboard goes when it holds no page key (D44: a valid cookie alone would serve it the
/// dashboard again at `/`). No vault → the setup page.
pub(super) async fn unlock_page(State(state): State<Arc<AppState>>) -> Html<&'static str> {
    if storage::vault::exists(&state.paths.vault) {
        Html(include_str!("../web/unlock.html"))
    } else {
        Html(include_str!("../web/setup.html"))
    }
}
