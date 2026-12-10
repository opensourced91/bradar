//! Setup, unlock, lock and auto-lock; the KDF slot and blocking work; the engine stopping with the session.

use super::*;

// A second KDF attempt while one runs is refused with 429.
#[test]
fn kdf_permit_is_single_flight() {
    let state = test_state();
    let held = kdf_permit(&state).ok().unwrap();
    assert!(matches!(
        kdf_permit(&state),
        Err(AppError(StatusCode::TOO_MANY_REQUESTS, _))
    ));
    drop(held);
    assert!(kdf_permit(&state).is_ok());
}

// ---- /api/transactions (D25), called as handlers: gate, validation, and end to end ----

// Aborting the request (dropping the handler future) must NOT free the slot while the
// blocking work still runs — the task owns the permit.
#[tokio::test]
async fn run_blocking_holds_the_guard_until_work_ends() {
    let state = Arc::new(test_state());
    let permit = kdf_permit(&state).ok().unwrap();
    let handler = tokio::spawn(run_blocking(permit, || {
        std::thread::sleep(Duration::from_millis(300))
    }));
    tokio::time::sleep(Duration::from_millis(50)).await;
    handler.abort(); // the client went away
    assert!(kdf_permit(&state).is_err()); // still busy: the work is running
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(kdf_permit(&state).is_ok()); // freed once the work finished
}

// R-10: only two jobs fit this test's whole-history slots. A third waits outside the blocking
// pool until one of the first two finishes; the barrier makes both hold their slots meanwhile.
#[tokio::test]
async fn whole_history_work_is_bounded() {
    let state = Arc::new(AppState {
        history_work: Arc::new(Semaphore::new(2)),
        ..test_state()
    });
    let (started_tx, mut started_rx) = tokio::sync::mpsc::channel(3);
    let gate = Arc::new(std::sync::Barrier::new(3));
    let mut handles = Vec::new();
    for _ in 0..2 {
        let state = Arc::clone(&state);
        let started = started_tx.clone();
        let gate = Arc::clone(&gate);
        handles.push(tokio::spawn(async move {
            run_history(&state, move || {
                started.try_send(()).unwrap();
                gate.wait();
            })
            .await
        }));
    }
    started_rx.recv().await.unwrap();
    started_rx.recv().await.unwrap();
    let remaining = state.history_work.available_permits();

    let third_state = Arc::clone(&state);
    let third_started = started_tx.clone();
    let third = tokio::spawn(async move {
        run_history(&third_state, move || {
            third_started.try_send(()).unwrap();
        })
        .await
    });
    let release = Arc::clone(&gate);
    tokio::task::spawn_blocking(move || release.wait())
        .await
        .unwrap();
    assert!(third.await.unwrap().is_ok());
    for handle in handles {
        assert!(handle.await.unwrap().is_ok());
    }
    assert!(started_rx.recv().await.is_some());
    assert_eq!(remaining, 0, "two running jobs must exhaust both slots");
    assert_eq!(state.history_work.available_permits(), 2);
}

// ---- the live engine and idle auto-lock in the HTTP layer (D27, D28) ----

// Lock (the Lock button's POST /logout): the session is gone, the engine stopped promptly
// and its connection closed — the response never waits long.
#[tokio::test]
async fn lock_stops_the_engine_promptly() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_lock_engine");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    assert_eq!(node.clients(), 1);
    let started = Instant::now();
    let _ = logout(State(Arc::clone(&state)), jar.clone(), CookieJar::new()).await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
    assert!(locked(&state.unlocked).is_none());
    wait_no_clients(&node).await;
    assert_eq!(
        status(
            live_status(State(Arc::clone(&state)), jar)
                .await
                .map(|_| ())
        ),
        StatusCode::UNAUTHORIZED
    );
}

// Engine removal is scoped to the session's DB: another handle cannot make the current
// session lose its engine, independently of the save's earlier identity check.
#[tokio::test]
async fn take_engine_ignores_another_sessions_db() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_take_engine_scoped");
    let (state, _jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let other_db = Arc::new(Mutex::new(Connection::open_in_memory().unwrap()));
    assert!(take_engine(&state, &other_db).is_none());
    assert!(live_view(&state).is_some(), "the engine stays in place");
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

#[test]
fn idle_too_long_adds_the_heartbeat_grace() {
    let t0 = Instant::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    assert!(!idle_too_long(t0, at(60), 1));
    assert!(!idle_too_long(t0, at(120), 1)); // 1 min + 1 min grace: not yet
    assert!(idle_too_long(t0, at(121), 1));
    assert!(!idle_too_long(t0, at(15 * 60 + 60), 15));
    assert!(idle_too_long(t0, at(15 * 60 + 61), 15));
    assert!(!idle_too_long(at(10), t0, 1)); // a clock that went "backwards" is not idle
}

// Auto-lock (fake clock): not before the setting (+ grace), then exactly the Lock path —
// session gone, engine stopped, connection closed.
#[tokio::test]
async fn auto_lock_locks_after_the_idle_time_and_stops_the_engine() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_auto_lock");
    let mut cfg = demo_config(node.proxy());
    cfg.auto_lock_minutes = 1;
    let (state, _jar) = unlocked(cfg, &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let last = *locked(&state.last_activity);
    assert!(!auto_lock_tick(&state, last + Duration::from_secs(119)).await);
    assert!(locked(&state.unlocked).is_some());
    let started = Instant::now();
    assert!(auto_lock_tick(&state, last + Duration::from_secs(121)).await);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(locked(&state.unlocked).is_none());
    wait_no_clients(&node).await;
    assert!(!auto_lock_tick(&state, last + Duration::from_secs(9_999)).await); // nothing to lock
}

// Only human activity counts: POST /api/activity resets the idle timer; GETs (even the
// ones a page polls) never do. Locked → 401 and no reset.
#[tokio::test]
async fn activity_resets_the_timer_and_gets_do_not() {
    let path = TempPath::db("main_activity");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let set_old = |state: &AppState| {
        let old = Instant::now() - Duration::from_secs(5);
        *locked(&state.last_activity) = old;
        old
    };
    let old = set_old(&state);
    let s = || State(Arc::clone(&state));
    let _ = portfolio_stored(s(), jar.clone()).await;
    let _ = live_status(s(), jar.clone()).await;
    let _ = get_config(s(), jar.clone()).await;
    let _ = history(s(), jar.clone()).await;
    let _ = page(&state, &jar, params(None, None, None)).await;
    assert_eq!(*locked(&state.last_activity), old);

    assert_eq!(
        activity(s(), Creds::default()).await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(*locked(&state.last_activity), old);
    assert_eq!(activity(s(), jar.clone()).await, StatusCode::NO_CONTENT);
    assert!(*locked(&state.last_activity) > old);

    // A user-initiated POST counts too (here: Rescan).
    let old = set_old(&state);
    let _ = rescan_now(s(), jar.clone()).await;
    assert!(*locked(&state.last_activity) > old);
    // An open event stream never does (D30).
    let old = set_old(&state);
    let _ = events(s(), jar.clone()).await;
    assert_eq!(*locked(&state.last_activity), old);
}

// D49: a wallet recorded as chain 0 before its marker → the unlock reconcile fixes it too
// (a save whose rewrite failed is finished there); aligned, nothing changes.
#[test]
fn the_unlock_reconcile_aligns_a_wallets_chain() {
    let path = TempPath::db("main_align_unlock");
    let mut db = storage::store::open(&path, &storage::db_key::DbKey::test()).unwrap();
    let change_d = format!("wpkh({}/1/*)", fake::TEST_XPUB);
    let id = wallet::config::wallet_id(&change_d).unwrap();
    let address = fake::address(&change_d, 0, 0).to_string();
    storage::store::record_addresses(
        &mut db,
        &[storage::store::OwnedAddress {
            address,
            wallet_id: id.clone(),
            chain: 0,
            index: 0,
        }],
    )
    .unwrap();
    let mut cfg = demo_config("127.0.0.1:9".into());
    cfg.wallets = vec![Wallet::new("c", change_d)];
    reconcile_ownership(&mut db, &cfg);
    assert_eq!(
        storage::store::used_indices(&db, &id, 0).unwrap(),
        [0],
        "unmarked: receive"
    );
    cfg.wallets[0].chain = Some(wallet::config::ChainRole::Change);
    reconcile_ownership(&mut db, &cfg);
    assert_eq!(storage::store::used_indices(&db, &id, 1).unwrap(), [0]);
    assert_eq!(
        storage::ownership::align_chains(&mut db, &cfg).unwrap(),
        0,
        "aligned: no change"
    );
}

// D44: unlock sets the per-port cookie `bt_session_<port>` and returns the page key in
// its body (never in a cookie); the key and the token are different secrets.
#[tokio::test]
async fn unlock_returns_the_page_key_and_a_per_port_cookie() {
    let dir = TempPath::dir("main_unlock_key");
    let mut state = test_state();
    state.paths = Paths::in_dir(dir.to_path_buf());
    state.cookie_name = cookie_name(47123);
    let state = Arc::new(state);
    let created = storage::access::create(&state.paths, demo_config("127.0.0.1:9".into()), PASS);
    assert!(created.is_ok());
    drop(created);
    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let (jar, Json(key)) = unlock(State(Arc::clone(&state)), CookieJar::new(), form)
        .await
        .ok()
        .unwrap();
    let cookie = jar.get("bt_session_47123").unwrap();
    assert!(jar.get("session").is_none());
    assert_eq!(key.key.len(), 64);
    assert_ne!(cookie.value(), key.key);
    assert_eq!(cookie.http_only(), Some(true));
    let creds = creds_of(&state, &jar, key.key);
    assert!(session_config(&state, &creds).is_some());
    lock_session(&state).await;
}

// D47: the app stopped in the middle of a write — `history.db-journal` is hot. Unlocking
// over HTTP answers 200 (it answered 500 "attempt to write a readonly database" on every
// try before), and the unfinished write is gone.
#[tokio::test]
async fn unlock_recovers_a_db_left_with_a_hot_journal() {
    let made = TempPath::dir("main_hot_made");
    let dir = TempPath::dir("main_hot_copy");
    let config = demo_config("127.0.0.1:9".into());
    let (_, db) = storage::access::create(&Paths::in_dir(made.to_path_buf()), config, PASS)
        .ok()
        .unwrap();
    let made_paths = Paths::in_dir(made.to_path_buf());
    let copy = storage::store::hot_journal_copy(&db, &made_paths.db, &dir);
    drop(db);
    let copy_paths = Paths::in_dir(dir.to_path_buf());
    std::fs::copy(&made_paths.vault, &copy_paths.vault).unwrap();
    assert!(storage::store::journal_of(&copy).exists());

    let mut state = test_state();
    state.paths = copy_paths;
    let state = Arc::new(state);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let body = format!("passphrase={}", PASS.replace(' ', "+"));
    let request = format!(
        "POST /unlock HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    let r = http(addr, &request, "\"key\"").await;
    assert!(r.starts_with("HTTP/1.1 200"), "{r}");
    assert!(!storage::store::journal_of(&copy).exists());
    // Clone the `Arc` out, so the session lock is released before the DB lock is taken.
    let db = Arc::clone(&locked(&state.unlocked).as_ref().unwrap().db);
    let unfinished: i64 = locked(&db)
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key LIKE 'uncommitted-%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unfinished, 0);
    lock_session(&state).await;
}

// R-09: the first setup holds the single-flight slot throughout validation, so a concurrent
// setup is refused before it can repeat that expensive work.
#[tokio::test]
async fn concurrent_setup_is_refused_before_validation() {
    let dir = TempPath::dir("main_setup_validation_permit");
    let state = Arc::new(AppState {
        paths: Paths::in_dir(dir.to_path_buf()),
        ..test_state()
    });
    let body = || {
        let cfg = demo_config("127.0.0.1:9".into());
        let value = serde_json::json!({
            "passphrase": PASS,
            "wallets": cfg.wallets.iter()
                .map(|w| serde_json::json!({"name": w.name, "descriptor": w.descriptor}))
                .collect::<Vec<_>>(),
            "tor_proxy": cfg.tor_proxy,
            "electrum_onion": cfg.electrum_onion,
            "electrum_port": cfg.electrum_port,
            "gap_limit": cfg.gap_limit,
        });
        axum::body::Bytes::from(serde_json::to_vec(&value).unwrap())
    };
    let (reached_tx, reached) = tokio::sync::oneshot::channel();
    let (release, release_rx) = tokio::sync::oneshot::channel();
    *locked(&state.setup_validation_pause) = Some(SavePause {
        reached: reached_tx,
        release: release_rx,
    });

    let first = tokio::spawn(setup(State(Arc::clone(&state)), CookieJar::new(), body()));
    reached.await.unwrap();
    let second_status = status(setup(State(Arc::clone(&state)), CookieJar::new(), body()).await);
    release.send(()).unwrap();
    let first_status = status(first.await.unwrap());
    lock_session(&state).await;

    assert_eq!(first_status, StatusCode::OK);
    assert_eq!(second_status, StatusCode::TOO_MANY_REQUESTS);
}

// D44: setup refuses an existing vault before it parses anything (even a body that is
// not JSON), and its body is capped at 256 KiB (413).
#[tokio::test]
async fn setup_refuses_an_existing_vault_first_and_caps_its_body() {
    let dir = TempPath::dir("main_setup_gate");
    let mut state = test_state();
    state.paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(state);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let head = |len: usize| {
        format!(
            "POST /setup HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
             Content-Type: application/json\r\nContent-Length: {len}\r\n\
             Connection: close\r\n\r\n"
        )
    };
    let big = vec![b' '; CONFIG_BODY_LIMIT + 1];
    let r = http_with_body(addr, head(big.len()), big).await;
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    let r = http_with_body(addr, head(3), b"{x}".to_vec()).await;
    assert!(r.starts_with("HTTP/1.1 400"), "no vault yet: parsed → {r}");
    let created = storage::access::create(&state.paths, demo_config("127.0.0.1:9".into()), PASS);
    assert!(created.is_ok());
    drop(created);
    let r = http_with_body(addr, head(3), b"{x}".to_vec()).await;
    assert!(r.starts_with("HTTP/1.1 409"), "{r}");
}

// ---- Lightning (D45): settings through the config route, the gated view, the nudge ----
