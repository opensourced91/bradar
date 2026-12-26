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
    let t0 = Moment::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    assert!(!idle_too_long(t0, at(60), 1));
    assert!(!idle_too_long(t0, at(120), 1)); // 1 min + 1 min grace: not yet
    assert!(idle_too_long(t0, at(121), 1));
    assert!(!idle_too_long(t0, at(15 * 60 + 60), 15));
    assert!(idle_too_long(t0, at(15 * 60 + 61), 15));
    assert!(!idle_too_long(at(10), t0, 1)); // a clock that went "backwards" is not idle
}

// Eight hours asleep: the uptime clock barely moves, the wall clock counts them.
#[tokio::test]
async fn auto_lock_counts_the_time_asleep() {
    let path = TempPath::db("main_auto_lock_sleep");
    let (state, _jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let last = *locked(&state.last_activity);
    let after = |uptime, wall: i64| Moment {
        uptime: last.uptime + Duration::from_secs(uptime),
        wall: if wall < 0 {
            last.wall - Duration::from_secs(wall.unsigned_abs())
        } else {
            last.wall + Duration::from_secs(wall.unsigned_abs())
        },
    };
    let limit = demo_config("127.0.0.1:9".into()).auto_lock_minutes;
    assert!(!idle_too_long(last, after(70, 70), limit));
    // The wall clock set back neither locks early nor extends the session.
    assert!(!idle_too_long(last, after(70, -3_600), limit));
    assert!(idle_too_long(last, after(17 * 60, -3_600), limit));
    assert!(auto_lock_tick(&state, after(70, 8 * 3_600)).await);
    assert!(locked(&state.unlocked).is_none());
}

// The first mouse move after a sleep must not renew a session that is already due: the gate
// locks it through the ordinary Lock path before the handler runs, whatever the request is.
#[tokio::test]
async fn an_activity_report_cannot_renew_an_overdue_session() {
    let path = TempPath::db("main_auto_lock_overdue");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    locked(&state.last_activity).wall -= Duration::from_secs(8 * 3_600);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let r = http(
        addr,
        &format!(
            "POST /api/activity HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n{}Content-Length: 0\r\nConnection: close\r\n\r\n",
            session_headers(&state, &jar)
        ),
        "\r\n\r\n",
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert!(locked(&state.unlocked).is_none());

    // A read is no different: it answers 401 and the session is gone.
    let path = TempPath::db("main_auto_lock_overdue_get");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    locked(&state.last_activity).wall -= Duration::from_secs(8 * 3_600);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let r = http(
        addr,
        &format!(
            "GET /api/live HTTP/1.1\r\nHost: {host}\r\n{}Connection: close\r\n\r\n",
            session_headers(&state, &jar)
        ),
        "\r\n\r\n",
    )
    .await;
    assert!(r.starts_with("HTTP/1.1 401"), "{r}");
    assert!(locked(&state.unlocked).is_none());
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
        let old = Moment::now() - Duration::from_secs(5);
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

// A failed ownership reconcile keeps the removal mark for the next unlock; the retry finishes
// the purge and clears it.
#[test]
fn a_failed_wallet_reconcile_keeps_the_mark_for_the_next_unlock() {
    let path = TempPath::db("main_failed_reconcile_mark");
    let mut db = storage::store::open(&path, &storage::db_key::DbKey::test()).unwrap();
    let mut cfg = demo_config("127.0.0.1:9".into());
    cfg.wallets.truncate(1);
    storage::store::record_addresses(
        &mut db,
        &[storage::store::OwnedAddress {
            address: "d1".into(),
            wallet_id: "dropped1".into(),
            chain: 0,
            index: 0,
        }],
    )
    .unwrap();
    storage::store::set_pending_forget(
        &db,
        &std::collections::BTreeSet::from(["dropped1".to_string()]),
    )
    .unwrap();
    db.execute_batch(
        "CREATE TEMP TRIGGER no_purge BEFORE DELETE ON addresses \
         BEGIN SELECT RAISE(ABORT, 'forced'); END;",
    )
    .unwrap();
    reconcile_ownership(&mut db, &cfg);
    assert!(
        storage::store::pending_forget(&db)
            .unwrap()
            .contains("dropped1"),
        "a failed reconcile must keep the mark"
    );
    db.execute_batch("DROP TRIGGER no_purge").unwrap();
    reconcile_ownership(&mut db, &cfg);
    assert!(storage::store::recorded_wallet_ids(&db).unwrap().is_empty());
    assert!(storage::store::pending_forget(&db).unwrap().is_empty());
}

// A failed Lightning reconcile keeps its mark for the next unlock; the retry deletes the rows
// and clears it.
#[test]
fn a_failed_lightning_reconcile_keeps_the_mark_for_the_next_unlock() {
    let path = TempPath::db("main_failed_ln_reconcile_mark");
    let mut db = storage::store::open(&path, &storage::db_key::DbKey::test()).unwrap();
    let cfg = demo_config("127.0.0.1:9".into());
    db.execute(
        "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
         status, created) VALUES ('02aa', 1, 'ab', 1000, 0, 'succeeded', 1700000000)",
        [],
    )
    .unwrap();
    storage::store::set_pending_forget(
        &db,
        &std::collections::BTreeSet::from([storage::store::FORGET_LIGHTNING.to_string()]),
    )
    .unwrap();
    db.execute_batch(
        "CREATE TEMP TRIGGER no_ln_purge BEFORE DELETE ON ln_payments \
         BEGIN SELECT RAISE(ABORT, 'forced'); END;",
    )
    .unwrap();
    reconcile_ownership(&mut db, &cfg);
    assert!(
        storage::store::pending_forget(&db)
            .unwrap()
            .contains(storage::store::FORGET_LIGHTNING),
        "a failed Lightning reconcile must keep the mark"
    );
    db.execute_batch("DROP TRIGGER no_ln_purge").unwrap();
    reconcile_ownership(&mut db, &cfg);
    let left: i64 = db
        .query_row("SELECT COUNT(*) FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    assert!(storage::store::pending_forget(&db).unwrap().is_empty());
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

// An older vault.age (same DB key) put back beside a newer history.db unlocks with a refusal
// that changes nothing — history, labels and Lightning rows stay — and says what to do; the
// newer vault opens everything again.
#[tokio::test]
async fn unlocking_with_an_older_vault_changes_nothing_and_says_what_to_do() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let lnd = testing::fake_lnd::FakeLnd::start(testing::fake_lnd::Mode::Normal).await;
    node.forward(testing::fake_lnd::LND_PORT, lnd.server());
    let dir = TempPath::dir("older_vault_unlock");
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    // Setup with wallet A (Taproot) only; keep a copy of the vault from that moment.
    let mut cfg = demo_config(node.proxy());
    let segwit = cfg.wallets.remove(0);
    let (config, db) = storage::access::create(&paths, cfg.clone(), PASS)
        .ok()
        .unwrap();
    let old_vault = std::fs::read(&paths.vault).unwrap();
    let creds = test_session(&state, config, db);
    wait_view(&state, "live", |v| v.phase == "live").await;
    // Later: wallet B (Segwit) and a Lightning node are added through the real config save.
    let mut wallets = cfg.wallets.clone();
    wallets.push(segwit);
    let body = serde_json::json!({
        "passphrase": PASS,
        "wallets": wallets,
        "tor_proxy": cfg.tor_proxy,
        "electrum_onion": cfg.electrum_onion,
        "electrum_port": cfg.electrum_port,
        "gap_limit": cfg.gap_limit,
        "lightning": {
            "onion": fake::FAKE_ONION,
            "port": testing::fake_lnd::LND_PORT,
            "macaroon": lnd.macaroon_hex(),
        },
    });
    let saved = save_config_current(
        State(Arc::clone(&state)),
        creds.clone(),
        Json(serde_json::from_value(body).unwrap()),
    )
    .await;
    assert_eq!(status(saved), StatusCode::OK);
    let count = |paths: &Paths, sql: &str| -> i64 {
        let key = storage::vault::load(&paths.vault, PASS).unwrap().db_key;
        let conn = storage::store::open(&paths.db, &key).unwrap();
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    };
    const LN: &str = "SELECT (SELECT COUNT(*) FROM ln_payments) + (SELECT COUNT(*) FROM \
                      ln_invoices) + (SELECT COUNT(*) FROM ln_channel_txs)";
    for _ in 0..1000 {
        if count(&paths, LN) >= 22 && count(&paths, "SELECT COUNT(*) FROM txs") >= 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let a = fake::address(&fake::taproot_descriptor(), 0, 2).to_string();
    let b = fake::address(&fake::segwit_descriptor(), 0, 1).to_string();
    for (address, label) in [(&a, "label of A"), (&b, "label of B")] {
        let body = serde_json::json!({"type": "addr", "ref": address, "label": label});
        let r = server::routes::labels::save(
            State(Arc::clone(&state)),
            creds.clone(),
            Ok(Json(serde_json::from_value(body).unwrap())),
        )
        .await;
        assert!(r.is_ok());
    }
    lock_session(&state).await;
    let new_vault = std::fs::read(&paths.vault).unwrap();
    let show = || {
        (
            count(&paths, "SELECT COUNT(DISTINCT wallet_id) FROM addresses"),
            count(&paths, "SELECT COUNT(*) FROM txs"),
            count(&paths, "SELECT COUNT(*) FROM labels"),
            count(&paths, LN),
        )
    };
    let before = show();
    assert_eq!(before, (2, 5, 2, 22));
    let history_before = std::fs::read(&paths.db).unwrap();
    // Only the old vault is put back; the node is stopped, so nothing could be refetched.
    std::fs::write(&paths.vault, &old_vault).unwrap();
    drop(node);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let form = format!("passphrase={}", PASS.replace(' ', "+"));
    let request = format!(
        "POST /unlock HTTP/1.1\r\nHost: {host}\r\nOrigin: http://{host}\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{form}",
        form.len()
    );
    let answer = http(addr, &request, "\"key\"").await;
    assert_eq!(
        show(),
        before,
        "unlocking with the older vault changed the history"
    );
    assert_eq!(
        std::fs::read(&paths.db).unwrap(),
        history_before,
        "the refusal changed history.db"
    );
    assert!(locked(&state.unlocked).is_none(), "no session may open");
    assert!(
        answer.starts_with("HTTP/1.1 428"),
        "expected a refusal, got: {answer}"
    );
    let body = answer.split("\r\n\r\n").nth(1).unwrap_or("");
    assert!(body.contains("Nothing was changed"), "{body}");
    assert!(body.contains("Backup and restore"), "{body}");
    assert!(body.contains("1 wallet"), "{body}");
    assert!(body.contains("Lightning history"), "{body}");
    // Put the newer vault back: everything is still there and unlocks.
    std::fs::write(&paths.vault, &new_vault).unwrap();
    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let opened = unlock(State(Arc::clone(&state)), CookieJar::new(), form).await;
    assert!(opened.is_ok(), "the newer vault did not unlock");
    assert_eq!(show(), before, "the data must still be there");
    lock_session(&state).await;
}

// A confirmed removal whose save was interrupted after the vault write is finished at the next
// unlock without a question, and its mark is cleared.
#[tokio::test]
async fn an_interrupted_removal_is_finished_at_the_next_unlock_and_its_mark_cleared() {
    let dir = TempPath::dir("interrupted_removal_unlock");
    let paths = Paths::in_dir(dir.to_path_buf());
    let old = demo_config("127.0.0.1:9".into());
    let keep = old.wallets[0].clone();
    let drop_me = old.wallets[1].clone();
    let drop_id = drop_me.id().unwrap();
    let keep_id = keep.id().unwrap();
    let (_, mut conn) = storage::access::create(&paths, old.clone(), PASS)
        .ok()
        .unwrap();
    let owned = |address: &str, w: &Wallet| storage::store::OwnedAddress {
        address: address.into(),
        wallet_id: w.id().unwrap(),
        chain: 0,
        index: 0,
    };
    storage::store::record_addresses(&mut conn, &[owned("k1", &keep), owned("d1", &drop_me)])
        .unwrap();
    conn.execute(
        "INSERT INTO labels (type, ref, label, wallet_id) VALUES \
         ('addr', 'k1', 'kept', ?1), ('addr', 'd1', 'dropped', ?2)",
        [&keep_id, &drop_id],
    )
    .unwrap();
    let key = storage::vault::load(&paths.vault, PASS).unwrap().db_key;
    let mut new = old;
    new.wallets.truncate(1);
    storage::vault::save(
        &paths.vault,
        &storage::vault::VaultContents::new(new, key.clone()),
        PASS,
    )
    .unwrap();
    storage::store::set_pending_forget(&conn, &std::collections::BTreeSet::from([drop_id.clone()]))
        .unwrap();
    drop(conn);
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let opened = unlock(
        State(Arc::clone(&state)),
        CookieJar::new(),
        Form(UnlockForm {
            passphrase: PASS.into(),
        }),
    )
    .await;
    assert!(opened.is_ok(), "an interrupted removal must not be refused");
    lock_session(&state).await;
    let conn = storage::store::open(&paths.db, &key).unwrap();
    assert_eq!(
        storage::store::recorded_wallet_ids(&conn).unwrap(),
        vec![keep_id]
    );
    let left: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM labels WHERE label = 'dropped'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
    assert!(storage::store::pending_forget(&conn).unwrap().is_empty());
}

// A mark written before a vault write that never happened names a wallet the vault still lists:
// unlock keeps everything, purges nothing, and clears the mark.
#[tokio::test]
async fn a_mark_before_the_vault_write_is_cleared_at_unlock_without_a_purge() {
    let dir = TempPath::dir("unlock_mark_before_vault");
    let paths = Paths::in_dir(dir.to_path_buf());
    let old = demo_config("127.0.0.1:9".into());
    let keep = old.wallets[0].clone();
    let drop_me = old.wallets[1].clone();
    let keep_id = keep.id().unwrap();
    let drop_id = drop_me.id().unwrap();
    let (_, mut conn) = storage::access::create(&paths, old, PASS).ok().unwrap();
    let owned = |address: &str, w: &Wallet| storage::store::OwnedAddress {
        address: address.into(),
        wallet_id: w.id().unwrap(),
        chain: 0,
        index: 0,
    };
    storage::store::record_addresses(&mut conn, &[owned("k1", &keep), owned("d1", &drop_me)])
        .unwrap();
    conn.execute(
        "INSERT INTO labels (type, ref, label, wallet_id) VALUES \
         ('addr', 'k1', 'kept', ?1), ('addr', 'd1', 'dropped', ?2)",
        [&keep_id, &drop_id],
    )
    .unwrap();
    storage::store::set_pending_forget(&conn, &std::collections::BTreeSet::from([drop_id.clone()]))
        .unwrap();
    let key = storage::vault::load(&paths.vault, PASS).unwrap().db_key;
    drop(conn);
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let opened = unlock(
        State(Arc::clone(&state)),
        CookieJar::new(),
        Form(UnlockForm {
            passphrase: PASS.into(),
        }),
    )
    .await;
    assert!(opened.is_ok());
    lock_session(&state).await;
    let conn = storage::store::open(&paths.db, &key).unwrap();
    let mut ids = storage::store::recorded_wallet_ids(&conn).unwrap();
    ids.sort();
    let mut both = vec![keep_id, drop_id];
    both.sort();
    assert_eq!(ids, both);
    let labels: i64 = conn
        .query_row("SELECT COUNT(*) FROM labels", [], |r| r.get(0))
        .unwrap();
    assert_eq!(labels, 2);
    assert!(storage::store::pending_forget(&conn).unwrap().is_empty());
}

// A Lightning purge interrupted after the wallet purge committed is finished at the next
// unlock, leaving the mark clear.
#[tokio::test]
async fn a_lightning_removal_left_unpurged_finishes_at_unlock() {
    let dir = TempPath::dir("interrupted_ln_unlock");
    let paths = Paths::in_dir(dir.to_path_buf());
    let old = demo_config("127.0.0.1:9".into());
    let keep = old.wallets[0].clone();
    let keep_id = keep.id().unwrap();
    let (_, mut conn) = storage::access::create(&paths, old.clone(), PASS)
        .ok()
        .unwrap();
    storage::store::record_addresses(
        &mut conn,
        &[storage::store::OwnedAddress {
            address: "k1".into(),
            wallet_id: keep_id.clone(),
            chain: 0,
            index: 0,
        }],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO ln_payments (node_pubkey, idx, payment_hash, amount_msat, fee_msat, \
         status, created) VALUES ('02aa', 1, 'ab', 1000, 0, 'succeeded', 1700000000)",
        [],
    )
    .unwrap();
    let key = storage::vault::load(&paths.vault, PASS).unwrap().db_key;
    let mut new = old;
    new.wallets.truncate(1);
    storage::vault::save(
        &paths.vault,
        &storage::vault::VaultContents::new(new, key.clone()),
        PASS,
    )
    .unwrap();
    storage::store::set_pending_forget(
        &conn,
        &std::collections::BTreeSet::from([storage::store::FORGET_LIGHTNING.to_string()]),
    )
    .unwrap();
    drop(conn);
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let opened = unlock(
        State(Arc::clone(&state)),
        CookieJar::new(),
        Form(UnlockForm {
            passphrase: PASS.into(),
        }),
    )
    .await;
    assert!(opened.is_ok(), "a marked Lightning removal must finish");
    lock_session(&state).await;
    let conn = storage::store::open(&paths.db, &key).unwrap();
    let left: i64 = conn
        .query_row("SELECT COUNT(*) FROM ln_payments", [], |r| r.get(0))
        .unwrap();
    assert_eq!(left, 0);
    assert!(storage::store::pending_forget(&conn).unwrap().is_empty());
}
