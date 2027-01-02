use super::*;
use crate::testing::fake_electrum::{self as fake, FakeChain, FakeElectrum};
use crate::util::TempPath;
use crate::wallet::config::Wallet;

const ONION: &str = fake::FAKE_ONION;
const HISTORY: &str = "blockchain.scripthash.get_history";
const SUBSCRIBE: &str = "blockchain.scripthash.subscribe";
const TX_GET: &str = "blockchain.transaction.get";
const HEADERS: &str = "blockchain.headers.subscribe";

/// Test timings: the same logic, on a fast clock.
pub(super) fn timing() -> Timing {
    Timing {
        poll: Duration::from_millis(30),
        coalesce: Duration::from_millis(100),
        block_settle: Duration::from_millis(700),
        ping_after: Duration::from_secs(60),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
        call_deadline: Duration::from_secs(10),
        ..Timing::default()
    }
}

pub(super) fn config(node: &FakeElectrum) -> Arc<Config> {
    Arc::new(Config {
        tor_proxy: node.proxy(),
        ..Config::for_tests(vec![
            Wallet {
                name: "Segwit".into(),
                descriptor: fake::segwit_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
            Wallet {
                name: "Taproot".into(),
                descriptor: fake::taproot_descriptor(),
                origin: None,
                origin_source: None,
                source: None,
                chain: None,
            },
        ])
    })
}

pub(super) fn open_db(path: &TempPath) -> Arc<Mutex<Connection>> {
    Arc::new(Mutex::new(
        store::open(path, &crate::storage::db_key::DbKey::test()).unwrap(),
    ))
}

pub(super) fn start(node: &FakeElectrum, db: &Arc<Mutex<Connection>>, timing: Timing) -> Engine {
    Engine::start_with(config(node), Arc::clone(db), timing)
}

/// The usual start of a live test: a fake Electrum serving `chain`, a fresh history DB named
/// after `tag`, and an engine on the test timings. Bind all four for the whole test (drop
/// order: engine, DB, file, node — the same as four `let`s in this order).
pub(super) fn start_demo(
    chain: FakeChain,
    tag: &str,
) -> (FakeElectrum, TempPath, Arc<Mutex<Connection>>, Engine) {
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db(tag);
    let db = open_db(&path);
    let engine = start(&node, &db, timing());
    (node, path, db, engine)
}

pub(super) fn live(engine: &Engine) -> LiveView {
    engine.wait_for("live", |v| v.phase == "live")
}

pub(super) fn seg() -> String {
    fake::segwit_descriptor()
}

fn seg_id() -> String {
    crate::wallet::config::wallet_id(&seg()).unwrap()
}

/// The scripthash of the segwit wallet's address `chain/index`.
fn sh(chain: usize, index: u32) -> String {
    scripthash(&fake::address(&seg(), chain, index))
}

/// Every stored tx as (txid, height, block_time), by height.
fn stored(db: &Mutex<Connection>) -> Vec<(String, i64, i64)> {
    let conn = locked(db);
    let mut stmt = conn
        .prepare("SELECT txid, height, block_time FROM txs ORDER BY height, txid")
        .unwrap();
    stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn txids(db: &Mutex<Connection>) -> HashSet<String> {
    stored(db).into_iter().map(|(t, _, _)| t).collect()
}

/// Poll the DB until `ready` holds (or fail after 20 s).
pub(super) fn wait_db(
    db: &Mutex<Connection>,
    what: &str,
    ready: impl Fn(&Mutex<Connection>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !ready(db) {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pending_of(view: &LiveView, wallet: &str) -> i64 {
    view.pending
        .iter()
        .find(|p| p.wallet == wallet)
        .map_or(0, |p| p.sats)
}

fn funding(data: &FakeChain, chain: usize, index: u32) -> bitcoin::Txid {
    data.outpoint_paying(&fake::address(&seg(), chain, index))
        .unwrap()
        .txid
}

/// Every stored coin's value together, in sats.
fn stored_sats(db: &Mutex<Connection>) -> i64 {
    store::current_utxos(&locked(db))
        .unwrap()
        .iter()
        .map(|u| u.value)
        .sum()
}

/// Pay a surely watched address, mine, and wait for it: whatever the node announced before
/// (one connection, in order) has been handled by then.
fn barrier(node: &FakeElectrum, db: &Mutex<Connection>) {
    let t = node.pay(&fake::address(&seg(), 0, 3), 7).to_string();
    node.mine();
    wait_db(db, "the barrier payment", |db| txids(db).contains(&t));
}

/// A chain whose segwit receive addresses `used` are each paid 1,000 sats in a block.
fn receive_chain(used: impl IntoIterator<Item = u32>) -> FakeChain {
    let mut chain = FakeChain::new(400);
    for index in used {
        chain.fund(&fake::address(&seg(), 0, index), 1_000, 100);
    }
    chain
}

/// One Segwit wallet (receive and change chains) with the given gap limit.
fn one_wallet(node: &FakeElectrum, gap: u32) -> Arc<Config> {
    let mut c = Config::for_tests(vec![Wallet {
        name: "Segwit".into(),
        descriptor: fake::segwit_descriptor(),
        origin: None,
        origin_source: None,
        source: None,
        chain: None,
    }]);
    c.tor_proxy = node.proxy();
    c.gap_limit = gap;
    Arc::new(c)
}

/// Pay 5,000 to `paid`, spend the coin at `spent` with no change, and check both show in the
/// pending list, then in the stored history and balance. A payment to a surely watched index
/// (`barrier`'s) ends the pending wait: the node sent the earlier notifications before it.
fn assert_payment_and_spend_past_the_gap(
    node: &FakeElectrum,
    db: &Mutex<Connection>,
    engine: &Engine,
    before: i64,
    spent: u32,
    paid: u32,
) {
    let paid_tx = node.pay(&fake::address(&seg(), 0, paid), 5_000).to_string();
    let spent_tx = node
        .spend_coin(&fake::address(&seg(), 0, spent))
        .unwrap()
        .to_string();
    let sentinel = node.pay(&fake::address(&seg(), 0, 3), 9).to_string();
    let deadline = Instant::now() + Duration::from_secs(20);
    let pending = loop {
        let pending = locked(&engine.state).pending_txs().unwrap_or_default();
        if pending.iter().any(|t| t.txid == sentinel) {
            break pending;
        }
        assert!(
            Instant::now() < deadline,
            "the sentinel never became pending"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    let has = |txid: &str| pending.iter().any(|t| t.txid == txid);
    assert!(has(&paid_tx), "pending payment past the gap");
    assert!(has(&spent_tx), "pending spend past the gap");
    node.mine();
    barrier(node, db);
    let stored = txids(db);
    assert!(stored.contains(&paid_tx), "stored payment past the gap");
    assert!(stored.contains(&spent_tx), "stored spend past the gap");
    assert_eq!(stored_sats(db), before + 5_000 - 1_000 + 9 + 7);
}

// ---- pure pieces ----

#[test]
fn needs_processing_compares_with_the_stored_status() {
    let (a, b) = (Some("a".repeat(64)), Some("b".repeat(64)));
    assert!(!needs_processing(&a, Some(&a.clone()))); // unchanged
    assert!(needs_processing(&b, Some(&a.clone()))); // changed
    assert!(needs_processing(&a, Some(&None))); // recorded, never processed
    assert!(needs_processing(&a, None)); // newly used
    assert!(needs_processing(&None, Some(&a.clone()))); // its history vanished
    assert!(!needs_processing(&None, None)); // unused, as ever
}

#[test]
fn backoff_doubles_with_jitter_up_to_the_cap_and_resets() {
    let t = Timing {
        backoff_min: Duration::from_secs(5),
        backoff_max: Duration::from_secs(300),
        ..Timing::default()
    };
    let mut b = Backoff::new(&t);
    let mut base = 5.0;
    // Long past the cap: 100 tries is a node away for hours.
    for _ in 0..100 {
        let d = b.next().as_secs_f64();
        assert!(
            d >= base * 0.8 - 1e-9 && d <= (base * 1.2f64).min(300.0) + 1e-9,
            "{d} vs {base}"
        );
        base = (base * 2.0f64).min(300.0);
    }
    b.reset();
    assert!(b.next() <= Duration::from_secs(6));
}

#[test]
fn the_version_grows_on_every_change_only() {
    let mut s = LiveState::new();
    s.set_phase(Phase::CatchingUp);
    s.set_tip(10);
    s.set_phase(Phase::Live { tip: 10 });
    let v = s.version;
    s.set_tip(10);
    s.set_phase(Phase::Live { tip: 10 });
    s.set_pending(Pending::default());
    s.set_progress(None);
    assert_eq!(s.version, v); // no change, no bump
    s.set_tip(11);
    assert_eq!(s.phase, Phase::Live { tip: 11 });
    let after_tip = s.version;
    assert!(after_tip > v);
    assert_eq!(s.view().checked_tip, None);
    s.set_checked_tip(Some(11));
    let after_checked = s.version;
    assert!(after_checked > after_tip);
    s.set_checked_tip(Some(11));
    assert_eq!(s.version, after_checked); // no change, no bump
    s.set_checked_tip(None);
    let after_clear = s.version;
    assert!(after_clear > after_checked);
    s.set_checked_tip(None);
    assert_eq!(s.version, after_clear);
    s.set_pending(Pending {
        amounts: [("w".to_string(), 5)].into_iter().collect(),
        ..Pending::default()
    });
    assert!(s.version > after_tip);
    assert_eq!(s.store_version, s.view().store_version);
    let before_store = s.store_version;
    s.bump_store();
    assert!(s.store_version > before_store && s.store_version == s.version);
    // A new engine's state starts above every version handed out so far.
    assert!(LiveState::new().version >= s.version);
    assert_eq!(
        s.view().pending,
        vec![PendingAmount {
            wallet: "w".into(),
            sats: 5
        }]
    );
    assert!(s.overlay().is_some());
    s.set_phase(Phase::Failed { error: "x".into() });
    assert_eq!(
        (s.view().phase, s.view().error.as_deref()),
        ("failed", Some("x"))
    );
    assert_eq!(s.view().address_limit, None);
    s.set_phase(Phase::TooManyAddresses {
        limit: 7,
        error: "y".into(),
    });
    let view = s.view();
    assert_eq!(
        (view.phase, view.error.as_deref(), view.address_limit),
        ("too_many_addresses", Some("y"), Some(7))
    );
    assert!(s.overlay().is_none());
    s.set_phase(Phase::Offline {
        retry_at: Instant::now(),
        retry_unix: 0,
        error: "z".into(),
    });
    assert!(
        s.overlay().is_none(),
        "offline: the last pending figures are not used"
    );
}

#[test]
fn live_view_bounds_node_error_text() {
    let mut state = LiveState::new();
    state.set_phase(Phase::Offline {
        retry_at: Instant::now(),
        retry_unix: 0,
        error: "é".repeat(MAX_REMOTE_ERROR_BYTES),
    });
    let error = state.view().error.unwrap();
    assert!(error.ends_with('…'), "{error}");
    assert!(error.len() <= MAX_REMOTE_ERROR_BYTES + '…'.len_utf8());
}

// ---- the engine against the fake node ----

fn test_pending_tx(
    txid: &str,
    inputs: Vec<(Option<&str>, Option<i64>)>,
    outputs: Vec<(Option<&str>, i64)>,
) -> PendingTx {
    PendingTx {
        txid: txid.into(),
        height: 0,
        first_seen: 1,
        replaceable: false,
        vsize: 100,
        fee: None,
        inputs: inputs
            .into_iter()
            .enumerate()
            .map(
                |(vin, (owner, value))| crate::wallet::transactions::InputView {
                    vin: vin as u32,
                    prev_txid: "cd".repeat(32),
                    prev_vout: 0,
                    value,
                    address: None,
                    owner: owner.map(str::to_string),
                    change: false,
                    path: owner.map(|_| (0, 0)),
                    chain: 0,
                    from_your_spend: false,
                    sequence: None,
                    low_r: None,
                },
            )
            .collect(),
        outputs: outputs
            .into_iter()
            .enumerate()
            .map(
                |(vout, (owner, value))| crate::wallet::transactions::OutputView {
                    vout: vout as u32,
                    value,
                    address: None,
                    owner: owner.map(str::to_string),
                    change: false,
                    path: owner.map(|_| (0, 0)),
                    chain: 0,
                },
            )
            .collect(),
        version: 1,
        locktime: 0,
        tip: 140,
    }
}

fn test_pending_coin(txid: &str, wallet: &str, value: u64) -> PendingUtxo {
    PendingUtxo {
        wallet_id: wallet.into(),
        chain: 0,
        index: 4,
        address: "test address".into(),
        txid: txid.into(),
        vout: 0,
        value,
        change: false,
    }
}

#[test]
fn commit_drops_confirmed_pending_amounts() {
    let mut s = LiveState::new();
    s.set_phase(Phase::Live { tip: 140 });
    let txid = "ab".repeat(32);
    s.set_pending(Pending {
        amounts: [("w".to_string(), 3_000)].into_iter().collect(),
        utxos: vec![test_pending_coin(&txid, "w", 3_000)],
        unspent: BTreeMap::new(),
    });
    s.commit(&HashSet::from([txid.as_str()]), true);
    assert!(s.pending.utxos.is_empty());
    assert!(
        s.pending.amounts.is_empty(),
        "a confirmed coin's pending amount survived the commit"
    );
}

#[test]
fn commit_subtracts_only_the_confirmed_transactions() {
    let mut s = LiveState::new();
    s.set_phase(Phase::Live { tip: 140 });
    let confirmed = "ab".repeat(32);
    let still_pending = "cd".repeat(32);
    let other_pending = "ef".repeat(32);
    s.set_pending_txs(vec![
        test_pending_tx(
            &confirmed,
            vec![(Some("b"), Some(1_000))],
            vec![(Some("b"), 400)],
        ),
        test_pending_tx(&still_pending, vec![], vec![(Some("b"), 1_100)]),
        test_pending_tx(&other_pending, vec![], vec![(Some("a"), 3_000)]),
    ]);
    s.set_pending(Pending {
        amounts: [("a".to_string(), 3_000), ("b".to_string(), 500)]
            .into_iter()
            .collect(),
        utxos: vec![
            test_pending_coin(&confirmed, "b", 400),
            test_pending_coin(&still_pending, "b", 1_100),
            test_pending_coin(&other_pending, "a", 3_000),
        ],
        unspent: BTreeMap::new(),
    });

    s.commit(&HashSet::from([confirmed.as_str()]), true);

    assert_eq!(s.pending.amounts.get("a"), Some(&3_000));
    assert_eq!(s.pending.amounts.get("b"), Some(&1_100));
    assert_eq!(s.pending_txs.len(), 2);
    assert!(s.pending_txs.iter().all(|tx| tx.txid != confirmed));
    assert_eq!(s.pending.utxos.len(), 2);
    assert!(s.pending.utxos.iter().all(|tx| tx.txid != confirmed));
}

#[test]
fn commit_treats_an_absent_amount_as_zero() {
    let mut s = LiveState::new();
    s.set_phase(Phase::Live { tip: 140 });
    let incoming = "ab".repeat(32);
    let outgoing = "cd".repeat(32);
    s.set_pending_txs(vec![
        test_pending_tx(&incoming, vec![], vec![(Some("b"), 1_000)]),
        test_pending_tx(&outgoing, vec![(Some("b"), Some(1_000))], vec![(None, 900)]),
    ]);
    s.set_pending(Pending {
        amounts: BTreeMap::new(), // +1,000 and -1,000 cancel, so the overlay omits the entry.
        utxos: vec![test_pending_coin(&incoming, "b", 1_000)],
        unspent: BTreeMap::new(),
    });

    s.commit(&HashSet::from([incoming.as_str()]), true);

    assert_eq!(s.pending.amounts.get("b"), Some(&-1_000));
    assert_eq!(s.pending_txs.len(), 1);
    assert_eq!(s.pending_txs[0].txid, outgoing);
}

#[test]
fn commit_drops_only_amounts_it_cannot_recompute() {
    let mut s = LiveState::new();
    s.set_phase(Phase::Live { tip: 140 });
    let confirmed = "ab".repeat(32);
    let still_pending = "cd".repeat(32);
    s.set_pending_txs(vec![
        test_pending_tx(&confirmed, vec![(None, None)], vec![(Some("b"), 400)]),
        test_pending_tx(&still_pending, vec![], vec![(Some("a"), 3_000)]),
    ]);
    s.set_pending(Pending {
        amounts: [("a".to_string(), 3_000), ("b".to_string(), 900)]
            .into_iter()
            .collect(),
        utxos: vec![
            test_pending_coin(&confirmed, "b", 400),
            test_pending_coin(&still_pending, "a", 3_000),
        ],
        unspent: BTreeMap::new(),
    });

    s.commit(&HashSet::from([confirmed.as_str()]), true);

    assert_eq!(s.pending.amounts.get("a"), Some(&3_000));
    assert!(!s.pending.amounts.contains_key("b"));
}

// Catch-up at open: the confirmed graph is stored (not the mempool tx), each used
// address's status is saved, the pending overlay shows the mempool coin, the tip is known.
#[test]
fn catch_up_stores_the_chain_and_saves_statuses() {
    let (_node, _path, db, engine) = start_demo(fake::demo_chain(), "live_catch_up");
    let view = live(&engine);
    assert_eq!(view.tip, Some(140));
    assert_eq!(
        view.pending,
        vec![PendingAmount {
            wallet: seg_id(),
            sats: 3_000
        }]
    );
    let heights: Vec<i64> = stored(&db).iter().map(|(_, h, _)| *h).collect();
    assert_eq!(heights, vec![100, 105, 110, 120, 130]);
    assert!(
        stored(&db)
            .iter()
            .all(|(_, h, t)| *t == i64::from(fake::block_time(u32::try_from(*h).unwrap())))
    );
    let statuses = store::address_statuses(&locked(&db)).unwrap();
    assert_eq!(statuses.len(), 6); // seg receive 0,1,3,4 + change 0; taproot receive 2
    assert!(statuses.values().all(Option::is_some), "{statuses:?}");
    assert!(engine.stop(Duration::from_secs(5)));

    // The stored graph is complete (D18): every fee (the fundings' from a parent fetched in
    // one batch, the spend's from a tx of the same batch), the served tx's vsize, the UTXOs
    // and the balance curve.
    let data = fake::demo_chain();
    let conn = locked(&db);
    let mut stmt = conn.prepare("SELECT txid, fee, vsize FROM txs").unwrap();
    let rows: Vec<(String, Option<i64>, Option<i64>)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (txid, fee, vsize) in &rows {
        let tx = data.transaction(txid.parse().unwrap()).unwrap();
        assert_eq!(*fee, Some(i64::try_from(fake::FEE).unwrap()));
        assert_eq!(*vsize, Some(i64::try_from(tx.vsize()).unwrap()));
    }
    let mut utxos: Vec<(String, i64)> = store::current_utxos(&conn)
        .unwrap()
        .into_iter()
        .map(|u| (u.address.unwrap(), u.value))
        .collect();
    utxos.sort();
    let tap = fake::taproot_descriptor();
    let mut expected = vec![
        (fake::address(&seg(), 0, 1).to_string(), 20_000),
        (fake::address(&seg(), 0, 3).to_string(), 7_000),
        (fake::address(&seg(), 1, 0).to_string(), 19_000),
        (fake::address(&tap, 0, 2).to_string(), 1_500),
    ];
    expected.sort();
    assert_eq!(utxos, expected); // receive 0 was spent; receive 4 is only in the mempool
    let t = |h| i64::from(fake::block_time(h));
    let points = store::balance_over_time(&conn).unwrap();
    assert_eq!(
        points[..4],
        [
            (t(100), 50_000),
            (t(105), 51_500),
            (t(110), 71_500),
            (t(120), 78_500)
        ]
    );
    assert_eq!((points.len(), points[4]), (5, (t(130), 47_500)));
}

// The point of statuses: re-opening with nothing changed asks for no history — except, D31,
// the histories of the addresses showing mempool activity (the demo's receive 4, and a
// payment to receive 5 made before the reopen): exactly those, once each, and no other. The
// pending txs are rebuilt from them.
#[test]
fn a_reopen_fetches_only_the_histories_of_addresses_with_mempool_activity() {
    let (node, _path, db, first) = start_demo(fake::demo_chain(), "live_second_open");
    live(&first);
    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000).to_string();
    wait_pending(&first, "the payment", |p| p.len() == 2);
    assert!(first.stop(Duration::from_secs(5)));
    let before: Vec<usize> = (0..=6)
        .map(|i| node.requests_for(HISTORY, &sh(0, i)))
        .collect();
    let (histories, txs) = (node.requests_of(HISTORY), node.requests_of(TX_GET));

    let second = start(&node, &db, timing());
    let view = live(&second);
    let pending = wait_pending(&second, "rebuilt", |p| p.len() == 2);
    assert!(pending.iter().any(|p| p.txid == paid));
    assert_eq!(node.requests_of(HISTORY) - histories, 2);
    for i in [4, 5] {
        let i = usize::try_from(i).unwrap();
        assert_eq!(
            node.requests_for(HISTORY, &sh(0, u32::try_from(i).unwrap())),
            before[i] + 1
        );
    }
    // Each pending tx and its (foreign) parent; no stored tx again.
    assert_eq!(node.requests_of(TX_GET) - txs, 4);
    assert_eq!(pending_of(&view, &seg_id()), 7_000);
    assert_eq!(node.requests_of(HEADERS), 2);
    assert!(second.stop(Duration::from_secs(5)));
}

// A payment lands in the mempool: pending only, nothing stored, the version moves. Mined:
// stored (with the earlier mempool coin), pending cleared, the tip follows.
#[test]
fn a_payment_is_pending_until_mined_then_stored() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_pay_mine");
    let before = live(&engine).version;
    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000).to_string();
    let view = engine.wait_for("pending 7000", |v| pending_of(v, &seg_id()) == 7_000);
    assert!(view.version > before);
    assert!(!txids(&db).contains(&paid)); // the mempool never enters the store
    assert_eq!(stored(&db).len(), 5);

    assert_eq!(node.mine(), 141);
    let view = engine.wait_for("mined", |v| v.tip == Some(141) && v.pending.is_empty());
    assert_eq!(view.phase, "live");
    wait_db(&db, "both mined txs stored", |db| stored(db).len() == 7);
    let at_141: Vec<String> = stored(&db)
        .into_iter()
        .filter(|(_, h, _)| *h == 141)
        .map(|(t, _, _)| t)
        .collect();
    assert!(at_141.contains(&paid));
    assert!(engine.stop(Duration::from_secs(5)));
}

// A reorg re-mines a stored tx one block later: its row is moved, with the new block time.
#[test]
fn a_reorg_height_change_updates_the_row() {
    let data = fake::demo_chain();
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_reorg_move");
    live(&engine);
    let moved = funding(&data, 0, 1); // +20 000 at 110
    node.move_tx(moved, 111);
    let txid = moved.to_string();
    wait_db(&db, "the row moved", |db| {
        stored(db).iter().any(|(t, h, _)| *t == txid && *h == 111)
    });
    let row = stored(&db)
        .into_iter()
        .find(|(t, _, _)| *t == txid)
        .unwrap();
    assert_eq!(row.2, i64::from(fake::block_time(111)));
    assert_eq!(stored(&db).len(), 5);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A reorg drops a stored tx: it and its stored child (the spend at 130) are deleted with
// their rows; the emptied addresses are unused again; everything else stays.
#[test]
fn a_vanished_tx_is_deleted_with_its_child() {
    let data = fake::demo_chain();
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_reorg_drop");
    live(&engine);
    let parent = funding(&data, 0, 0).to_string(); // +50 000 at 100, spent at 130
    let child = funding(&data, 1, 0).to_string(); // the spend (it pays change 0)
    node.remove_tx(funding(&data, 0, 0));
    wait_db(&db, "parent and child gone", |db| {
        let t = txids(db);
        !t.contains(&parent) && !t.contains(&child)
    });
    let heights: Vec<i64> = stored(&db).iter().map(|(_, h, _)| *h).collect();
    assert_eq!(heights, vec![105, 110, 120]);
    let conn = locked(&db);
    let orphans: i64 = conn
        .query_row(
            "SELECT (SELECT count(*) FROM outputs WHERE txid NOT IN (SELECT txid FROM txs)) \
                  + (SELECT count(*) FROM inputs WHERE txid NOT IN (SELECT txid FROM txs))",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0);
    let statuses = store::address_statuses(&conn).unwrap();
    let r0 = fake::address(&seg(), 0, 0).to_string();
    let c0 = fake::address(&seg(), 1, 0).to_string();
    assert!(!statuses.contains_key(&r0) && !statuses.contains_key(&c0));
    assert_eq!(statuses.len(), 4);
    drop(conn);
    assert!(engine.stop(Duration::from_secs(5)));
}

// An address far out in the subscribed window becomes used: the window grows so that
// `gap_limit` unused addresses follow it, and a payment there is seen too.
#[test]
fn the_gap_window_extends_when_an_address_becomes_used() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_gap");
    live(&engine);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 99)), 1); // the walk's first window
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 100)), 0);
    let far = node.pay(&fake::address(&seg(), 0, 90), 1_000).to_string();
    node.mine();
    wait_db(&db, "index 90 stored", |db| txids(db).contains(&far));
    engine.wait_for("subscribed up to 110", |_| {
        node.requests_for(SUBSCRIBE, &sh(0, 110)) == 1
    });
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 111)), 0); // exactly 90 + gap 20
    let further = node.pay(&fake::address(&seg(), 0, 110), 2_000).to_string();
    node.mine();
    wait_db(&db, "index 110 stored", |db| txids(db).contains(&further));
    // A reconnect rebuilds the watch from the walk: the window must still reach past 110, so a
    // payment and a spend at its far end are seen.
    let headers = node.requests_of(HEADERS);
    node.drop_clients();
    engine.wait_for("live again", |v| {
        v.phase == "live" && node.requests_of(HEADERS) > headers
    });
    let balance = stored_sats(&db);
    let paid = node.pay(&fake::address(&seg(), 0, 121), 3_000).to_string();
    let spent = node
        .spend_coin(&fake::address(&seg(), 0, 110))
        .unwrap()
        .to_string();
    node.mine();
    barrier(&node, &db);
    let stored = txids(&db);
    assert!(stored.contains(&paid), "payment past the gap stored");
    assert!(stored.contains(&spent), "spend past the gap stored");
    assert_eq!(stored_sats(&db), balance + 3_000 - 2_000 + 7);
    assert!(engine.stop(Duration::from_secs(5)));
}

// The next session starts its cursor at the highest used address the walk probed or the store
// recorded: after a reconnect or an unlock, a payment and a spend past the gap show pending,
// stored and in the balance.
#[test]
fn a_reconnect_shows_a_payment_and_a_spend_past_the_gap() {
    let (node, _path, db, engine) = start_demo(
        receive_chain((0..=30).chain(60..=120)),
        "live_gap_reconnect",
    );
    live(&engine);
    assert_eq!(stored_sats(&db), 92_000);
    assert_eq!(
        store::used_indices(&locked(&db), &seg_id(), 0)
            .unwrap()
            .last(),
        Some(&120)
    );
    let headers = node.requests_of(HEADERS);
    node.drop_clients();
    engine.wait_for("live again", |v| {
        v.phase == "live" && node.requests_of(HEADERS) > headers
    });
    assert_payment_and_spend_past_the_gap(&node, &db, &engine, 92_000, 110, 121);
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn an_unlock_shows_a_payment_and_a_spend_past_the_gap() {
    let (node, _path, db, engine) =
        start_demo(receive_chain((0..=30).chain(60..=120)), "live_gap_unlock");
    live(&engine);
    assert_eq!(stored_sats(&db), 92_000);
    assert!(engine.stop(Duration::from_secs(5)));
    let engine = start(&node, &db, timing());
    live(&engine);
    assert_payment_and_spend_past_the_gap(&node, &db, &engine, 92_000, 110, 121);
    assert!(engine.stop(Duration::from_secs(5)));
}

// Lowering the gap limit keeps addresses already found watched, including the unused ones
// between the walk's first window and the recorded window (Receive hands out the lowest
// unused one).
#[test]
fn lowering_the_gap_limit_keeps_found_addresses_watched() {
    let node = FakeElectrum::start(receive_chain((0..=50).chain([130]))).unwrap();
    let path = TempPath::db("live_gap_lowered");
    let db = open_db(&path);
    let engine = Engine::start_with(one_wallet(&node, 100), Arc::clone(&db), timing());
    live(&engine);
    assert_eq!(stored_sats(&db), 52_000);
    assert_eq!(
        store::used_indices(&locked(&db), &seg_id(), 0)
            .unwrap()
            .last(),
        Some(&130)
    );
    assert!(engine.stop(Duration::from_secs(5)));
    let engine = Engine::start_with(one_wallet(&node, 20), Arc::clone(&db), timing());
    live(&engine);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 130)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 100)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 150)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 151)), 1);
    assert_payment_and_spend_past_the_gap(&node, &db, &engine, 52_000, 130, 131);
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_rescan_after_lowering_the_gap_keeps_recorded_addresses_watched() {
    let node = FakeElectrum::start(receive_chain((0..=50).chain([130]))).unwrap();
    let path = TempPath::db("live_gap_rescan");
    let db = open_db(&path);
    let engine = Engine::start_with(one_wallet(&node, 100), Arc::clone(&db), timing());
    live(&engine);
    assert_eq!(stored_sats(&db), 52_000);
    assert!(engine.stop(Duration::from_secs(5)));
    let engine = Engine::start_with(one_wallet(&node, 20), Arc::clone(&db), timing());
    live(&engine);
    let reply = engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap();
    assert_eq!(reply, Ok(()));
    live(&engine);
    assert_payment_and_spend_past_the_gap(&node, &db, &engine, 52_000, 130, 131);
    assert!(engine.stop(Duration::from_secs(5)));
}

// Mempool activity past the gap, with a status unchanged across the reconnect, is seeded again.
#[test]
fn a_pending_tx_past_the_gap_is_seeded_again() {
    let (node, _path, db, engine) =
        start_demo(receive_chain((0..=30).chain(60..=120)), "live_gap_pending");
    live(&engine);
    assert_eq!(stored_sats(&db), 92_000);
    let paid = node.pay(&fake::address(&seg(), 0, 110), 5_000).to_string();
    engine.wait_for("pending", |v| pending_of(v, &seg_id()) == 5_000);
    let headers = node.requests_of(HEADERS);
    node.drop_clients();
    engine.wait_for("live again", |v| {
        v.phase == "live" && node.requests_of(HEADERS) > headers
    });
    assert_eq!(pending_of(&engine.view(), &seg_id()), 5_000);
    let pending = locked(&engine.state).pending_txs().unwrap();
    assert!(pending.iter().any(|t| t.txid == paid), "pending row lost");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A coin received and spent again in the mempool leaves its address with no balance change;
// after a reconnect both rows are still listed (with or without change paid to you).
fn assert_received_and_spent_survive_reconnect(with_change: bool, tag: &str) {
    let a = fake::address(&seg(), 0, 5);
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), tag);
    live(&engine);
    let received = node.pay(&a, 40_000).to_string();
    let spent = if with_change {
        node.send_coin(&a, &fake::address(&seg(), 1, 0))
            .unwrap()
            .to_string()
    } else {
        node.spend_coin(&a).unwrap().to_string()
    };
    let p = wait_pending(&engine, "both rows", |p| p.len() == 3);
    for txid in [&received, &spent] {
        assert!(p.iter().any(|t| &t.txid == txid), "missing {txid}");
    }
    let headers = node.requests_of(HEADERS);
    node.drop_clients();
    engine.wait_for("live again", |v| {
        v.phase == "live" && node.requests_of(HEADERS) > headers
    });
    let p = wait_pending(&engine, "both rows after reconnect", |p| p.len() == 3);
    for txid in [&received, &spent] {
        assert!(
            p.iter().any(|t| &t.txid == txid),
            "missing {txid} after reconnect"
        );
    }
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn received_and_spent_in_the_mempool_survives_reconnect() {
    assert_received_and_spent_survive_reconnect(false, "live_pending_reconnect");
}

#[test]
fn received_and_spent_with_change_survives_reconnect() {
    assert_received_and_spent_survive_reconnect(true, "live_pending_reconnect_change");
}

// A tx evicted between the history that listed it and the request for it: the update reads the
// histories again and retries on the same session, without going Offline.
#[test]
fn a_tx_evicted_between_two_requests_keeps_the_session() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_pending_evict_on_get");
    live(&engine);
    let subscribes = node.requests_of(SUBSCRIBE);
    let gone = node.pay_then_evict_on_get(&fake::address(&seg(), 0, 5), 4_000);
    engine.wait_for("the tx was asked for", |_| {
        node.requests_for(TX_GET, &gone.to_string()) >= 1
    });
    barrier(&node, &db);
    assert_eq!(node.requests_of(HEADERS), 1, "the session was dropped");
    assert_eq!(node.requests_of(SUBSCRIBE), subscribes, "subscribed again");
    let p = wait_pending(&engine, "live", |_| true);
    assert!(p.iter().all(|t| t.txid != gone.to_string()));
    assert!(engine.stop(Duration::from_secs(5)));
}

// The same window with replace-by-fee: the retry reads the history again, lists the
// replacement and stays on the same session.
#[test]
fn a_tx_replaced_between_two_requests_keeps_the_session() {
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_pending_replace_on_get");
    live(&engine);
    let subscribes = node.requests_of(SUBSCRIBE);
    let demo = wait_pending(&engine, "the demo row", |p| p.len() == 1)[0]
        .txid
        .clone();
    let old = node.pay_then_replace_on_get(&fake::address(&seg(), 0, 5), 4_000);
    let p = wait_pending(&engine, "the replacement", |p| p.len() == 2);
    assert!(p.iter().all(|t| t.txid != old.to_string()));
    let new = p
        .iter()
        .find(|t| t.txid != demo)
        .expect("the replacement row");
    assert_eq!(row(new).net, 3_000);
    assert_eq!(node.requests_of(HEADERS), 1, "the session was dropped");
    assert_eq!(node.requests_of(SUBSCRIBE), subscribes, "subscribed again");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A tx the server lists but never serves still ends the session after the bounded retries.
#[test]
fn a_tx_listed_but_never_served_still_goes_offline() {
    let mut chain = fake::demo_chain();
    let t = chain.fund(&fake::address(&seg(), 0, 5), 4_000, 0).txid;
    chain.withhold(t);
    let (node, _path, _db, engine) = start_demo(chain, "live_pending_never_served");
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(view.error.unwrap().contains("not serving"));
    let asks = node.requests_for(TX_GET, &t.to_string());
    assert!(
        (1..=STATUS_RETRIES as usize + 1).contains(&asks),
        "{asks} requests"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// A tx that vanished past the gap while the app was closed is seen again (its recorded address
// keeps its window) and leaves the balance and the address table.
#[test]
fn a_tx_that_vanished_past_the_gap_leaves_the_balance() {
    let data = receive_chain([3, 85, 104]);
    let gone = funding(&data, 0, 104);
    let (node, _path, db, engine) = start_demo(data, "live_gap_stale");
    live(&engine);
    assert_eq!(stored_sats(&db), 3_000);
    assert!(engine.stop(Duration::from_secs(5)));
    node.remove_tx(gone);
    let engine = start(&node, &db, timing());
    live(&engine);
    assert_eq!(stored_sats(&db), 2_000);
    assert_eq!(
        store::used_indices(&locked(&db), &seg_id(), 0).unwrap(),
        vec![3, 85]
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// A recorded address emptied by a reorg is watched so the reorg clears it, and the next
// catch-up no longer widens the window from it.
#[test]
fn a_recorded_address_emptied_by_a_reorg_stops_widening_the_window() {
    let data = receive_chain([3, 85, 104]);
    let gone = funding(&data, 0, 104);
    let (node, _path, db, engine) = start_demo(data, "live_gap_reorg");
    live(&engine);
    assert_eq!(stored_sats(&db), 3_000);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 124)), 1);
    node.remove_tx(gone);
    wait_db(&db, "104 cleared by the reorg", |db| {
        !txids(db).contains(&gone.to_string())
            && store::used_indices(&locked(db), &seg_id(), 0).unwrap() == vec![3, 85]
    });
    assert_eq!(stored_sats(&db), 2_000);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 124)), 1);
    assert!(engine.stop(Duration::from_secs(5)));
    let engine = start(&node, &db, timing());
    live(&engine);
    // 85 + gap 20 = 105 is the new window end; 106..124 are no longer subscribed.
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 105)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 106)), 1);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 124)), 1);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A recorded index far past the walk's first window is reached in batches of 100, and every
// unused address in between is watched too.
#[test]
fn a_high_recorded_index_is_reached_in_batches() {
    let mut data = FakeChain::new(400);
    for index in [0, 900, 1700] {
        data.fund(&fake::address(&seg(), 0, index), 1_000, 100);
    }
    let node = FakeElectrum::start(data).unwrap();
    let path = TempPath::db("live_gap_high_index");
    let db = open_db(&path);
    let engine = Engine::start_with(one_wallet(&node, 1000), Arc::clone(&db), timing());
    live(&engine);
    assert_eq!(stored_sats(&db), 3_000);
    assert_eq!(
        store::used_indices(&locked(&db), &seg_id(), 0).unwrap(),
        vec![0, 900, 1700]
    );
    assert!(engine.stop(Duration::from_secs(5)));
    let trips = node.round_trips();
    let engine = Engine::start_with(
        one_wallet(&node, 20),
        Arc::clone(&db),
        Timing {
            max_next_spend_checks: 0,
            ..timing()
        },
    );
    live(&engine);
    use Progress::{Processing, Walking};
    let mut expected = vec![
        Walking { checked: 0 },
        Walking { checked: 100 },
        Walking { checked: 200 },
    ];
    expected.extend((3..=18).map(|i| Walking { checked: i * 100 }));
    expected.push(Walking { checked: 1_821 });
    expected.push(Processing { done: 0, total: 0 });
    assert_eq!(
        engine.progress_log(),
        expected,
        "the window extension counts its windows"
    );
    // `server.version` + headers + the two chains' first windows + 16 extension batches of 100
    // through 1699 and one of 21 (1700..1721) + the pending seed's balances and unspent coins.
    assert_eq!(node.round_trips() - trips, 1 + 1 + 2 + 17 + 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 100)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 1000)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 1700)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 1720)), 2);
    assert_eq!(node.requests_for(SUBSCRIBE, &sh(0, 1721)), 1);
    assert_eq!(stored_sats(&db), 3_000);
    // A used address extending the window later (inside `refresh`) stays out of the walking count.
    node.pay(&fake::address(&seg(), 0, 1720), 1_000);
    engine.wait_for("extended past 1720", |_| {
        node.requests_for(SUBSCRIBE, &sh(0, 1740)) == 2
    });
    assert_eq!(
        engine.progress_log(),
        expected,
        "no walking progress during processing"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// At the subscription ceiling, a lowered gap limit keeps the recorded address's window: the
// ceiling message suggests removing a wallet first.
#[test]
fn at_the_address_cap_lowering_the_gap_keeps_found_addresses() {
    let node = FakeElectrum::start(receive_chain((0..=50).chain([130]))).unwrap();
    let path = TempPath::db("live_gap_cap");
    let db = open_db(&path);
    let engine = Engine::start_with(one_wallet(&node, 100), Arc::clone(&db), timing());
    live(&engine);
    assert_eq!(stored_sats(&db), 52_000);
    assert!(engine.stop(Duration::from_secs(5)));
    let engine = Engine::start_with(
        one_wallet(&node, 20),
        Arc::clone(&db),
        Timing {
            max_subscriptions: 250,
            ..timing()
        },
    );
    let view = engine.wait_for("the ceiling or live", |v| {
        v.phase == "too_many_addresses" || v.phase == "live"
    });
    assert_eq!(view.phase, "too_many_addresses", "{view:?}");
    assert_eq!(view.address_limit, Some(250));
    assert_eq!(view.tip, Some(400), "the restarted engine knows the tip");
    assert_eq!(
        view.checked_tip, None,
        "a restarted engine starts without a checked block"
    );
    let error = view.error.unwrap();
    assert!(error.contains("remove a wallet first"), "{error}");
    assert!(!error.contains("misbehaving"), "{error}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// The connection drops; a payment happens around it; the reconnect's catch-up fetches the
// history of that one changed address — plus (D31) that of receive 4, unchanged but with
// mempool activity — and no other.
#[test]
fn a_reconnect_catches_up_only_changed_addresses() {
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_reconnect");
    live(&engine);
    let histories = node.requests_of(HISTORY);
    node.drop_clients();
    node.pay(&fake::address(&seg(), 0, 6), 6_000);
    engine.wait_for("reconnected with the payment", |v| {
        v.phase == "live" && node.requests_of(HEADERS) >= 2 && pending_of(v, &seg_id()) == 9_000
    });
    assert_eq!(node.requests_of(HISTORY) - histories, 2);
    assert_eq!(node.requests_for(HISTORY, &sh(0, 6)), 1);
    assert_eq!(node.requests_for(HISTORY, &sh(0, 4)), 2);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A node whose history never matches the status it announces: a few bounded retries, then
// an error and Offline (with backoff) — and nothing of that round is stored.
#[test]
fn a_lying_node_is_retried_then_backed_off() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    node.lie_about(&sh(0, 1));
    let path = TempPath::db("live_lying");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(
        view.error.as_deref().unwrap().contains("misbehaving"),
        "{view:?}"
    );
    assert_eq!(
        node.requests_for(HISTORY, &sh(0, 1)),
        1 + usize::try_from(STATUS_RETRIES).unwrap()
    );
    assert!(stored(&db).is_empty());
    assert!(
        store::address_statuses(&locked(&db))
            .unwrap()
            .values()
            .all(Option::is_none)
    );
    let started = Instant::now();
    assert!(engine.stop(Duration::from_secs(5))); // Stop cuts the 30 s backoff short
    assert!(started.elapsed() < Duration::from_secs(2));
}

// A burst of 500 notifications for one address costs one round of processing (one fetch,
// plus one retry for the bogus status), not 500.
#[test]
fn a_notification_flood_is_coalesced() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_flood");
    live(&engine);
    let before = node.requests_for(HISTORY, &sh(0, 1));
    node.flood(&sh(0, 1), 500);
    std::thread::sleep(Duration::from_millis(600));
    let view = engine.view();
    assert_eq!(view.phase, "live");
    let fetched = node.requests_for(HISTORY, &sh(0, 1)) - before;
    assert!((1..=2).contains(&fetched), "{fetched}");
    assert_eq!(stored(&db).len(), 5); // nothing really changed
    assert!(engine.stop(Duration::from_secs(5)));
}

// D47: wallets needing more watched addresses than the ceiling stop the engine in a phase
// of its own — not "misbehaving", not Offline with a countdown: no reconnect loop, the
// ceiling in the view, nothing stored. A Rescan tries again (and is answered with the
// reason); Lock ends it at once.
#[test]
fn more_addresses_than_the_ceiling_stop_the_engine_in_their_own_phase() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_ceiling");
    let db = open_db(&path);
    // 2 wallets × 2 chains × a 20-address gap window: 80 to watch at least.
    let engine = start(
        &node,
        &db,
        Timing {
            max_subscriptions: 50,
            ..timing()
        },
    );
    let view = engine.wait_for("the ceiling", |v| v.phase == "too_many_addresses");
    assert_eq!(view.address_limit, Some(50));
    assert_eq!(view.retry_at, None);
    assert_eq!(view.tip, Some(140), "the node answered its tip: {view:?}");
    assert_eq!(
        view.checked_tip, None,
        "no address was walked, so no block was checked: {view:?}"
    );
    let error = view.error.unwrap();
    assert!(
        error.contains("more watched addresses than this app supports (50)")
            && !error.contains("misbehaving"),
        "{error}"
    );
    assert!(stored(&db).is_empty());
    // No reconnect loop: the backoff here is 50-200 ms, yet nothing is tried again.
    let connects = node.requests_of(HEADERS);
    std::thread::sleep(Duration::from_millis(600));
    assert_eq!(node.requests_of(HEADERS), connects);
    assert_eq!(engine.view().phase, "too_many_addresses");
    // A Rescan walks again, reaches the same ceiling, and says so.
    let outcome = engine.rescan().unwrap();
    let reply = outcome.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(reply.unwrap_err().contains("supports (50)"));
    assert_eq!(node.requests_of(HEADERS), connects + 1);
    engine.wait_for("the ceiling again", |v| v.phase == "too_many_addresses");
    let started = Instant::now();
    assert!(engine.stop(Duration::from_secs(5)));
    assert!(started.elapsed() < Duration::from_secs(2));
}

// The ceiling in words: grouped digits.
#[test]
fn the_ceiling_message_groups_its_digits() {
    let text = TooManyAddresses {
        limit: MAX_SUBSCRIPTIONS,
    }
    .to_string();
    assert!(text.contains("(20,000)"), "{text}");
    assert_eq!(group_thousands(999), "999");
    assert_eq!(group_thousands(1_000), "1,000");
    assert_eq!(group_thousands(1_234_567), "1,234,567");
}

// A legitimate burst is worked at the history-fetch ceiling, not mistaken for a flood. Empty
// histories keep the fixture focused on pacing: recorded stale statuses make every announced
// `null` a change, and a completed fetch clears it. The 601 case also repeats every notification.
fn changed_addresses_are_paced(n: usize) {
    let wallet_count = n.div_ceil(2_000);
    let gap = u32::try_from(n.div_ceil(wallet_count * 2)).unwrap();
    let wallets = (0..wallet_count)
        .map(|i| Wallet {
            name: format!("Burst {i}"),
            descriptor: format!("wpkh({}/{i}/<0;1>/*)", fake::TEST_XPUB),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        })
        .collect();
    let node = FakeElectrum::start(FakeChain::new(100)).unwrap();
    let mut config = Config::for_tests(wallets);
    config.tor_proxy = node.proxy();
    config.gap_limit = gap;
    let config = Arc::new(config);
    let mut owned = Vec::with_capacity(n);
    let mut announced = Vec::with_capacity(n);
    'wallets: for wallet in &config.wallets {
        let wallet_id = wallet.id().unwrap();
        for chain in 0..2u32 {
            for index in 0..gap {
                if owned.len() == n {
                    break 'wallets;
                }
                let address = fake::address(&wallet.descriptor, chain as usize, index);
                announced.push(scripthash(&address));
                owned.push(OwnedAddress {
                    address: address.to_string(),
                    wallet_id: wallet_id.clone(),
                    chain,
                    index,
                });
            }
        }
    }

    let path = TempPath::db(&format!("live_rate_{n}"));
    let db = open_db(&path);
    let fetch_log = Arc::new(Mutex::new(Vec::new()));
    let engine = Engine::start_with(
        config,
        Arc::clone(&db),
        Timing {
            queue_cap: 2 * n + 2,
            fetch_log: Some(Arc::clone(&fetch_log)),
            ..timing()
        },
    );
    live(&engine); // the first catch-up is not rate-limited
    {
        let mut conn = locked(&db);
        store::record_addresses(&mut conn, &owned).unwrap();
        conn.execute("UPDATE addresses SET status = 'stale'", [])
            .unwrap();
    }
    let repeats = if n == 601 { 2 } else { 1 };
    for _ in 0..repeats {
        for sh in &announced {
            node.notify(sh, None);
        }
    }

    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let view = engine.view();
        assert_ne!(
            view.phase, "offline",
            "{n} changes were treated as a flood: {view:?}"
        );
        let done = store::address_statuses(&locked(&db))
            .unwrap()
            .values()
            .all(Option::is_none);
        if done {
            break;
        }
        assert!(Instant::now() < deadline, "timed out pacing {n} changes");
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(engine.view().phase, "live");
    assert_eq!(node.requests_of(HEADERS), 1); // paced on one connection: no reconnect
    assert_eq!(node.requests_of(HISTORY), n); // none omitted, none fetched twice
    let times = locked(&fetch_log).clone();
    assert_eq!(times.len(), n);
    for i in MAX_HISTORY_FETCHES_PER_MINUTE..times.len() {
        let elapsed = times[i].duration_since(times[i - MAX_HISTORY_FETCHES_PER_MINUTE]);
        assert!(
            elapsed >= FETCH_WINDOW,
            "{} histories within {FETCH_WINDOW:?} at request {i}: only {elapsed:?} since request {}",
            MAX_HISTORY_FETCHES_PER_MINUTE + 1,
            i - MAX_HISTORY_FETCHES_PER_MINUTE
        );
    }
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_burst_of_600_changed_addresses_completes() {
    changed_addresses_are_paced(600);
}

#[test]
fn a_burst_of_601_changed_addresses_is_paced_and_coalesced() {
    changed_addresses_are_paced(601);
}

#[test]
fn a_burst_of_1_000_changed_addresses_is_paced() {
    changed_addresses_are_paced(1_000);
}

#[test]
fn a_burst_of_20_000_changed_addresses_is_paced() {
    changed_addresses_are_paced(20_000);
}

// A chatty node overflows the (tiny) notification queue during the catch-up: the engine
// runs a full re-check — a second catch-up — which finds nothing changed, then stays Live.
#[test]
fn a_queue_overflow_triggers_a_full_recheck() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    node.chatter(10);
    let path = TempPath::db("live_overflow");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            queue_cap: 2,
            ..timing()
        },
    );
    engine.wait_for("re-checked and live", |v| {
        v.phase == "live" && node.requests_of(HEADERS) == 2
    });
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(node.requests_of(HEADERS), 2); // one re-check, not a loop
    // The re-check fetched nothing again but receive 4's (mempool activity, D31).
    assert_eq!(node.requests_of(HISTORY), 7);
    assert_eq!(node.requests_for(HISTORY, &sh(0, 4)), 2);
    assert_eq!(engine.view().phase, "live");
    assert!(engine.stop(Duration::from_secs(5)));
}

/// Bound for `stop_is_prompt_and_closes_the_connection`: production's poll is 1 s, and a
/// loaded Intel CI runner (where a 10 ms sleep once stretched to 33 ms) needs several seconds
/// of slack for that wait to end and the thread to close the connection and finish.
const STOP_PROMPT: Duration = Duration::from_secs(5);

/// The wait given to `Engine::stop` in that test: much longer than `STOP_PROMPT`, so a Stop
/// that waited for the node (which sends nothing here) would hit it and fail.
const STOP_WAIT: Duration = Duration::from_secs(30);

// Stop is seen within the poll interval: the thread ends and the connection closes.
#[test]
fn stop_is_prompt_and_closes_the_connection() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_stop");
    let db = open_db(&path);
    let engine = Engine::start_with(config(&node), Arc::clone(&db), Timing::default());
    live(&engine);
    assert_eq!(node.clients(), 1);
    let started = Instant::now();
    assert!(engine.stop(STOP_WAIT), "the engine had to be detached");
    assert!(
        started.elapsed() < STOP_PROMPT,
        "stop took {:?} (bound {STOP_PROMPT:?})",
        started.elapsed()
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while node.clients() > 0 {
        assert!(Instant::now() < deadline, "the connection stayed open");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// A panic inside the engine becomes `Failed` (not a dead thread or a poisoned app); a
// Rescan restarts it.
#[test]
fn a_panic_fails_the_engine_and_a_rescan_restarts_it() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_panic");
    let db = open_db(&path);
    let flag = Arc::new(AtomicBool::new(true));
    let engine = start(
        &node,
        &db,
        Timing {
            panic_once: Some(Arc::clone(&flag)),
            ..timing()
        },
    );
    let view = engine.wait_for("failed", |v| v.phase == "failed");
    assert!(view.error.as_deref().unwrap().contains("internal error"));
    let outcome = engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap();
    assert_eq!(outcome, Ok(()));
    live(&engine);
    assert_eq!(stored(&db).len(), 5);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A rescan from scratch (`POST /rescan`): every used address is fetched again (statuses were
// cleared), every stored tx is fetched and stored again (D43) — so rows stored before
// schema v9, without version, locktime, sequence and low-R, get them — and the reply comes
// when it's done.
#[test]
fn a_rescan_reprocesses_every_address() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_rescan");
    live(&engine);
    // As rows stored before v9 would be.
    locked(&db)
        .execute_batch(
            "UPDATE txs SET version = NULL, locktime = NULL;
                 UPDATE inputs SET sequence = NULL, low_r = NULL;",
        )
        .unwrap();
    let missing = |db: &Mutex<Connection>| -> i64 {
        locked(db)
            .query_row(
                "SELECT (SELECT COUNT(*) FROM txs WHERE version IS NULL OR locktime IS NULL)
                          + (SELECT COUNT(*) FROM inputs WHERE sequence IS NULL)",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert!(missing(&db) > 0);
    let stored_txs = stored(&db).len();
    let (histories, txs) = (node.requests_of(HISTORY), node.requests_of(TX_GET));
    let outcome = engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap();
    assert_eq!(outcome, Ok(()));
    let view = engine.wait_for("live after the rescan", |v| v.phase == "live");
    assert_eq!(view.checked_tip, Some(140));
    assert_eq!(node.requests_of(HISTORY) - histories, 6);
    assert!(node.requests_of(TX_GET) - txs >= stored_txs);
    assert_eq!(missing(&db), 0, "every row has its v9 facts again");
    assert!(
        !store::rescan_pending(&locked(&db)).unwrap(),
        "the rescan's mark is cleared"
    );
    assert_eq!(stored(&db).len(), stored_txs, "nothing added, nothing lost");
    assert!(
        store::address_statuses(&locked(&db))
            .unwrap()
            .values()
            .all(Option::is_some)
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// D44: a rescan interrupted after its first step (statuses cleared, the mark written)
// — by a Lock, a config save, a restart — is finished by the next engine: it stores every
// tx again and then clears the mark. Without the mark (statuses gone some other way), a
// new engine plans against the stored rows as usual and rewrites nothing.
#[test]
fn an_interrupted_rescan_resumes_in_the_next_engine() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_rescan_resume");
    live(&engine);
    assert!(engine.stop(Duration::from_secs(5)));
    let strip = |db: &Mutex<Connection>| {
        locked(db)
            .execute_batch(
                "UPDATE txs SET version = NULL, locktime = NULL;
                     UPDATE inputs SET sequence = NULL, low_r = NULL;",
            )
            .unwrap()
    };
    let missing = |db: &Mutex<Connection>| -> i64 {
        locked(db)
            .query_row(
                "SELECT (SELECT COUNT(*) FROM txs WHERE version IS NULL)
                          + (SELECT COUNT(*) FROM inputs WHERE sequence IS NULL)",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    // No mark: statuses cleared by hand, as if by something else — nothing is rewritten.
    strip(&db);
    locked(&db)
        .execute("UPDATE addresses SET status = NULL", [])
        .unwrap();
    let engine = start(&node, &db, timing());
    live(&engine);
    assert!(engine.stop(Duration::from_secs(5)));
    assert!(
        missing(&db) > 0,
        "no rescan pending: rows planned as stored"
    );
    // The rescan's first step, then the engine is gone: the next one finishes it.
    store::clear_statuses(&locked(&db)).unwrap();
    assert!(store::rescan_pending(&locked(&db)).unwrap());
    let engine = start(&node, &db, timing());
    live(&engine);
    assert!(engine.stop(Duration::from_secs(5)));
    assert_eq!(missing(&db), 0, "the resumed rescan stored every tx again");
    assert!(
        !store::rescan_pending(&locked(&db)).unwrap(),
        "and cleared its mark"
    );
}

// A rescan while the node is unreachable reports the error instead of hanging.
#[test]
fn a_rescan_while_offline_reports_the_error() {
    let path = TempPath::db("live_rescan_offline");
    let db = open_db(&path);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let closed = listener.local_addr().unwrap().to_string();
    drop(listener); // nothing listens there now
    let mut cfg = (*config(&FakeElectrum::start(FakeChain::new(1)).unwrap())).clone();
    cfg.tor_proxy = closed;
    let engine = Engine::start_with(
        Arc::new(cfg),
        Arc::clone(&db),
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    engine.wait_for("offline", |v| v.phase == "offline");
    let outcome = engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// D44: a rescan answered with a connect error doesn't stay pending — the engine waits
// out its backoff instead of reconnecting in a tight loop. A "proxy" that hangs up at once
// counts the attempts: one before the rescan, one for it, and no more within the 30 s.
#[test]
fn a_failed_rescan_waits_out_the_backoff() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let path = TempPath::db("live_rescan_backoff");
    let db = open_db(&path);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = listener.local_addr().unwrap().to_string();
    let attempts = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&attempts);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            counter.fetch_add(1, Ordering::SeqCst);
            drop(stream); // hang up: the SOCKS5 handshake fails
        }
    });
    let mut cfg = (*config(&FakeElectrum::start(FakeChain::new(1)).unwrap())).clone();
    cfg.tor_proxy = proxy;
    let engine = Engine::start_with(
        Arc::new(cfg),
        Arc::clone(&db),
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    engine.wait_for("offline", |v| v.phase == "offline");
    let outcome = engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    std::thread::sleep(Duration::from_millis(1_500));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A node answering txid A with transaction B is caught; since every fetch happens before
// any write, nothing at all is stored — not even the statuses.
#[test]
fn a_substituted_transaction_is_refused_and_nothing_stored() {
    let mut chain = FakeChain::new(200);
    let a = chain.fund(&fake::address(&seg(), 0, 0), 5_000, 150);
    let b = chain.fund(&fake::address(&seg(), 0, 1), 6_000, 160);
    chain.substitute(a.txid, b.txid);
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("live_substituted");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(
        view.error
            .as_deref()
            .unwrap()
            .contains("different transaction"),
        "{view:?}"
    );
    assert!(stored(&db).is_empty());
    assert!(
        store::address_statuses(&locked(&db))
            .unwrap()
            .values()
            .all(Option::is_none)
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// A trickling node can't hang the engine: the per-call deadline cuts it off → Offline.
#[test]
fn a_trickling_node_hits_the_deadline() {
    let mut chain = fake::demo_chain();
    chain.trickle(Duration::from_millis(20));
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("live_trickle");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            call_deadline: Duration::from_millis(300),
            backoff_min: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(
        view.error.as_deref().unwrap().contains("deadline"),
        "{view:?}"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

/// Bound for `a_stop_during_a_long_batch_ends_the_engine_promptly`: D44 promises Stop ends the
/// engine within one reply, so the worst wait is the longest reply the fake sends during the
/// catch-up — 265 bytes (a `blockchain.transaction.get` reply) × the test's 10 ms per trickled
/// byte = 2.65 s — plus scheduler rounding. macOS rounds a 10 ms sleep up: measured 14 ms per
/// byte on an M4 Mac, and 33 ms per byte on the Intel CI runner (where Stop, asked 3 s into
/// the 218-byte headers reply, waited the 4.187 s left of it). At 33 ms per byte the longest
/// reply is 8.75 s (2.65 s nominal + 6.1 s of sleep rounding); the 7 s margin covers that 6.1 s
/// plus 0.9 s of thread scheduling, for 9.65 s. The whole catch-up trickles ~22 KiB (over 220 s
/// nominally), far above the bound, so a Stop that waited for the batch still fails.
const STOP_BOUND: Duration = Duration::from_millis(265 * 10 + 7_000);

/// D44: a Lock during a long batch ends the engine within one reply — the client
/// checks the engine's stop flag between replies and chunks — instead of after the whole
/// batch. Here every reply trickles in a byte per 10 ms, so one batch takes many seconds.
#[test]
fn a_stop_during_a_long_batch_ends_the_engine_promptly() {
    let mut chain = fake::demo_chain();
    chain.trickle(Duration::from_millis(10));
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("live_stop_batch");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            call_deadline: Duration::from_secs(120),
            ..timing()
        },
    );
    // Wait until the pipelined walk has sent a subscribe request: the engine is now inside the
    // long catch-up batch, reading its first trickled reply.
    let deadline = Instant::now() + Duration::from_secs(30);
    while node.requests_of(SUBSCRIBE) == 0 {
        assert!(
            Instant::now() < deadline,
            "the catch-up never reached the walk"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = Instant::now();
    // Wait longer than the bound so a slow Stop is measured there, still far below the batch.
    assert!(
        engine.stop(STOP_BOUND + Duration::from_secs(5)),
        "the engine had to be detached"
    );
    assert!(
        started.elapsed() < STOP_BOUND,
        "{:?} (bound {STOP_BOUND:?})",
        started.elapsed()
    );
}

// The write gate: a round whose gate refuses (the engine was stopped) writes nothing.
#[test]
fn a_closed_write_gate_writes_nothing() {
    let data = fake::demo_chain();
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_gate");
    let db = open_db(&path);
    let mut client = ElectrumClient::connect(&node.proxy(), ONION, 50001).unwrap();
    client.identify().unwrap();
    let address = fake::address(&seg(), 0, 1);
    let history = client
        .histories(std::slice::from_ref(&address), &mut ReplyBudget::batch())
        .unwrap()
        .remove(0);
    let items = [AddressHistory {
        address: address.to_string(),
        status: crate::chain::provider::status_of(&history),
        history,
    }];
    let err = sync::apply_histories(
        &mut client,
        &db,
        &items,
        false,
        &mut ReplyBudget::catch_up(),
        &|| Err(Stopped.into()),
        &|_, _| {},
    )
    .unwrap_err();
    assert!(is_stop(err.as_ref()));
    assert!(stored(&db).is_empty());
    let (changed, pending) = sync::apply_histories(
        &mut client,
        &db,
        &items,
        false,
        &mut ReplyBudget::catch_up(),
        &|| Ok(()),
        &|_, _| {},
    )
    .unwrap();
    assert!(changed && pending.is_empty());
    assert!(txids(&db).contains(&funding(&data, 0, 1).to_string()));
}

#[test]
fn catch_up_reply_budget_fails_the_whole_round_without_writing() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_round_reply_budget");
    let db = open_db(&path);
    let mut client = ElectrumClient::connect(&node.proxy(), ONION, 50001).unwrap();
    client.identify().unwrap();
    let address = fake::address(&seg(), 0, 1);
    let history = client
        .histories(std::slice::from_ref(&address), &mut ReplyBudget::batch())
        .unwrap()
        .remove(0);
    let items = [AddressHistory {
        address: address.to_string(),
        status: crate::chain::provider::status_of(&history),
        history,
    }];
    let err = sync::apply_histories(
        &mut client,
        &db,
        &items,
        false,
        &mut ReplyBudget::new("catch-up test", 1024 * 1024, 0),
        &|| Ok(()),
        &|_, _| {},
    )
    .unwrap_err();
    assert!(err.to_string().contains("item budget"), "{err}");
    assert!(stored(&db).is_empty(), "an over-budget round wrote a tx");
    assert!(
        store::address_statuses(&locked(&db))
            .unwrap()
            .values()
            .all(Option::is_none),
        "an over-budget round wrote a status"
    );
}

#[test]
fn parents_count_toward_the_pending_refresh_reply_budget() {
    let data = fake::demo_chain();
    let node = FakeElectrum::start(data.clone()).unwrap();
    let path = TempPath::db("live_pending_parent_budget");
    let db = open_db(&path);
    let mut client = ElectrumClient::connect(&node.proxy(), ONION, 50001).unwrap();
    client.identify().unwrap();
    let ids = vec![funding(&data, 0, 4).to_string()];
    let mut budget = ReplyBudget::new("pending test", 1024 * 1024, 1);
    let txs = sync::fetch_txs(&mut client, &ids, &mut budget).unwrap();
    let todo = vec![&txs[&ids[0]]];
    // The pending tx consumed the one available item. Its foreign parent must fail the same
    // budget instead of being retained as an uncounted second transaction.
    let err = sync::resolve_spent_outputs(&mut client, &db, &todo, &txs, &mut budget).unwrap_err();
    assert!(err.to_string().contains("item budget"), "{err}");
    assert_eq!(
        node.requests_of(TX_GET),
        2,
        "the parent fetch was attempted"
    );
}

#[test]
fn an_over_budget_pending_refresh_goes_offline_without_partial_results() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_pending_reply_budget");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            pending_budget: ReplyBudget::new("pending test", 1024 * 1024, 0),
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    let error = view.error.as_deref().unwrap();
    assert!(error.contains("pending test"), "{view:?}");
    assert!(error.contains("item budget"), "{view:?}");
    assert!(engine.pending_reader().snapshot().is_none());
    assert!(engine.stop(Duration::from_secs(5)));
}

// ---- D30: progress, last contact, publishing, the pending overlay ----

// The catch-up reports its two stages in order — walking (one window of 100 per chain:
// 2 wallets × 2 chains) then processing the 6 used addresses — and none once Live.
#[test]
fn the_catch_up_reports_its_progress() {
    let (_node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_progress");
    let view = live(&engine);
    assert_eq!(view.progress, None);
    use Progress::{Processing, Walking};
    assert_eq!(
        engine.progress_log(),
        vec![
            Walking { checked: 0 },
            Walking { checked: 100 },
            Walking { checked: 200 },
            Walking { checked: 300 },
            Walking { checked: 400 },
            Processing { done: 0, total: 6 },
            Processing { done: 6, total: 6 },
        ]
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// Every change is published on the watch channel (the latest view only); Stop closes it.
#[test]
fn views_are_published_and_stop_closes_the_channel() {
    let (_node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_publish");
    let mut rx = engine.subscribe().unwrap();
    let view = live(&engine);
    assert_eq!(rx.borrow_and_update().version, view.version);
    engine.poke();
    assert!(rx.has_changed().unwrap());
    assert!(rx.borrow_and_update().version > view.version);
    assert!(engine.stop(Duration::from_secs(5)));
    assert!(rx.has_changed().is_err()); // closed: the reader knows the engine is gone
}

// `last_contact` is the time of the node's last message; going Offline keeps it (and says
// when the next attempt is), so the page can show "last contact X ago".
#[test]
fn last_contact_is_kept_and_survives_going_offline() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_contact");
    let db = open_db(&path);
    let started = unix_now();
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = live(&engine);
    let seen = view.last_contact.expect("a contact time once live");
    assert!(seen >= started && seen <= unix_now(), "{seen}");
    assert_eq!(view.retry_at, None);
    let stored_before = view.store_version;
    node.drop_clients();
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(view.last_contact >= Some(seen));
    assert!(view.retry_at.unwrap() >= unix_now() + 20, "{view:?}");
    assert_eq!(view.tip, Some(140)); // the pill's last seen block
    assert_eq!(view.checked_tip, Some(140)); // "as of block 140"
    assert_eq!(view.store_version, stored_before); // nothing stored changed
    assert!(engine.stop(Duration::from_secs(5)));
}

// Done when: unlocking, the node answers its tip and the connection drops before the catch-up
// ends: the view keeps the node's tip for the pill, but names no completely checked block, so
// the total's age cannot claim "as of block N".
#[test]
fn a_drop_after_the_tip_before_the_first_catch_up_ends_names_no_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    node.drop_after(HEADERS, 1);
    let path = TempPath::db("live_first_catch_up_interrupted");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline after the tip", |v| v.phase == "offline");
    assert_eq!(view.tip, Some(140), "the node's tip was received: {view:?}");
    assert_eq!(
        view.checked_tip, None,
        "no block was completely checked: {view:?}"
    );
    assert!(view.last_contact.is_some(), "{view:?}");
    assert!(stored(&db).is_empty());
    assert!(engine.stop(Duration::from_secs(5)));
}

// Done when: live at block 140, connection lost, reconnected at block 145, lost again before
// the catch-up ends: the total still says "as of block 140" — the node's newer tip is kept for
// the pill, but the checked block stays at the last complete check.
#[test]
fn a_drop_during_a_reconnect_keeps_the_last_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_reconnect_interrupted");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(3),
            backoff_max: Duration::from_secs(3),
            ..timing()
        },
    );
    let view = live(&engine);
    assert_eq!(
        (view.tip, view.checked_tip),
        (Some(140), Some(140)),
        "{view:?}"
    );
    node.drop_after(HEADERS, 1);
    node.drop_clients();
    for _ in 0..5 {
        node.mine();
    }
    assert_eq!(node.tip(), 145);
    let view = engine.wait_for("offline after the reconnect at 145", |v| {
        v.phase == "offline" && v.tip == Some(145)
    });
    assert_eq!(view.tip, Some(145), "{view:?}");
    assert_eq!(view.checked_tip, Some(140), "{view:?}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// While Live, a new block's checked block moves only once the block's changes are in the store:
// after the live loop has refreshed them (and also for a block with no change to our addresses).
#[test]
fn a_new_block_moves_the_checked_block_while_live() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_block_checked");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = live(&engine);
    assert_eq!((view.tip, view.checked_tip), (Some(140), Some(140)));

    // demo_chain's mempool tx confirms in block 141: the block changes the store.
    assert_eq!(node.mine(), 141);
    let view = engine.wait_for("block 141 stored and checked", |v| {
        v.phase == "live" && v.tip == Some(141) && v.checked_tip == Some(141)
    });
    assert_eq!(view.checked_tip, Some(141));
    wait_db(&db, "block 141's tx stored", |db| stored(db).len() == 6);

    // Block 142 has no mempool tx to confirm: no watched address changes, and the checked
    // block still follows the tip.
    assert_eq!(node.mine(), 142);
    engine.wait_for("block 142 checked", |v| {
        v.phase == "live" && v.tip == Some(142) && v.checked_tip == Some(142)
    });
    node.drop_clients();
    let view = engine.wait_for("offline at 142", |v| v.phase == "offline");
    assert_eq!(view.tip, Some(142), "{view:?}");
    assert_eq!(view.checked_tip, Some(142), "{view:?}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A drop right after a new block arrives, before its changed addresses are stored, keeps the
// previous checked block: the node's tip moved but the store did not.
#[test]
fn a_drop_before_a_new_blocks_changes_are_stored_keeps_the_previous_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_block_dropped_before_store");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = live(&engine);
    assert_eq!(view.checked_tip, Some(140));
    node.drop_on(HISTORY, 1);
    assert_eq!(node.mine(), 141);
    let view = engine.wait_for("offline with the new tip", |v| {
        v.phase == "offline" && v.tip == Some(141)
    });
    assert_eq!(view.tip, Some(141), "{view:?}");
    assert_eq!(view.checked_tip, Some(140), "{view:?}");
    assert_eq!(stored(&db).len(), 5, "the block's change was not stored");
    assert!(engine.stop(Duration::from_secs(5)));
}

// ElectrumX sends a new block's header first and computes and sends the changed statuses
// afterwards (within 30 s): the checked block is named only once the settle time has passed
// since the header and a quiet moment has no notification queued, so the late change is stored
// before the block is named checked. The settle time is several seconds, so a slow machine
// cannot run it out before the late statuses' short sleep has passed.
#[test]
fn late_statuses_after_a_header_are_stored_before_the_block_is_named_checked() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_block_settle");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            block_settle: Duration::from_secs(5),
            ..timing()
        },
    );
    assert_eq!(live(&engine).checked_tip, Some(140));
    assert_eq!(node.mine_split(Duration::from_millis(300)), 141);
    let view = engine.wait_for("block 141 settled and checked", |v| {
        v.phase == "live" && v.tip == Some(141) && v.checked_tip == Some(141)
    });
    assert_eq!(view.checked_tip, Some(141));
    assert_eq!(
        stored(&db).len(),
        6,
        "the late change was stored before block 141 was named"
    );
    node.drop_clients();
    let view = engine.wait_for("offline after the settled block", |v| v.phase == "offline");
    assert_eq!(
        (view.tip, view.checked_tip),
        (Some(141), Some(141)),
        "{view:?}"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

// A drop after a block's header but before its late statuses arrive keeps the previous checked
// block: quiet moments pass (the pings) without naming it, and the settle time cannot run out
// during the test.
#[test]
fn a_drop_before_late_statuses_arrive_keeps_the_previous_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_dropped_before_late_statuses");
    let db = open_db(&path);
    let mut cfg = (*one_wallet(&node, 20)).clone();
    cfg.check_next_spends = false;
    let engine = Engine::start_with(
        Arc::new(cfg),
        Arc::clone(&db),
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            block_settle: Duration::from_secs(30),
            ping_after: Duration::from_millis(200),
            ..timing()
        },
    );
    assert_eq!(live(&engine).checked_tip, Some(140));
    assert_eq!(node.mine_split(Duration::from_secs(60)), 141);
    let view = engine.wait_for("the header before the late statuses", |v| {
        v.phase == "live" && v.tip == Some(141)
    });
    assert_eq!(view.checked_tip, Some(140), "{view:?}");
    // A ping is sent only at a quiet moment, after the settle check: with the settle wait
    // missing, the first of these quiet moments would have named block 141.
    let pings = node.requests_of("server.ping");
    let until = Instant::now() + Duration::from_secs(4);
    while node.requests_of("server.ping") < pings + 2 {
        assert!(Instant::now() < until, "no quiet moment");
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        engine.view().checked_tip,
        Some(140),
        "the quiet moments did not name block 141 before its changes"
    );
    node.drop_clients();
    let view = engine.wait_for("offline before the late statuses", |v| v.phase == "offline");
    assert_eq!(view.tip, Some(141), "{view:?}");
    assert_eq!(view.checked_tip, Some(140), "{view:?}");
    assert_eq!(stored(&db).len(), 4, "block 141's change was not stored");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A drop while the late statuses' histories are being read keeps the previous checked block.
// The settle time cannot run out during the test, so the drop is what keeps it old.
#[test]
fn a_drop_while_reading_late_statuses_keeps_the_previous_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_dropped_in_late_statuses");
    let db = open_db(&path);
    let mut cfg = (*one_wallet(&node, 20)).clone();
    cfg.check_next_spends = false;
    let engine = Engine::start_with(
        Arc::new(cfg),
        Arc::clone(&db),
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            block_settle: Duration::from_secs(30),
            ..timing()
        },
    );
    assert_eq!(live(&engine).checked_tip, Some(140));
    node.drop_on(HISTORY, 1);
    assert_eq!(node.mine_split(Duration::from_millis(400)), 141);
    let view = engine.wait_for("offline with the late statuses lost", |v| {
        v.phase == "offline" && v.tip == Some(141)
    });
    assert_eq!(view.tip, Some(141), "{view:?}");
    assert_eq!(view.checked_tip, Some(140), "{view:?}");
    assert_eq!(stored(&db).len(), 4, "block 141's change was not stored");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A rescan from scratch that is interrupted does not name the block from before the rescan:
// clearing the stored statuses starts the history again, so no block is checked until that
// rescan's catch-up ends.
#[test]
fn an_interrupted_rescan_clears_the_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_rescan_interrupted_checked");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = live(&engine);
    assert_eq!(view.checked_tip, Some(140));
    node.drop_after(HEADERS, 1);
    let outcome = engine.rescan().unwrap();
    let view = engine.wait_for("offline in the rescan", |v| v.phase == "offline");
    assert_eq!(view.tip, Some(140), "the node answered its tip: {view:?}");
    assert_eq!(view.checked_tip, None, "{view:?}");
    let error = outcome.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(error.is_err(), "{error:?}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// A new engine (an unlock, or a config save that restarts it) starts without a checked block
// even when the store already holds a complete history; an interrupted catch-up names none.
#[test]
fn a_new_engine_starts_without_a_checked_block() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_new_engine_checked");
    let db = open_db(&path);
    let engine = start(&node, &db, timing());
    assert_eq!(live(&engine).checked_tip, Some(140));
    assert!(engine.stop(Duration::from_secs(5)));

    node.drop_after(HEADERS, 1);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline in the new engine", |v| v.phase == "offline");
    assert_eq!(view.tip, Some(140), "{view:?}");
    assert_eq!(view.checked_tip, None, "{view:?}");
    assert_eq!(stored(&db).len(), 5, "the stored history is still there");
    assert!(engine.stop(Duration::from_secs(5)));
}

// Protocol 1.6 (ElectrumX 1.19 and later): every connection opens with `server.version`
// before anything else (the fake refuses a different first message), once per connection,
// with an empty client name and protocol 1.4 — so the server's log learns nothing about the
// app, and the scripthash methods stay available.
#[test]
fn every_connection_identifies_itself_first_and_once() {
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_identify");
    live(&engine);
    assert_eq!(node.targets().len(), 1);
    assert_eq!(node.requests_of("server.version"), 1);
    assert_eq!(node.requests_for("server.version", ""), 1);

    node.drop_clients();
    // The second connection stays true; the short Offline moment (50 ms backoff) can pass
    // between looks, and then never comes back.
    engine.wait_for("reconnected", |v| {
        v.phase == "live" && node.requests_of("server.version") >= 2
    });
    assert_eq!(node.targets().len(), 2);
    assert_eq!(node.requests_of("server.version"), 2);
    assert_eq!(node.requests_for("server.version", ""), 2);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A server that refuses `server.version` ends the session as an ordinary Offline: the server's
// words reach the page's error, nothing else is asked on that connection, and the engine will
// retry after its backoff.
#[test]
fn a_version_error_ends_as_an_ordinary_offline_with_the_servers_words() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    node.refuse_version("unsupported protocol version: 1.4");
    let path = TempPath::db("live_version_error");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    let error = view.error.as_deref().unwrap();
    assert!(
        error.contains("unsupported protocol version: 1.4"),
        "{view:?}"
    );
    assert!(view.retry_at.is_some(), "{view:?}");
    assert_eq!(node.requests_of("server.version"), 1);
    assert_eq!(node.requests(), 1);
    assert_eq!(node.requests_of(HEADERS), 0);
    assert!(engine.pending_reader().snapshot().is_none());
    assert!(engine.stop(Duration::from_secs(5)));
}

// A server that answers the version with an error still counts as the last contact.
#[test]
fn a_refused_version_is_still_a_contact() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    node.refuse_version("unsupported protocol version: 1.4");
    let path = TempPath::db("live_version_contact");
    let db = open_db(&path);
    let started = unix_now();
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(view.last_contact >= Some(started), "{view:?}");
    assert!(engine.stop(Duration::from_secs(5)));
}

// The version reply is bound by the engine's own call deadline, not the 120 s constant.
#[test]
fn the_version_reply_obeys_the_engine_deadline() {
    let mut chain = fake::demo_chain();
    chain.trickle(Duration::from_millis(50)); // the version reply takes over 3 s
    let node = FakeElectrum::start(chain).unwrap();
    let path = TempPath::db("live_version_deadline");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            call_deadline: Duration::from_millis(300),
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    engine.wait_for("offline", |v| v.phase == "offline");
    assert_eq!(node.requests_of(HEADERS), 0);
    assert!(engine.stop(Duration::from_secs(5)));
}

/// Wait until the engine is Live and its overlay satisfies `ready`.
fn wait_overlay(engine: &Engine, what: &str, ready: impl Fn(&Pending) -> bool) -> Pending {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(o) = engine.overlay().filter(|o| ready(&o.pending)) {
            return o.pending;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

// The pending overlay against the live fake node: a payment → a pending row + its amount;
// spending a stored coin in the mempool → that coin is "spending" (and the amount goes
// negative); a block → both cleared, the txs stored; a reorg still corrects the store. The
// store version moves only when the store does.
#[test]
fn pending_rows_and_spending_marks_follow_the_mempool() {
    let data = fake::demo_chain();
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_overlay");
    let first = live(&engine);
    // At open: the demo's own mempool coin (receive 4, 3 000).
    let p = wait_overlay(&engine, "the demo's pending coin", |p| p.utxos.len() == 1);
    let r4 = fake::address(&seg(), 0, 4).to_string();
    assert_eq!(
        (
            p.utxos[0].address.as_str(),
            p.utxos[0].value,
            p.utxos[0].index
        ),
        (r4.as_str(), 3_000, 4)
    );

    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000).to_string();
    let p = wait_overlay(&engine, "the payment's row", |p| p.utxos.len() == 2);
    let row = p.utxos.iter().find(|u| u.txid == paid).unwrap();
    assert_eq!(
        (
            row.wallet_id.as_str(),
            row.chain,
            row.index,
            row.vout,
            row.value
        ),
        (seg_id().as_str(), 0, 5, 0, 4_000)
    );
    assert_eq!(p.amounts.get(&seg_id()), Some(&7_000));
    assert!(!txids(&db).contains(&paid)); // the mempool never enters the store

    // Spend the stored 20 000 coin at receive 1 in the mempool.
    let r1 = fake::address(&seg(), 0, 1);
    let coin = funding(&data, 0, 1).to_string();
    let spend = node.spend_coin(&r1).unwrap().to_string();
    let p = wait_overlay(&engine, "the spending mark", |p| {
        p.is_spending(&r1.to_string(), &coin, 0)
    });
    assert_eq!(p.amounts.get(&seg_id()), Some(&(7_000 - 20_000)));
    assert!(!p.is_spending(&fake::address(&seg(), 0, 3).to_string(), "x", 0)); // no activity there
    let view = engine.view();
    assert_eq!(view.store_version, first.store_version); // nothing stored yet

    assert_eq!(node.mine(), 141);
    let p = wait_overlay(&engine, "cleared by the block", |p| {
        *p == Pending::default()
    });
    assert!(p.utxos.is_empty());
    wait_db(&db, "the block stored", |db| {
        let t = txids(db);
        t.contains(&paid) && t.contains(&spend)
    });
    let after_block = engine.wait_for("the store moved", |v| {
        v.store_version > first.store_version && v.tip == Some(141)
    });
    // The portfolio fold sees it all: receive 1 is gone, receive 5 is a confirmed coin.
    let utxos = store::current_utxos(&locked(&db)).unwrap();
    assert!(utxos.iter().all(|u| u.txid != coin));
    assert!(utxos.iter().any(|u| u.txid == paid));

    // A reorg moving the last block one up still corrects the stored rows.
    assert_eq!(node.reorg_last_block(), 3); // the three mempool txs mined at 141
    wait_db(&db, "moved to 142", |db| {
        stored(db).iter().any(|(t, h, _)| *t == paid && *h == 142)
    });
    engine.wait_for("the store moved again", |v| {
        v.store_version > after_block.store_version
    });
    assert!(engine.stop(Duration::from_secs(5)));
}

// The fold of the overlay into the portfolio, end to end: a pending row and a spending mark
// reach `/api/portfolio/stored`'s data.
#[test]
fn the_portfolio_shows_pending_rows_and_spending_marks() {
    let data = fake::demo_chain();
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_overlay_fold");
    let db = open_db(&path);
    let cfg = config(&node);
    let engine = Engine::start_with(Arc::clone(&cfg), Arc::clone(&db), timing());
    live(&engine);
    let r1 = fake::address(&seg(), 0, 1);
    node.spend_coin(&r1).unwrap();
    let coin = funding(&data, 0, 1).to_string();
    wait_overlay(&engine, "spending", |p| {
        p.is_spending(&r1.to_string(), &coin, 0)
    });
    let overlay = engine.overlay().unwrap();
    let utxos = store::current_utxos(&locked(&db)).unwrap();
    let p = crate::wallet::portfolio::portfolio_from_stored(&cfg, &utxos, Some(&overlay)).unwrap();
    let spending: Vec<&str> = p
        .utxos
        .iter()
        .filter(|u| u.spending)
        .map(|u| u.txid.as_str())
        .collect();
    assert_eq!(spending, vec![coin.as_str()]);
    let pending: Vec<u64> = p
        .utxos
        .iter()
        .filter(|u| u.confirmations == Some(0))
        .map(|u| u.value)
        .collect();
    assert_eq!(pending, vec![3_000]); // receive 4 (the spend pays a foreign payee)
    assert_eq!(p.total_confirmed, 47_500); // spending coins stay confirmed sats
    assert_eq!(p.total_unconfirmed, 3_000 - 20_000);
    assert!(engine.stop(Duration::from_secs(5)));
}

// A rescan is single-flight: a second request while the first is unanswered is refused.
#[test]
fn a_second_rescan_waits_for_the_first() {
    let (_node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_rescan_once");
    live(&engine);
    let first = engine.rescan().unwrap();
    assert!(engine.rescan().is_none());
    assert_eq!(first.recv_timeout(Duration::from_secs(20)).unwrap(), Ok(()));
    assert!(engine.rescan().is_some()); // answered: accepted again
    assert!(engine.stop(Duration::from_secs(5)));
}

// A caller woken by a rescan's reply can ask for the next rescan at once. The hook pauses the
// worker right after the waiting replies are sent, so the next rescan is asked before the
// worker gets any further — the gap where the old order still had the single-flight flag set.
#[test]
fn a_rescan_right_after_a_reply_is_accepted_at_once() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_rescan_after_reply");
    let db = open_db(&path);
    let (reached_tx, reached) = mpsc::channel();
    let (release_tx, release) = mpsc::channel();
    let hook = Arc::new(RescanReplyHook {
        armed: AtomicBool::new(false),
        reached: reached_tx,
        release: Mutex::new(release),
    });
    let engine = Engine::start_with(
        config(&node),
        Arc::clone(&db),
        Timing {
            rescan_reply_hook: Some(Arc::clone(&hook)),
            ..timing()
        },
    );
    live(&engine);
    hook.armed.store(true, Ordering::SeqCst);
    let first = engine.rescan().unwrap();
    reached.recv_timeout(Duration::from_secs(20)).unwrap();
    assert_eq!(first.recv_timeout(Duration::from_secs(20)).unwrap(), Ok(()));
    let second = engine.rescan();
    release_tx.send(()).unwrap();
    assert!(
        second.is_some(),
        "a rescan asked right after the reply was refused"
    );
    assert_eq!(
        second
            .unwrap()
            .recv_timeout(Duration::from_secs(20))
            .unwrap(),
        Ok(())
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_failed_rescan_send_does_not_latch_the_flag() {
    let (commands, inbox) = mpsc::channel();
    drop(inbox); // the engine thread is already gone
    let (_done_tx, done) = mpsc::channel();
    let engine = Engine {
        commands,
        stop: Arc::new(AtomicBool::new(false)),
        state: Arc::new(Mutex::new(LiveState::new())),
        rescanning: Arc::new(AtomicBool::new(false)),
        done,
        thread: None,
    };

    let first = engine.rescan().unwrap();
    assert!(first.recv().is_err(), "the failed command drops its reply");
    assert!(
        engine.rescan().is_some(),
        "a later rescan is accepted after the send failure"
    );
}

// D29 defense in depth: a config breaking the connection rules can't get here (setup,
// config save and unlock refuse it), but if one did, the engine fails before sending
// anything — and a rescan only fails again.
#[test]
fn a_config_breaking_d29_never_connects() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    for (onion, proxy, rule) in [
        ("electrum.example.com", node.proxy(), "v3 onion"),
        (ONION, "10.0.0.5:9050".to_string(), "this machine"),
    ] {
        let path = TempPath::db("live_d29");
        let db = open_db(&path);
        let mut cfg = (*config(&node)).clone();
        cfg.electrum_onion = onion.into();
        cfg.tor_proxy = proxy;
        let engine = Engine::start_with(Arc::new(cfg), Arc::clone(&db), timing());
        let view = engine.wait_for("failed", |v| v.phase == "failed");
        assert!(view.error.as_deref().unwrap().contains(rule), "{view:?}");
        let outcome = engine
            .rescan()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert!(outcome.unwrap_err().contains(rule));
        assert!(engine.stop(Duration::from_secs(5)));
    }
    assert_eq!(node.requests(), 0); // nothing ever reached the node
    assert!(node.targets().is_empty());
}

// ---- pending transactions (D31) ----

/// Wait until the engine is Live and its pending txs satisfy `ready`.
fn wait_pending(
    engine: &Engine,
    what: &str,
    ready: impl Fn(&[PendingTx]) -> bool,
) -> Vec<PendingTx> {
    let reader = engine.pending_reader();
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        if let Some(p) = reader.snapshot().filter(|p| ready(p)) {
            return p;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {:?}",
            engine.view()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn find<'a>(pending: &'a [PendingTx], txid: &str) -> &'a PendingTx {
    pending.iter().find(|p| p.txid == txid).unwrap()
}

/// The list row of `p` (all wallets).
fn row(p: &PendingTx) -> pending_tx::PendingSummary {
    let order = [
        seg_id(),
        crate::wallet::config::wallet_id(&fake::taproot_descriptor()).unwrap(),
    ];
    pending_tx::summaries(std::slice::from_ref(p), &order, None, None, &HashMap::new())
        .unwrap()
        .remove(0)
}

// A payment → a pending Received tx with its net, the tx's fee (resolved through the
// sender's fetched parent), its vsize, RBF and height 0. Spending a stored coin → a pending
// Sent tx with its fee shown. A payment to a fresh gap-window address is yours too.
#[test]
fn mempool_payments_and_spends_become_classified_pending_txs() {
    use crate::wallet::classify::TxType;
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_pending_kinds");
    live(&engine);
    let before = engine.view().pending_version;
    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000);
    let p = wait_pending(&engine, "the payment", |p| p.len() == 2);
    assert!(engine.view().pending_version > before);
    let tx = node_tx(&node, paid);
    let got = find(&p, &paid.to_string());
    assert_eq!(
        (got.height, got.replaceable, got.fee, got.vsize),
        (
            0,
            true,
            Some(i64::try_from(fake::FEE).unwrap()),
            i64::try_from(tx.vsize()).unwrap()
        )
    );
    let r = row(got);
    assert_eq!((r.tx_type, r.net, r.fee), (TxType::Received, 4_000, None)); // the sender's fee
    assert!(!txids(&db).contains(&paid.to_string())); // memory only (D18)

    let spend = node
        .spend_coin(&fake::address(&seg(), 0, 1))
        .unwrap()
        .to_string();
    let p = wait_pending(&engine, "the spend", |p| p.len() == 3);
    let r = row(find(&p, &spend));
    assert_eq!(
        (r.tx_type, r.net, r.fee),
        (TxType::Sent, -20_000, Some(1_000))
    );
    assert_eq!(
        find(&p, &spend).inputs[0].owner.as_deref(),
        Some(seg_id().as_str())
    );

    // Receive 15: inside the gap window, never used — not in `addresses` before this.
    let fresh = fake::address(&seg(), 0, 15).to_string();
    assert!(
        !store::address_statuses(&locked(&db))
            .unwrap()
            .contains_key(&fresh)
    );
    let gift = node.pay(&fake::address(&seg(), 0, 15), 900).to_string();
    let p = wait_pending(&engine, "the fresh one", |p| p.len() == 4);
    let r = row(find(&p, &gift));
    assert_eq!(
        (r.tx_type, r.net, r.wallets.clone()),
        (TxType::Received, 900, vec![seg_id()])
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

/// The tx the fake serves under `txid`.
fn node_tx(node: &FakeElectrum, txid: bitcoin::Txid) -> Transaction {
    let mut client = ElectrumClient::connect(&node.proxy(), ONION, 50001).unwrap();
    client.identify().unwrap();
    let hex = client
        .transactions_hex(&[txid.to_string()], &mut ReplyBudget::batch())
        .unwrap()
        .remove(0);
    bitcoin::consensus::encode::deserialize_hex(&hex).unwrap()
}

// A two-tx unconfirmed chain, both ours: both listed, the child at height -1, its input's
// value and owner resolved through the parent in memory (the parent fetched once).
#[test]
fn an_unconfirmed_chain_is_listed_and_resolved_through_the_parent() {
    use crate::wallet::classify::TxType;
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_pending_chain");
    live(&engine);
    let parent = node.pay(&fake::address(&seg(), 0, 5), 4_000).to_string();
    wait_pending(&engine, "the parent", |p| p.len() == 2);
    let child = node
        .send_coin(&fake::address(&seg(), 0, 5), &fake::address(&seg(), 1, 1))
        .unwrap()
        .to_string();
    let p = wait_pending(&engine, "the child", |p| {
        p.len() == 3 && p.iter().any(|t| t.txid == child && t.height == -1)
    });
    let c = find(&p, &child);
    assert_eq!((c.inputs[0].value, c.fee), (Some(4_000), Some(1_000)));
    assert_eq!(c.inputs[0].owner.as_deref(), Some(seg_id().as_str()));
    assert_eq!(row(c).tx_type, TxType::ToYourself);
    assert_eq!(find(&p, &parent).height, 0);
    assert_eq!(node.requests_for(TX_GET, &parent), 1); // memory, not a refetch
    assert!(engine.stop(Duration::from_secs(5)));
}

// A block: each pending tx moves to the store in the same version that drops it from the
// pending set. A reader doing what the HTTP layer does (DB lock, then the snapshot) never
// sees a tx in both places or in neither — checked at every moment it could look.
#[test]
fn a_block_moves_pending_txs_to_the_store_atomically() {
    let (node, _path, db, engine) = start_demo(fake::demo_chain(), "live_pending_block");
    live(&engine);
    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000).to_string();
    let first = wait_pending(&engine, "pending", |p| p.len() == 2);
    let watched: Vec<String> = first.iter().map(|p| p.txid.clone()).collect();
    let reader = engine.pending_reader();
    let stop = Arc::new(AtomicBool::new(false));
    let checker = {
        let (db, stop, watched) = (Arc::clone(&db), Arc::clone(&stop), watched.clone());
        std::thread::spawn(move || {
            let mut looks = 0usize;
            while !stop.load(Ordering::SeqCst) {
                let conn = locked(&db);
                if let Some(pending) = reader.snapshot() {
                    let stored = store::stored_heights(&conn, &watched).unwrap();
                    for txid in &watched {
                        let in_pending = pending.iter().any(|p| &p.txid == txid);
                        assert!(
                            in_pending != stored.contains_key(txid),
                            "{txid}: pending {in_pending}, stored {}",
                            stored.contains_key(txid)
                        );
                    }
                    looks += 1;
                }
                drop(conn);
                std::thread::yield_now();
            }
            looks
        })
    };
    let mut events = engine.subscribe().unwrap();
    let before = events.borrow_and_update().clone();
    node.mine();
    let after = wait_pending(&engine, "mined", <[PendingTx]>::is_empty);
    wait_db(&db, "stored", |db| {
        watched.iter().all(|t| txids(db).contains(t))
    });
    let view = engine.view();
    assert!(after.is_empty() && txids(&db).contains(&paid));
    assert!(view.pending_version > before.pending_version);
    assert!(view.store_version > before.store_version);
    stop.store(true, Ordering::SeqCst);
    assert!(checker.join().unwrap() > 0);
    assert!(engine.stop(Duration::from_secs(5)));
}

// Eviction removes a pending tx; RBF replaces it: the old txid gone, the new one listed.
#[test]
fn eviction_and_replacement_follow_the_mempool() {
    let (node, _path, _db, engine) = start_demo(fake::demo_chain(), "live_pending_rbf");
    live(&engine);
    let paid = node.pay(&fake::address(&seg(), 0, 5), 4_000);
    wait_pending(&engine, "paid", |p| p.len() == 2);
    let new = node.replace(paid).unwrap().to_string();
    let p = wait_pending(&engine, "replaced", |p| p.iter().any(|t| t.txid == new));
    assert!(p.iter().all(|t| t.txid != paid.to_string()));
    let r = find(&p, &new);
    assert_eq!(
        (r.fee, r.replaceable, row(r).net),
        (Some(2_000), true, 3_000)
    );

    node.remove_tx(new.parse().unwrap()); // evicted
    let p = wait_pending(&engine, "evicted", |p| p.len() == 1);
    assert!(p.iter().all(|t| t.txid != new));
    assert!(engine.stop(Duration::from_secs(5)));
}

// A chain of your own unconfirmed spends (change coming back to an address of yours) keeps
// its sign, amount and fee at any depth: at depths 25, 26, 40, 64 and beyond it is still Sent
// and every spent coin resolves through its tracked pending parent, with no extra request.
#[test]
fn own_unconfirmed_chain_resolves_at_any_depth() {
    use crate::wallet::classify::TxType;
    let mut chain = fake::demo_chain();
    let r5 = fake::address(&seg(), 0, 5);
    let coin = chain.fund(&r5, 300_000, 0);
    let mut ids = vec![coin.txid.to_string()];
    let (mut coin, mut left) = (coin, 300_000u64);
    for _ in 1..=70u32 {
        left -= 2_000;
        let txid = chain.spend(
            &[coin],
            &[(&fake::foreign_address(0xaa), 1_000), (&r5, left)],
            0,
        );
        ids.push(txid.to_string());
        coin = bitcoin::OutPoint::new(txid, 1);
    }
    let (node, _path, _db, engine) = start_demo(chain, "live_pending_depth");
    live(&engine);
    let p = wait_pending(&engine, "the chain", |p| p.len() == 72);
    for depth in [25, 26, 40, 64, 65, 70] {
        let t = find(&p, &ids[depth - 1]);
        assert_eq!(t.height, -1, "depth {depth}");
        assert_eq!(t.fee, Some(1_000), "depth {depth}");
        let r = row(t);
        assert_eq!(
            (r.tx_type, r.net, r.fee),
            (TxType::Sent, -2_000, Some(1_000)),
            "depth {depth}"
        );
    }
    for id in &ids {
        assert_eq!(node.requests_for(TX_GET, id), 1, "tx {id}");
    }
    assert!(engine.stop(Duration::from_secs(5)));
}

// Past the depth limit a tx still resolves a coin whose parent is a tracked pending tx; an
// input whose parent is not tracked stays unknown and is not fetched past the limit.
#[test]
fn deep_tx_leaves_untracked_unconfirmed_parent_unknown() {
    use crate::wallet::classify::TxType;
    let mut chain = fake::demo_chain();
    let r5 = fake::address(&seg(), 0, 5);
    let mut left = 300_000u64;
    let mut coin = chain.fund(&r5, left, 0);
    for _ in 2..=64u32 {
        left -= 2_000;
        let txid = chain.spend(
            &[coin],
            &[(&fake::foreign_address(0xaa), 1_000), (&r5, left)],
            0,
        );
        coin = bitcoin::OutPoint::new(txid, 1);
    }
    let foreign = chain.fund(&fake::foreign_address(0xbb), 5_000, 0);
    let final_id = chain
        .spend(
            &[coin, foreign],
            &[(&fake::foreign_address(0xcc), 10_000), (&r5, 168_000)],
            0,
        )
        .to_string();
    let (node, _path, _db, engine) = start_demo(chain, "live_pending_depth_foreign");
    live(&engine);
    let p = wait_pending(&engine, "the chain", |p| p.len() == 66);
    let t = find(&p, &final_id);
    assert_eq!(t.fee, None);
    assert_eq!(t.inputs.len(), 2);
    assert_eq!(
        (t.inputs[0].value, t.inputs[0].owner.as_deref(),),
        (Some(174_000), Some(seg_id().as_str()))
    );
    assert_eq!(
        (t.inputs[1].value, t.inputs[1].owner.as_ref()),
        (None, None)
    );
    let r = row(t);
    assert_eq!((r.tx_type, r.net, r.fee), (TxType::Sent, -6_000, None));
    assert_eq!(node.requests_for(TX_GET, &foreign.txid.to_string()), 0);
    assert!(engine.stop(Duration::from_secs(5)));
}

// More than MAX_PENDING_TXS pending txs at our addresses: misbehaving → Offline, and the
// pending txs are unavailable (not an empty list).
#[test]
fn too_many_pending_txs_is_misbehaving() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_pending_cap");
    let db = open_db(&path);
    let engine = start(
        &node,
        &db,
        Timing {
            backoff_min: Duration::from_secs(30),
            backoff_max: Duration::from_secs(30),
            ..timing()
        },
    );
    live(&engine);
    node.pay_many(&fake::address(&seg(), 0, 5), 1_000, MAX_PENDING_TXS); // + the demo's
    let view = engine.wait_for("offline", |v| v.phase == "offline");
    assert!(
        view.error.unwrap().contains("more than 1000 pending"),
        "{:?}",
        engine.view()
    );
    assert!(engine.pending_reader().snapshot().is_none());
    assert!(engine.stop(Duration::from_secs(5)));
}

// Reaching Live resets the delay: nineteen short outages in a row never add up to a long wait
// (without the reset the last wait would be 2^18 ms, over four minutes).
#[test]
fn reaching_live_resets_the_delay() {
    let node = FakeElectrum::start(fake::demo_chain()).unwrap();
    let path = TempPath::db("live_backoff_resets");
    let db = open_db(&path);
    let t = Timing {
        backoff_min: Duration::from_millis(1),
        backoff_max: Duration::from_secs(3_600),
        ..timing()
    };
    let engine = start(&node, &db, t);
    live(&engine);
    for round in 2..=20 {
        node.drop_clients();
        engine.wait_for("live again", |v| {
            v.phase == "live" && node.requests_of(HEADERS) >= round
        });
    }
    assert!(engine.stop(Duration::from_secs(5)));
}
