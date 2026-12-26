//! The Lightning routes: settings, the view, payments, the node's wallet and channel transactions.

use super::*;

/// A vault + session whose Tor proxy is the fake LND's SOCKS stub (the Electrum side is then
/// unreachable — the live engine is offline, which these tests don't need).
async fn lightning_session(
    fake: &FakeLnd,
    dir: &TempPath,
    sse: SseTiming,
) -> (Arc<AppState>, Creds, Paths) {
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        sse,
        ..test_state()
    });
    let cfg = demo_config(fake.proxy());
    let (config, db) = {
        let paths = paths.clone();
        tokio::task::spawn_blocking(move || storage::access::create(&paths, cfg, PASS))
            .await
            .unwrap()
            .ok()
            .unwrap()
    };
    let creds = test_session(&state, config, db);
    (state, creds, paths)
}

/// A config save of the demo config (through `fake`'s proxy) plus `lightning` as the page
/// would send it (`Value::Null` = the field left out, as every other section does).
async fn save_with(
    state: &Arc<AppState>,
    creds: &Creds,
    fake: &FakeLnd,
    lightning: Value,
) -> Result<StatusCode, AppError> {
    let cfg = demo_config(fake.proxy());
    let mut body = serde_json::json!({
        "passphrase": PASS, "wallets": cfg.wallets, "tor_proxy": cfg.tor_proxy,
        "electrum_onion": cfg.electrum_onion, "electrum_port": cfg.electrum_port,
        "gap_limit": cfg.gap_limit, "auto_lock_minutes": cfg.auto_lock_minutes,
        "dust_threshold_sats": cfg.dust_threshold_sats,
    });
    if !lightning.is_null() {
        body["lightning"] = lightning;
    }
    let payload: ConfigPayload = serde_json::from_value(body).unwrap();
    save_config_current(State(Arc::clone(state)), creds.clone(), Json(payload)).await
}

fn stored_lightning(paths: &Paths) -> Option<LightningConfig> {
    storage::vault::load(&paths.vault, PASS)
        .unwrap()
        .config
        .lightning
}

async fn config_json(state: &Arc<AppState>, creds: &Creds) -> String {
    let Json(view) = get_config(State(Arc::clone(state)), creds.clone())
        .await
        .ok()
        .unwrap();
    serde_json::to_string(&view).unwrap()
}

async fn lightning_json(state: &Arc<AppState>, creds: &Creds) -> Value {
    let Json(view) = lightning_status(State(Arc::clone(state)), creds.clone())
        .await
        .ok()
        .unwrap();
    serde_json::to_value(&view).unwrap()
}

async fn wait_lightning(state: &Arc<AppState>, creds: &Creds, want: &str) -> Value {
    for _ in 0..1000 {
        let v = lightning_json(state, creds).await;
        if v["state"] == want {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!(
        "timed out waiting for Lightning {want}: {}",
        lightning_json(state, creds).await
    );
}

/// Settings → Node end to end: a save stores the node (onion lowercased, the cert as
/// DER); `GET /api/config` and `GET /api/lightning` never carry the macaroon or the
/// certificate; a save of another section keeps both byte for byte; a broad macaroon is
/// refused with the bake command and changes nothing; Remove clears it all.
#[tokio::test]
async fn lightning_settings_save_keep_refuse_and_remove() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_settings");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    assert_eq!(
        lightning_json(&state, &creds).await["state"],
        "not_configured"
    );
    assert!(
        config_json(&state, &creds)
            .await
            .contains("\"lightning\":null")
    );

    // A save that adds the node, as the page sends it: hex macaroon, PEM certificate.
    let mac = fake.macaroon_hex();
    let cert = fake.cert();
    let add = serde_json::json!({ "onion": fake::FAKE_ONION.to_uppercase(), "port": testing::fake_lnd::LND_PORT,
                                  "macaroon": mac.to_uppercase(), "cert": cert.pem });
    assert_eq!(
        status(save_with(&state, &creds, &fake, add).await),
        StatusCode::OK
    );
    let stored = stored_lightning(&paths).expect("stored in the vault");
    assert_eq!(stored.onion, fake::FAKE_ONION, "lowercased");
    assert_eq!(stored.macaroon.as_str(), mac, "hex, lowercased");
    let der_hex = bitcoin::hex::DisplayHex::to_lower_hex_string(&cert.der[..]);
    assert_eq!(stored.cert.as_deref(), Some(der_hex.as_str()));

    // The page never gets the secrets back: only what they allow.
    let pem_body = cert.pem.lines().nth(1).unwrap().to_string();
    let shown = config_json(&state, &creds).await;
    for secret in [&mac, &der_hex, &pem_body] {
        assert!(
            !shown.contains(secret.as_str()),
            "GET /api/config leaks a secret"
        );
    }
    let view: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(view["lightning"]["calls"].as_array().unwrap().len(), 8);
    assert_eq!(view["lightning"]["missing"], serde_json::json!([]));
    assert_eq!(view["lightning"]["cert_pinned"], true);
    assert_eq!(view["lightning"]["port"], testing::fake_lnd::LND_PORT);

    // The task restarted for the saved node: connected, with the node's data — and no secret.
    let live = wait_lightning(&state, &creds, "connected").await;
    assert_eq!(live["node"]["alias"], "fake-node");
    assert_eq!(live["balance"]["local"], 1_880_000);
    let text = live.to_string();
    for secret in [mac.as_str(), der_hex.as_str(), fake::FAKE_ONION] {
        assert!(!text.contains(secret), "GET /api/lightning leaks {secret}");
    }

    // A save of another section (no `lightning` field) keeps both secrets byte for byte.
    assert_eq!(
        status(save_with(&state, &creds, &fake, Value::Null).await),
        StatusCode::OK
    );
    let kept = stored_lightning(&paths).unwrap();
    assert!(
        kept == stored,
        "a Wallets-only save keeps the node as it was"
    );
    // So does a Lightning save that changes only the port (no new macaroon or cert sent).
    let port_only = serde_json::json!({ "onion": fake::FAKE_ONION, "port": 8081 });
    assert_eq!(
        status(save_with(&state, &creds, &fake, port_only).await),
        StatusCode::OK
    );
    let moved = stored_lightning(&paths).unwrap();
    assert_eq!(
        (moved.port, moved.macaroon.as_str(), moved.cert.as_deref()),
        (8081, mac.as_str(), Some(der_hex.as_str()))
    );

    // The admin macaroon: refused (400), with the reason and the bake command; nothing changes.
    let admin: Vec<(&str, Vec<String>)> = ["info", "offchain", "onchain"]
        .iter()
        .map(|e| (*e, vec!["read".into(), "write".into()]))
        .collect();
    let admin_hex =
        bitcoin::hex::DisplayHex::to_lower_hex_string(&testing::fake_lnd::bake(&admin, &[])[..]);
    let broad =
        serde_json::json!({ "onion": fake::FAKE_ONION, "port": 8080, "macaroon": admin_hex });
    let Err(AppError(code, text)) = save_with(&state, &creds, &fake, broad).await else {
        panic!("accepted")
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        text.contains("info:read") && text.contains("lncli bakemacaroon"),
        "{text}"
    );
    assert!(
        stored_lightning(&paths).unwrap() == moved,
        "the vault is unchanged"
    );
    // Not a macaroon at all, and an unknown field: 400 too.
    let junk = serde_json::json!({ "onion": fake::FAKE_ONION, "port": 8080, "macaroon": "zz" });
    assert_eq!(
        status(save_with(&state, &creds, &fake, junk).await),
        StatusCode::BAD_REQUEST
    );
    let clear = serde_json::json!({ "onion": "node.example.com", "port": 8080 });
    let Err(AppError(_, text)) = save_with(&state, &creds, &fake, clear).await else {
        panic!()
    };
    assert!(
        text.contains("Lightning node host must be a v3 onion"),
        "{text}"
    );

    // Remove: the vault has no node, the page sees none, the task is gone.
    let remove = serde_json::json!({ "remove": true });
    assert_eq!(
        status(save_with(&state, &creds, &fake, remove).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).is_none());
    assert!(
        config_json(&state, &creds)
            .await
            .contains("\"lightning\":null")
    );
    assert_eq!(
        lightning_json(&state, &creds).await["state"],
        "not_configured"
    );
    // Adding it back without a macaroon is refused: there is none to keep.
    let bare = serde_json::json!({ "onion": fake::FAKE_ONION, "port": 8080 });
    let Err(AppError(_, text)) = save_with(&state, &creds, &fake, bare).await else {
        panic!()
    };
    assert!(text.contains("add the macaroon"), "{text}");
}

/// The event stream nudges the page (`event: lightning`) when the snapshot changes; the
/// node is reached through the Tor proxy by name, to the onion and port configured; Lock
/// ends it all.
#[tokio::test]
async fn the_event_stream_nudges_on_lightning_changes() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_events");
    let (state, creds, _paths) = lightning_session(&fake, &dir, sse_timing(20, 60_000)).await;
    let mut body = open_events(&state, &creds).await.unwrap();
    let first = next_event(&mut body, Duration::from_secs(5)).await.unwrap();
    assert_eq!(field(&first, "event"), Some("state"));
    let add = serde_json::json!({ "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT, "macaroon": fake.macaroon_hex() });
    assert_eq!(
        status(save_with(&state, &creds, &fake, add).await),
        StatusCode::OK
    );
    let mut nudges = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline {
        let Some(event) = next_event(&mut body, Duration::from_secs(1)).await else {
            continue;
        };
        if field(&event, "event") == Some("lightning") {
            nudges.push(field(&event, "data").unwrap().to_string());
            let v = lightning_json(&state, &creds).await;
            if v["state"] == "connected" && v["history"].is_object() {
                break;
            }
        }
    }
    assert!(!nudges.is_empty(), "no lightning event");
    let v = lightning_json(&state, &creds).await;
    assert_eq!(v["state"], "connected");
    assert_eq!(
        nudges.last().unwrap(),
        &v["version"].to_string(),
        "the event carries the version"
    );
    assert!(
        fake.targets().iter().all(|t| t
            == &format!("{}:{}", fake::FAKE_ONION, testing::fake_lnd::LND_PORT)
            || t.ends_with(":50001")),
        "only the configured onion and port, by name: {:?}",
        fake.targets()
    );
    lock_session(&state).await;
    expect_locked(&mut body).await;
}

/// A node that refuses the macaroon shows as refused, with the bake command; one that
/// denies a call shows that feature as unavailable.
#[tokio::test]
async fn refused_and_denied_show_on_the_lightning_view() {
    for (mode, check) in [
        (Mode::RefuseMacaroon, "refused"),
        (Mode::DenyClosed, "connected"),
    ] {
        let fake = FakeLnd::start(mode).await;
        let dir = TempPath::dir("main_ln_refused");
        let (state, creds, _paths) = node_session(&fake, &dir).await;
        let v = wait_lightning(&state, &creds, check).await;
        if mode == Mode::RefuseMacaroon {
            assert!(
                v["error"].as_str().unwrap().contains("lncli bakemacaroon"),
                "{v}"
            );
        } else {
            assert_eq!(v["closed"], Value::Null);
            assert_eq!(v["unavailable"][0]["feature"], "closed");
        }
    }
}

/// The page fixture for the Lightning tab has the shape the server sends.
#[tokio::test]
async fn the_page_fixture_matches_the_lightning_view() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_fixture");
    let (state, creds, _paths) = node_session(&fake, &dir).await;
    let mut live = Value::Null;
    for _ in 0..1000 {
        live = lightning_json(&state, &creds).await;
        if live["state"] == "connected" && live["history"].is_object() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(live["state"], "connected");
    assert!(live["history"].is_object());
    let fixture: Value =
        serde_json::from_str(include_str!("../../../tests/page/fixtures/lightning.json")).unwrap();
    fn keys(v: &Value, path: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => m
                .iter()
                .for_each(|(k, v)| keys(v, &format!("{path}.{k}"), out)),
            Value::Array(a) => a
                .iter()
                .take(1)
                .for_each(|v| keys(v, &format!("{path}[]"), out)),
            _ => out.push(path.to_string()),
        }
    }
    let (mut want, mut got) = (Vec::new(), Vec::new());
    keys(&live, "", &mut want);
    keys(&fixture, "", &mut got);
    want.sort();
    want.dedup();
    got.sort();
    got.dedup();
    // The live view has null `error`/`retry_at`; the fixture the same.
    assert_eq!(got, want);
}

// ---- Lightning payments (D46): the stored history through the Activity feed (D58) ----

/// `GET /api/transactions?{query}` — the Activity feed — as JSON (or the error).
async fn feed(state: &Arc<AppState>, creds: &Creds, query: &str) -> Result<Value, AppError> {
    let params =
        Query::<TxListParams>::try_from_uri(&format!("/api/transactions?{query}").parse().unwrap());
    transactions_page(State(Arc::clone(state)), creds.clone(), params)
        .await
        .map(|Json(body)| serde_json::to_value(&body).unwrap())
}

/// The feed listing Lightning only, with `query` added.
async fn ln_payments(state: &Arc<AppState>, creds: &Creds, query: &str) -> Result<Value, AppError> {
    feed(state, creds, &format!("source=lightning&{query}")).await
}

/// A Lightning session with `fake` added as its node (its macaroon), the save accepted.
async fn node_session(fake: &FakeLnd, dir: &TempPath) -> (Arc<AppState>, Creds, Paths) {
    let (state, creds, paths) = lightning_session(fake, dir, SSE_TIMING).await;
    let add = serde_json::json!({ "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT, "macaroon": fake.macaroon_hex() });
    assert_eq!(
        status(save_with(&state, &creds, fake, add).await),
        StatusCode::OK
    );
    (state, creds, paths)
}

/// A session connected to `fake` (its macaroon), its first sync finished.
async fn synced_session(fake: &FakeLnd, dir: &TempPath) -> (Arc<AppState>, Creds, Paths) {
    let (state, creds, paths) = node_session(fake, dir).await;
    for _ in 0..1000 {
        let v = lightning_json(&state, &creds).await;
        if v["history"]["payments"] == 5 && v["history"]["invoices"] == 6 {
            return (state, creds, paths);
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("never synced: {}", lightning_json(&state, &creds).await);
}

/// The current session's history writer and DB, for forced teardown interleavings.
fn session_history(state: &AppState) -> (lightning::history::HistoryDb, Arc<Mutex<Connection>>) {
    let session = locked(&state.unlocked);
    let u = session.as_ref().expect("unlocked");
    (u.lightning.history_db(), Arc::clone(&u.db))
}

/// One step already writing under the DB lock, and one queued behind it. Channels force the
/// interleaving: the queued step cannot pass the DB lock until the test releases the first.
struct ControlledSteps {
    running: tokio::task::JoinHandle<Result<(), lightning::history::DbStop>>,
    queued: tokio::task::JoinHandle<Result<(), lightning::history::DbStop>>,
    release: std::sync::mpsc::Sender<()>,
}

impl ControlledSteps {
    async fn start(history: &lightning::history::HistoryDb, running_writes_payment: bool) -> Self {
        let (entered_tx, entered) = tokio::sync::oneshot::channel();
        let (release, release_rx) = std::sync::mpsc::channel();
        let running_history = history.clone();
        let running = tokio::spawn(async move {
            running_history
                .run(move |conn| {
                    let _ = entered_tx.send(());
                    release_rx.recv().expect("the test releases this step");
                    if running_writes_payment {
                        // A payment the fake never serves: it must not outlive the rescan purge.
                        conn.execute(
                            "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, \
                             fee_msat, status, created, settled, destination) \
                             VALUES (?1, ?2, ?3, ?4, ?5, 'succeeded', ?6, ?6, ?7)",
                            rusqlite::params![
                                testing::fake_lnd::demo_node().info.pubkey,
                                9_000_000_i64,
                                "aa".repeat(32),
                                1_i64,
                                0_i64,
                                1_700_000_000_i64,
                                format!("02{}", "11".repeat(32)),
                            ],
                        )?;
                    } else {
                        conn.execute(
                            "INSERT OR REPLACE INTO meta(key, value) VALUES('a2-running', 'committed')",
                            [],
                        )?;
                    }
                    Ok::<(), Box<dyn std::error::Error>>(())
                })
                .await
        });
        entered.await.unwrap(); // the first step owns the DB lock and waits inside its closure

        let queued_history = history.clone();
        let queued = tokio::spawn(async move {
            queued_history
                .run(|conn| {
                    conn.execute(
                        "INSERT OR REPLACE INTO meta(key, value) VALUES('a2-queued', 'committed')",
                        [],
                    )?;
                    Ok::<(), Box<dyn std::error::Error>>(())
                })
                .await
        });
        ControlledSteps {
            running,
            queued,
            release,
        }
    }

    /// Let the running step commit, then collect the queued step's result.
    async fn finish(
        self,
    ) -> (
        Result<(), lightning::history::DbStop>,
        Result<(), lightning::history::DbStop>,
    ) {
        self.release.send(()).unwrap();
        let running = self.running.await.unwrap();
        let queued = self.queued.await.unwrap();
        (running, queued)
    }
}

/// A meta value written by a controlled step; `None` also proves the queued write didn't land.
fn controlled_meta(db: &Arc<Mutex<Connection>>, key: &str) -> Option<String> {
    locked(db)
        .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
        .ok()
}

#[tokio::test]
async fn a_non_mainnet_node_is_neither_bound_nor_read() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let mut info = testing::fake_lnd::info_json();
    info["chains"] = serde_json::json!([{ "chain": "bitcoin", "network": "testnet" }]);
    fake.set_answer("/v1/getinfo", info);
    let dir = TempPath::dir("main_ln_testnet");
    let (state, creds, _paths) = node_session(&fake, &dir).await;
    let view = wait_lightning(&state, &creds, "offline").await;
    assert!(
        view["error"].as_str().unwrap().contains("mainnet only"),
        "{view}"
    );
    let (_history, db) = session_history(&state);
    assert_eq!(controlled_meta(&db, lightning::store::NODE_KEY), None);
    let requests = fake.requests();
    assert!(!requests.is_empty());
    assert!(
        requests.iter().all(|r| r.path == "/v1/getinfo"),
        "{requests:?}"
    );
}

/// Lock invalidates queued work at once; the step already inside the DB closure may finish.
#[tokio::test]
async fn lock_rejects_a_queued_history_write_but_finishes_the_running_step() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_lock_write_gate");
    let (state, _creds, _paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let (history, db) = session_history(&state);
    let db_weak = Arc::downgrade(&db);
    let steps = ControlledSteps::start(&history, false).await;

    lock_session(&state).await;
    let (running, queued) = steps.finish().await;
    assert_eq!(running, Ok(()), "the running step finishes by design");
    assert_eq!(queued, Err(lightning::history::DbStop::Stale));
    assert_eq!(
        controlled_meta(&db, "a2-running").as_deref(),
        Some("committed")
    );
    assert_eq!(controlled_meta(&db, "a2-queued"), None);
    drop(history);
    drop(db);
    assert!(
        db_weak.upgrade().is_none(),
        "the old session's DB is released once the running step and test handles end"
    );
}

/// Lock aborts a synced task in its refresh wait, releasing its DB and hub clones at once.
#[tokio::test]
async fn lock_releases_idle_lightning_task_session_data() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_lock_idle_release");
    let (state, _creds, _paths) = synced_session(&fake, &dir).await;

    // Remove the live engine's DB clone from the check, and prove its thread has actually ended.
    let engine = locked(&state.unlocked)
        .as_mut()
        .and_then(|u| u.engine.take())
        .expect("the session has a live engine");
    let stopped = tokio::task::spawn_blocking(move || engine.stop(Duration::from_secs(5)))
        .await
        .unwrap();
    assert!(stopped, "the live engine stops before checking Lightning");

    let (history, db) = session_history(&state);
    let db_weak = Arc::downgrade(&db);
    let hub_weak = locked(&state.unlocked)
        .as_ref()
        .expect("unlocked")
        .lightning
        .hub_weak();
    drop(history);
    drop(db);

    lock_session(&state).await;

    // Abort schedules cancellation; 32 scheduler yields let the runtime drop the cancelled
    // future without a timing sleep, while keeping a leaked task from hanging the test.
    const RELEASE_YIELDS: usize = 32;
    for _ in 0..RELEASE_YIELDS {
        if db_weak.upgrade().is_none() && hub_weak.upgrade().is_none() {
            return;
        }
        tokio::task::yield_now().await;
    }
    let db_released = db_weak.upgrade().is_none();
    let hub_released = hub_weak.upgrade().is_none();
    assert!(
        db_released && hub_released,
        "the idle Lightning task must release its session data on Lock \
         (DB released: {db_released}, hub released: {hub_released})"
    );
}

/// Replacing the session drops its old Lightning and applies the same generation boundary.
#[tokio::test]
async fn session_replacement_rejects_a_queued_history_write() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_replacement_write_gate");
    let (state, _creds, _paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let (history, db) = session_history(&state);
    let steps = ControlledSteps::start(&history, false).await;

    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let _ = unlock(State(Arc::clone(&state)), CookieJar::new(), form)
        .await
        .ok()
        .unwrap();
    let (running, queued) = steps.finish().await;
    assert_eq!(running, Ok(()));
    assert_eq!(queued, Err(lightning::history::DbStop::Stale));
    assert_eq!(
        controlled_meta(&db, "a2-running").as_deref(),
        Some("committed")
    );
    assert_eq!(controlled_meta(&db, "a2-queued"), None);
    lock_session(&state).await;
}

/// A rescan also rejects queued work; its fresh task purges after the running step and refetches.
#[tokio::test]
async fn rescan_rejects_a_queued_history_write_before_purging() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_rescan_write_gate");
    let (state, creds, paths) = synced_session(&fake, &dir).await;
    assert_eq!(ln_rows(&paths), 22);
    let (history, db) = session_history(&state);
    let steps = ControlledSteps::start(&history, true).await;
    let before = fake.requests().len();

    assert_eq!(
        rescan_now(State(Arc::clone(&state)), creds).await.ok(),
        Some(StatusCode::ACCEPTED)
    );
    let (running, queued) = steps.finish().await;
    assert_eq!(running, Ok(()));
    assert_eq!(queued, Err(lightning::history::DbStop::Stale));
    assert_eq!(controlled_meta(&db, "a2-queued"), None);

    for _ in 0..1000 {
        let refetched = fake.requests()[before..].iter().any(|r| {
            r.path == "/v1/payments?include_incomplete=true&index_offset=0&max_payments=500&reversed=true"
        });
        if refetched && ln_rows(&paths) == 22 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.requests()[before..].iter().any(|r| {
        r.path
            == "/v1/payments?include_incomplete=true&index_offset=0&max_payments=500&reversed=true"
    }));
    assert_eq!(ln_rows(&paths), 22, "exactly the rows the fake serves");
    let stale_payment: i64 = locked(&db)
        .query_row(
            "SELECT COUNT(*) FROM ln_payments WHERE idx = 9000000",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        stale_payment, 0,
        "the running payment was purged before refetching"
    );
    lock_session(&state).await;
}

/// D50: `GET /api/privacy` gains a `lightning` part with a node (absent without one), and
/// `GET /api/lightning` the count of its findings; both gated; the node's announced
/// addresses only ever appear as counts — never the address itself.
#[tokio::test]
async fn the_node_findings_over_the_routes() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_privacy");
    let (state, creds, _paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let before = coins_privacy_json(&state, &creds).await;
    assert!(before.get("lightning").is_none(), "no node: no part");
    assert!(
        lightning_json(&state, &creds)
            .await
            .get("privacy_findings")
            .is_none()
    );
    assert_eq!(
        status(lightning_status(State(Arc::clone(&state)), Creds::default()).await),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        status(privacy_report(State(Arc::clone(&state)), Creds::default()).await),
        StatusCode::UNAUTHORIZED
    );
    drop((state, creds));
    let dir = TempPath::dir("main_ln_privacy_node");
    let (state, creds, _paths) = synced_session(&fake, &dir).await;
    let report = coins_privacy_json(&state, &creds).await;
    let ln = &report["lightning"];
    assert_eq!(
        ln["announced"],
        serde_json::json!({"onion": 1, "ipv4": 1, "ipv6": 0, "other": 0})
    );
    assert_eq!(
        ln["channels"],
        serde_json::json!({"public": 2, "private": 1, "taproot": 1})
    );
    let kinds: Vec<&str> = ln["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["ln_clearnet_address", "ln_hybrid", "ln_invoice_hints"]
    );
    assert_eq!(ln["findings"][2]["invoices"], 2);
    assert_eq!(ln["advice"][0]["kind"], "ln_onion_only");
    let view = lightning_json(&state, &creds).await;
    assert_eq!(view["privacy_findings"], 3);
    for text in [report.to_string(), view.to_string()] {
        assert!(!text.contains("203.0.113.7"), "an announced IP leaked");
        assert!(
            !text.contains(testing::fake_lnd::FAKE_NODE_ONION),
            "the announced onion leaked"
        );
    }
}

fn ln_rows(paths: &Paths) -> i64 {
    let conn = storage::store::open(
        &paths.db,
        &storage::vault::load(&paths.vault, PASS).unwrap().db_key,
    )
    .unwrap();
    conn.query_row(
        "SELECT (SELECT COUNT(*) FROM ln_payments) + (SELECT COUNT(*) FROM ln_invoices) \
           + (SELECT COUNT(*) FROM ln_channel_txs)",
        [],
        |r| r.get(0),
    )
    .unwrap()
}

/// The Lightning rows of a feed page.
fn ln_items(v: &Value) -> Vec<&Value> {
    v["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["source"] == "lightning")
        .collect()
}

fn row_kinds(v: &Value) -> Vec<String> {
    ln_items(v)
        .into_iter()
        .map(|r| {
            format!(
                "{}:{}",
                r["kind"].as_str().unwrap(),
                r["status"].as_str().unwrap()
            )
        })
        .collect()
}

/// The demo node end to end through the feed (`source=lightning`): the type filter, failed
/// hidden then shown, cursor paging over payments and invoices, the waiting invoices, strict
/// input — and no hash, preimage or payment request in the answer.
#[tokio::test]
async fn the_feed_lists_filters_and_pages_the_lightning_history() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_payments");
    let (state, creds, _paths) = synced_session(&fake, &dir).await;
    let all = ln_payments(&state, &creds, "").await.ok().unwrap();
    assert_eq!(
        row_kinds(&all),
        [
            "sent:in_flight",
            "received:settled",
            "self:succeeded",
            "sent:succeeded",
            "received:settled",
            "sent:succeeded"
        ]
    );
    assert_eq!(all["failed_count"], 1);
    assert!(all.get("ln_missing").is_none(), "no call missing");
    assert!(
        all.get("pending").is_none(),
        "Lightning only: no on-chain pending"
    );
    assert_eq!(all["items"][2]["memo"], "Move to the savings channel");
    assert_eq!(all["items"][2]["fee_msat"], 12_000);
    assert_eq!(all["items"][3]["amount_msat"], 120_500_250);
    assert_eq!(
        all["items"][5]["destination"],
        format!("02{}", "a1".repeat(32))
    );
    let waiting = all["waiting"].as_array().unwrap();
    assert_eq!(
        waiting.len(),
        1,
        "the open one; not the expired, not the canceled"
    );
    assert_eq!(waiting[0]["memo"], "Invoice 43 — design work");
    let text = all.to_string();
    for secret in [
        "payment_hash",
        "preimage",
        "lnbc1",
        &"31".repeat(32),
        &"44".repeat(32),
    ] {
        assert!(!text.contains(secret), "the list carries {secret}");
    }

    let with_failed = ln_payments(&state, &creds, "failed=1").await.ok().unwrap();
    assert_eq!(ln_items(&with_failed).len(), 7);
    assert!(row_kinds(&with_failed).contains(&"sent:failed".to_string()));
    let sent = ln_payments(&state, &creds, "type=sent").await.ok().unwrap();
    assert_eq!(
        row_kinds(&sent),
        ["sent:in_flight", "sent:succeeded", "sent:succeeded"]
    );
    let received = ln_payments(&state, &creds, "type=received")
        .await
        .ok()
        .unwrap();
    assert_eq!(
        row_kinds(&received),
        ["received:settled", "received:settled"]
    );
    assert_eq!(received["failed_count"], 0);
    let me = ln_payments(&state, &creds, "type=internal")
        .await
        .ok()
        .unwrap();
    assert_eq!(row_kinds(&me), ["self:succeeded"]);

    // Pages of 2 over mixed kinds: the same rows, in order, once each.
    let (mut seen, mut cursor) = (Vec::new(), String::new());
    loop {
        let q = if cursor.is_empty() {
            "limit=2&failed=1".to_string()
        } else {
            format!("limit=2&failed=1&before={cursor}")
        };
        let page = ln_payments(&state, &creds, &q).await.ok().unwrap();
        if !cursor.is_empty() {
            assert_eq!(
                page["waiting"],
                Value::Null,
                "waiting comes with the first page only"
            );
        }
        seen.extend(row_kinds(&page));
        match page["next_cursor"].as_str() {
            Some(next) => cursor = next.to_string(),
            None => break,
        }
    }
    assert_eq!(seen, row_kinds(&with_failed));

    for bad in [
        "type=self",
        "type=sent,received",
        "before=abc",
        "before=l:1:x:2",
        "before=1700000000:p:1",
        "limit=0",
        "limit=201",
        "failed=true",
        "limit=1&limit=2",
    ] {
        assert_eq!(
            status(ln_payments(&state, &creds, bad).await),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    let stranger = Creds {
        token: creds.token.clone(),
        key: Some("k".repeat(64)),
    };
    assert_eq!(
        status(ln_payments(&state, &stranger, "").await),
        StatusCode::UNAUTHORIZED,
        "the page key is checked"
    );
}

/// The page fixture for the feed's Lightning rows has the shape the server sends.
#[tokio::test]
async fn the_page_fixture_matches_the_lightning_feed() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_pay_fixture");
    let (state, creds, _paths) = synced_session(&fake, &dir).await;
    let live = ln_payments(&state, &creds, "").await.ok().unwrap();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../tests/page/fixtures/feed_lightning.json"
    ))
    .unwrap();
    fn keys(v: &Value, path: &str, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => m
                .iter()
                .for_each(|(k, v)| keys(v, &format!("{path}.{k}"), out)),
            Value::Array(a) => a.iter().for_each(|v| keys(v, &format!("{path}[]"), out)),
            _ => out.push(path.to_string()),
        }
    }
    let (mut want, mut got) = (Vec::new(), Vec::new());
    keys(&live, "", &mut want);
    keys(&fixture, "", &mut got);
    for v in [&mut want, &mut got] {
        v.sort();
        v.dedup();
    }
    assert_eq!(got, want);
    assert_eq!(row_kinds(&live), row_kinds(&fixture), "the same demo rows");
}

/// A macaroon baked for the first five calls: the node is read as before; the list says
/// both calls are missing, and nothing was asked of the node for them.
#[tokio::test]
async fn a_five_call_macaroon_lists_nothing_and_names_the_missing_calls() {
    let fake = FakeLnd::start_with(Mode::Normal, &testing::fake_lnd::APP_CALLS[..5]).await;
    let dir = TempPath::dir("main_ln_five");
    let (state, creds, _paths) = node_session(&fake, &dir).await;
    let v = wait_lightning(&state, &creds, "connected").await;
    assert!(v["channels"].is_array());
    assert_eq!(v["history"], Value::Null);
    let list = ln_payments(&state, &creds, "").await.ok().unwrap();
    assert_eq!(
        list["ln_missing"],
        serde_json::json!([
            "/lnrpc.Lightning/ListPayments",
            "/lnrpc.Lightning/ListInvoices"
        ])
    );
    assert!(list["items"].as_array().unwrap().is_empty());
    assert!(
        fake.requests()
            .iter()
            .all(|r| !r.path.starts_with("/v1/payments") && !r.path.starts_with("/v1/invoices")),
        "never asked"
    );
    let shown = config_json(&state, &creds).await;
    let view: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(view["lightning"]["calls"].as_array().unwrap().len(), 5);
    assert_eq!(view["lightning"]["missing"].as_array().unwrap().len(), 3);
}

/// Removing the node deletes its payments and invoices — after the vault write (D44's
/// order); a rescan from scratch forgets and fetches them again.
#[tokio::test]
async fn removing_the_node_purges_its_history_and_a_rescan_refetches_it() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_purge");
    let (state, creds, paths) = synced_session(&fake, &dir).await;
    assert_eq!(ln_rows(&paths), 22);

    // Rescan: the history is forgotten and fetched again (the node is asked from offset 0).
    let before = fake.requests().len();
    assert_eq!(
        rescan_now(State(Arc::clone(&state)), creds.clone())
            .await
            .ok(),
        Some(StatusCode::ACCEPTED)
    );
    for _ in 0..1000 {
        let asked_again = fake.requests()[before..].iter().any(|r| {
            r.path == "/v1/payments?include_incomplete=true&index_offset=0&max_payments=500&reversed=true"
        });
        if asked_again && ln_rows(&paths) == 22 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(fake.requests()[before..].iter().any(|r| {
        r.path
            .contains("index_offset=0&max_payments=500&reversed=true")
    }));
    assert_eq!(ln_rows(&paths), 22);

    // A save of another section keeps the history (and the view: no reconnect).
    assert_eq!(
        status(save_with(&state, &creds, &fake, Value::Null).await),
        StatusCode::OK
    );
    assert_eq!(ln_rows(&paths), 22);
    assert_ne!(lightning_json(&state, &creds).await["state"], "connecting");

    // Remove: no node in the vault, no row in the DB, an empty list.
    let remove = serde_json::json!({ "remove": true });
    assert_eq!(
        status(save_with(&state, &creds, &fake, remove).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).is_none());
    assert_eq!(ln_rows(&paths), 0);
    let list = ln_payments(&state, &creds, "").await.ok().unwrap();
    assert!(list["items"].as_array().unwrap().is_empty());
    assert!(
        list.get("waiting").is_none() && list.get("ln_missing").is_none(),
        "no node: no Lightning part at all"
    );
}

// ---- The node's on-chain wallet (D48): the proposal, the normal save, missing call ----

/// The button's request end to end: ListAccounts asked once, only then; the hybrid
/// account proposed as two wallets, the Native SegWit and Taproot accounts already
/// watched (the demo wallets have their keys), the imported keys skipped; a gap warning
/// when the node derived more than a walk reaches. Nothing changes until the normal save,
/// which adds the ticked wallets — and removing the node keeps them.
#[tokio::test]
async fn the_node_wallet_is_proposed_then_saved_like_any_wallet() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_accounts");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let none = ln_accounts(&state, &creds).await.err().unwrap();
    assert_eq!(none.0, StatusCode::NOT_FOUND, "no node: nothing to ask");
    let add = serde_json::json!({ "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT, "macaroon": fake.macaroon_hex() });
    assert_eq!(
        status(save_with(&state, &creds, &fake, add).await),
        StatusCode::OK
    );
    wait_lightning(&state, &creds, "connected").await;
    let asked = |fake: &FakeLnd| {
        fake.requests()
            .iter()
            .filter(|r| r.path == "/v2/wallet/accounts")
            .count()
    };
    assert_eq!(asked(&fake), 0, "the poll loop never asks for the accounts");
    let body = ln_accounts(&state, &creds).await.ok().unwrap();
    assert_eq!(asked(&fake), 1);
    assert_eq!(body["missing"], Value::Null);
    let p = &body["proposal"];
    let accounts = p["accounts"].as_array().unwrap();
    assert_eq!(accounts.len(), 4);
    let hybrid = &accounts[0];
    assert_eq!(hybrid["kind"], "Nested SegWit + Native SegWit change");
    let names: Vec<_> = hybrid["wallets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|w| w["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "Node · Nested SegWit · receive",
            "Node · Native SegWit · change"
        ]
    );
    let child = lightning::accounts::mainnet_xpub(&testing::fake_lnd::test_child_key(
        49,
        [4, 0x9d, 0x7c, 0xb2],
    ))
    .unwrap();
    assert_eq!(
        hybrid["wallets"][0]["descriptor"],
        format!("sh(wpkh({child}/0/*))")
    );
    assert_eq!(
        hybrid["wallets"][1]["descriptor"],
        format!("wpkh({child}/1/*)")
    );
    assert!(
        hybrid["wallets"]
            .as_array()
            .unwrap()
            .iter()
            .all(|w| w["watched_by"].is_null())
    );
    assert_eq!(
        accounts[1]["wallets"][0]["watched_by"], "Segwit",
        "same key and script type"
    );
    assert_eq!(accounts[2]["wallets"][0]["watched_by"], "Taproot");
    assert!(
        accounts[3]["skipped"]
            .as_str()
            .unwrap()
            .contains("Single imported keys")
    );
    assert_eq!(
        (p["gap_limit"].clone(), p["gap_needed"].clone()),
        (serde_json::json!(20), Value::Null)
    );
    // Nothing was saved by asking.
    assert_eq!(
        storage::vault::load(&paths.vault, PASS)
            .unwrap()
            .config
            .wallets
            .len(),
        2
    );

    // A node that derived 35 receive addresses: a walk of 20 from nothing may miss some.
    let mut many = testing::fake_lnd::accounts_json();
    many["accounts"][0]["external_key_count"] = serde_json::json!(35);
    fake.set_accounts(many);
    let p = ln_accounts(&state, &creds).await.ok().unwrap()["proposal"].clone();
    assert_eq!(p["gap_needed"], 35);
    assert_eq!(
        p["accounts"][0]["gap"],
        serde_json::json!([{ "chain": "receive", "derived": 35, "needed": 35 }])
    );

    // The page saves the ticked wallets through the normal config save.
    let mut cfg = demo_config(fake.proxy());
    for w in hybrid["wallets"].as_array().unwrap() {
        cfg.wallets.push(Wallet {
            name: w["name"].as_str().unwrap().into(),
            descriptor: w["descriptor"].as_str().unwrap().into(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        });
    }
    let body = serde_json::json!({
        "passphrase": PASS, "wallets": cfg.wallets, "tor_proxy": cfg.tor_proxy,
        "electrum_onion": cfg.electrum_onion, "electrum_port": cfg.electrum_port,
        "gap_limit": 35, "auto_lock_minutes": cfg.auto_lock_minutes,
        "dust_threshold_sats": cfg.dust_threshold_sats,
    });
    let payload: ConfigPayload = serde_json::from_value(body).unwrap();
    assert_eq!(
        status(save_config_current(State(Arc::clone(&state)), creds.clone(), Json(payload)).await),
        StatusCode::OK
    );
    let saved = storage::vault::load(&paths.vault, PASS).unwrap().config;
    assert_eq!(saved.wallets.len(), 4);
    assert!(
        saved.lightning.is_some(),
        "the node is kept by a Wallets save"
    );
    let p = ln_accounts(&state, &creds).await.ok().unwrap()["proposal"].clone();
    assert_eq!(
        p["accounts"][0]["wallets"][0]["watched_by"],
        "Node · Nested SegWit · receive"
    );
    assert_eq!(p["gap_needed"], Value::Null, "the gap limit is 35 now");

    // Removing the Lightning node doesn't remove the node's wallets: the page's Lightning
    // save sends the wallets in force, as every section does.
    let body = serde_json::json!({
        "passphrase": PASS, "wallets": saved.wallets, "tor_proxy": saved.tor_proxy,
        "electrum_onion": saved.electrum_onion, "electrum_port": saved.electrum_port,
        "gap_limit": saved.gap_limit, "auto_lock_minutes": saved.auto_lock_minutes,
        "dust_threshold_sats": saved.dust_threshold_sats, "lightning": { "remove": true },
    });
    let payload: ConfigPayload = serde_json::from_value(body).unwrap();
    assert_eq!(
        status(save_config_current(State(Arc::clone(&state)), creds.clone(), Json(payload)).await),
        StatusCode::OK
    );
    let kept = storage::vault::load(&paths.vault, PASS).unwrap().config;
    assert!(kept.lightning.is_none());
    assert_eq!(kept.wallets.len(), 4, "the node's wallets stay");
    let ok = ln_accounts(&state, &creds).await.err().unwrap();
    assert_eq!(ok.0, StatusCode::NOT_FOUND);
}

/// A macaroon baked before the node's wallet could be watched (seven calls): still valid,
/// and the button says which call is missing — nothing is sent to the node.
#[tokio::test]
async fn a_seven_call_macaroon_says_list_accounts_is_missing() {
    let fake = FakeLnd::start_with(Mode::Normal, &testing::fake_lnd::APP_CALLS[..7]).await;
    let dir = TempPath::dir("main_ln_accounts7");
    let (state, creds, _paths) = node_session(&fake, &dir).await;
    let body = ln_accounts(&state, &creds).await.ok().unwrap();
    assert_eq!(body["missing"], lightning::macaroon::LIST_ACCOUNTS);
    assert_eq!(body["proposal"], Value::Null);
    assert!(!fake.requests().iter().any(|r| r.path.starts_with("/v2/")));
    let view: Value = serde_json::from_str(&config_json(&state, &creds).await).unwrap();
    assert_eq!(
        view["lightning"]["missing"],
        serde_json::json!([lightning::macaroon::LIST_ACCOUNTS])
    );
}

#[tokio::test]
async fn a_cancelled_accounts_request_holds_its_permit_until_the_work_ends() {
    use std::io::Read;

    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_accounts_cancelled");
    let (state, creds, _paths) = node_session(&fake, &dir).await;

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy_addr = listener.local_addr().unwrap();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let proxy = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut greeting = [0; 3];
        stream.read_exact(&mut greeting).unwrap();
        started_tx.send(()).unwrap();
        // Hold the blocking SOCKS read until the test has cancelled the HTTP handler.
        let _ = release_rx.recv();
    });
    {
        let mut unlocked = locked(&state.unlocked);
        let session = unlocked.as_mut().unwrap();
        Arc::make_mut(&mut session.config).tor_proxy = proxy_addr.to_string();
    }

    let request = tokio::spawn(lightning_accounts(State(Arc::clone(&state)), creds.clone()));
    started_rx.await.unwrap();
    request.abort();
    let _ = request.await;

    assert_eq!(
        state.ln_accounts.available_permits(),
        0,
        "cancellation released the permit while the blocking SOCKS work was still waiting"
    );
    let busy = lightning_accounts(State(Arc::clone(&state)), creds.clone())
        .await
        .err()
        .unwrap();
    assert_eq!(busy.0, StatusCode::TOO_MANY_REQUESTS);

    release_tx.send(()).unwrap();
    tokio::task::spawn_blocking(move || proxy.join().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.ln_accounts.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

/// Channel txs end to end (D48), over the fake Electrum chain and the fake LND behind the
/// same Tor proxy: a funding tx from the wallet, a cooperative close whose coin is spent in an
/// ordinary payment (stored and pending), a force close's sweep and a pending open — tagged in
/// Activity (rows, pending row, detail), the type filter by direction, the coin history's
/// channel steps and the privacy notes agree; removing the node clears the tags.
#[tokio::test]
async fn channel_transactions_are_tagged_across_activity_and_coin_history() {
    use fake::{FakeChain, address, foreign_address};
    let seg = fake::segwit_descriptor();
    let mut chain: FakeChain = fake::demo_chain();
    let coin = chain.fund(&address(&seg, 0, 5), 1_000_000, 112);
    let open = chain.spend(
        &[coin],
        &[
            (&foreign_address(0xc0), 500_000),
            (&address(&seg, 1, 1), 499_000),
        ],
        115,
    );
    let close = chain.spend(
        &[bitcoin::OutPoint::new(open, 0)],
        &[
            (&address(&seg, 0, 6), 400_000),
            (&foreign_address(0xc1), 99_000),
        ],
        118,
    );
    let force = chain.fund(&foreign_address(0xc2), 300_000, 119); // not yours: not stored
    let sweep = chain.spend(&[force], &[(&address(&seg, 0, 7), 299_000)], 121);
    let coin2 = chain.fund(&address(&seg, 0, 8), 200_000, 122);
    let pending_open = chain.spend(
        &[coin2],
        &[
            (&foreign_address(0xc3), 150_000),
            (&address(&seg, 1, 2), 49_000),
        ],
        0,
    );
    // A stored payment spending the cooperative close's coin with a KYC coin, and a second
    // cooperative close whose coin a pending payment spends.
    let kyc_coin = chain.fund(&address(&seg, 0, 9), 300_000, 123);
    let pay = chain.spend(
        &[bitcoin::OutPoint::new(close, 0), kyc_coin],
        &[
            (&foreign_address(0xc4), 550_000),
            (&address(&seg, 1, 3), 149_000),
        ],
        126,
    );
    let coin3 = chain.fund(&address(&seg, 0, 10), 500_000, 128);
    let open2 = chain.spend(
        &[coin3],
        &[
            (&foreign_address(0xc5), 400_000),
            (&address(&seg, 1, 4), 99_000),
        ],
        130,
    );
    let close2 = chain.spend(
        &[bitcoin::OutPoint::new(open2, 0)],
        &[
            (&address(&seg, 0, 11), 300_000),
            (&foreign_address(0xc6), 99_000),
        ],
        132,
    );
    let pending_pay = chain.spend(
        &[bitcoin::OutPoint::new(close2, 0)],
        &[
            (&foreign_address(0xc7), 150_000),
            (&address(&seg, 1, 5), 149_000),
        ],
        0,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let lnd = FakeLnd::start(Mode::Normal).await;
    node.forward(testing::fake_lnd::LND_PORT, lnd.server());
    let peer = |tag: &str| format!("02{}", tag.repeat(32));
    lnd.set_answer("/v1/channels", serde_json::json!({ "channels": [] }));
    lnd.set_answer(
        "/v1/channels/pending",
        serde_json::json!({
            "total_limbo_balance": "0",
            "pending_open_channels": [{ "channel": { "remote_node_pub": peer("d4"),
                "channel_point": format!("{pending_open}:0"), "capacity": "150000" } }],
        }),
    );
    lnd.set_answer("/v1/channels/closed", serde_json::json!({ "channels": [
        { "channel_point": format!("{open}:0"), "remote_pubkey": peer("a1"), "capacity": "500000",
          "close_height": 118, "close_type": "COOPERATIVE_CLOSE", "closing_tx_hash": close.to_string() },
        { "channel_point": format!("{}:3", "ee".repeat(32)), "remote_pubkey": peer("b2"), "capacity": "300000",
          "close_height": 119, "close_type": "REMOTE_FORCE_CLOSE", "closing_tx_hash": force.txid.to_string() },
        { "channel_point": format!("{open2}:0"), "remote_pubkey": peer("a2"), "capacity": "500000",
          "close_height": 132, "close_type": "COOPERATIVE_CLOSE", "closing_tx_hash": close2.to_string() },
    ]}));
    let mut cfg = demo_config(node.proxy());
    cfg.lightning = Some(LightningConfig {
        kind: Default::default(),
        onion: fake::FAKE_ONION.into(),
        port: testing::fake_lnd::LND_PORT,
        macaroon: Zeroizing::new(lnd.macaroon_hex()),
        rune: None,
        cert: None,
    });
    let path = TempPath::db("main_ln_channel_txs");
    let (state, jar) = unlocked(cfg, &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    put_label(
        &state,
        &jar,
        "output",
        &format!("{}:0", kyc_coin.txid),
        "Exchange #kyc",
    )
    .await
    .unwrap();
    put_label(&state, &jar, "tx", &pay.to_string(), "Shop payment")
        .await
        .unwrap();
    let tagged = |b: &TxListBody, txid: &str| -> Option<String> {
        txs(b)
            .into_iter()
            .find(|t| t.txid == txid)
            .and_then(|t| t.channel.as_ref().map(|c| c.role.as_str().to_string()))
    };
    let mut b = body(&state, &jar, params(None, None, Some("100")))
        .await
        .ok()
        .unwrap();
    for _ in 0..500 {
        let pending_ready = b.pending.as_ref().is_some_and(|p| {
            p.iter()
                .any(|r| r.txid == pending_open.to_string() && r.channel.is_some())
                && p.iter().any(|r| r.txid == pending_pay.to_string())
        });
        let pay_listed = txs(&b).into_iter().any(|t| t.txid == pay.to_string());
        if tagged(&b, &open.to_string()).is_some() && pending_ready && pay_listed {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        b = body(&state, &jar, params(None, None, Some("100")))
            .await
            .ok()
            .unwrap();
    }
    assert_eq!(tagged(&b, &open.to_string()).as_deref(), Some("open"));
    assert_eq!(tagged(&b, &close.to_string()).as_deref(), Some("close"));
    assert_eq!(tagged(&b, &sweep.to_string()).as_deref(), Some("sweep"));
    assert_eq!(
        tagged(&b, &coin.txid.to_string()),
        None,
        "an ordinary receive"
    );
    assert_eq!(
        tagged(&b, &pay.to_string()),
        None,
        "a payment spending the coin a cooperative close paid you"
    );
    let pay_row = txs(&b)
        .into_iter()
        .find(|t| t.txid == pay.to_string())
        .unwrap();
    assert_eq!(
        (pay_row.tx_type, pay_row.net, pay_row.channel.as_ref()),
        (wallet::classify::TxType::Sent, -551_000, None)
    );
    let p = b.pending.take().unwrap();
    let row = p
        .iter()
        .find(|r| r.txid == pending_open.to_string())
        .unwrap();
    assert_eq!(
        row.channel.as_ref().unwrap().role,
        lightning::channels::Role::Open
    );
    let pending_pay_row = p
        .iter()
        .find(|r| r.txid == pending_pay.to_string())
        .unwrap();
    assert_eq!(
        (
            pending_pay_row.tx_type,
            pending_pay_row.net,
            pending_pay_row.channel.as_ref()
        ),
        (wallet::classify::TxType::Sent, -151_000, None)
    );
    // Amounts unchanged: the open is your spend (500,000 to the channel + the fee).
    let open_row = txs(&b)
        .into_iter()
        .find(|t| t.txid == open.to_string())
        .unwrap();
    assert_eq!(open_row.net, -501_000);
    // The type filter: open = sent, close and sweep = received; the payment spending the
    // close's coin and the pending open and payment are sent.
    let sent = body(&state, &jar, typed("sent", None, None))
        .await
        .ok()
        .unwrap();
    assert!(txs(&sent).into_iter().any(|t| t.txid == open.to_string()));
    assert!(txs(&sent).into_iter().any(|t| t.txid == pay.to_string()));
    assert!(!txs(&sent).into_iter().any(|t| t.txid == close.to_string()));
    assert!(!txs(&sent).into_iter().any(|t| t.txid == sweep.to_string()));
    let sent_pending = sent.pending.as_ref().unwrap();
    assert!(
        sent_pending
            .iter()
            .any(|t| t.txid == pending_open.to_string())
    );
    assert!(
        sent_pending
            .iter()
            .any(|t| t.txid == pending_pay.to_string())
    );
    let received = body(&state, &jar, typed("received", None, None))
        .await
        .ok()
        .unwrap();
    assert!(
        txs(&received)
            .into_iter()
            .any(|t| t.txid == sweep.to_string())
    );
    assert!(
        !txs(&received)
            .into_iter()
            .any(|t| t.txid == open.to_string())
    );
    assert!(
        !txs(&received)
            .into_iter()
            .any(|t| t.txid == pay.to_string())
    );
    assert!(
        !received
            .pending
            .as_ref()
            .unwrap()
            .iter()
            .any(|t| t.txid == pending_pay.to_string())
    );
    // A label search with the type filter lists and counts the payment under Sent only.
    let searched = body(
        &state,
        &jar,
        TxListParams {
            q: Some("Shop payment".into()),
            tx_type: Some("sent".into()),
            ..params(None, None, Some("100"))
        },
    )
    .await
    .ok()
    .unwrap();
    let searched = serde_json::to_value(&searched).unwrap();
    let hits: Vec<String> = searched["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i.get("txid").and_then(|t| t.as_str()).map(str::to_string))
        .collect();
    assert_eq!(
        (hits, searched["match_count"].as_u64()),
        (vec![pay.to_string()], Some(1))
    );
    let searched = body(
        &state,
        &jar,
        TxListParams {
            q: Some("Shop payment".into()),
            tx_type: Some("received".into()),
            ..params(None, None, Some("100"))
        },
    )
    .await
    .ok()
    .unwrap();
    let searched = serde_json::to_value(&searched).unwrap();
    assert_eq!(
        (
            searched["items"].as_array().unwrap().len(),
            searched["match_count"].as_u64()
        ),
        (0, Some(0))
    );
    // The detail names the channel point; the payment has no channel tag.
    let d = any_detail_json(&state, &jar, &close.to_string()).await;
    assert_eq!(d["channel"]["role"], "close");
    assert_eq!(d["channel"]["channel_point"], format!("{open}:0"));
    assert_eq!(d["channel"]["capacity"], 500_000);
    let d = any_detail_json(&state, &jar, &pending_open.to_string()).await;
    assert_eq!(
        (d["pending"].clone(), d["channel"]["role"].clone()),
        (Value::Bool(true), Value::from("open"))
    );
    let d = any_detail_json(&state, &jar, &pay.to_string()).await;
    assert!(d.get("channel").is_none(), "{d}");
    let d = any_detail_json(&state, &jar, &pending_pay.to_string()).await;
    assert_eq!(d["pending"], Value::Bool(true));
    assert!(d.get("channel").is_none(), "{d}");
    // The coin history: the close's coin comes from a channel (the walk stops), the
    // funding's change is a channel open, and the payment spending the close's coin goes on
    // with the KYC coin beside it.
    let h = coin_history_json(&state, &jar, &format!("{close}:0"))
        .await
        .unwrap();
    assert_eq!(
        (h["steps"][0]["kind"].clone(), h["steps"][0]["end"].clone()),
        (Value::from("from_channel"), Value::from("channel"))
    );
    let h = coin_history_json(&state, &jar, &format!("{open}:1"))
        .await
        .unwrap();
    assert_eq!(h["steps"][0]["kind"], "channel_open");
    assert_eq!(h["steps"][0]["peer"], peer("a1"));
    let h = coin_history_json(&state, &jar, &format!("{sweep}:0"))
        .await
        .unwrap();
    assert_eq!(h["steps"][0]["kind"], "from_channel");
    let h = coin_history_json(&state, &jar, &format!("{pay}:1"))
        .await
        .unwrap();
    let payment = &h["steps"][0];
    assert_eq!(
        (&payment["kind"], &payment["count"]),
        (&Value::from("spent_together"), &Value::from(2))
    );
    let parents = payment["parents"].as_array().unwrap();
    assert_eq!(parents.len(), 2, "{h}");
    let steps = h["steps"].as_array().unwrap();
    let by_txid = |txid: &str| steps.iter().find(|s| s["txid"] == txid).unwrap();
    let closed = by_txid(&close.to_string());
    assert_eq!(
        (&closed["kind"], &closed["end"]),
        (&Value::from("from_channel"), &Value::from("channel"))
    );
    let kyc_step = by_txid(&kyc_coin.txid.to_string());
    assert_eq!(kyc_step["kind"], "received");
    let kyc_input = payment["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["coin"] == format!("{}:0", kyc_coin.txid))
        .unwrap();
    assert_eq!(kyc_input["origin"], "kyc");
    // The privacy report agrees on the same data: the payment's change takes no channel
    // note of its own, while the force close's sweep keeps its notes.
    let report = coins_privacy_json(&state, &jar).await;
    let coins: &Vec<Value> = report["coins"].as_array().unwrap();
    let change = coins
        .iter()
        .find(|c| c["txid"] == pay.to_string() && c["vout"] == 1)
        .unwrap();
    assert!(
        !change["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "ln_public_funding"),
        "the payment's change takes no channel note: {change}"
    );
    let swept = coins
        .iter()
        .find(|c| c["txid"] == sweep.to_string() && c["vout"] == 0)
        .unwrap();
    assert!(
        swept["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["kind"] == "ln_public_funding" && n["from"] == "close"),
        "a sweep keeps its notes: {swept}"
    );

    // D58: one feed — on-chain and Lightning merged by time behind one cursor.
    for _ in 0..1000 {
        if lightning_json(&state, &jar).await["history"]["payments"] == 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let id = |r: &Value| match r["source"].as_str() {
        Some("onchain") => r["txid"].as_str().unwrap().to_string(),
        _ => r["cursor"].as_str().unwrap().to_string(),
    };
    let items = |v: &Value| v["items"].as_array().unwrap().clone();
    let whole = feed(&state, &jar, "limit=200").await.ok().unwrap();
    let onchain = feed(&state, &jar, "limit=200&source=onchain")
        .await
        .ok()
        .unwrap();
    let ln_only = feed(&state, &jar, "limit=200&source=lightning")
        .await
        .ok()
        .unwrap();
    assert_eq!(
        items(&whole).len(),
        items(&onchain).len() + items(&ln_only).len(),
        "all = on-chain + Lightning"
    );
    assert_eq!(ln_items(&whole).len(), 6);
    let times: Vec<i64> = items(&whole)
        .iter()
        .map(|r| r["time"].as_i64().unwrap())
        .collect();
    assert!(
        times.windows(2).all(|w| w[0] >= w[1]),
        "newest first: {times:?}"
    );
    assert!(whole["pending"].is_array() && whole["waiting"].as_array().unwrap().len() == 1);
    // Pages of 4: every item once, in the same order; the cursor carries both positions.
    let (mut seen, mut cursor) = (Vec::new(), None::<String>);
    loop {
        let q = match &cursor {
            None => "limit=4".to_string(),
            Some(c) => format!("limit=4&before={}", c.replace('|', "%7C")),
        };
        let page = feed(&state, &jar, &q).await.ok().unwrap();
        if cursor.is_some() {
            assert!(page.get("pending").is_none() && page.get("waiting").is_none());
        }
        seen.extend(items(&page).iter().map(id));
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(seen, items(&whole).iter().map(id).collect::<Vec<_>>());
    // A wallet filter or a label search: on-chain only. The type filter maps across.
    let seg_id = wallet::config::wallet_id(&seg).unwrap();
    let one = feed(&state, &jar, &format!("wallet={seg_id}"))
        .await
        .ok()
        .unwrap();
    assert!(ln_items(&one).is_empty() && one.get("waiting").is_none());
    let searched = feed(&state, &jar, "q=savings").await.ok().unwrap();
    assert!(
        ln_items(&searched).is_empty(),
        "a search lists on-chain only"
    );
    let internal = feed(&state, &jar, "type=internal").await.ok().unwrap();
    assert_eq!(row_kinds(&internal), ["self:succeeded"]);
    let failed = feed(&state, &jar, "failed=1&limit=200").await.ok().unwrap();
    assert_eq!(ln_items(&failed).len(), 7);
    for bad in ["source=both", "source=", "failed=2", "before=o:1|l:x"] {
        assert_eq!(
            status(feed(&state, &jar, bad).await),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
}

/// The bake commands have one source (`macaroon::BAKE_COMMAND`, `BAKE_COMMAND_UMBREL`) and the
/// Core Lightning rune command one (`rune::CREATE_COMMAND`): the page's copies (Settings → Node,
/// read again by Activity's/missing-wallet notes) and the user guide's Settings part match them.
#[test]
fn the_page_shows_the_bake_commands_of_the_one_source() {
    use lightning::macaroon::{BAKE_COMMAND, BAKE_COMMAND_UMBREL};
    use lightning::rune::CREATE_COMMAND;
    for (name, doc) in [
        (
            "user-guide/settings.md",
            include_str!("../../../docs/user-guide/settings.md"),
        ),
        (
            "0060-name-b-radar.md",
            include_str!("../../../docs/adr/0060-name-b-radar.md"),
        ),
    ] {
        assert!(doc.contains(BAKE_COMMAND), "{name}: the bake command");
        assert!(
            doc.contains(BAKE_COMMAND_UMBREL),
            "{name}: the Umbrel command"
        );
    }
    assert!(
        include_str!("../../../docs/user-guide/settings.md").contains(CREATE_COMMAND),
        "user-guide/settings.md: the rune create command"
    );
    let page = include_str!("../../web/index.html");
    assert!(page.contains(&format!(
        r#"<pre class="cmd" id="ln-bake">{BAKE_COMMAND}</pre>"#
    )));
    assert!(page.contains(&format!(
        r#"<pre class="cmd" id="ln-bake-umbrel">{BAKE_COMMAND_UMBREL}</pre>"#
    )));
    assert!(page.contains(&format!(
        r#"<pre class="cmd" id="ln-rune-create">{CREATE_COMMAND}</pre>"#
    )));
}

/// A Lightning node in a vault: saved, read back by a new unlock (D38: a vault without one
/// still opens — covered by every other test).
#[test]
fn a_lightning_config_round_trips_through_the_vault_toml() {
    let mut config = demo_config("127.0.0.1:9050".into());
    config.lightning = Some(LightningConfig {
        kind: Default::default(),
        onion: fake::FAKE_ONION.into(),
        port: 8080,
        macaroon: Zeroizing::new(bitcoin::hex::DisplayHex::to_lower_hex_string(
            &testing::fake_lnd::app_macaroon()[..],
        )),
        rune: None,
        cert: Some(bitcoin::hex::DisplayHex::to_lower_hex_string(
            &TestCert::new().der[..],
        )),
    });
    let toml = toml::to_string(&config).unwrap();
    let back: Config = toml::from_str(&toml).unwrap();
    assert!(back.lightning == config.lightning);
    assert!(back.clone().validate().is_ok());
}

/// Settings → Node with a Core Lightning node (D62): the vault holds the kind, onion, port, rune
/// and certificate pin; `GET /api/config`, `GET /api/lightning` and the accounts answer never
/// carry the rune; a save of another section or another field keeps it; a broad rune is refused
/// with the reason and the create command; switching kinds needs the new kind's credential.
#[tokio::test]
async fn core_lightning_settings_save_and_never_return_the_rune() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_cln_settings");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let rune = lightning::rune::seven_method_rune();
    let cert = fake.cert();
    let add = serde_json::json!({
        "kind": "cln",
        "onion": fake::FAKE_ONION.to_uppercase(),
        "port": 3010,
        "rune": format!(" {rune} "),
        "cert": cert.pem,
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, add).await),
        StatusCode::OK
    );
    let stored = stored_lightning(&paths).expect("stored in the vault");
    assert_eq!(stored.kind, lightning::NodeKind::Cln);
    assert_eq!(stored.onion, fake::FAKE_ONION, "lowercased");
    assert_eq!(stored.port, 3010);
    assert!(stored.macaroon.is_empty(), "no macaroon for CLN");
    assert_eq!(
        stored.rune.as_deref().map(|r| r.as_str()),
        Some(rune.as_str()),
        "trimmed"
    );
    let der_hex = bitcoin::hex::DisplayHex::to_lower_hex_string(&cert.der[..]);
    assert_eq!(stored.cert.as_deref(), Some(der_hex.as_str()));

    // GET /api/config: the kind and allowed calls in CLN's names, never the rune or the cert.
    let shown = config_json(&state, &creds).await;
    assert!(!shown.contains(&rune), "GET /api/config leaks the rune");
    assert!(
        !shown.contains(&der_hex),
        "GET /api/config leaks the certificate"
    );
    let view: Value = serde_json::from_str(&shown).unwrap();
    assert_eq!(view["lightning"]["kind"], "cln");
    assert_eq!(view["lightning"]["port"], 3010);
    assert_eq!(view["lightning"]["cert_pinned"], true);
    let calls = view["lightning"]["calls"].as_array().unwrap();
    assert!(
        calls.iter().any(|c| c == "getinfo")
            && calls
                .iter()
                .any(|c| c == "listclosedchannels + listchainmoves")
            && calls.iter().any(|c| c == "listinvoices + decode"),
        "{calls:?}"
    );
    assert_eq!(
        view["lightning"]["missing"],
        serde_json::json!(["unavailable on Core Lightning"])
    );

    // The saved Core Lightning node is polled: through the fake LND's proxy only the LND port
    // answers, so clnrest is unreachable — offline, and the view carries no secret either.
    let live = wait_lightning(&state, &creds, "offline").await;
    assert_eq!(live["kind"], "cln");
    assert!(
        live["error"]
            .as_str()
            .is_some_and(|e| e.contains("could not reach your Lightning node")),
        "{live}"
    );
    let live_text = live.to_string();
    for secret in [rune.as_str(), der_hex.as_str()] {
        assert!(
            !live_text.contains(secret),
            "GET /api/lightning leaks a secret"
        );
    }
    // The accounts answer says the on-chain wallet is unavailable, naming no secret.
    let accounts = ln_accounts(&state, &creds).await.ok().unwrap();
    let accounts_text = serde_json::to_string(&accounts).unwrap();
    assert!(!accounts_text.contains(&rune), "{accounts_text}");
    assert_eq!(accounts["missing"], "unavailable on Core Lightning");
    assert_eq!(accounts["proposal"], Value::Null);

    // A Wallets-only save keeps the node as it was; so does a lightning save without a rune
    // (whether it names the kind or leaves it out to keep the stored one).
    assert_eq!(
        status(save_with(&state, &creds, &fake, Value::Null).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).unwrap() == stored);
    for port_only in [
        serde_json::json!({ "kind": "cln", "onion": fake::FAKE_ONION, "port": 3011 }),
        serde_json::json!({ "onion": fake::FAKE_ONION, "port": 3012 }),
    ] {
        assert_eq!(
            status(save_with(&state, &creds, &fake, port_only).await),
            StatusCode::OK
        );
        let moved = stored_lightning(&paths).unwrap();
        assert_eq!(moved.kind, lightning::NodeKind::Cln);
        assert_eq!(
            moved.rune.as_deref().map(|r| r.as_str()),
            Some(rune.as_str())
        );
    }
    let kept = stored_lightning(&paths).unwrap();

    // A broad rune: refused (400) with the reason and the create command, never echoing the
    // rune; the vault is unchanged.
    let broad = lightning::rune::encode_test_rune("=0&method^list|method^get|method=summary");
    let bad = serde_json::json!({ "kind": "cln", "onion": fake::FAKE_ONION, "port": 3010, "rune": broad });
    let Err(AppError(code, text)) = save_with(&state, &creds, &fake, bad).await else {
        panic!("accepted a broad rune")
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        text.contains("doesn't limit its methods")
            && text.contains(lightning::rune::CREATE_COMMAND),
        "{text}"
    );
    assert!(!text.contains(&broad), "the refusal echoes the rune");
    assert!(stored_lightning(&paths).unwrap() == kept);

    // Exactly one credential: a CLN save carrying a macaroon is refused; switching to LND
    // without its macaroon is refused (nothing is carried across kinds), with one it saves.
    let both = serde_json::json!({
        "kind": "cln", "onion": fake::FAKE_ONION, "port": 3010,
        "rune": rune, "macaroon": fake.macaroon_hex(),
    });
    let Err(AppError(code, text)) = save_with(&state, &creds, &fake, both).await else {
        panic!("accepted two credentials")
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        text.contains("a Core Lightning node uses a rune, not a macaroon"),
        "{text}"
    );
    let switch_bare = serde_json::json!({
        "kind": "lnd", "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT,
    });
    let Err(AppError(code, text)) = save_with(&state, &creds, &fake, switch_bare).await else {
        panic!("switched to LND without a macaroon")
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(text.contains("add the macaroon"), "{text}");
    assert!(stored_lightning(&paths).unwrap() == kept);
    let switch = serde_json::json!({
        "kind": "lnd", "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT,
        "macaroon": fake.macaroon_hex(),
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, switch).await),
        StatusCode::OK
    );
    let switched = stored_lightning(&paths).unwrap();
    assert_eq!(switched.kind, lightning::NodeKind::Lnd);
    assert!(switched.rune.is_none(), "the old rune is dropped");
    assert_eq!(switched.macaroon.as_str(), fake.macaroon_hex());
    let view: Value = serde_json::from_str(&config_json(&state, &creds).await).unwrap();
    assert_eq!(view["lightning"]["kind"], "lnd");
    assert_eq!(view["lightning"]["calls"].as_array().unwrap().len(), 8);
}

/// A Core Lightning node that is connected gets the same "unavailable on Core Lightning" answer
/// for the on-chain wallet as the config view, and the accounts route asks the node nothing:
/// `Call::Accounts` is never granted by a rune (D62 §7).
#[tokio::test]
async fn core_lightning_accounts_are_unavailable_without_a_request() {
    use crate::testing::fake_cln::{self, FakeCln};
    let fake = FakeCln::start(fake_cln::Mode::Normal).await;
    let dir = TempPath::dir("main_cln_accounts");
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        sse: SSE_TIMING,
        ..test_state()
    });
    let mut cfg = demo_config(fake.proxy());
    cfg.lightning = Some(LightningConfig {
        kind: lightning::NodeKind::Cln,
        onion: fake::FAKE_ONION.into(),
        port: fake_cln::CLN_PORT,
        macaroon: Zeroizing::new(String::new()),
        rune: Some(Zeroizing::new(fake.rune())),
        cert: None,
    });
    let (config, db) = {
        let paths = paths.clone();
        tokio::task::spawn_blocking(move || storage::access::create(&paths, cfg, PASS))
            .await
            .unwrap()
            .ok()
            .unwrap()
    };
    let creds = test_session(&state, config, db);
    let live = wait_lightning(&state, &creds, "connected").await;
    assert_eq!(live["kind"], "cln");
    let view: Value = serde_json::from_str(&config_json(&state, &creds).await).unwrap();
    assert_eq!(view["lightning"]["kind"], "cln");
    assert_eq!(view["lightning"]["calls"].as_array().unwrap().len(), 5);
    assert_eq!(
        view["lightning"]["missing"],
        serde_json::json!(["unavailable on Core Lightning"])
    );
    let before = fake.requests().len();
    let body = ln_accounts(&state, &creds).await.ok().unwrap();
    assert_eq!(body["missing"], "unavailable on Core Lightning");
    assert_eq!(body["proposal"], Value::Null);
    assert_eq!(
        fake.requests().len(),
        before,
        "the accounts route asked the Core Lightning node nothing"
    );
}

/// A rune that lacks one of the seven reads lists it beside the wallet's "unavailable on Core
/// Lightning" phrase, and the view's kind is `cln` (D62).
#[tokio::test]
async fn a_rune_missing_a_method_lists_it_and_keeps_the_wallet_unavailable() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_cln_rune_subset");
    let (state, creds, _paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let rune = lightning::rune::encode_test_rune(
        "=0&method=getinfo|method=listpeerchannels|method=listclosedchannels|method=listchainmoves|method=listinvoices|method=decode",
    );
    let add = serde_json::json!({
        "kind": "cln", "onion": fake::FAKE_ONION, "port": 3010, "rune": rune,
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, add).await),
        StatusCode::OK
    );
    let live = wait_lightning(&state, &creds, "offline").await;
    assert_eq!(live["kind"], "cln");
    let view: Value = serde_json::from_str(&config_json(&state, &creds).await).unwrap();
    assert_eq!(
        view["lightning"]["missing"],
        serde_json::json!(["listsendpays", "unavailable on Core Lightning"])
    );
    let calls = view["lightning"]["calls"].as_array().unwrap();
    assert!(
        calls.iter().all(|c| c != "listsendpays"),
        "the missing rune method isn't listed as allowed: {calls:?}"
    );
    let accounts = ln_accounts(&state, &creds).await.ok().unwrap();
    assert_eq!(accounts["missing"], "unavailable on Core Lightning");
    assert_eq!(accounts["proposal"], Value::Null);
}

/// Switching between LND and Core Lightning without sending a new certificate does not keep the
/// other node's pinned certificate: a pin matches byte for byte, so it could only fail. A save
/// of the same kind without a certificate keeps the stored pin.
#[tokio::test]
async fn switching_kinds_does_not_keep_the_other_nodes_certificate() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_kind_switch_cert");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let lnd = serde_json::json!({
        "kind": "lnd", "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT,
        "macaroon": fake.macaroon_hex(), "cert": fake.cert().pem,
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, lnd).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).unwrap().cert.is_some());
    let lnd_again = serde_json::json!({
        "kind": "lnd", "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT,
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, lnd_again).await),
        StatusCode::OK
    );
    assert!(
        stored_lightning(&paths).unwrap().cert.is_some(),
        "the LND certificate is dropped for the same kind"
    );
    let cln = serde_json::json!({
        "kind": "cln", "onion": fake::FAKE_ONION, "port": 3010,
        "rune": lightning::rune::seven_method_rune(),
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, cln).await),
        StatusCode::OK
    );
    assert!(
        stored_lightning(&paths).unwrap().cert.is_none(),
        "the LND certificate is still pinned for the Core Lightning node"
    );
    let cln_cert = serde_json::json!({
        "kind": "cln", "onion": fake::FAKE_ONION, "port": 3010,
        "cert": fake.cert().pem,
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, cln_cert).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).unwrap().cert.is_some());
    let lnd_switch = serde_json::json!({
        "kind": "lnd", "onion": fake::FAKE_ONION, "port": testing::fake_lnd::LND_PORT,
        "macaroon": fake.macaroon_hex(),
    });
    assert_eq!(
        status(save_with(&state, &creds, &fake, lnd_switch).await),
        StatusCode::OK
    );
    assert!(
        stored_lightning(&paths).unwrap().cert.is_none(),
        "the Core Lightning certificate is still pinned for the LND node"
    );
}

// A Lightning save and removal send the config revision the page read: a removal based on
// settings before another save is refused and keeps the node; with a fresh read it removes it.
#[tokio::test]
async fn a_lightning_save_and_removal_use_the_current_revision() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_save_revision");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let view = |v: String| serde_json::from_str::<Value>(&v).unwrap();
    let a = view(config_json(&state, &creds).await);
    assert_eq!(a["revision"].as_u64(), Some(0));
    assert_eq!(a["lightning"], Value::Null);

    // Save the node with the revision the page read.
    let add = serde_json::json!({
        "onion": fake::FAKE_ONION,
        "port": testing::fake_lnd::LND_PORT,
        "macaroon": fake.macaroon_hex(),
    });
    assert_eq!(
        status(page_save(&state, &creds, &a, serde_json::json!({ "lightning": add })).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).is_some(), "the node is stored");

    // Read again with the node in force, then another section's save changes the settings.
    let b = view(config_json(&state, &creds).await);
    assert_eq!(b["revision"].as_u64(), Some(1));
    assert!(b["lightning"].is_object());
    assert_eq!(
        status(
            page_save(
                &state,
                &creds,
                &b,
                serde_json::json!({ "auto_lock_minutes": 30 })
            )
            .await
        ),
        StatusCode::OK
    );

    // Removing the node from the old read is refused; the node stays.
    let remove = serde_json::json!({ "lightning": { "remove": true } });
    assert_eq!(
        status(page_save(&state, &creds, &b, remove.clone()).await),
        StatusCode::CONFLICT
    );
    assert!(
        stored_lightning(&paths).is_some(),
        "the stale removal changed nothing"
    );

    // A fresh read removes it.
    let fresh = view(config_json(&state, &creds).await);
    assert_eq!(fresh["revision"].as_u64(), Some(2));
    assert_eq!(
        status(page_save(&state, &creds, &fresh, remove).await),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).is_none());
    lock_session(&state).await;
}

// A stale Lightning change is refused with 409 before validation, even when the payload
// would fail validation against the config now in force: a port-only change after another
// tab removed the node would otherwise answer 400 "add the macaroon" and never reload the page.
#[tokio::test]
async fn a_stale_lightning_change_is_refused_before_validation() {
    let fake = FakeLnd::start(Mode::Normal).await;
    let dir = TempPath::dir("main_ln_stale_before_validation");
    let (state, creds, paths) = lightning_session(&fake, &dir, SSE_TIMING).await;
    let view = |v: String| serde_json::from_str::<Value>(&v).unwrap();

    // Add the node, then read the settings with it in force.
    let a = view(config_json(&state, &creds).await);
    let add = serde_json::json!({
        "onion": fake::FAKE_ONION,
        "port": testing::fake_lnd::LND_PORT,
        "macaroon": fake.macaroon_hex(),
    });
    assert_eq!(
        status(page_save(&state, &creds, &a, serde_json::json!({ "lightning": add })).await),
        StatusCode::OK
    );
    let tab_a = view(config_json(&state, &creds).await);
    assert_eq!(tab_a["revision"].as_u64(), Some(1));
    assert!(tab_a["lightning"].is_object());

    // Another tab removes the node from its fresh read.
    let tab_b = view(config_json(&state, &creds).await);
    assert_eq!(
        status(
            page_save(
                &state,
                &creds,
                &tab_b,
                serde_json::json!({ "lightning": { "remove": true } })
            )
            .await
        ),
        StatusCode::OK
    );
    assert!(stored_lightning(&paths).is_none());

    // Tab A changes only its node's port from the old read: stale, so 409 before validation
    // (not the 400 a missing macaroon would give against the config now in force).
    let port_only = serde_json::json!({ "lightning": { "onion": fake::FAKE_ONION, "port": 8081 } });
    let answer = page_save(&state, &creds, &tab_a, port_only).await;
    assert_eq!(
        answer.err().map(|AppError(code, text)| (code, text)),
        Some((StatusCode::CONFLICT, SETTINGS_CHANGED.into()))
    );
    assert!(stored_lightning(&paths).is_none());
    lock_session(&state).await;
}
