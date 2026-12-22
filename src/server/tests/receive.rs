//! The Receive routes: which address is handed out, offline, multisig, a change-only wallet.

use super::*;

/// The index `GET /api/receive` hands out for `wallet` from `index`.
async fn picked(state: &Arc<AppState>, jar: &Creds, wallet: &str, index: Option<&str>) -> u32 {
    receive(state, jar, rparams(Some(wallet), index))
        .await
        .ok()
        .unwrap()
        .index
}

// The demo chain: segwit receive 0, 1, 3 confirmed and 4 in the mempool; taproot receive 2.
// The lowest unused address comes first; `index` steps to the next unused one; the gap
// limit (20 past the last used one) is never passed; a mempool payment takes an address;
// every bad input is a 400, and without a session a 401.
#[tokio::test]
async fn receive_hands_out_unused_addresses_within_the_gap_limit() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_receive");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let (seg_id, tap_id) = (
        wallet::config::wallet_id(&seg).unwrap(),
        wallet::config::wallet_id(&tap).unwrap(),
    );

    let first = receive(&state, &jar, rparams(Some(&seg_id), None))
        .await
        .ok()
        .unwrap();
    assert_eq!(
        first,
        wallet::receive::ReceiveAddress {
            wallet: seg_id.clone(),
            index: 2,
            address: fake::address(&seg, 0, 2).to_string(),
            uri: format!("bitcoin:{}", fake::address(&seg, 0, 2)),
            max_index: 24, // last used 4 (the mempool coin) + gap 20
            label: None,
        }
    );
    assert_eq!(picked(&state, &jar, &seg_id, Some("3")).await, 5); // 3, 4 used
    assert_eq!(picked(&state, &jar, &seg_id, Some("24")).await, 24);
    assert_eq!(
        status(receive(&state, &jar, rparams(Some(&seg_id), Some("25"))).await),
        StatusCode::CONFLICT
    );
    assert_eq!(picked(&state, &jar, &tap_id, None).await, 0);
    assert_eq!(
        receive(&state, &jar, rparams(Some(&tap_id), Some("23")))
            .await
            .err()
            .map(|AppError(code, message)| (code, message.contains("gap limit"))),
        Some((StatusCode::CONFLICT, true))
    );

    // A mempool payment to receive 2: no longer handed out once the node reports it.
    node.pay(&fake::address(&seg, 0, 2), 1_234);
    for _ in 0..1000 {
        if picked(&state, &jar, &seg_id, None).await == 5 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(picked(&state, &jar, &seg_id, None).await, 5);

    // The QR code: the same address, as an SVG of its uppercase BIP21 URI.
    let r = receive_qr(
        State(Arc::clone(&state)),
        jar.clone(),
        Ok(Query(rparams(Some(&seg_id), Some("6")))),
    )
    .await
    .ok()
    .unwrap();
    assert_eq!(r.headers()[header::CONTENT_TYPE], "image/svg+xml");
    let bytes = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
    let svg = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(svg.starts_with("<?xml") && svg.ends_with("</svg>"), "{svg}");
    let expected = format!(
        "BITCOIN:{}",
        fake::address(&seg, 0, 6).to_string().to_uppercase()
    );
    assert_eq!(wallet::receive::tests::decode_svg(&svg), expected);

    // 400s: no wallet, an unknown one, malformed indices, a duplicate parameter.
    for bad in [
        rparams(None, None),
        rparams(Some("nope1234"), None),
        rparams(Some(&seg_id), Some("-1")),
        rparams(Some(&seg_id), Some("x")),
        rparams(Some(&seg_id), Some("100001")),
    ] {
        assert_eq!(
            status(receive(&state, &jar, bad).await),
            StatusCode::BAD_REQUEST
        );
    }
    let dup = Query::<ReceiveParams>::try_from_uri(
        &format!("/api/receive?wallet={seg_id}&wallet={tap_id}")
            .parse()
            .unwrap(),
    );
    let r = receive_address(State(Arc::clone(&state)), jar.clone(), dup).await;
    assert_eq!(status(r), StatusCode::BAD_REQUEST);
    // 401 before anything else, for both routes.
    let stranger = stranger();
    for jar in [Creds::default(), stranger] {
        assert_eq!(
            status(receive(&state, &jar, rparams(Some(&seg_id), None)).await),
            StatusCode::UNAUTHORIZED
        );
        let r = receive_qr(
            State(Arc::clone(&state)),
            jar,
            Ok(Query(rparams(None, Some("junk")))),
        )
        .await;
        assert_eq!(status(r), StatusCode::UNAUTHORIZED);
    }
    lock_session(&state).await;
}

// Offline with an empty store: nothing is used, so receive 0 first and the first
// `gap_limit` addresses at most.
#[tokio::test]
async fn receive_works_offline_from_the_store_alone() {
    let path = TempPath::db("main_receive_off");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let seg_id = wallet::config::wallet_id(&fake::segwit_descriptor()).unwrap();
    let r = receive(&state, &jar, rparams(Some(&seg_id), None))
        .await
        .ok()
        .unwrap();
    assert_eq!((r.index, r.max_index), (0, 19));
    assert_eq!(picked(&state, &jar, &seg_id, Some("19")).await, 19);
    assert_eq!(
        status(receive(&state, &jar, rparams(Some(&seg_id), Some("20"))).await),
        StatusCode::CONFLICT
    );
    lock_session(&state).await;
}

// D35: each Bitcoin Core multisig vector, as a wallet in its multipath form, through the
// handlers: `GET /api/receive` hands out Core's address at index 0 first and, stepping with
// `index`, Core's addresses at 1..4; `GET /api/config` carries the type label, the
// multisig flag and Core's index-0 address as the first receive address.
#[tokio::test]
async fn core_multisig_vectors_over_receive_and_config() {
    let v = testing::multisig_vectors::core();
    for d in &v.descriptors {
        let path = TempPath::db(&format!("main_core_{}", d.name));
        let mut cfg = demo_config("127.0.0.1:9".into());
        cfg.wallets = vec![Wallet {
            name: d.name.clone(),
            descriptor: d.multipath(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        }];
        let id = cfg.wallets[0].id().unwrap();
        let (state, jar) = unlocked(cfg, &path);
        let first = receive(&state, &jar, rparams(Some(&id), None))
            .await
            .ok()
            .unwrap();
        assert_eq!(
            (first.index, first.address.as_str()),
            (0, d.addresses[0].as_str())
        );
        for (i, expected) in (0..).zip(&d.addresses) {
            let r = receive(&state, &jar, rparams(Some(&id), Some(&i.to_string())))
                .await
                .ok()
                .unwrap();
            assert_eq!((r.index, &r.address), (i, expected), "{}", d.name);
        }
        let Json(view) = get_config(State(Arc::clone(&state)), jar.clone())
            .await
            .ok()
            .unwrap();
        let w = &view.wallets[0];
        assert!(w.multisig, "{}", d.name);
        assert!(
            w.kind.as_deref().unwrap().starts_with("Multisig 2-of-3 · "),
            "{}",
            d.name
        );
        assert_eq!(w.first_address.as_ref(), Some(&d.addresses[0]));
        lock_session(&state).await;
    }
}

// D49: a change-only wallet of your own is not handed out either (a readable 409), and the
// portfolio says so; a `<0;1>` wallet next to it still is.
#[tokio::test]
async fn receive_leaves_out_a_change_only_wallet() {
    let path = TempPath::db("main_recv_change_only");
    let mut cfg = demo_config("127.0.0.1:9".into());
    let mut change = Wallet::new("Change", format!("wpkh({}/1/*)", fake::TEST_XPUB));
    change.chain = Some(wallet::config::ChainRole::Change);
    cfg.wallets = vec![cfg.wallets[1].clone(), change];
    let ids = cfg.wallet_ids().unwrap();
    let (state, jar) = unlocked(cfg, &path);
    let r = receive(&state, &jar, rparams(Some(&ids[1]), None)).await;
    assert!(
        matches!(&r, Err(AppError(StatusCode::CONFLICT, m)) if m == wallet::receive::CHANGE_ONLY),
        "a change-only wallet: refused"
    );
    assert_eq!(picked(&state, &jar, &ids[0], None).await, 0);
    let Json(p) = portfolio_stored(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    let flags: Vec<(bool, bool)> = p.wallets.iter().map(|w| (w.node, w.receive)).collect();
    assert_eq!(flags, [(false, true), (false, false)]);
}
