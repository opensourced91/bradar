//! The served files: their types and CSP, nothing external or inline, and the pages reaching gated routes only through `api()`.

use super::*;

// D32: the static assets — public, exact Content-Type, every security header (the new CSP
// with no 'unsafe-inline'), still behind the Host guard; the QR route is gated.
#[tokio::test]
async fn assets_are_served_with_their_type_and_the_strict_csp() {
    let path = TempPath::db("main_assets");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let session_hdr = session_headers(&state, &jar);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let get = |path: &str, host: &str, extra: &str| {
        format!("GET {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Connection: close\r\n\r\n")
    };
    let csp = SECURITY_HEADERS[4].1;
    assert!(csp.contains("script-src 'self';") && csp.contains("style-src 'self';"));
    assert!(!csp.contains("unsafe-inline"));
    // Pinned whole (D51: `blob:` in img-src only, for the QR code's object URL): any other
    // change to the policy is a decision, not a side effect.
    assert_eq!(
        csp,
        "default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; \
         img-src 'self' data: blob:; form-action 'self'; frame-ancestors 'none'; \
         base-uri 'none'"
    );
    for (path, content_type, body) in ASSETS {
        let r = http(addr, &get(path, &host, ""), "\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 200"), "{path}: {r}");
        assert!(
            r.contains(&format!("content-type: {content_type}")),
            "{path}: {r}"
        );
        for (name, value) in SECURITY_HEADERS {
            assert!(
                r.contains(&format!("{name}: {value}")),
                "{path} lacks {name}"
            );
        }
        assert!(!body.is_empty(), "{path}");
        let r = http(addr, &get(path, "evil.com", ""), "\r\n\r\n").await;
        assert!(r.starts_with("HTTP/1.1 403"), "{path}: {r}");
    }
    // The pages under the strict CSP: no inline script, handler, style or external URL.
    for page in [
        include_str!("../../web/index.html"),
        include_str!("../../web/setup.html"),
        include_str!("../../web/unlock.html"),
    ] {
        assert_no_inline_code(page);
    }
    for (path, _, body) in ASSETS {
        assert_loads_nothing_external(path, body);
    }
    let qr = "/api/receive/qr?wallet=x";
    let r = http(addr, &get(qr, &host, ""), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    let seg_id = wallet::config::wallet_id(&fake::segwit_descriptor()).unwrap();
    let qr = format!("/api/receive/qr?wallet={seg_id}");
    // D51: what an `<img src>` sends — this session's cookie, no page key — is refused.
    let cookie_only = format!(
        "Cookie: {}={}\r\n",
        state.cookie_name,
        jar.token.as_deref().unwrap()
    );
    let r = http(addr, &get(&qr, &host, &cookie_only), "\r\n\r\n").await;
    assert!(
        r.starts_with("HTTP/1.1 401"),
        "an image request (cookie only): {r}"
    );
    let r = http(addr, &get(&qr, &host, &session_hdr), "</svg>").await;
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(r.contains("content-type: image/svg+xml") && r.contains("cache-control: no-store"));
    assert!(r.contains(csp), "{r}");
    lock_session(&state).await;
}

/// An asset loads nothing from elsewhere: no absolute URL in a `src`/`href`/`url()`/`fetch`/
/// `EventSource`/`@import`, and no inline `style` attribute in the markup it generates.
fn assert_loads_nothing_external(path: &str, body: &str) {
    let lower = body.to_ascii_lowercase();
    for bad in [
        "src=\"http",
        "href=\"http",
        "url(http",
        "url(\"http",
        "url('http",
        "@import",
        "fetch(\"http",
        "fetch(`http",
        "eventsource(\"http",
        "//cdn",
        " style=\"",
        " style='",
        "setattribute(\"style",
        "onclick=",
        "onchange=",
        "javascript:",
    ] {
        assert!(!lower.contains(bad), "{path} contains {bad:?}");
    }
}

/// A served HTML page holds no inline code or style: no `<script>` with a body, no `on…=`
/// handler, no `style` attribute or block, no `javascript:` URL, no external URL.
fn assert_no_inline_code(page: &str) {
    let lower = page.to_ascii_lowercase();
    for script in lower.split("<script").skip(1) {
        let (tag, rest) = script.split_once('>').unwrap();
        assert!(tag.contains("src=\"/"), "an inline script: <script{tag}>");
        assert!(rest.starts_with("</script>"), "a script with a body");
    }
    for bad in [
        " onclick=",
        " onchange=",
        " onsubmit=",
        " oninput=",
        " onload=",
        " style=",
        "<style",
        "javascript:",
        "http://",
        "https://",
    ] {
        assert!(!lower.contains(bad), "found {bad:?}");
    }
}

/// Every page names the tab icon once, and the path it names is a served asset with the SVG
/// type: the icon loads while locked and says nothing about wallets or state.
#[test]
fn pages_link_the_icon_asset_once() {
    for (name, page) in [
        ("index.html", include_str!("../../web/index.html")),
        ("setup.html", include_str!("../../web/setup.html")),
        ("unlock.html", include_str!("../../web/unlock.html")),
    ] {
        let mut icons = Vec::new();
        for tag in page.split("<link").skip(1) {
            let tag = &tag[..tag.find('>').expect("a closed <link> tag")];
            let (mut rel, mut href, mut link_type) = (None, None, None);
            for attr in tag.split_whitespace() {
                let Some((key, value)) = attr.split_once("=\"") else {
                    continue;
                };
                let value = value.trim_end_matches('"');
                match key {
                    "rel" => rel = Some(value),
                    "href" => href = Some(value),
                    "type" => link_type = Some(value),
                    _ => {}
                }
            }
            if rel == Some("icon") {
                icons.push((href.expect("href on the icon link"), link_type));
            }
        }
        assert_eq!(icons.len(), 1, "{name}: one <link rel=\"icon\">");
        let (href, link_type) = icons[0];
        assert_eq!(
            link_type,
            Some(SVG),
            "{name}: the icon link names the SVG type"
        );
        let asset = ASSETS
            .iter()
            .find(|(path, _, _)| *path == href)
            .unwrap_or_else(|| panic!("{name}: {href} is not served in ASSETS"));
        assert_eq!(asset.1, SVG, "{name}: {href} is served as SVG");
    }
}

/// The page sources the static check reads: everything the browser runs or renders. The
/// dashboard's script is read as its parts ([`app_parts`]), so a finding names the part and
/// its line.
const PAGE_SOURCES: [(&str, &str); 7] = [
    ("src/web/unlock.js", include_str!("../../web/unlock.js")),
    ("src/web/setup.js", include_str!("../../web/setup.js")),
    ("src/web/index.html", include_str!("../../web/index.html")),
    ("src/web/unlock.html", include_str!("../../web/unlock.html")),
    ("src/web/setup.html", include_str!("../../web/setup.html")),
    ("src/web/app.css", include_str!("../../web/app.css")),
    ("src/web/auth.css", include_str!("../../web/auth.css")),
];

/// The parts of `/app.js` (D56), in the order `src/web/app/parts.txt` lists them: each part's
/// path and its text, read from disk.
fn app_parts() -> Vec<(String, String)> {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web/app");
    let list = std::fs::read_to_string(dir.join("parts.txt")).expect("src/web/app/parts.txt");
    list.lines()
        .map(|name| {
            let text = std::fs::read_to_string(dir.join(name)).expect("a part of app.js");
            (format!("src/web/app/{name}"), text)
        })
        .collect()
}

// D56: `/app.js` is its parts joined, and the `include_str!` list in `server/assets.rs` names
// the files of `parts.txt` in the same order — the list the page harness reads cannot drift
// from what the browser gets.
#[test]
fn app_js_is_the_parts_of_parts_txt_in_order() {
    let parts = app_parts();
    let listed: Vec<&str> = parts.iter().map(|(n, _)| n.as_str()).collect();
    let marker = "include_str!(\"../web/app/";
    let included: Vec<String> = include_str!("../assets.rs")
        .split(marker)
        .skip(1)
        .map(|rest| {
            format!(
                "src/web/app/{}",
                &rest[..rest.find('"').expect("a closing quote")]
            )
        })
        .collect();
    assert_eq!(
        included, listed,
        "assets.rs includes the parts parts.txt lists, in order"
    );
    let joined: String = parts.iter().map(|(_, text)| text.as_str()).collect();
    assert!(APP_JS == joined, "APP_JS is the parts of parts.txt joined");
}

/// The routes the unlock and setup pages call before any session exists: ungated (no page
/// key yet), so a plain `fetch` is right for them — and only for them.
const PRE_UNLOCK_ROUTES: [&str; 2] = ["/unlock", "/setup"];

/// What the static check says when it fails: the rule itself.
const API_RULE: &str = "every request from a page to a gated route goes through api() (the \
                        X-BT-Key header); the one exception is the event stream (?k=) — an \
                        <img src>, a link, a form or a bare fetch sends the cookie alone and \
                        gets a 401 (D51)";

/// `text` with its comments blanked to spaces (newlines kept, so line numbers still hold):
/// `/* … */` (a `/*` followed by a space, a newline or `*` — `…/*)` in a placeholder is
/// text), `<!-- … -->` in HTML, and in JavaScript `//` to the end of the line when it
/// follows a space, a tab, a newline or `;{},` (so `http://` in a string stays text).
fn without_comments(name: &str, text: &str) -> String {
    let (js, html) = (name.ends_with(".js"), name.ends_with(".html"));
    let src = text.as_bytes();
    let mut out = src.to_vec();
    let find = |from: usize, what: &[u8]| {
        src[from..]
            .windows(what.len())
            .position(|w| w == what)
            .map(|p| from + p)
    };
    let mut i = 0;
    while i < src.len() {
        let rest = &src[i..];
        let before = if i == 0 { b'\n' } else { src[i - 1] };
        let end = if rest.starts_with(b"/*") && matches!(rest.get(2), Some(b' ' | b'\n' | b'*')) {
            find(i + 2, b"*/").map(|e| e + 2)
        } else if html && rest.starts_with(b"<!--") {
            find(i + 4, b"-->").map(|e| e + 3)
        } else if js && rest.starts_with(b"//") && b" \t\n;{},".contains(&before) {
            Some(find(i, b"\n").unwrap_or(src.len()))
        } else {
            None
        };
        match end {
            Some(end) => {
                for byte in &mut out[i..end] {
                    if *byte != b'\n' {
                        *byte = b' ';
                    }
                }
                i = end;
            }
            None => i += 1,
        }
    }
    // Whole comments only are blanked, so no character is ever cut in half.
    String::from_utf8(out).expect("blanking whole comments keeps UTF-8")
}

/// A URL as a list of path segments, a `None` where it holds a `${…}` (or an axum `{…}`)
/// parameter; the query (`?…`) and a trailing `${…}` that builds one are dropped.
fn route_shape(url: &str) -> Vec<Option<&str>> {
    let path = url.split('?').next().unwrap_or("");
    let mut shape = Vec::new();
    for segment in path.split('/').skip(1) {
        if segment.starts_with("${") || segment.starts_with('{') {
            shape.push(None);
        } else {
            match segment.split_once("${") {
                Some((head, _)) => {
                    shape.push(Some(head));
                    break;
                }
                None => shape.push(Some(segment)),
            }
        }
    }
    shape
}

/// Every source file of the app outside the tests that could declare a route: the crate root
/// and each file of the HTTP layer (test files — `tests/`, `tests.rs`, `*_tests.rs` — aside). [`routes_in_the_gated_router`] checks that this list is
/// every such file on disk.
const SERVER_SOURCES: [(&str, &str); 14] = [
    ("main.rs", include_str!("../../main.rs")),
    ("server/mod.rs", include_str!("../mod.rs")),
    ("server/assets.rs", include_str!("../assets.rs")),
    ("server/blocking.rs", include_str!("../blocking.rs")),
    ("server/events.rs", include_str!("../events.rs")),
    ("server/gate.rs", include_str!("../gate.rs")),
    ("server/session.rs", include_str!("../session.rs")),
    ("server/routes/mod.rs", include_str!("../routes/mod.rs")),
    (
        "server/routes/activity.rs",
        include_str!("../routes/activity.rs"),
    ),
    (
        "server/routes/config.rs",
        include_str!("../routes/config.rs"),
    ),
    (
        "server/routes/labels.rs",
        include_str!("../routes/labels.rs"),
    ),
    (
        "server/routes/lightning.rs",
        include_str!("../routes/lightning.rs"),
    ),
    (
        "server/routes/privacy.rs",
        include_str!("../routes/privacy.rs"),
    ),
    (
        "server/routes/receive.rs",
        include_str!("../routes/receive.rs"),
    ),
];

/// The gated routes as the router declares them: every `.route(…)` between
/// `let gated = Router::new()` and its `.route_layer(`, in the one file that holds the gated
/// router. Every file of the HTTP layer is read ([`SERVER_SOURCES`], checked against the files
/// on disk), and a `.route(` in any other file fails: no route is declared where this scan
/// doesn't look.
fn routes_in_the_gated_router() -> Vec<String> {
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut on_disk = vec!["main.rs".to_string()];
    let mut dirs = vec![src.join("server")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir).expect("the server sources") {
            let path = entry.expect("a directory entry").path();
            if path.is_dir() {
                if path.file_name() != Some(std::ffi::OsStr::new("tests")) {
                    dirs.push(path);
                }
            } else if path.extension() == Some(std::ffi::OsStr::new("rs"))
                && !path.to_string_lossy().ends_with("tests.rs")
            {
                let rel = path.strip_prefix(&src).expect("under src/");
                on_disk.push(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    on_disk.sort();
    let mut listed: Vec<String> = SERVER_SOURCES.iter().map(|(n, _)| n.to_string()).collect();
    listed.sort();
    assert_eq!(
        listed, on_disk,
        "SERVER_SOURCES is every source file of the HTTP layer"
    );
    let holders: Vec<&(&str, &str)> = SERVER_SOURCES
        .iter()
        .filter(|(_, text)| text.contains("let gated = Router::new()"))
        .collect();
    assert_eq!(holders.len(), 1, "exactly one file holds the gated router");
    for (name, text) in SERVER_SOURCES {
        if name != holders[0].0 {
            assert!(
                !text.contains(".route("),
                "{name} declares a route outside the router"
            );
        }
    }
    let me = holders[0].1;
    let start = me
        .find("let gated = Router::new()")
        .expect("the gated router");
    let block = &me[start..];
    let block = &block[..block.find(".route_layer(").expect("its route_layer")];
    block
        .split(".route(")
        .skip(1)
        .map(|call| {
            let arg = call.trim_start();
            if let Some(quoted) = arg.strip_prefix('"') {
                quoted[..quoted.find('"').expect("a closing quote")].to_string()
            } else {
                assert!(arg.starts_with("EVENTS_PATH"), "an unexpected route: {arg}");
                EVENTS_PATH.to_string()
            }
        })
        .collect()
}

/// Do two route shapes name the same route? Same length; a `None` matches any segment.
fn same_route(a: &[Option<&str>], b: &[Option<&str>]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.is_none() || y.is_none() || x == y)
}

/// Line `n` (1-based) of `text`, trimmed: where a finding is.
fn line_at(text: &str, at: usize) -> (usize, &str) {
    let n = text[..at].matches('\n').count() + 1;
    let line = text.lines().nth(n - 1).unwrap_or("").trim();
    (n, line)
}

// D51: every page request to a gated route goes through api(). A static scan of the page
// sources (comments blanked): a gated URL (`/api/…`, `/config`, …) may only open an
// `api(` call, or be the event stream's `?k=`; a bare `fetch(` reaches only the pre-unlock
// routes; `new EventSource(` is the event stream alone; and every route of the gated router
// is fetched through api() somewhere, or is the event stream. Blind spots (it reads text,
// it doesn't run it): a URL glued from pieces (`"/ap" + "i/x"`), or a URL that reached a
// variable through api()'s own literal and is then handed to an <img>; a `//` comment told
// apart by the character before it. The page harness and the screenshot run cover those.
#[test]
fn pages_reach_gated_routes_only_through_api() {
    // The list the gate test walks and the router itself agree, both ways.
    let router = routes_in_the_gated_router();
    let shapes: Vec<Vec<Option<&str>>> = router.iter().map(|p| route_shape(p)).collect();
    for (_, path) in GATED_ROUTES {
        assert!(
            shapes.iter().any(|s| same_route(s, &route_shape(path))),
            "{path} is in GATED_ROUTES but not in the gated router"
        );
    }
    for (route, shape) in router.iter().zip(&shapes) {
        assert!(
            GATED_ROUTES
                .iter()
                .any(|(_, p)| same_route(shape, &route_shape(p))),
            "{route} is in the gated router but not in GATED_ROUTES (the gate test walks it)"
        );
    }
    assert!(router.iter().any(|r| r == "/api/receive/qr"));

    // Where a gated URL may appear in code: right after `api(` and a quote.
    let others: Vec<&str> = router
        .iter()
        .map(String::as_str)
        .filter(|r| !r.starts_with("/api/"))
        .collect();
    let mut api_urls: Vec<String> = Vec::new();
    let parts = app_parts();
    let sources = parts
        .iter()
        .map(|(n, t)| (n.as_str(), t.as_str()))
        .chain(PAGE_SOURCES);
    for (name, text) in sources {
        let code = without_comments(name, text);
        let mut at: Vec<usize> = code.match_indices("/api/").map(|(i, _)| i).collect();
        for route in &others {
            for quote in ['"', '\'', '`'] {
                let needle = format!("{quote}{route}");
                at.extend(code.match_indices(&needle).map(|(i, _)| i + 1));
            }
        }
        for i in at {
            let before = &code[..i];
            let in_api = ["api(\"", "api('", "api(`"]
                .iter()
                .any(|o| before.ends_with(o));
            let stream = before.ends_with("new EventSource(`")
                && code[i..].starts_with(&format!("{EVENTS_PATH}?k="));
            let (n, line) = line_at(&code, i);
            assert!(
                in_api || stream,
                "{name}:{n}: a gated route outside api(): `{line}`\n  the rule: {API_RULE}"
            );
        }
        // The URL of every api(…) call, for the coverage check below.
        for (i, _) in code.match_indices("api(") {
            let rest = &code[i + 4..];
            let Some(quote) = rest.chars().next().filter(|c| "\"'`".contains(*c)) else {
                continue;
            };
            let body = &rest[1..];
            if let Some(end) = body.find(quote) {
                api_urls.push(body[..end].to_string());
            }
        }
        // A bare fetch: api()'s own (the one that adds the header), or a pre-unlock route.
        for (i, _) in code.match_indices("fetch(") {
            let rest = &code[i + 6..];
            let (n, line) = line_at(&code, i);
            let helper = rest.starts_with("url, ") && line.contains("\"X-BT-Key\"");
            let pre_unlock = PRE_UNLOCK_ROUTES
                .iter()
                .any(|r| rest.starts_with(&format!("\"{r}\"")));
            assert!(
                helper || pre_unlock,
                "{name}:{n}: a fetch that isn't api(): `{line}`\n  the rule: {API_RULE}"
            );
        }
        for (i, _) in code.match_indices("new EventSource(") {
            let (n, line) = line_at(&code, i);
            assert!(
                code[i..].starts_with(&format!("new EventSource(`{EVENTS_PATH}?k=")),
                "{name}:{n}: an EventSource that isn't the event stream: `{line}`\n  the \
                 rule: {API_RULE}"
            );
        }
        for bad in ["new Image(", "new Audio(", "sendBeacon("] {
            if let Some(i) = code.find(bad) {
                let (n, line) = line_at(&code, i);
                panic!(
                    "{name}:{n}: `{line}` — a request api() doesn't make\n  the rule: {API_RULE}"
                );
            }
        }
    }
    // Every gated route is fetched through api() somewhere, or is the event stream.
    let called: Vec<Vec<Option<&str>>> = api_urls.iter().map(|u| route_shape(u)).collect();
    for (route, shape) in router.iter().zip(&shapes) {
        assert!(
            route == EVENTS_PATH || called.iter().any(|c| same_route(c, shape)),
            "{route}: a gated route the page never fetches through api()\n  the rule: \
             {API_RULE}"
        );
    }
}
