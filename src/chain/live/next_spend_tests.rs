//! The live engine's next-spend checks (D53) against the fake Electrum server, which counts
//! every request: what is asked (only payments whose answer can matter), what is stored, the
//! caps (busy addresses, candidates, the hourly budget), the setting, error replies, re-checks
//! of a mempool spender and a reorg, Lock, a rescan and a vanished spend.

use super::tests::{config, live, open_db, seg, start, start_demo, timing, wait_db};
use super::*;
use crate::privacy::graph::LockKind;
use crate::privacy::next_spend::{Built, NextSpends};
use crate::testing::fake_electrum::{self as fake, FakeChain, FakeElectrum};
use crate::util::TempPath;
use bitcoin::{Amount, ScriptBuf, Sequence, TxIn, TxOut, Witness, absolute, transaction};

const HISTORY: &str = "blockchain.scripthash.get_history";
const TX_GET: &str = "blockchain.transaction.get";

/// One payment of yours in [`chain`]: the output and the address it pays.
struct Payment {
    outpoint: OutPoint,
    payee: Address,
}

/// `n` spends of yours (block 110) whose change was spent next (block 120) built like the
/// spend — so each payment's next spend decides. The positions alternate (no change habit).
/// `extra`: one more spend whose change is **unspent** (never worth a question).
fn chain(n: u8, extra: bool) -> (FakeChain, Vec<Payment>, Option<Address>) {
    let mut chain = FakeChain::new(140);
    let mut pays = Vec::new();
    for i in 0..n {
        let coin = chain.fund(&fake::address(&seg(), 0, u32::from(i)), 50_000, 100);
        let payee = fake::foreign_address(0x50 + i);
        let change = fake::address(&seg(), 1, u32::from(i));
        let first = i % 2 == 0;
        let outs = if first {
            [(&payee, 30_123), (&change, 19_000)]
        } else {
            [(&change, 19_000), (&payee, 30_123)]
        };
        let s = chain.spend(&[coin], &outs, 110);
        let (pay, own) = if first { (0, 1) } else { (1, 0) };
        let next = fake::foreign_address(0x90 + i);
        chain.spend(&[OutPoint::new(s, own)], &[(&next, 18_000)], 120);
        pays.push(Payment {
            outpoint: OutPoint::new(s, pay),
            payee,
        });
    }
    let lone = extra.then(|| {
        let coin = chain.fund(&fake::address(&seg(), 0, 15), 50_000, 100);
        let payee = fake::foreign_address(0x70);
        let change = fake::address(&seg(), 1, 15);
        chain.spend(&[coin], &[(&payee, 30_123), (&change, 19_000)], 111);
        payee
    });
    (chain, pays, lone)
}

/// The payment spent by a tx built like your spends (v2, final, locktime 0, a witness).
fn spend_alike(chain: &mut FakeChain, coin: OutPoint, height: u32) -> bitcoin::Txid {
    chain.add(
        Transaction {
            version: transaction::Version::TWO,
            lock_time: absolute::LockTime::ZERO,
            input: vec![TxIn {
                previous_output: coin,
                script_sig: ScriptBuf::new(),
                sequence: Sequence::MAX,
                witness: Witness::from_slice(&[vec![1u8; 72], vec![2u8; 33]]),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(29_000),
                script_pubkey: fake::foreign_address(0xa1).script_pubkey(),
            }],
        },
        height,
    )
}

/// The payment spent by a tx built otherwise (no witness).
fn spend_otherwise(chain: &mut FakeChain, coin: OutPoint, height: u32) -> bitcoin::Txid {
    chain.spend(&[coin], &[(&fake::foreign_address(0xa2), 29_000)], height)
}

fn answers(db: &Mutex<Connection>) -> NextSpends {
    next_spend::load(&locked(db)).unwrap()
}

fn answer(db: &Mutex<Connection>, p: &Payment) -> Option<State> {
    answers(db)
        .get(&(p.outpoint.txid.to_string(), p.outpoint.vout))
        .map(|c| c.state)
}

fn asked(node: &FakeElectrum, payee: &Address) -> usize {
    node.requests_for(HISTORY, &scripthash(payee))
}

/// The observer's picks over what is stored now (the page's view).
fn picks(db: &Mutex<Connection>) -> HashSet<String> {
    let (stored, checked) = {
        let conn = locked(db);
        (
            crate::privacy::history::load(&conn).unwrap(),
            next_spend::load(&conn).unwrap(),
        )
    };
    let txs = crate::privacy::history::views(&stored, &[]);
    next_spend::assess_history(&txs, &checked, None)
        .picks
        .into_keys()
        .collect()
}

fn settle() {
    std::thread::sleep(Duration::from_millis(600)); // 20 polls
}

#[test]
fn only_what_can_matter_is_asked_and_each_answer_is_stored() {
    let (mut data, pays, lone) = chain(4, true);
    // 0 unspent · 1 spent like you · 2 spent otherwise · 3 a busy address (> 50 entries).
    let alike = spend_alike(&mut data, pays[1].outpoint, 130);
    spend_otherwise(&mut data, pays[2].outpoint, 130);
    for _ in 0..=next_spend::MAX_HISTORY {
        data.fund(&pays[3].payee, 1_000, 105);
    }
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_asks");
    live(&engine);
    wait_db(&db, "four answers", |db| answers(db).len() == 4);
    assert_eq!(answer(&db, &pays[0]), Some(State::Unspent));
    assert_eq!(
        answer(&db, &pays[1]),
        Some(State::Spent {
            built: Built {
                version: 2,
                rbf: false,
                locktime: LockKind::Zero,
                segwit: true,
            },
            height: Some(130),
        })
    );
    assert!(matches!(
        answer(&db, &pays[2]),
        Some(State::Spent {
            built: Built { segwit: false, .. },
            height: Some(130),
        })
    ));
    assert_eq!(answer(&db, &pays[3]), Some(State::Busy));
    // Request accounting: one history per payment asked, the spender fetched once, nothing
    // for the spend whose change was never spent, nothing for the busy address's txs.
    for p in &pays {
        assert_eq!(asked(&node, &p.payee), 1);
    }
    assert_eq!(
        asked(&node, &lone.unwrap()),
        0,
        "a change that doesn't qualify: no question"
    );
    assert_eq!(node.requests_for(TX_GET, &alike.to_string()), 1);
    // The observer picks your change where the payment wasn't spent alike, and nowhere else.
    let txid = |p: &Payment| p.outpoint.txid.to_string();
    assert_eq!(picks(&db), HashSet::from([txid(&pays[0]), txid(&pays[2])]));
    // New blocks: a busy address is never asked again, nor a final or a fresh answer.
    node.mine();
    node.mine();
    engine.wait_for("tip 142", |v| v.tip == Some(142));
    settle();
    for p in &pays {
        assert_eq!(asked(&node, &p.payee), 1);
    }
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn at_most_eight_candidates_are_fetched_then_it_is_busy() {
    let (mut data, pays, _) = chain(1, false);
    let later: Vec<String> = (0..10)
        .map(|_| data.fund(&pays[0].payee, 1_000, 115).txid.to_string())
        .collect();
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_candidates");
    live(&engine);
    wait_db(&db, "an answer", |db| answers(db).len() == 1);
    assert_eq!(answer(&db, &pays[0]), Some(State::Busy));
    let fetched: usize = later.iter().map(|t| node.requests_for(TX_GET, t)).sum();
    assert_eq!(fetched, next_spend::MAX_CANDIDATES);
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn the_hourly_budget_caps_the_checks() {
    let (data, pays, _) = chain(4, false);
    let node = FakeElectrum::start(data).unwrap();
    let path = TempPath::db("live_next_spend_budget");
    let db = open_db(&path);
    let t = Timing {
        max_next_spend_checks: 2,
        ..timing()
    };
    let engine = start(&node, &db, t);
    live(&engine);
    wait_db(&db, "two answers", |db| answers(db).len() == 2);
    settle();
    assert_eq!(answers(&db).len(), 2);
    let total: usize = pays.iter().map(|p| asked(&node, &p.payee)).sum();
    assert_eq!(total, 2, "never more than the budget");
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn with_the_setting_off_nothing_is_asked() {
    let (data, pays, _) = chain(2, false);
    let node = FakeElectrum::start(data).unwrap();
    let path = TempPath::db("live_next_spend_off");
    let db = open_db(&path);
    let off = Arc::new(Config {
        check_next_spends: false,
        ..(*config(&node)).clone()
    });
    let engine = Engine::start_with(off, Arc::clone(&db), timing());
    live(&engine);
    settle();
    assert!(answers(&db).is_empty());
    assert!(
        pays.iter().all(|p| asked(&node, &p.payee) == 0),
        "zero requests"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn an_error_reply_is_recorded_and_the_connection_kept() {
    let (mut data, pays, _) = chain(1, false);
    let spender = spend_alike(&mut data, pays[0].outpoint, 130);
    data.withhold(spender);
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_error");
    live(&engine);
    wait_db(&db, "an answer", |db| answers(db).len() == 1);
    assert_eq!(answer(&db, &pays[0]), Some(State::Error));
    settle();
    assert_eq!(engine.view().phase, "live");
    assert_eq!(node.clients(), 1, "the same connection");
    assert_eq!(
        asked(&node, &pays[0].payee),
        1,
        "asked again only a day later"
    );
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_mempool_spender_is_asked_again_as_it_confirms_and_moves() {
    let (mut data, pays, _) = chain(1, false);
    spend_otherwise(&mut data, pays[0].outpoint, 0);
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_mempool");
    live(&engine);
    let height = |db: &Mutex<Connection>| match answer(db, &pays[0]) {
        Some(State::Spent { height, .. }) => Some(height),
        _ => None,
    };
    wait_db(&db, "a mempool spender", |db| height(db) == Some(None));
    node.mine();
    wait_db(&db, "the spender confirmed", |db| {
        height(db) == Some(Some(141))
    });
    node.reorg_last_block();
    wait_db(&db, "the spender moved", |db| height(db) == Some(Some(142)));
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_lock_stops_the_checks() {
    let (data, _, _) = chain(6, false);
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_lock");
    live(&engine);
    let started = Instant::now();
    assert!(engine.stop(Duration::from_secs(5)));
    assert!(started.elapsed() < Duration::from_millis(1_500));
    let after = answers(&db).len();
    let asked_after = node.requests_of(HISTORY);
    settle();
    assert_eq!(answers(&db).len(), after, "nothing written after the Lock");
    assert_eq!(
        node.requests_of(HISTORY),
        asked_after,
        "nothing asked after the Lock"
    );
}

#[test]
fn a_rescan_clears_the_answers_and_asks_again() {
    let (data, pays, _) = chain(1, false);
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_rescan");
    live(&engine);
    wait_db(&db, "an answer", |db| answers(db).len() == 1);
    engine
        .rescan()
        .unwrap()
        .recv_timeout(Duration::from_secs(20))
        .unwrap()
        .unwrap();
    wait_db(&db, "asked again", |_| asked(&node, &pays[0].payee) == 2);
    wait_db(&db, "the answer back", |db| answers(db).len() == 1);
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_vanished_spend_takes_its_answers_with_it() {
    let (data, pays, _) = chain(1, false);
    let (node, _path, db, engine) = start_demo(data, "live_next_spend_vanished");
    live(&engine);
    wait_db(&db, "an answer", |db| answers(db).len() == 1);
    node.remove_tx(pays[0].outpoint.txid);
    wait_db(&db, "the answer gone", |db| answers(db).is_empty());
    assert!(engine.stop(Duration::from_secs(5)));
}

#[test]
fn a_wallet_removal_purges_answers_left_without_their_spend() {
    let path = TempPath::db("live_next_spend_purge");
    let db = open_db(&path);
    let conn = locked(&db);
    conn.execute(
        "INSERT INTO next_spends (txid, vout, state, checked_height) VALUES (?1, 0, 'unspent', 1)",
        ["ab".repeat(32)],
    )
    .unwrap();
    assert_eq!(store::purge_next_spends(&conn).unwrap(), 1);
    assert!(next_spend::load(&conn).unwrap().is_empty());
}
