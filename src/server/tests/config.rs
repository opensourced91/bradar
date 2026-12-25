//! Settings: reading and saving the config (and what a save restarts), wallet ids, a save that fails or is interrupted.

use super::*;

// D67 §1, §6: a wallet's optional KYC source name travels through the config payload and
// view; an invalid name from the page is refused with a clear message, a name on a non-KYC
// origin is dropped, and a bad stored name reads as not named without locking anyone out.
#[test]
fn a_wallet_source_is_checked_and_read_as_not_named_when_stored_bad() {
    let cfg = demo_config("127.0.0.1:9050".into());
    let wallet = |origin: &str, source: &str| {
        json!({
            "name": cfg.wallets[0].name, "descriptor": cfg.wallets[0].descriptor,
            "origin": origin, "origin_source": source,
        })
    };
    let mut body = json!({
        "passphrase": "p",
        "wallets": [wallet("kyc", "Exchange-A"), json!({"name": cfg.wallets[1].name, "descriptor": cfg.wallets[1].descriptor})],
        "tor_proxy": cfg.tor_proxy, "electrum_onion": cfg.electrum_onion,
        "electrum_port": cfg.electrum_port, "gap_limit": 20,
    });
    let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
    let (_, config) = payload.into_parts(None).ok().unwrap();
    assert_eq!(
        config.wallets[0].origin_source.as_deref(),
        Some("exchange-a")
    );
    let view = serde_json::to_value(ConfigView::from((&config, 0))).unwrap();
    assert_eq!(view["wallets"][0]["origin_source"], "exchange-a");
    assert!(view["wallets"][1].get("origin_source").is_none());

    // An invalid name sent by the page → 400 with the rule in the message.
    body["wallets"][0]["origin_source"] = json!("bad!");
    let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
    let Err(AppError(code, why)) = payload.into_parts(None) else {
        panic!("invalid source name was accepted")
    };
    assert_eq!(code, StatusCode::BAD_REQUEST);
    assert!(
        why.contains("source name") && why.contains("1 to 32"),
        "{why}"
    );

    // Origin changed away from KYC drops the name (even a valid one).
    body["wallets"][0]["origin"] = json!("non_kyc");
    body["wallets"][0]["origin_source"] = json!("exchange-a");
    let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
    let (_, config) = payload.into_parts(None).ok().unwrap();
    assert_eq!(config.wallets[0].origin_source, None);

    // A bad name already in a stored config: unlock's check passes and the view reads it as
    // not named (D38).
    let mut stored = cfg;
    stored.wallets[0].origin = Some(labels::Origin::Kyc);
    stored.wallets[0].origin_source = Some("bad!".into());
    stored.check_connection().unwrap();
    let view = serde_json::to_value(ConfigView::from((&stored, 0))).unwrap();
    assert_eq!(view["wallets"][0]["origin"], "kyc");
    assert!(view["wallets"][0].get("origin_source").is_none());
}

// D23: the DB key lives only in the vault's contents — never in the config the browser
// gets from `GET /api/config`.
#[test]
fn config_view_never_carries_the_db_key() {
    let xpub = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
    let config = Config::for_tests(vec![Wallet {
        name: "Test".into(),
        descriptor: format!("wpkh([73c5da0a/84'/0'/0']{xpub}/<0;1>/*)"),
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    }]);
    let key = storage::db_key::DbKey::generate().unwrap();
    let contents = storage::vault::VaultContents::new(config, key.clone());
    let json = serde_json::to_string(&ConfigView::from((&contents.config, 0))).unwrap();
    let toml = toml::to_string(&contents.config).unwrap();
    for text in [&json, &toml] {
        assert!(!text.contains(key.to_hex().as_str()), "{text}");
        assert!(
            !text.contains("db_key") && !text.contains("migration"),
            "{text}"
        );
    }
    assert!(json.contains("\"Test\"")); // it is the config, just without the key
    // …plus the display-only fields the server derives from the descriptor.
    let view: serde_json::Value = serde_json::from_str(&json).unwrap();
    let w = &view["wallets"][0];
    assert_eq!(w["kind"], "Native SegWit");
    assert_eq!(w["multisig"], false);
    assert_eq!(
        w["first_address"],
        "bc1qcr8te4kr609gcawutmrza0j4xv80jy8z306fyu"
    );
}

// D37/D38: the setup page sends no dust threshold → the default; out of range → 400 with
// the reason, nothing saved.
#[test]
fn the_dust_threshold_defaults_and_is_range_checked() {
    let cfg = demo_config("127.0.0.1:9050".into());
    let mut body = json!({
        "passphrase": "p", "wallets": cfg.wallets.iter()
            .map(|w| json!({"name": w.name, "descriptor": w.descriptor})).collect::<Vec<_>>(),
        "tor_proxy": cfg.tor_proxy, "electrum_onion": cfg.electrum_onion,
        "electrum_port": cfg.electrum_port, "gap_limit": 20,
    });
    let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
    let (_, config) = payload.into_parts(None).ok().unwrap();
    assert_eq!(
        config.dust_threshold_sats,
        wallet::config::DUST_THRESHOLD_SATS
    );
    for (sats, ok) in [(0, false), (1, true), (100_000, true), (100_001, false)] {
        body["dust_threshold_sats"] = json!(sats);
        let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
        match payload.into_parts(None) {
            Ok((_, c)) => assert!(ok && c.dust_threshold_sats == sats, "{sats}"),
            Err(AppError(code, why)) => {
                assert!(!ok, "{sats}");
                assert_eq!(code, StatusCode::BAD_REQUEST);
                assert_eq!(why, "dust threshold must be between 1 and 100,000 sats");
            }
        }
    }
}

#[test]
fn setup_and_config_save_refuse_electrum_port_zero() {
    let cfg = demo_config("127.0.0.1:9050".into());
    let mut body = json!({
        "passphrase": "p", "wallets": cfg.wallets.iter()
            .map(|w| json!({"name": w.name, "descriptor": w.descriptor})).collect::<Vec<_>>(),
        "tor_proxy": cfg.tor_proxy, "electrum_onion": cfg.electrum_onion,
        "electrum_port": 0, "gap_limit": 20,
    });
    // Setup has no old config; a save keeps the old Lightning settings through the same validator.
    for old in [None, Some(&cfg)] {
        let payload: ConfigPayload = serde_json::from_value(body.clone()).unwrap();
        let Err(AppError(code, why)) = payload.into_parts(old) else {
            panic!("port zero was accepted")
        };
        assert_eq!(code, StatusCode::BAD_REQUEST);
        assert_eq!(
            why,
            "the Electrum server's port must be between 1 and 65535"
        );
    }
    body["electrum_port"] = json!(1);
    let payload: ConfigPayload = serde_json::from_value(body).unwrap();
    assert!(payload.into_parts(None).is_ok());
}

// Config save: the engine is stopped before the vault/DB work and restarted with the new
// config (a second catch-up on a new connection); a failed save restarts it with the old
// config. The session stays unlocked throughout.
#[tokio::test]
async fn config_save_restarts_the_engine_with_the_config_in_force() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_restart");
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let passphrase = "correct horse battery staple";
    let cfg = demo_config(node.proxy());
    let (config, db) = {
        let paths = paths.clone();
        let cfg = cfg.clone();
        tokio::task::spawn_blocking(move || storage::access::create(&paths, cfg, passphrase))
            .await
            .unwrap()
            .ok()
            .unwrap()
    };
    let jar = test_session(&state, config, db);
    wait_view(&state, "live", |v| v.phase == "live").await;
    assert_eq!(node.requests_of("blockchain.headers.subscribe"), 1);

    // The first wallet gets a default origin (Settings → Wallets, D40).
    let mut wallets = cfg.wallets.clone();
    wallets[0].origin = Some(labels::Origin::Kyc);
    let payload = |pass: &str, gap: u32| ConfigPayload {
        passphrase: pass.into(),
        wallets: wallets.clone(),
        tor_proxy: cfg.tor_proxy.clone(),
        electrum_onion: cfg.electrum_onion.clone(),
        electrum_port: cfg.electrum_port,
        gap_limit: gap,
        auto_lock_minutes: 30,
        dust_threshold_sats: 2_500,
        check_next_spends: true,
        lightning: None,
        revision: None,
    };
    let saved = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(payload(passphrase, 25)),
    )
    .await;
    assert_eq!(status(saved), StatusCode::OK);
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!((config.gap_limit, config.auto_lock_minutes), (25, 30));
    assert_eq!(config.dust_threshold_sats, 2_500); // Settings → Privacy (D37)
    let Json(view) = get_config(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&view).unwrap()["dust_threshold_sats"],
        2_500
    );
    // The default origin is in force, shown to the editor, and in the vault itself.
    assert_eq!(config.wallets[0].origin, Some(labels::Origin::Kyc));
    assert_eq!(config.wallets[1].origin, None);
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["wallets"][0]["origin"], "kyc");
    assert!(json["wallets"][1].get("origin").is_none());
    let vault_path = paths.vault.clone();
    let stored = tokio::task::spawn_blocking(move || {
        storage::vault::load(&vault_path, passphrase)
            .map(|c| c.config.wallets[0].origin)
            .ok()
    })
    .await
    .unwrap();
    assert_eq!(stored, Some(Some(labels::Origin::Kyc)));
    wait_view(&state, "live again", |v| v.phase == "live").await;
    assert_eq!(node.requests_of("blockchain.headers.subscribe"), 2); // a new engine caught up
    assert_eq!(node.clients(), 1); // the old connection is closed

    let wrong = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(payload("wrong passphrase!", 30)),
    )
    .await;
    assert_eq!(status(wrong), StatusCode::FORBIDDEN);
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!(config.gap_limit, 25); // the config in force stays
    wait_view(&state, "live after the failed save", |v| v.phase == "live").await;
    assert_eq!(node.requests_of("blockchain.headers.subscribe"), 3);
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// D49 end to end, over the fake Electrum chain: your node's hybrid account as its two
// wallets — the receive one already marked as the node's, the change one imported before
// the marker existed (so recorded as chain 0). A funding tx from the node's wallet sends its
// change to the change wallet: not change yet. Marked through the config save, that coin is
// change — the totals, the tx's type and amount and the coins unchanged — Receive refuses
// both wallets, and an unlock (restart) and a Rescan give the same answer.
#[tokio::test]
async fn marking_the_nodes_change_wallet_makes_its_coins_change() {
    /// What the test compares: the total, the change wallet's coin (value, change tag),
    /// each wallet's (node, receive) flags, the tx's (type, net), its outputs' change tags,
    /// the privacy report's coins.
    type Looks = (
        u64,
        (u64, bool),
        Vec<(bool, bool)>,
        (wallet::classify::TxType, i64),
        Vec<bool>,
        Vec<String>,
    );
    let receive_d = format!("sh(wpkh({}/0/*))", fake::TEST_XPUB);
    let change_d = format!("wpkh({}/1/*)", fake::TEST_XPUB);
    let mut chain = fake::FakeChain::new(10);
    let funded = chain.fund(&fake::address(&receive_d, 0, 0), 100_000, 2);
    let change_to = fake::address(&change_d, 0, 0);
    let spend = chain.spend(
        &[funded],
        &[(&fake::foreign_address(7), 60_000), (&change_to, 39_000)],
        3,
    );
    let node = FakeElectrum::start(chain).unwrap();
    let dir = TempPath::dir("main_node_change");
    let paths = Paths::in_dir(dir.to_path_buf());
    let state = Arc::new(AppState {
        paths: paths.clone(),
        ..test_state()
    });
    let passphrase = "correct horse battery staple";
    let mut cfg = demo_config(node.proxy());
    cfg.wallets = vec![
        Wallet {
            source: Some(wallet::config::WalletSource::Node),
            ..Wallet::new("Node · receive", receive_d.clone())
        },
        Wallet::new("Node · change", change_d.clone()),
    ];
    let (receive_id, change_id) = (
        wallet::config::wallet_id(&receive_d).unwrap(),
        wallet::config::wallet_id(&change_d).unwrap(),
    );
    let (config, db) = {
        let (paths, cfg) = (paths.clone(), cfg.clone());
        tokio::task::spawn_blocking(move || storage::access::create(&paths, cfg, passphrase))
            .await
            .unwrap()
            .ok()
            .unwrap()
    };
    let jar = test_session(&state, config, db);
    wait_view(&state, "live", |v| v.phase == "live").await;

    // What the page shows: the coins (with the change tag), the tx, the privacy coins.
    // Each call's future owns its own copy of the address (`async move`), so the closure
    // only borrows `change_addr` and can be called again.
    let change_addr = change_to.to_string();
    let looks = |state: Arc<AppState>, jar: Creds| {
        let change_addr = change_addr.clone();
        async move {
            let Json(p) = portfolio_stored(State(Arc::clone(&state)), jar.clone())
                .await
                .ok()
                .unwrap();
            let coin = p
                .utxos
                .iter()
                .find(|u| u.address == change_addr)
                .map(|u| (u.value, u.change))
                .unwrap();
            let flags: Vec<(bool, bool)> = p.wallets.iter().map(|w| (w.node, w.receive)).collect();
            let row = page(&state, &jar, params(None, None, None))
                .await
                .ok()
                .unwrap()
                .items;
            let row = row.iter().find(|t| t.txid == spend.to_string()).unwrap();
            let d = detail(&state, &jar, &spend.to_string()).await.ok().unwrap();
            let out_change: Vec<bool> = d.outputs.iter().map(|o| o.change).collect();
            let Json(report) = privacy_report(State(Arc::clone(&state)), jar.clone())
                .await
                .ok()
                .unwrap();
            let coins: Vec<String> = report
                .coins
                .iter()
                .map(|c| format!("{}:{}", c.txid, c.vout))
                .collect();
            (
                p.total_confirmed,
                coin,
                flags,
                (row.tx_type, row.net),
                out_change,
                coins,
            )
        }
    };
    let before = looks(Arc::clone(&state), jar.clone()).await;
    assert_eq!(before.0, 39_000);
    assert_eq!(before.1, (39_000, false), "chain 0: not change yet");
    assert_eq!(before.2, [(true, false), (false, true)]);
    assert_eq!(before.4, [false, false]);
    let r = receive(&state, &jar, rparams(Some(&receive_id), None)).await;
    assert!(
        matches!(&r, Err(AppError(StatusCode::CONFLICT, m)) if m.contains("lncli newaddress")),
        "the node's wallet: refused, saying where to get an address"
    );

    // "Mark as the node's wallet": the normal config save, the descriptor unchanged.
    let mut wallets = cfg.wallets.clone();
    wallets[1].source = Some(wallet::config::WalletSource::Node);
    wallets[1].chain = Some(wallet::config::ChainRole::Change);
    let payload = ConfigPayload {
        passphrase: passphrase.into(),
        wallets,
        tor_proxy: cfg.tor_proxy.clone(),
        electrum_onion: cfg.electrum_onion.clone(),
        electrum_port: cfg.electrum_port,
        gap_limit: cfg.gap_limit,
        auto_lock_minutes: cfg.auto_lock_minutes,
        dust_threshold_sats: cfg.dust_threshold_sats,
        check_next_spends: cfg.check_next_spends,
        lightning: None,
        revision: None,
    };
    let saved = save_config_current(State(Arc::clone(&state)), jar.clone(), Json(payload)).await;
    assert_eq!(status(saved), StatusCode::OK);
    let (_, db) = session_full(&state, &jar).unwrap();
    assert_eq!(
        storage::store::used_indices(&locked(&db), &change_id, 1).unwrap(),
        [0],
        "the stored row rewritten to chain 1"
    );
    assert!(
        storage::store::used_indices(&locked(&db), &change_id, 0)
            .unwrap()
            .is_empty()
    );
    wait_view(&state, "live again", |v| v.phase == "live").await;
    let after = looks(Arc::clone(&state), jar.clone()).await;
    let expect = |b: &Looks| {
        assert_eq!(b.0, before.0, "the total is unchanged");
        assert_eq!(b.1, (39_000, true), "the coin is change now");
        assert_eq!(b.2, [(true, false), (true, false)]);
        assert_eq!(b.3, before.3, "the tx's type and amount are unchanged");
        assert_eq!(b.4, [false, true], "the detail tags the change output");
        assert_eq!(b.5, before.5, "the same coins in the privacy report");
    };
    expect(&after);
    for id in [&receive_id, &change_id] {
        assert_eq!(
            status(receive(&state, &jar, rparams(Some(id), None)).await),
            StatusCode::CONFLICT
        );
    }

    // A restart: lock, unlock from the vault (the markers are in it), the same answer.
    lock_session(&state).await;
    let (config, db) = {
        let paths = paths.clone();
        tokio::task::spawn_blocking(move || {
            let (config, mut db) = storage::access::open(&paths, passphrase).ok().unwrap();
            reconcile_ownership(&mut db, &config);
            (config, db)
        })
        .await
        .unwrap()
    };
    assert_eq!(
        config.wallets[1].chain,
        Some(wallet::config::ChainRole::Change)
    );
    let jar = test_session(&state, config, db);
    let live = wait_view(&state, "live after unlock", |v| v.phase == "live").await;
    expect(&looks(Arc::clone(&state), jar.clone()).await);
    // A Rescan: every address fetched again, the same answer.
    assert_eq!(
        code(rescan_now(State(Arc::clone(&state)), jar.clone()).await),
        StatusCode::ACCEPTED
    );
    wait_view(&state, "rescanned", |v| {
        v.phase == "live" && v.store_version > live.store_version
    })
    .await;
    expect(&looks(Arc::clone(&state), jar.clone()).await);
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

/// `POST /api/wallet-id` as the handler: the id, or (status, message).
async fn id_of(
    state: &Arc<AppState>,
    jar: &Creds,
    descriptor: &str,
) -> Result<String, (StatusCode, String)> {
    let body = serde_json::from_value(json!({ "descriptor": descriptor })).unwrap();
    wallet_id_of(State(Arc::clone(state)), jar.clone(), Ok(Json(body)))
        .await
        .map(|Json(v)| v.id)
        .map_err(|AppError(code, m)| (code, m))
}

// The id is the server's own (D21): equivalent spellings of one descriptor share it, a
// different descriptor doesn't; a bad one is a 400 with the reason; locked → 401; over
// HTTP the Origin guard (403) and the body limit (413) apply.
#[tokio::test]
async fn wallet_id_matches_the_ids_a_config_save_compares() {
    let path = TempPath::db("main_wallet_id");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let xpub = fake::TEST_XPUB;
    let apostrophes = format!("wpkh([73c5da0a/84'/0'/0']{xpub}/<0;1>/*)");
    let id = id_of(&state, &jar, &apostrophes).await.unwrap();
    assert_eq!(id, wallet::config::wallet_id(&apostrophes).unwrap());
    let h = format!("  wpkh([73c5da0a/84h/0h/0h]{xpub}/<0;1>/*) ");
    assert_eq!(id_of(&state, &jar, &h).await.unwrap(), id, "84' = 84h");
    let other = format!("wpkh([73c5da0a/84h/0h/1h]{xpub}/<0;1>/*)");
    assert_ne!(id_of(&state, &jar, &other).await.unwrap(), id);
    let (code, why) = id_of(&state, &jar, "wpkh(nonsense)").await.unwrap_err();
    assert!(
        code == StatusCode::BAD_REQUEST && why.starts_with("not a valid descriptor"),
        "{why}"
    );
    let stranger = stranger();
    assert_eq!(
        id_of(&state, &stranger, &apostrophes).await.unwrap_err().0,
        StatusCode::UNAUTHORIZED
    );

    let session_hdr = session_headers(&state, &jar);
    let addr = serve(Arc::clone(&state)).await;
    let host = format!("127.0.0.1:{}", addr.port());
    let head = |extra: &str, len: usize| {
        format!(
            "POST /api/wallet-id HTTP/1.1\r\nHost: {host}\r\n{extra}{session_hdr}\
             Content-Type: application/json\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n"
        )
    };
    let body = json!({ "descriptor": apostrophes }).to_string();
    let r = http(addr, &format!("{}{body}", head("", body.len())), "\r\n\r\n").await;
    assert!(r.starts_with("HTTP/1.1 403"), "without Origin: {r}");
    let origin = format!("Origin: http://{host}\r\n");
    let r = http(addr, &format!("{}{body}", head(&origin, body.len())), "}").await;
    assert!(
        r.starts_with("HTTP/1.1 200") && r.contains(&format!("{{\"id\":\"{id}\"}}")),
        "{r}"
    );
    let big = vec![b' '; server::routes::labels::SMALL_BODY_LIMIT + 1];
    let r = http_with_body(addr, head(&origin, big.len()), big).await;
    assert!(r.starts_with("HTTP/1.1 413"), "{r}");
    lock_session(&state).await;
}

// ---- POST /rescan (D30) ----

/// Arm a [`SavePause`] in `slot`: (reached, release).
fn arm_pause(
    slot: &Mutex<Option<SavePause>>,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    let (reached_tx, reached) = tokio::sync::oneshot::channel();
    let (release, release_rx) = tokio::sync::oneshot::channel();
    *locked(slot) = Some(SavePause {
        reached: reached_tx,
        release: release_rx,
    });
    (reached, release)
}

/// Arm [`SavePause`] for the next config save: (reached, release).
fn arm_save_pause(
    state: &AppState,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    arm_pause(&state.save_pause)
}

/// Pause the next save after validation, before it takes the KDF slot.
fn arm_validation_pause(
    state: &AppState,
) -> (
    tokio::sync::oneshot::Receiver<()>,
    tokio::sync::oneshot::Sender<()>,
) {
    arm_pause(&state.save_validation_pause)
}

/// Wait until the KDF slot is free again: no passphrase operation is under way.
async fn wait_kdf_free(state: &AppState) {
    for _ in 0..500 {
        if state.kdf.available_permits() == 1 {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the KDF slot stayed taken");
}

/// The wallet ids the vault on disk holds.
fn vault_wallet_ids(paths: &Paths) -> Vec<String> {
    let contents = storage::vault::load(&paths.vault, PASS).unwrap();
    contents.config.wallet_ids().unwrap()
}

/// The session's wallet ids, whether an engine runs, whether an import waits.
fn session_shape(state: &AppState) -> (Vec<String>, bool, bool) {
    let guard = locked(&state.unlocked);
    let u = guard.as_ref().expect("still unlocked");
    (
        u.config.wallet_ids().unwrap(),
        u.engine.is_some(),
        u.pending_import.is_some(),
    )
}

/// Number of address rows, to prove a stale save did not purge the active history.
fn stored_address_count(db: &Arc<Mutex<Connection>>) -> i64 {
    locked(db)
        .query_row("SELECT COUNT(*) FROM addresses", [], |r| r.get(0))
        .unwrap()
}

/// Preview a one-record labels import, so one waits in the session.
async fn import_waiting(state: &Arc<AppState>, jar: &Creds) {
    let addr = fake::address(&fake::taproot_descriptor(), 0, 2);
    let file = format!("{{\"type\":\"addr\",\"ref\":\"{addr}\",\"label\":\"x\"}}\n");
    preview(state, jar, file.into_bytes(), None).await.unwrap();
}

// The browser disconnecting mid-save (axum drops the handler's future) must not stop the
// save half-way: right after the vault write and purge, the request is cancelled — the
// session still ends up running the config the vault holds, with an engine for it, and the
// waiting labels import dropped. Never "new vault + old config".
#[tokio::test]
async fn a_config_save_completes_even_if_its_request_is_dropped() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_cancelled");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    import_waiting(&state, &jar).await;
    let (reached, release) = arm_save_pause(&state);
    let request = tokio::spawn(save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(&node, PASS)),
    ));
    reached.await.unwrap(); // purged and the vault written; the config not swapped yet
    request.abort(); // the client went away
    assert!(request.await.is_err_and(|e| e.is_cancelled()));
    let _ = release.send(()); // (nobody listens if the save died with the request)
    wait_kdf_free(&state).await;

    let new_ids = vault_wallet_ids(&paths);
    assert_eq!(new_ids.len(), 1, "the vault holds the new config");
    assert_eq!(
        session_shape(&state),
        (new_ids, true, false),
        "the session runs the vault's config, with an engine, and no stale import"
    );
    wait_view(&state, "live with the new config", |v| v.phase == "live").await;
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// The failure rule: the config in force is the one the vault holds. A vault write that
// fails before the purge (a directory squats on its temp file's name) → 500; the vault is
// untouched and the session keeps the old config, with an engine running for it, and the
// waiting import.
#[tokio::test]
async fn a_failed_vault_write_keeps_the_config_the_vault_holds() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_vault_fails");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    import_waiting(&state, &jar).await;
    let old_ids = vault_wallet_ids(&paths);
    let mut squatter = paths.vault.as_os_str().to_owned();
    squatter.push(".tmp");
    std::fs::create_dir(&squatter).unwrap();

    let failed = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(&node, PASS)),
    )
    .await;
    assert_eq!(status(failed), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(vault_wallet_ids(&paths), old_ids, "the vault is untouched");
    assert_eq!(session_shape(&state), (old_ids, true, true));
    assert_eq!(state.kdf.available_permits(), 1);
    wait_view(&state, "live with the old config", |v| v.phase == "live").await;
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// A Lock (or logout, or auto-lock) while a save runs: the save still finishes its vault
// write and answers, but brings nothing back to life — no session, no engine — and the next
// unlock reads the new config from the vault.
#[tokio::test]
async fn a_lock_during_a_config_save_stays_locked() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_lock_during");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let (reached, release) = arm_save_pause(&state);
    let request = tokio::spawn(save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(&node, PASS)),
    ));
    reached.await.unwrap();
    lock_session(&state).await;
    release.send(()).unwrap();
    assert_eq!(status(request.await.unwrap()), StatusCode::OK);
    assert!(locked(&state.unlocked).is_none(), "still locked");
    wait_no_clients(&node).await; // no engine was started for the locked session

    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let (jar, Json(key)) = unlock(State(Arc::clone(&state)), CookieJar::new(), form)
        .await
        .ok()
        .unwrap();
    let jar = creds_of(&state, &jar, key.key);
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!(config.wallet_ids().unwrap(), vault_wallet_ids(&paths));
    assert_eq!(config.wallets.len(), 1);
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// A new unlock can replace the session while a save is validating, before that save owns the
// KDF slot. The stale save must lose the race without touching the newer session's engine, its
// history, or the vault.
#[tokio::test]
async fn a_config_save_that_loses_its_session_changes_nothing() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_new_unlock_during_validation");
    let (state, old_jar, paths) = vault_session(&node, &dir).await;
    let (reached, release) = arm_validation_pause(&state);
    let request = tokio::spawn(save_config_current(
        State(Arc::clone(&state)),
        old_jar,
        Json(taproot_only(&node, PASS)),
    ));
    reached.await.unwrap(); // validated; the KDF slot is still free

    lock_session(&state).await;
    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let (jar, Json(key)) = unlock(State(Arc::clone(&state)), CookieJar::new(), form)
        .await
        .ok()
        .unwrap();
    let new_jar = creds_of(&state, &jar, key.key);
    let (new_config, new_db) = session_full(&state, &new_jar).unwrap();
    let new_ids = new_config.wallet_ids().unwrap();
    let addresses_before = stored_address_count(&new_db);
    let vault_before = std::fs::read(&paths.vault).unwrap();

    release.send(()).unwrap();
    let answer = request.await.unwrap();
    let (ids_after, engine_runs, _) = session_shape(&state);
    let vault_unchanged = std::fs::read(&paths.vault).unwrap() == vault_before;
    assert_eq!(
        (
            status(answer),
            vault_unchanged,
            stored_address_count(&new_db),
            ids_after,
            engine_runs,
        ),
        (
            StatusCode::UNAUTHORIZED,
            true,
            addresses_before,
            new_ids,
            true,
        ),
        "a stale save must leave the newer session, its history and the vault untouched"
    );
    assert!(session_full(&state, &new_jar).is_some());
    assert_eq!(state.kdf.available_permits(), 1);
    wait_view(&state, "the newer session's engine", |v| v.phase == "live").await;
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// Two saves from one session can validate concurrently. Once the slower save gets the KDF slot,
// its session DB is unchanged but its captured config is stale: it must not undo the first save.
#[tokio::test]
async fn a_config_save_refuses_settings_changed_by_another_save() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_second_save_changes_config");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let (reached, release) = arm_validation_pause(&state);
    let first = tokio::spawn(save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(&node, PASS)),
    ));
    reached.await.unwrap(); // the first save validated; it does not hold the KDF slot

    // The second save keeps both wallets and completes while the first is paused.
    let mut second_payload = taproot_only(&node, PASS);
    second_payload.wallets = demo_config(node.proxy()).wallets;
    let second =
        save_config_current(State(Arc::clone(&state)), jar.clone(), Json(second_payload)).await;
    assert_eq!(status(second), StatusCode::OK);
    let (second_config, second_db) = session_full(&state, &jar).unwrap();
    let second_ids = second_config.wallet_ids().unwrap();
    let second_addresses = stored_address_count(&second_db);
    let second_vault = std::fs::read(&paths.vault).unwrap();

    release.send(()).unwrap();
    let answer = first.await.unwrap();
    let (answer_status, answer_text) = match answer {
        Ok(_) => (StatusCode::OK, String::new()),
        Err(AppError(code, text)) => (code, text),
    };
    let (current_config, _) = session_full(&state, &jar).unwrap();
    let current_ids = current_config.wallet_ids().unwrap();
    let same_config = Arc::ptr_eq(&current_config, &second_config);
    let engine_runs = session_shape(&state).1;
    let vault_unchanged = std::fs::read(&paths.vault).unwrap() == second_vault;
    assert_eq!(
        (
            answer_status,
            answer_text,
            vault_unchanged,
            stored_address_count(&second_db),
            current_ids,
            engine_runs,
            same_config,
        ),
        (
            StatusCode::CONFLICT,
            "settings changed meanwhile — reload".into(),
            true,
            second_addresses,
            second_ids,
            true,
            true,
        ),
        "a save based on stale settings must leave the completed save untouched"
    );
    assert_eq!(state.kdf.available_permits(), 1);
    wait_view(&state, "the completed save's engine", |v| v.phase == "live").await;
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// An unexpected failure inside the sequence (here a panic right after the vault write: what
// was done is not known) locks the session, so the next unlock reads the vault. The request
// gets a 500, the KDF slot is free, and nothing stays poisoned.
#[tokio::test]
async fn a_panic_during_a_config_save_locks_the_session() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_panics");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let (_reached, release) = arm_save_pause(&state);
    drop(release); // the pause panics instead of waiting
    let failed = save_config_current(
        State(Arc::clone(&state)),
        jar.clone(),
        Json(taproot_only(&node, PASS)),
    )
    .await;
    assert_eq!(status(failed), StatusCode::INTERNAL_SERVER_ERROR);
    assert!(locked(&state.unlocked).is_none(), "locked");
    wait_no_clients(&node).await;
    assert_eq!(state.kdf.available_permits(), 1);

    let form = Form(UnlockForm {
        passphrase: PASS.into(),
    });
    let (jar, Json(key)) = unlock(State(Arc::clone(&state)), CookieJar::new(), form)
        .await
        .ok()
        .unwrap();
    let jar = creds_of(&state, &jar, key.key);
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!(config.wallet_ids().unwrap(), vault_wallet_ids(&paths));
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

/// The config fields a two-tab test watches and the stored tx, address and label counts.
#[derive(Debug, PartialEq)]
struct SessionCounts {
    wallets: Vec<(String, Option<String>)>,
    gap_limit: u32,
    dust_threshold_sats: u64,
    check_next_spends: bool,
    auto_lock_minutes: u32,
    txs: i64,
    addresses: i64,
    labels: i64,
}

/// Snapshot the config fields and stored history counts for a two-tab test.
fn session_counts(state: &Arc<AppState>, jar: &Creds) -> SessionCounts {
    let (c, db) = session_full(state, jar).unwrap();
    let conn = locked(&db);
    let n = |t: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap()
    };
    SessionCounts {
        wallets: c
            .wallets
            .iter()
            .map(|w| (w.name.clone(), w.origin_source.clone()))
            .collect(),
        gap_limit: c.gap_limit,
        dust_threshold_sats: c.dust_threshold_sats,
        check_next_spends: c.check_next_spends,
        auto_lock_minutes: c.auto_lock_minutes,
        txs: n("txs"),
        addresses: n("addresses"),
        labels: n("labels"),
    }
}

/// Label a transaction, an address and a coin of the Segwit wallet (synced).
async fn label_segwit_sample(state: &Arc<AppState>, jar: &Creds) {
    let data = fake::demo_chain();
    let seg = fake::segwit_descriptor();
    let addr = fake::address(&seg, 0, 1).to_string();
    let tx = data
        .outpoint_paying(&fake::address(&seg, 0, 1))
        .unwrap()
        .txid
        .to_string();
    let change_tx = data.outpoint_paying(&fake::address(&seg, 1, 0)).unwrap();
    put_label(state, jar, "tx", &tx, "Salary #kyc:exchange-a")
        .await
        .unwrap();
    put_label(state, jar, "addr", &addr, "Employer")
        .await
        .unwrap();
    put_label(state, jar, "output", &change_tx.to_string(), "Change")
        .await
        .unwrap();
}

/// `GET /api/config` as the page receives it.
async fn config_json(state: &Arc<AppState>, jar: &Creds) -> Value {
    let Json(view) = get_config(State(Arc::clone(state)), jar.clone())
        .await
        .ok()
        .unwrap();
    serde_json::to_value(&view).unwrap()
}

/// A save as the page sends it (`sectionPayload`): everything from `loaded`, `change` on top.
async fn page_save(
    state: &Arc<AppState>,
    jar: &Creds,
    loaded: &Value,
    change: Value,
) -> Result<StatusCode, AppError> {
    let mut body = loaded.clone();
    let o = body.as_object_mut().unwrap();
    o.remove("lightning"); // sent by its own section only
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
    save_config(
        State(Arc::clone(state)),
        jar.clone(),
        Json(serde_json::from_value(body).unwrap()),
    )
    .await
}

// A save is based on the settings the page read (`GET /api/config`): tab A reads its
// settings, tab B adds a wallet and changes other settings, then tab A saves only its
// auto-lock from the copy it read first. It must be refused with 409 and change nothing.
#[tokio::test]
async fn a_save_from_settings_read_before_another_save_changes_nothing() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_two_tabs");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let both = config_json(&state, &jar).await;
    // Start with Taproot only.
    let start = json!({ "wallets": [both["wallets"][1].clone()] });
    assert_eq!(
        status(page_save(&state, &jar, &both, start).await),
        StatusCode::OK
    );
    wait_view(&state, "live", |v| v.phase == "live").await;

    let tab_a = config_json(&state, &jar).await;

    // Tab B: adds Segwit as KYC from exchange-a, renames Taproot, changes gap, dust and next-spend.
    let mut segwit = both["wallets"][0].clone();
    segwit["origin"] = json!("kyc");
    segwit["origin_source"] = json!("exchange-a");
    let mut taproot = both["wallets"][1].clone();
    taproot["name"] = json!("Renamed");
    let change = json!({
        "wallets": [taproot, segwit],
        "gap_limit": 33,
        "dust_threshold_sats": 2500,
        "check_next_spends": false,
    });
    let tab_b = config_json(&state, &jar).await;
    assert_eq!(
        status(page_save(&state, &jar, &tab_b, change).await),
        StatusCode::OK
    );
    wait_view(&state, "live", |v| v.phase == "live").await;
    // ... and labels a transaction, an address and a coin of the new wallet.
    label_segwit_sample(&state, &jar).await;

    let before = session_counts(&state, &jar);
    assert_eq!(before.labels, 3, "three labels exist before the stale save");
    let vault_before = std::fs::read(&paths.vault).unwrap();

    let answer = page_save(&state, &jar, &tab_a, json!({ "auto_lock_minutes": 30 })).await;
    let code = status(answer);
    let after = session_counts(&state, &jar);
    eprintln!("tab A's save: {code}\nbefore: {before:?}\nafter:  {after:?}");
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(after, before);
    assert_eq!(std::fs::read(&paths.vault).unwrap(), vault_before);

    // Read again, the same save works.
    let fresh = config_json(&state, &jar).await;
    let code = status(page_save(&state, &jar, &fresh, json!({ "auto_lock_minutes": 30 })).await);
    assert_eq!(code, StatusCode::OK);
    let after_save = session_counts(&state, &jar);
    assert_eq!(after_save.wallets, before.wallets, "wallets unchanged");
    assert_eq!(
        after_save.auto_lock_minutes, 30,
        "the new auto-lock is saved"
    );
    assert_eq!(
        [after_save.txs, after_save.addresses, after_save.labels],
        [before.txs, before.addresses, before.labels],
        "history, addresses and labels kept"
    );
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// The same two-tab sequence saving the Wallets section: tab A read its settings before tab B
// added Segwit and labeled it. Saving tab A's old wallets list (Taproot renamed) must be
// refused instead of removing Segwit and purging its history and labels.
#[tokio::test]
async fn a_wallets_save_from_settings_read_before_another_save_removes_nothing() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_two_tabs_wallets");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let both = config_json(&state, &jar).await;
    let start = json!({ "wallets": [both["wallets"][1].clone()] });
    assert_eq!(
        status(page_save(&state, &jar, &both, start).await),
        StatusCode::OK
    );
    wait_view(&state, "live", |v| v.phase == "live").await;
    let tab_a = config_json(&state, &jar).await;

    // Tab B adds Segwit (KYC, exchange-a) from its own read, then it syncs and gets labels.
    let tab_b = config_json(&state, &jar).await;
    let mut segwit = both["wallets"][0].clone();
    segwit["origin"] = json!("kyc");
    segwit["origin_source"] = json!("exchange-a");
    let change = json!({ "wallets": [tab_b["wallets"][0].clone(), segwit] });
    assert_eq!(
        status(page_save(&state, &jar, &tab_b, change).await),
        StatusCode::OK
    );
    wait_view(&state, "live", |v| v.phase == "live").await;
    label_segwit_sample(&state, &jar).await;

    let before = session_counts(&state, &jar);
    assert_eq!(before.labels, 3, "three labels exist before the stale save");
    let vault_before = std::fs::read(&paths.vault).unwrap();

    // Tab A saves its Wallets section from the old copy: Taproot renamed, Segwit absent.
    let mut tap = tab_a["wallets"][0].clone();
    tap["name"] = json!("Renamed from A");
    let answer = page_save(&state, &jar, &tab_a, json!({ "wallets": [tap] })).await;
    let code = status(answer);
    let after = session_counts(&state, &jar);
    eprintln!("tab A's wallets save: {code}\nbefore: {before:?}\nafter:  {after:?}");
    assert_eq!(code, StatusCode::CONFLICT);
    assert_eq!(after, before);
    assert_eq!(std::fs::read(&paths.vault).unwrap(), vault_before);

    // Read again, saving the wallets works and keeps the new wallet and its labels.
    let fresh = config_json(&state, &jar).await;
    let mut fresh_wallets = fresh["wallets"].clone();
    fresh_wallets[0]["name"] = json!("Renamed");
    let code = status(page_save(&state, &jar, &fresh, json!({ "wallets": fresh_wallets })).await);
    assert_eq!(code, StatusCode::OK);
    let after_save = session_counts(&state, &jar);
    assert_eq!(
        after_save.wallets,
        vec![
            ("Renamed".to_string(), None),
            ("Segwit".to_string(), Some("exchange-a".to_string())),
        ]
    );
    assert_eq!(
        [after_save.txs, after_save.addresses, after_save.labels],
        [before.txs, before.addresses, before.labels],
        "history, addresses and labels kept"
    );
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// A page saves section after section: after each save it reads the config again (with the new
// revision) and the next save succeeds; a save from the first read is refused.
#[tokio::test]
async fn saving_section_after_section_in_one_tab_works() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_two_saves_one_tab");
    let (state, jar, _paths) = vault_session(&node, &dir).await;
    let first = config_json(&state, &jar).await;
    assert_eq!(
        first["revision"].as_u64(),
        Some(0),
        "a new session starts at 0"
    );
    let code = status(page_save(&state, &jar, &first, json!({ "auto_lock_minutes": 30 })).await);
    assert_eq!(code, StatusCode::OK);
    let second = config_json(&state, &jar).await;
    assert_eq!(
        second["revision"].as_u64(),
        Some(1),
        "a save puts a new revision in force"
    );
    let code = status(
        page_save(
            &state,
            &jar,
            &second,
            json!({ "dust_threshold_sats": 2500, "check_next_spends": false }),
        )
        .await,
    );
    assert_eq!(code, StatusCode::OK);
    assert_eq!(
        config_json(&state, &jar).await["revision"].as_u64(),
        Some(2)
    );
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!(
        (
            config.auto_lock_minutes,
            config.dust_threshold_sats,
            config.check_next_spends
        ),
        (30, 2500, false),
        "both sections' changes are in force"
    );
    // The first read is stale now: a save from it is refused and changes nothing.
    let code = status(page_save(&state, &jar, &first, json!({ "gap_limit": 40 })).await);
    assert_eq!(code, StatusCode::CONFLICT);
    let (config, _) = session_full(&state, &jar).unwrap();
    assert_eq!(config.gap_limit, 20);
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// A save without the config revision — a client that never read it, or a dropped field — is
// refused with the existing 409 and leaves the config and vault unchanged.
#[tokio::test]
async fn a_config_save_without_a_revision_changes_nothing() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let dir = TempPath::dir("main_cfg_missing_revision");
    let (state, jar, paths) = vault_session(&node, &dir).await;
    let loaded = config_json(&state, &jar).await;
    assert_eq!(loaded["revision"].as_u64(), Some(0));
    let before = session_counts(&state, &jar);
    let vault_before = std::fs::read(&paths.vault).unwrap();

    let mut missing = loaded.clone();
    missing.as_object_mut().unwrap().remove("revision");
    assert_eq!(
        status(page_save(&state, &jar, &missing, json!({ "auto_lock_minutes": 30 })).await),
        StatusCode::CONFLICT
    );
    let mut null_rev = loaded.clone();
    null_rev["revision"] = json!(null);
    assert_eq!(
        status(page_save(&state, &jar, &null_rev, json!({ "auto_lock_minutes": 30 })).await),
        StatusCode::CONFLICT
    );
    assert_eq!(session_counts(&state, &jar), before);
    assert_eq!(std::fs::read(&paths.vault).unwrap(), vault_before);
    lock_session(&state).await;
    wait_no_clients(&node).await;
}

// The page tells a stale save (409) from another 409 (an old vault) by the server's exact text.
#[test]
fn the_page_knows_the_settings_changed_409_text() {
    assert!(
        APP_JS.contains(&format!("const SETTINGS_CHANGED = \"{SETTINGS_CHANGED}\";")),
        "app.js SETTINGS_CHANGED must equal routes/config.rs SETTINGS_CHANGED"
    );
}
