//! The guards: `Host`, `Origin`, the session cookie and page key on every gated route, the refusal log line.

use super::*;

// Constant-time token compare. We can't observe timing in a unit test, but we can
// pin the correctness contract: equal tokens match, and differences (same length or not) don't.
#[test]
fn token_eq_matches_only_equal() {
    assert!(token_eq("abc", "abc"));
    assert!(!token_eq("abc", "abd")); // same length, one byte differs
    assert!(!token_eq("abc", "abcd")); // different length
    assert!(!token_eq("", "x"));
}

// Only our exact loopback origins pass — built from the port we are given.
#[test]
fn origin_allowlist_is_exact_and_follows_the_port() {
    let lb = Loopback::new(3000);
    assert!(lb.origin_allowed(Some("http://127.0.0.1:3000")));
    assert!(lb.origin_allowed(Some("http://localhost:3000")));
    assert!(lb.origin_allowed(Some("http://[::1]:3000")));
    for bad in [
        "http://evil.com",
        "http://127.0.0.1:3001",
        "https://127.0.0.1:3000",
        "http://127.0.0.1:3000.evil.com",
        "http://127.0.0.1",
        "null",
        "",
    ] {
        assert!(!lb.origin_allowed(Some(bad)), "{bad}");
    }
    assert!(!lb.origin_allowed(None));

    let other = Loopback::new(3999);
    assert_eq!(
        other.origins,
        vec![
            "http://127.0.0.1:3999",
            "http://localhost:3999",
            "http://[::1]:3999"
        ]
    );
    assert!(!other.origin_allowed(Some("http://127.0.0.1:3000"))); // the default is not special
    assert_eq!(other.url(), "http://127.0.0.1:3999");
    assert_eq!(other.bind_addr().to_string(), "127.0.0.1:3999");
}

// D14: the Host must be a loopback name AND carry our port; anything else is refused.
#[test]
fn host_guard_needs_a_loopback_name_and_our_port() {
    let lb = Loopback::new(3999);
    for ok in ["127.0.0.1:3999", "localhost:3999", "[::1]:3999"] {
        assert!(lb.host_allowed(Some(ok)), "{ok}");
    }
    for bad in [
        "127.0.0.1",       // missing port
        "localhost",       // missing port
        "[::1]",           // missing port
        "::1",             // bare IPv6, no brackets
        "127.0.0.1:3000",  // wrong port (the default)
        "127.0.0.1:39990", // wrong port (prefix of ours)
        "127.0.0.1:03999", // not the canonical form
        "127.0.0.1:",      // empty port
        "evil.com:3999",   // DNS rebinding
        "127.0.0.1.evil.com:3999",
        "LOCALHOST:3999",
        "",
    ] {
        assert!(!lb.host_allowed(Some(bad)), "{bad}");
    }
    assert!(!lb.host_allowed(None)); // no Host header at all
}

// Port 80: browsers omit the default port in Host and Origin, so the bare forms are ours.
#[test]
fn port_80_accepts_what_browsers_send() {
    let lb = Loopback::new(80);
    assert!(lb.host_allowed(Some("127.0.0.1")));
    assert!(lb.host_allowed(Some("127.0.0.1:80")));
    assert!(!lb.host_allowed(Some("127.0.0.1:8080")));
    assert!(lb.origin_allowed(Some("http://localhost")));
    assert!(!lb.origin_allowed(Some("http://localhost:3000")));
    assert_eq!(lb.url(), "http://127.0.0.1");
}

// The page tells a blocked request from a wrong passphrase (both 403) by the guard's exact
// text: the two must stay the same.
#[test]
fn the_page_knows_the_csrf_guards_403_text() {
    let app_js = APP_JS;
    assert!(
        app_js.contains(&format!("const ORIGIN_REFUSED = \"{ORIGIN_REFUSED}\";")),
        "app.js ORIGIN_REFUSED must equal server/gate.rs ORIGIN_REFUSED"
    );
    assert_ne!(ORIGIN_REFUSED, "wrong passphrase");
}

// ---- POST /api/wallet-id: the page asks before warning that a wallet will be forgotten ----

#[tokio::test]
async fn removed_routes_are_404_and_the_new_ones_are_guarded() {
    let path = TempPath::db("main_router");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let session_hdr = session_headers(&state, &jar);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let origin = format!("http://{host}");
    let req = |method: &str, path: &str, extra: &str| {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Content-Length: 0\r\n\
             Connection: close\r\n\r\n"
        )
    };
    let with_origin = format!("Origin: {origin}\r\n");
    let with_cookie = session_hdr.clone();
    let both = format!("{with_origin}{with_cookie}");
    for (method, path) in [("GET", "/api/portfolio"), ("POST", "/sync")] {
        let r = http(addr, &req(method, path, &both), "\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 404"), "{method} {path}: {r}");
    }
    // POST /rescan: Origin-guarded (403 without), session-gated (401 without a cookie).
    let r = http(addr, &req("POST", "/rescan", &with_cookie), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 403"), "{r}");
    let r = http(addr, &req("POST", "/rescan", &with_origin), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let r = http(addr, &req("POST", "/rescan", &both), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 202"), "{r}");
    // The stream over real HTTP: 401 without the cookie; with it, an event stream whose
    // first event arrives at once — under the unchanged CSP.
    let r = http(addr, &req("GET", "/api/events", ""), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let r = http(
        addr,
        &req("GET", "/api/events", &with_cookie),
        "event: state",
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains("content-type: text/event-stream"), "{r}");
    assert!(r.contains(SECURITY_HEADERS[4].1), "{r}");
    assert!(
        r.contains("event: state\n") && r.contains("retry: 3000"),
        "{r}"
    );
    lock_session(&state).await;
}

// ---- labels (D34) ----

// D44: every session route needs the cookie AND the page key — over real HTTP, for
// each route of GATED_ROUTES: the cookie alone (what another local server would get), the
// key alone, or this session's cookie with the key of a previous session → 401; both →
// anything but 401.
#[tokio::test]
async fn every_session_route_needs_the_cookie_and_the_page_key() {
    let path = TempPath::db("main_gate_table");
    let (state, old) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let db = storage::store::open(&path, &storage::db_key::DbKey::test()).unwrap();
    let jar = test_session(&state, demo_config("127.0.0.1:9".into()), db);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let name = &state.cookie_name;
    let token = jar.token.clone().unwrap();
    let key = jar.key.clone().unwrap();
    let cookie_only = format!("Cookie: {name}={token}\r\n");
    let key_only = format!("X-BT-Key: {key}\r\n");
    let stale_key = format!("{cookie_only}X-BT-Key: {}\r\n", old.key.clone().unwrap());
    let both = session_headers(&state, &jar);
    // D51: the QR code is an image the page used to load with <img src> (cookie only).
    assert!(GATED_ROUTES.contains(&("GET", "/api/receive/qr")));
    for (method, route) in GATED_ROUTES {
        let request = |extra: &str| {
            format!(
                "{method} {route} HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
                 {extra}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
        };
        for (what, extra) in [
            ("nothing", ""),
            ("the cookie alone", cookie_only.as_str()),
            ("the key alone", key_only.as_str()),
            ("a previous session's key", stale_key.as_str()),
        ] {
            let r = http(addr, &request(extra), "\r\n\r\n").await;
            assert!(
                r.starts_with("HTTP/1.1 401"),
                "{method} {route} with {what}: {r}"
            );
        }
        let r = http(addr, &request(&both), "\r\n\r\n").await;
        assert!(
            r.starts_with("HTTP/1.1 ") && !r.starts_with("HTTP/1.1 401"),
            "{method} {route} with both: {r}"
        );
    }
    lock_session(&state).await;
}

// ---------- D51: the page reaches a gated route only through api() ----------

// A refused request's log line names the route's pattern — never a path value or a query.
#[test]
fn a_refusal_is_logged_by_its_route_pattern() {
    let line = refusal_line(&Method::GET, Some("/api/transactions/{txid}"));
    assert!(line.starts_with("session: refused GET /api/transactions/{txid} (401"));
    assert!(refusal_line(&Method::POST, None).contains("refused POST ?"));
}

// D44: EventSource can't send headers, so the stream takes the key as `?k=` — that
// route only; without it (the cookie alone) → 401. Elsewhere `k` is ignored.
#[tokio::test]
async fn the_event_stream_takes_the_key_from_its_query() {
    let path = TempPath::db("main_gate_events");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let cookie = format!(
        "Cookie: {}={}\r\n",
        state.cookie_name,
        jar.token.as_deref().unwrap()
    );
    let key = jar.key.clone().unwrap();
    let get = |path: &str| {
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{cookie}Connection: close\r\n\r\n")
    };
    let r = http(addr, &get("/api/events"), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let wrong = format!("/api/events?k={}", "0".repeat(64));
    let r = http(addr, &get(&wrong), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let r = http(addr, &get(&format!("/api/events?k={key}")), "event: state").await;
    assert!(
        r.starts_with("HTTP/1.1 200") && r.contains("event: state"),
        "{r}"
    );
    let r = http(addr, &get(&format!("/api/live?k={key}")), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    lock_session(&state).await;
}

// D44: a session-less request is refused before its body is read — a 64 MB import
// without a session gets its 401 at once: only the head is sent here, so a server that
// read the body first would wait for it.
#[tokio::test]
async fn a_session_less_large_body_is_refused_before_it_is_read() {
    let path = TempPath::db("main_gate_body");
    let (state, _jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let len = labels::bip329::MAX_IMPORT_BYTES;
    let head = format!(
        "POST /api/labels/import HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Cookie: {}={}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n",
        state.cookie_name,
        "0".repeat(64)
    );
    let started = Instant::now();
    let r = http(addr, &head, "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    lock_session(&state).await;
}

fn short_http_limits() -> HttpLimits {
    HttpLimits {
        max_connections: 4,
        header_read_timeout: Duration::from_millis(75),
        body_idle_timeout: Duration::from_millis(75),
    }
}

async fn serve_limited(state: Arc<AppState>, limits: HttpLimits) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = router(state, Arc::new(Loopback::new(addr.port())));
    tokio::spawn(async move { server::serve_with_limits(listener, app, limits).await });
    addr
}

/// Read at most 16 KiB while waiting for the server to close or reset the connection.
async fn ends_within(stream: &mut tokio::net::TcpStream, wait: Duration) -> bool {
    use tokio::io::AsyncReadExt;

    tokio::time::timeout(wait, async {
        let mut total = 0;
        let mut buf = [0; 1024];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return true,
                Ok(n) => {
                    total += n;
                    if total > 16 * 1024 {
                        return false;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or(false)
}

// R-08: a client that never finishes its headers cannot retain a connection slot forever.
#[tokio::test]
async fn slow_header_connections_are_closed() {
    let state = Arc::new(test_state());
    let addr = serve_limited(state, short_http_limits()).await;
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut stream, b"GET / HTTP/1.1\r\nHost: 127.0.0.1")
        .await
        .unwrap();
    assert!(
        ends_within(&mut stream, Duration::from_secs(1)).await,
        "the slow-header connection stayed open"
    );
}

// R-08: the idle deadline applies while a handler is reading a body, not just to its headers.
#[tokio::test]
async fn idle_request_bodies_are_closed() {
    let state = Arc::new(test_state());
    let addr = serve_limited(Arc::clone(&state), short_http_limits()).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    let request = format!(
        "POST /unlock HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: 100\r\n\
         Connection: close\r\n\r\npassphrase="
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
        .await
        .unwrap();
    assert!(
        ends_within(&mut stream, Duration::from_secs(1)).await,
        "the idle-body connection stayed open"
    );
}

// R-08: a keep-alive connection occupies one bounded slot until it closes.
#[tokio::test]
async fn connection_limit_queues_a_new_connection() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let state = Arc::new(test_state());
    let limits = HttpLimits {
        max_connections: 1,
        header_read_timeout: Duration::from_secs(10),
        body_idle_timeout: Duration::from_secs(10),
    };
    let addr = serve_limited(state, limits).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let request = format!("GET / HTTP/1.1\r\nHost: {host}\r\n\r\n");
    let mut first = tokio::net::TcpStream::connect(addr).await.unwrap();
    first.write_all(request.as_bytes()).await.unwrap();
    let mut buf = [0; 1024];
    let n = tokio::time::timeout(Duration::from_secs(1), first.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert!(n > 0, "the first connection was not served");

    let mut second = tokio::net::TcpStream::connect(addr).await.unwrap();
    second.write_all(request.as_bytes()).await.unwrap();
    let early = tokio::time::timeout(Duration::from_millis(150), second.read(&mut buf)).await;
    assert!(
        early.is_err(),
        "a second connection was served above the limit: {early:?}"
    );
    drop(first);
    let answered = tokio::time::timeout(Duration::from_secs(1), second.read(&mut buf)).await;
    assert!(
        matches!(answered, Ok(Ok(n)) if n > 0),
        "the queued connection was not served after a slot freed: {answered:?}"
    );
}

// R-08: the request-body deadline does not impose a lifetime on the event stream.
#[tokio::test]
async fn event_stream_outlives_the_request_body_deadline() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let path = TempPath::db("main_http_sse_timeout");
    let state = Arc::new(AppState {
        sse: sse_timing(20, 150),
        ..test_state()
    });
    let db = storage::store::open(&path, &storage::db_key::DbKey::test()).unwrap();
    let jar = test_session(&state, demo_config("127.0.0.1:9".into()), db);
    let addr = serve_limited(Arc::clone(&state), short_http_limits()).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let key = jar.key.as_deref().unwrap();
    let request = format!(
        "GET /api/events?k={key} HTTP/1.1\r\nHost: {host}\r\nCookie: {}={}\r\n\r\n",
        state.cookie_name,
        jar.token.as_deref().unwrap()
    );
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut received = Vec::new();
    let heartbeat = tokio::time::timeout(Duration::from_secs(1), async {
        let mut buf = [0; 1024];
        loop {
            match stream.read(&mut buf).await {
                Ok(0) | Err(_) => return false,
                Ok(n) => {
                    received.extend_from_slice(&buf[..n]);
                    if received.len() > 64 * 1024 {
                        return false;
                    }
                    if String::from_utf8_lossy(&received).contains(": heartbeat") {
                        return true;
                    }
                }
            }
        }
    })
    .await
    .unwrap_or(false);
    assert!(heartbeat, "the event stream ended before its heartbeat");
    lock_session(&state).await;
}

// Review item 1: an aborted client is skipped, and every other accept error backs off rather
// than returning from `serve` and letting `main` exit.
#[test]
fn accept_errors_skip_clients_and_back_off_other_failures() {
    for kind in [
        std::io::ErrorKind::ConnectionRefused,
        std::io::ErrorKind::ConnectionAborted,
        std::io::ErrorKind::ConnectionReset,
    ] {
        let error = std::io::Error::new(kind, "test accept error");
        assert!(
            matches!(accept_error_action(&error), AcceptErrorAction::Skip),
            "{kind:?}"
        );
    }
    for kind in [
        std::io::ErrorKind::Interrupted,
        std::io::ErrorKind::WouldBlock,
        std::io::ErrorKind::Other,
    ] {
        let error = std::io::Error::new(kind, "test accept error");
        assert!(
            matches!(accept_error_action(&error), AcceptErrorAction::Backoff),
            "{kind:?}"
        );
    }
}
