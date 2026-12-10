//! The transaction routes: listing, filtering, a transaction's detail, pending transactions, rescan.

use super::*;

// Both routes are session-gated: no cookie, or a wrong one → 401, before any validation.
#[tokio::test]
async fn transaction_routes_need_a_session() {
    let path = TempPath::db("main_tx_gate");
    let (state, _jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let stranger = stranger();
    for jar in [Creds::default(), stranger] {
        assert_eq!(
            status(page(&state, &jar, params(None, Some("junk"), None)).await),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            status(detail(&state, &jar, "junk").await),
            StatusCode::UNAUTHORIZED
        );
    }
}

// Every 400 of the list (cursor, limit, wallet; an unparseable query string) and of the
// detail (txid); a well-formed but unknown txid → 404.
#[tokio::test]
async fn transaction_routes_reject_bad_input_and_unknown_txids() {
    let path = TempPath::db("main_tx_400");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    let txid = "ab".repeat(32);
    let bad_cursor = format!("x:{txid}");
    for bad in [
        params(None, Some(&bad_cursor), None),
        params(None, Some("100"), None),
        params(None, None, Some("0")),
        params(None, None, Some("201")),
        params(Some("nope1234"), None, None),
    ] {
        assert_eq!(
            status(page(&state, &jar, bad).await),
            StatusCode::BAD_REQUEST
        );
    }
    let rejected =
        Query::<TxListParams>::try_from_uri(&"/api/transactions?limit=1&limit=2".parse().unwrap());
    let r = transactions_page(State(Arc::clone(&state)), jar.clone(), rejected).await;
    assert_eq!(status(r), StatusCode::BAD_REQUEST); // duplicate parameter
    assert_eq!(
        status(page(&state, &jar, params(None, None, None)).await),
        StatusCode::OK
    );

    for bad in ["abc", &txid.to_uppercase(), &format!("{txid}0")] {
        assert_eq!(
            status(detail(&state, &jar, bad).await),
            StatusCode::BAD_REQUEST,
            "{bad}"
        );
    }
    assert_eq!(
        status(detail(&state, &jar, &txid).await),
        StatusCode::NOT_FOUND
    );
}

// D31 over the routes: the first page carries the pending txs (the demo's mempool payment
// and a new one), filtered by wallet with that wallet's net; a later page carries neither
// field; the detail of a pending txid says so. Offline: `pending_available: false` and no
// list at all — and a pending detail is a 404.
#[tokio::test]
async fn pending_transactions_are_listed_filtered_and_detailed() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_tx_pending");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let seg = fake::segwit_descriptor();
    let (seg_id, tap_id) = (
        wallet::config::wallet_id(&seg).unwrap(),
        wallet::config::wallet_id(&fake::taproot_descriptor()).unwrap(),
    );
    let paid = node.pay(&fake::address(&seg, 0, 5), 4_000).to_string();
    let mut first = None;
    for _ in 0..1000 {
        let b = body(&state, &jar, params(None, None, None))
            .await
            .ok()
            .unwrap();
        if b.pending.as_ref().is_some_and(|p| p.len() == 2) {
            first = Some(b);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let first = first.expect("two pending txs listed");
    assert_eq!(first.pending_available, Some(true));
    assert!(txs(&first).iter().all(|i| i.txid != paid)); // never in both lists
    let pending = first.pending.unwrap();
    let row = pending.iter().find(|p| p.txid == paid).unwrap();
    assert_eq!(
        (row.tx_type, row.net, row.height, row.replaceable),
        (wallet::classify::TxType::Received, 4_000, 0, true)
    );
    assert_eq!(row.wallets, vec![seg_id.clone()]);

    let only = |w: &str| params(Some(w), None, None);
    let seg_rows = body(&state, &jar, only(&seg_id))
        .await
        .ok()
        .unwrap()
        .pending
        .unwrap();
    assert_eq!(seg_rows.len(), 2);
    let tap_rows = body(&state, &jar, only(&tap_id))
        .await
        .ok()
        .unwrap()
        .pending
        .unwrap();
    assert!(tap_rows.is_empty()); // neither touches the taproot wallet

    let cursor = format!("o:130:{}", "f".repeat(64));
    let later = body(&state, &jar, params(None, Some(&cursor), None))
        .await
        .ok()
        .unwrap();
    assert!(later.pending.is_none() && later.pending_available.is_none());
    let json = serde_json::to_value(&later).unwrap();
    assert!(json.get("pending").is_none() && json.get("pending_available").is_none());

    let AnyTxDetail::Pending(d) = any_detail(&state, &jar, &paid).await.ok().unwrap() else {
        panic!("a pending detail");
    };
    assert!(d.pending && d.replaceable);
    assert_eq!((d.height, d.net, d.tx_fee), (0, 4_000, Some(1_000)));
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!(json["pending"], true);
    assert!(json["first_seen"].as_u64().unwrap() > 0);

    // Offline (the node is unreachable): unavailable, not empty.
    lock_session(&state).await;
    let path = TempPath::db("main_tx_pending_off");
    let (state, jar) = unlocked(demo_config("127.0.0.1:9".into()), &path);
    wait_view(&state, "offline", |v| v.phase == "offline").await;
    let b = body(&state, &jar, params(None, None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!(
        (b.pending_available, b.pending.is_none()),
        (Some(false), true)
    );
    let json = serde_json::to_value(&b).unwrap();
    assert_eq!(json["pending_available"], false);
    assert!(json.get("pending").is_none());
    assert_eq!(
        status(any_detail(&state, &jar, &paid).await),
        StatusCode::NOT_FOUND
    );
    lock_session(&state).await;
}

// End to end: unlocking starts the live engine, whose catch-up stores the demo chain from
// the fake node; then the routes return exactly its confirmed txs — all wallets and per
// wallet, paged — and the spend's detail with change.
#[tokio::test]
async fn synced_history_is_listed_and_detailed() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let cfg = demo_config(node.proxy());
    let path = TempPath::db("main_tx_e2e");
    let (state, jar) = unlocked(cfg.clone(), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;

    let data = fake::demo_chain(); // deterministic: the txids the node served
    let (seg, tap) = (fake::segwit_descriptor(), fake::taproot_descriptor());
    let (seg_id, tap_id) = (
        wallet::config::wallet_id(&seg).unwrap(),
        wallet::config::wallet_id(&tap).unwrap(),
    );
    let txid_paying = |d: &str, chain, index| {
        data.outpoint_paying(&fake::address(d, chain, index))
            .unwrap()
            .txid
            .to_string()
    };
    let spend = txid_paying(&seg, 1, 0); // the spend at 130 created change 0
    // The vsize of the tx the node served, as stored by the sync (D26).
    let vsize_of = |txid: &str| {
        let tx = data.transaction(txid.parse().unwrap()).unwrap();
        Some(i64::try_from(tx.vsize()).unwrap())
    };
    let row = |txid: String, height: u32, tx_type, net, fee, wallet: &str| TxSummary {
        vsize: vsize_of(&txid),
        txid,
        height,
        time: Some(i64::from(fake::block_time(height))),
        tx_type,
        net,
        fee,
        fee_shared: false,
        wallets: vec![wallet.to_string()],
        label: None,
        channel: None,
    };
    use crate::wallet::classify::TxType::{Received, Sent};
    let fee = Some(fake::FEE as i64);
    let expected_all = vec![
        row(spend.clone(), 130, Sent, -31_000, fee, &seg_id), // 30 000 paid + the fee
        row(txid_paying(&seg, 0, 3), 120, Received, 7_000, None, &seg_id),
        row(
            txid_paying(&seg, 0, 1),
            110,
            Received,
            20_000,
            None,
            &seg_id,
        ),
        row(txid_paying(&tap, 0, 2), 105, Received, 1_500, None, &tap_id),
        row(
            txid_paying(&seg, 0, 0),
            100,
            Received,
            50_000,
            None,
            &seg_id,
        ),
    ]; // the mempool coin (receive 4) is not stored, so not listed

    let all = page(&state, &jar, params(None, None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!((all.items, all.next_cursor), (expected_all.clone(), None));

    // "Load more" with limit 2: three pages, the same rows, the last without a cursor.
    let mut paged = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..3 {
        let p = page(&state, &jar, params(None, cursor.as_deref(), Some("2")))
            .await
            .ok()
            .unwrap();
        paged.extend(p.items);
        cursor = p.next_cursor;
    }
    assert_eq!((paged, cursor), (expected_all.clone(), None));

    let taproot = page(&state, &jar, params(Some(&tap_id), None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!(taproot.items, vec![expected_all[3].clone()]);
    let segwit = page(&state, &jar, params(Some(&seg_id), None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!(segwit.items.len(), 4);
    assert_eq!(
        (segwit.items[0].tx_type, segwit.items[0].net),
        (Sent, -31_000)
    );

    let d = detail(&state, &jar, &spend).await.ok().unwrap();
    assert_eq!(
        (d.tx_type, d.net, d.fee, d.fee_shared),
        (Sent, -31_000, fee, false)
    );
    assert_eq!((d.tx_fee, d.vsize), (fee, vsize_of(&spend)));
    // A received tx's detail shows the sender's fee and the size too (D26).
    let funding = txid_paying(&seg, 0, 1);
    let r = detail(&state, &jar, &funding).await.ok().unwrap();
    assert_eq!(
        (r.tx_type, r.fee, r.tx_fee, r.vsize),
        (Received, None, fee, vsize_of(&funding))
    );
    assert_eq!(d.time, Some(i64::from(fake::block_time(130))));
    assert_eq!(d.inputs.len(), 1);
    let input = &d.inputs[0];
    assert_eq!(input.address, Some(fake::address(&seg, 0, 0).to_string()));
    assert_eq!(input.path, Some((0, 0))); // "yours (Segwit, 0/0)"
    let paths: Vec<_> = d.outputs.iter().map(|o| o.path).collect();
    assert_eq!(paths, vec![None, Some((1, 0))]); // external payee, change 1/0
    assert_eq!(
        (input.value, input.owner.as_deref(), input.change),
        (Some(50_000), Some(seg_id.as_str()), false)
    );
    let outputs: Vec<(String, i64, Option<&str>, bool)> = d
        .outputs
        .iter()
        .map(|o| {
            (
                o.address.clone().unwrap(),
                o.value,
                o.owner.as_deref(),
                o.change,
            )
        })
        .collect();
    assert_eq!(
        outputs,
        vec![
            (fake::foreign_address(0xaa).to_string(), 30_000, None, false),
            (
                fake::address(&seg, 1, 0).to_string(),
                19_000,
                Some(seg_id.as_str()),
                true
            ),
        ]
    );
}

// The type filter over the route (D32), confirmed and pending alike, with paging; a bad
// type is a 400. And the portfolio's coins carry their block time.
#[tokio::test]
async fn type_filter_and_coin_times_over_the_routes() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_tx_typed");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    wait_view(&state, "live", |v| v.phase == "live").await;
    let seg = fake::segwit_descriptor();
    // A pending spend of receive 1's coin, besides the demo's pending payment to receive 4.
    let spent = node
        .spend_coin(&fake::address(&seg, 0, 1))
        .unwrap()
        .to_string();
    for _ in 0..1000 {
        let b = body(&state, &jar, params(None, None, None))
            .await
            .ok()
            .unwrap();
        if b.pending.as_ref().is_some_and(|p| p.len() == 2) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let sent = body(&state, &jar, typed("sent", None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!(txs(&sent).len(), 1);
    assert!(
        txs(&sent)
            .into_iter()
            .all(|t| t.tx_type == wallet::classify::TxType::Sent)
    );
    let pending: Vec<&str> = sent
        .pending
        .as_ref()
        .unwrap()
        .iter()
        .map(|p| p.txid.as_str())
        .collect();
    assert_eq!(pending, vec![spent.as_str()]);
    let received = body(&state, &jar, typed("received", None, None))
        .await
        .ok()
        .unwrap();
    assert_eq!(txs(&received).len(), 4);
    assert_eq!(received.pending.as_ref().unwrap().len(), 1);
    assert!(
        received
            .pending
            .unwrap()
            .iter()
            .all(|p| p.tx_type == wallet::classify::TxType::Received)
    );
    let internal = body(&state, &jar, typed("internal", None, None))
        .await
        .ok()
        .unwrap();
    assert!(txs(&internal).is_empty() && internal.pending.unwrap().is_empty());
    // Paging with a filter: limit 1, every received tx exactly once, newest first.
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut p = typed("received", None, cursor.as_deref());
        p.limit = Some("1".into());
        let page = page(&state, &jar, p).await.ok().unwrap();
        seen.extend(page.items.into_iter().map(|t| t.height));
        match page.next_cursor {
            Some(c) => cursor = Some(c),
            None => break,
        }
    }
    assert_eq!(seen, vec![120, 110, 105, 100]);
    for bad in ["", "all", "Sent", "to_yourself"] {
        assert_eq!(
            status(body(&state, &jar, typed(bad, None, None)).await),
            StatusCode::BAD_REQUEST,
            "{bad:?}"
        );
    }

    // Coin times: each stored coin's block time; the pending coin has none.
    let Json(p) = portfolio_stored(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert!(!p.utxos.is_empty());
    for u in &p.utxos {
        match u.confirmations {
            Some(0) => assert_eq!(u.time, None),
            _ => assert!(
                u.time
                    .is_some_and(|t| t >= i64::from(fake::block_time(100)))
            ),
        }
    }
    assert_eq!(p.wallets[0].kind, "Native SegWit");
    assert_eq!(p.wallets[1].kind, "Taproot");
    lock_session(&state).await;
}

// The route pauses after its stored reads and before the overlay read. Holding the DB lock at
// that barrier is what prevents a confirmation from landing between them and counting a coin twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn portfolio_snapshot_locks_out_confirmation_between_reads() {
    let data = fake::demo_chain();
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_portfolio_confirmation_interleaving");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    let before = wait_view(&state, "live", |v| v.phase == "live").await;
    let outpoint = data
        .outpoint_paying(&fake::address(&fake::segwit_descriptor(), 0, 4))
        .unwrap();
    let txid = outpoint.txid.to_string();
    let pause = Arc::new(PortfolioPause {
        reached: std::sync::Barrier::new(2),
        resume: std::sync::Barrier::new(2),
    });
    let request = {
        let state = Arc::clone(&state);
        let jar = jar.clone();
        let pause = Arc::clone(&pause);
        tokio::spawn(async move { portfolio_stored_paused(State(state), jar, pause).await })
    };
    let reached = {
        let pause = Arc::clone(&pause);
        tokio::task::spawn_blocking(move || pause.reached.wait())
    };
    reached.await.unwrap();

    let (_, db) = session_full(&state, &jar).unwrap();
    let db_was_locked = matches!(db.try_lock(), Err(std::sync::TryLockError::WouldBlock));
    let resume = {
        let pause = Arc::clone(&pause);
        tokio::task::spawn_blocking(move || pause.resume.wait())
    };
    resume.await.unwrap();
    let Json(p) = request.await.unwrap().ok().unwrap();
    assert!(
        db_was_locked,
        "the DB lock must cover both the stored and overlay reads"
    );

    let assert_one_coin = |p: &crate::wallet::portfolio::Portfolio| {
        let matching = p
            .utxos
            .iter()
            .filter(|u| u.txid == txid && u.vout == outpoint.vout)
            .count();
        let combined = i64::try_from(p.total_confirmed).unwrap() + p.total_unconfirmed;
        assert_eq!(
            (matching, combined),
            (1, 50_500),
            "one snapshot: no duplicate coin or double count"
        );
    };
    assert_one_coin(&p);

    node.mine();
    wait_view(&state, "confirmed", |v| {
        v.phase == "live"
            && v.tip == Some(141)
            && v.store_version > before.store_version
            && v.pending.is_empty()
    })
    .await;
    let Json(confirmed) = portfolio_stored(State(Arc::clone(&state)), jar.clone())
        .await
        .ok()
        .unwrap();
    assert_one_coin(&confirmed);
    lock_session(&state).await;
}

// Fire and forget: 202 at once, the rescan runs in the engine (every used address fetched
// again) and the store version moves when it is done.
#[tokio::test]
async fn rescan_answers_202_and_runs_in_the_engine() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("main_rescan");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    let before = wait_view(&state, "live", |v| v.phase == "live").await;
    let histories = node.requests_of("blockchain.scripthash.get_history");
    assert_eq!(
        code(rescan_now(State(Arc::clone(&state)), jar.clone()).await),
        StatusCode::ACCEPTED
    );
    wait_view(&state, "rescanned", |v| {
        v.phase == "live" && v.store_version > before.store_version
    })
    .await;
    assert_eq!(
        node.requests_of("blockchain.scripthash.get_history") - histories,
        6
    );
    // Locked → 401.
    lock_session(&state).await;
    assert_eq!(
        code(rescan_now(State(Arc::clone(&state)), jar).await),
        StatusCode::UNAUTHORIZED
    );
}

// 409 while a rescan is unanswered (the engine is stuck on a node trickling its replies),
// and while no engine runs (a config save restarting it).
#[tokio::test]
async fn rescan_refuses_a_second_one_and_a_missing_engine() {
    let mut chain = fake::demo_chain();
    chain.trickle(Duration::from_millis(20));
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("main_rescan_409");
    let (state, jar) = unlocked(demo_config(node.proxy()), &path);
    let rescan = || rescan_now(State(Arc::clone(&state)), jar.clone());
    assert_eq!(code(rescan().await), StatusCode::ACCEPTED);
    assert_eq!(code(rescan().await), StatusCode::CONFLICT);
    let (_, db) = session_full(&state, &jar).unwrap();
    let engine = take_engine(&state, &db);
    assert_eq!(code(rescan().await), StatusCode::CONFLICT);
    drop(engine);
    node.drop_clients(); // free the stuck engine thread
}

// ---- GET /api/events (D30) ----
