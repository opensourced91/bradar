//! Unit tests for the next-spend rule (D53, *findNext2*) on hand-built histories: each of the
//! five conditions true and false for your change and for a payment, exactly one / two / none
//! qualifying, unknown answers, the position habit, the skipped shapes, the re-checks, the
//! finding through `change_identifiable`, and the table's round trip.

use super::fingerprint::{ChangeSide, TxMeta};
use super::graph::LockKind;
use super::next_spend::{
    self, Ask, Built, Checked, FINAL_CONFIRMATIONS, NextSpends, RECHECK_BLOCKS, State, assess,
};
use super::tests::{EXT, MINE, MY_CHANGE, W, Who, addr};
use super::*;
use crate::wallet::transactions::{InputView, OutputView};
use std::collections::HashMap;

/// One transaction's rows, owning their strings.
#[derive(Clone, Debug)]
struct Rows {
    txid: String,
    height: Option<u32>,
    pending: bool,
    ins: Vec<InputView>,
    outs: Vec<OutputView>,
    meta: TxMeta,
}

fn txid(tag: &str) -> String {
    let hex: String = tag.bytes().map(|b| format!("{b:02x}")).collect();
    format!("{hex:0>64}")
}

/// A v2 tx at `height`, locktime 0.
fn tx(tag: &str, height: u32) -> Rows {
    Rows {
        txid: txid(tag),
        height: Some(height),
        pending: false,
        ins: Vec::new(),
        outs: Vec::new(),
        meta: TxMeta {
            version: Some(2),
            locktime: Some(0),
            height: Some(height),
            ..TxMeta::default()
        },
    }
}

impl Rows {
    /// An input spending `prev:vout`, paid to `address`, owned by `who`, final.
    fn input(mut self, prev: &str, vout: u32, address: &str, who: Who) -> Self {
        self.ins.push(InputView {
            vin: u32::try_from(self.ins.len()).unwrap(),
            prev_txid: prev.to_string(),
            prev_vout: vout,
            value: Some(100_000),
            address: Some(address.to_string()),
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            from_your_spend: false,
            path: who.map(|(_, c)| (c, 0)),
            chain: who.map_or(0, |(_, c)| c),
            sequence: Some(u32::MAX),
            low_r: None,
        });
        self
    }

    fn output(mut self, value: i64, address: &str, who: Who) -> Self {
        self.outs.push(OutputView {
            vout: u32::try_from(self.outs.len()).unwrap(),
            value,
            address: Some(address.to_string()),
            owner: who.map(|(w, _)| w.to_string()),
            change: who.is_some_and(|(_, c)| c == 1),
            path: who.map(|(_, c)| (c, 0)),
            chain: who.map_or(0, |(_, c)| c),
        });
        self
    }

    fn version(mut self, v: i32) -> Self {
        self.meta.version = Some(v);
        self
    }
}

fn history(rows: &[Rows]) -> Vec<HistoryTx<'_>> {
    rows.iter()
        .map(|r| HistoryTx {
            txid: &r.txid,
            pending: r.pending,
            height: r.height,
            time: None,
            fee: None,
            vsize: None,
            view: TxView::new(&r.ins, &r.outs)
                .with_meta(r.meta)
                .with_txid(&r.txid),
        })
        .collect()
}

/// Your input's address, your change's address, the payee's.
fn a_in() -> String {
    addr('w', 0x01)
}
fn a_change() -> String {
    addr('w', 0x02)
}
fn a_pay() -> String {
    addr('w', 0x0a)
}

/// Your spend `S` at block 100: one coin in, the payment first, your change last.
fn spend_s() -> Rows {
    tx("s", 100)
        .input(&txid("p0"), 0, &a_in(), MINE)
        .output(31_234, &a_pay(), EXT)
        .output(61_789, &a_change(), MY_CHANGE)
}

/// The next spend of your change (`S:1`), built like `S`.
fn change_spent() -> Rows {
    tx("c", 110)
        .input(&txid("s"), 1, &a_change(), MY_CHANGE)
        .output(60_000, &addr('w', 0x0b), EXT)
}

/// S's settings: v2, final, locktime 0, SegWit.
fn built_like_s() -> Built {
    Built {
        version: 2,
        rbf: false,
        locktime: LockKind::Zero,
        segwit: true,
    }
}

fn answered(state: State) -> NextSpends {
    HashMap::from([(
        (txid("s"), 0),
        Checked {
            state,
            checked_height: 120,
        },
    )])
}

fn run(rows: &[Rows], checked: &NextSpends, tip: Option<u32>) -> next_spend::Assessment {
    let txs = history(rows);
    assess(&txs, &HistoryIndex::default(), checked, tip)
}

fn picked(a: &next_spend::Assessment) -> Option<u32> {
    a.picks.get(&txid("s")).copied()
}

// ---------- your change C ----------

#[test]
fn an_unchecked_payment_is_asked_about_and_blocks_the_pick() {
    let a = run(&[spend_s(), change_spent()], &NextSpends::new(), Some(120));
    assert_eq!(picked(&a), None, "unknown is never \"doesn't qualify\"");
    assert_eq!(a.unchecked, 1);
    assert_eq!(
        a.asks,
        vec![Ask {
            txid: txid("s"),
            vout: 0,
            address: a_pay(),
            height: 100,
            recheck: false,
        }]
    );
}

#[test]
fn an_unspent_payment_leaves_your_change_the_only_one_qualifying() {
    let a = run(
        &[spend_s(), change_spent()],
        &answered(State::Unspent),
        None,
    );
    assert_eq!(picked(&a), Some(1));
    assert_eq!((a.unchecked, a.asks.len()), (0, 0));
}

#[test]
fn a_payment_spent_differently_doesnt_qualify_one_spent_alike_does() {
    let other = Built {
        version: 1,
        ..built_like_s()
    };
    let spent = |built| State::Spent {
        built,
        height: Some(115),
    };
    let rows = [spend_s(), change_spent()];
    assert_eq!(picked(&run(&rows, &answered(spent(other)), None)), Some(1));
    assert_eq!(
        picked(&run(&rows, &answered(spent(built_like_s())), None)),
        None,
        "two qualify: the observer can't pick"
    );
    for differs in [
        Built {
            rbf: true,
            ..built_like_s()
        },
        Built {
            locktime: LockKind::Height,
            ..built_like_s()
        },
        Built {
            segwit: false,
            ..built_like_s()
        },
    ] {
        assert_eq!(
            picked(&run(&rows, &answered(spent(differs)), None)),
            Some(1)
        );
    }
}

#[test]
fn condition_1_an_unspent_change_asks_nothing() {
    let a = run(&[spend_s()], &NextSpends::new(), Some(120));
    assert_eq!((picked(&a), a.unchecked, a.asks.len()), (None, 0, 0));
}

#[test]
fn condition_2_a_change_type_outside_the_cluster_asks_nothing() {
    let s = tx("s", 100)
        .input(&txid("p0"), 0, &a_in(), MINE)
        .output(31_234, &a_pay(), EXT)
        .output(61_789, &addr('t', 0x02), MY_CHANGE);
    let c = tx("c", 110)
        .input(&txid("s"), 1, &addr('t', 0x02), MY_CHANGE)
        .output(60_000, &addr('w', 0x0b), EXT);
    let a = run(&[s, c], &NextSpends::new(), Some(120));
    assert_eq!((picked(&a), a.asks.len()), (None, 0));
}

#[test]
fn condition_3_a_change_spent_with_other_settings_asks_nothing() {
    let a = run(
        &[spend_s(), change_spent().version(1)],
        &NextSpends::new(),
        Some(120),
    );
    assert_eq!((picked(&a), a.asks.len()), (None, 0));
}

#[test]
fn condition_4_a_change_spent_with_an_address_co_spent_elsewhere_asks_nothing() {
    let other = addr('w', 0x03);
    let c = tx("c", 110)
        .input(&txid("s"), 1, &a_change(), MY_CHANGE)
        .input(&txid("q"), 0, &other, MINE)
        .output(150_000, &addr('w', 0x0b), EXT);
    // `other` was also spent with a third address of yours: the change's spender's inputs were
    // not only ever spent together with each other.
    let d = tx("d", 90)
        .input(&txid("r"), 0, &other, MINE)
        .input(&txid("r"), 1, &addr('w', 0x04), MINE)
        .output(150_000, &addr('w', 0x0c), EXT);
    let a = run(&[d, spend_s(), c], &NextSpends::new(), Some(120));
    assert_eq!((picked(&a), a.asks.len()), (None, 0));
}

#[test]
fn condition_5_the_position_habit() {
    let rows = [spend_s(), change_spent()];
    let txs = history(&rows);
    let first = HistoryIndex::default()
        .with_change_sides(HashMap::from([(W.to_string(), ChangeSide::First)]));
    let a = assess(&txs, &first, &NextSpends::new(), Some(120));
    assert_eq!(
        (picked(&a), a.asks.len()),
        (None, 0),
        "change not at the habit"
    );
    let last = HistoryIndex::default()
        .with_change_sides(HashMap::from([(W.to_string(), ChangeSide::Last)]));
    let a = assess(&txs, &last, &NextSpends::new(), Some(120));
    assert_eq!(
        (picked(&a), a.asks.len()),
        (Some(1), 0),
        "the payment isn't at the habit position: no question needed"
    );
}

// ---------- a payment P ----------

#[test]
fn a_payment_of_a_type_outside_a_complete_cluster_is_never_asked() {
    let s = tx("s", 100)
        .input(&txid("p0"), 0, &a_in(), MINE)
        .output(31_234, &addr('l', 0x0a), EXT)
        .output(61_789, &a_change(), MY_CHANGE);
    let a = run(&[s, change_spent()], &NextSpends::new(), Some(120));
    assert_eq!((picked(&a), a.asks.len()), (Some(1), 0));
}

#[test]
fn busy_and_error_answers_block_the_pick() {
    let rows = [spend_s(), change_spent()];
    let busy = run(&rows, &answered(State::Busy), Some(10_000));
    assert_eq!(
        (picked(&busy), busy.unchecked, busy.asks.len()),
        (None, 0, 0),
        "busy: never re-asked"
    );
    let error = run(&rows, &answered(State::Error), Some(121));
    assert_eq!(
        (picked(&error), error.unchecked, error.asks.len()),
        (None, 1, 0)
    );
    let later = run(&rows, &answered(State::Error), Some(120 + RECHECK_BLOCKS));
    assert_eq!(later.asks.len(), 1, "an error is asked again after a day");
    assert!(later.asks[0].recheck);
}

#[test]
fn two_payments_one_unknown_blocks_the_pick() {
    let s = spend_s().output(41_234, &addr('w', 0x0d), EXT);
    let mut checked = answered(State::Unspent);
    let a = run(&[s.clone(), change_spent()], &checked, Some(120));
    assert_eq!(picked(&a), None);
    assert_eq!(a.asks.iter().map(|k| k.vout).collect::<Vec<_>>(), [2]);
    checked.insert(
        (txid("s"), 2),
        Checked {
            state: State::Unspent,
            checked_height: 120,
        },
    );
    assert_eq!(
        picked(&run(&[s, change_spent()], &checked, Some(120))),
        Some(1)
    );
}

#[test]
fn rechecks_unspent_after_a_day_and_a_spender_until_final() {
    let rows = [spend_s(), change_spent()];
    let unspent = answered(State::Unspent);
    assert!(
        run(&rows, &unspent, Some(120 + RECHECK_BLOCKS - 1))
            .asks
            .is_empty()
    );
    assert_eq!(
        run(&rows, &unspent, Some(120 + RECHECK_BLOCKS)).asks.len(),
        1
    );
    let spent = answered(State::Spent {
        built: built_like_s(),
        height: Some(200),
    });
    assert_eq!(
        run(&rows, &spent, Some(200 + FINAL_CONFIRMATIONS - 2))
            .asks
            .len(),
        1
    );
    assert!(
        run(&rows, &spent, Some(200 + FINAL_CONFIRMATIONS - 1))
            .asks
            .is_empty()
    );
    let mempool = answered(State::Spent {
        built: built_like_s(),
        height: None,
    });
    assert_eq!(
        run(&rows, &mempool, Some(10_000)).asks.len(),
        1,
        "a mempool spender: asked again"
    );
    assert!(
        run(&rows, &mempool, None).asks.is_empty(),
        "no tip (the page): no re-check"
    );
}

#[test]
fn first_questions_come_before_rechecks_newest_first() {
    let s2 = tx("t", 105)
        .input(&txid("p1"), 0, &addr('w', 0x11), MINE)
        .output(31_234, &addr('w', 0x1a), EXT)
        .output(61_789, &addr('w', 0x12), MY_CHANGE);
    let c2 = tx("u", 111)
        .input(&txid("t"), 1, &addr('w', 0x12), MY_CHANGE)
        .output(60_000, &addr('w', 0x1b), EXT);
    let s3 = tx("v", 103)
        .input(&txid("p2"), 0, &addr('w', 0x21), MINE)
        .output(31_234, &addr('w', 0x2a), EXT)
        .output(61_789, &addr('w', 0x22), MY_CHANGE);
    let c3 = tx("x", 112)
        .input(&txid("v"), 1, &addr('w', 0x22), MY_CHANGE)
        .output(60_000, &addr('w', 0x2b), EXT);
    let a = run(
        &[spend_s(), change_spent(), s2, c2, s3, c3],
        &answered(State::Unspent),
        Some(120 + RECHECK_BLOCKS),
    );
    let order: Vec<(String, bool)> = a.asks.into_iter().map(|k| (k.txid, k.recheck)).collect();
    assert_eq!(
        order,
        [(txid("t"), false), (txid("v"), false), (txid("s"), true)]
    );
}

// ---------- skipped shapes ----------

#[test]
fn self_transfers_single_outputs_pending_and_unknown_settings_are_skipped() {
    let all_mine = tx("s", 100)
        .input(&txid("p0"), 0, &a_in(), MINE)
        .output(31_234, &addr('w', 0x05), MINE)
        .output(61_789, &a_change(), MY_CHANGE);
    let single =
        tx("s", 100)
            .input(&txid("p0"), 0, &a_in(), MINE)
            .output(61_789, &a_change(), MY_CHANGE);
    let mut pending = spend_s();
    pending.pending = true;
    pending.height = None;
    let mut unknown = spend_s();
    unknown.meta.version = None;
    for s in [all_mine, single, pending, unknown] {
        let a = run(&[s, change_spent()], &NextSpends::new(), Some(120));
        assert_eq!((picked(&a), a.unchecked, a.asks.len()), (None, 0, 0));
    }
}

#[test]
fn a_coinjoin_is_skipped() {
    let mut s = tx("s", 100);
    for i in 0..5u8 {
        s = s.input(
            &txid("p0"),
            u32::from(i),
            &addr('w', 0x30 + i),
            if i == 0 { MINE } else { EXT },
        );
    }
    for i in 0..5u8 {
        let who = if i == 0 { MY_CHANGE } else { EXT };
        let address = if i == 0 {
            a_change()
        } else {
            addr('w', 0x40 + i)
        };
        s = s.output(100_000, &address, who);
    }
    let c = tx("c", 110)
        .input(&txid("s"), 0, &a_change(), MY_CHANGE)
        .output(60_000, &addr('w', 0x0b), EXT);
    let a = run(&[s, c], &NextSpends::new(), Some(120));
    assert_eq!((picked(&a), a.asks.len()), (None, 0));
}

// ---------- the settings ----------

#[test]
fn built_of_a_raw_tx() {
    use bitcoin::{Sequence, Transaction, TxIn, Witness, absolute, transaction};
    let mut tx = Transaction {
        version: transaction::Version(2),
        lock_time: absolute::LockTime::from_consensus(800_000),
        input: vec![TxIn {
            sequence: Sequence(0xffff_fffd),
            witness: Witness::from_slice(&[vec![1u8]]),
            ..TxIn::default()
        }],
        output: Vec::new(),
    };
    assert_eq!(
        Built::of_raw(&tx),
        Built {
            version: 2,
            rbf: true,
            locktime: LockKind::Height,
            segwit: true,
        }
    );
    tx.input[0] = TxIn {
        sequence: Sequence::MAX,
        ..TxIn::default()
    };
    tx.lock_time = absolute::LockTime::ZERO;
    assert_eq!(
        Built::of_raw(&tx),
        Built {
            version: 2,
            rbf: false,
            locktime: LockKind::Zero,
            segwit: false,
        }
    );
}

#[test]
fn built_of_history_needs_every_setting_known() {
    let rows = [spend_s()];
    let txs = history(&rows);
    assert_eq!(Built::of_history(&txs[0]), Some(built_like_s()));
    let mut no_seq = spend_s();
    no_seq.ins[0].sequence = None;
    let nested = tx("s", 100)
        .input(&txid("p0"), 0, &addr('h', 0x01), MINE)
        .output(1_000, &a_pay(), EXT);
    let legacy = tx("s", 100)
        .input(&txid("p0"), 0, &addr('l', 0x01), MINE)
        .output(1_000, &a_pay(), EXT);
    let rows = [no_seq, nested, legacy];
    let txs = history(&rows);
    assert_eq!(Built::of_history(&txs[0]), None);
    assert_eq!(
        Built::of_history(&txs[1]),
        None,
        "a 3… input: SegWit unknown"
    );
    assert_eq!(Built::of_history(&txs[2]).map(|b| b.segwit), Some(false));
}

// ---------- the finding ----------

#[test]
fn the_pick_becomes_a_change_reason() {
    let rows = [spend_s(), change_spent()];
    let txs = history(&rows);
    let base = HistoryIndex::default();
    let next = next_spend::index(&txs, &base, &answered(State::Unspent), true);
    assert_eq!(
        next.summary(),
        next_spend::Summary {
            checking: true,
            unchecked: 0
        }
    );
    // `with_next_spends` takes the index by value: a clone keeps `base` for the second case.
    let index = base.clone().with_next_spends(next);
    let findings = analyze(&txs[0].view, &index, &tests::settings());
    let change = findings
        .iter()
        .find_map(|f| match &f.kind {
            FindingKind::ChangeIdentifiable { reasons } => {
                Some((reasons.clone(), f.outputs.clone()))
            }
            _ => None,
        })
        .expect("a change finding");
    assert_eq!(change, (vec![ChangeReason::NextSpend], vec![1]));
    assert_eq!(
        serde_json::to_value(ChangeReason::NextSpend).unwrap(),
        "next_spend"
    );
    // Not picked (the payment not checked yet): no finding, and the count says so.
    let unknown = next_spend::index(&txs, &base, &NextSpends::new(), false);
    assert_eq!(
        unknown.summary(),
        next_spend::Summary {
            checking: false,
            unchecked: 1
        }
    );
    let none = analyze(
        &txs[0].view,
        &base.with_next_spends(unknown),
        &tests::settings(),
    );
    assert!(
        !none
            .iter()
            .any(|f| matches!(f.kind, FindingKind::ChangeIdentifiable { .. }))
    );
}

// ---------- the table ----------

#[test]
fn answers_round_trip_through_the_table_only_for_a_stored_spend() {
    let path = crate::util::TempPath::db("test_next_spends");
    let conn = crate::storage::store::open(&path, &crate::storage::db_key::DbKey::test()).unwrap();
    conn.execute(
        "INSERT INTO txs (txid, height) VALUES (?1, 100)",
        [txid("s")],
    )
    .unwrap();
    let rows = [
        (0, State::Unspent, None),
        (1, State::Busy, None),
        (2, State::Error, None),
        (
            3,
            State::Spent {
                built: built_like_s(),
                height: Some(115),
            },
            Some(txid("c")),
        ),
        (
            4,
            State::Spent {
                built: Built {
                    version: 1,
                    rbf: true,
                    locktime: LockKind::Time,
                    segwit: false,
                },
                height: None,
            },
            Some(txid("d")),
        ),
    ];
    for (vout, state, spender) in &rows {
        let checked = Checked {
            state: *state,
            checked_height: 120,
        };
        next_spend::save(&conn, &txid("s"), *vout, &checked, spender.as_deref()).unwrap();
    }
    // A spend that isn't stored gets no row.
    let lone = Checked {
        state: State::Unspent,
        checked_height: 120,
    };
    next_spend::save(&conn, &txid("gone"), 0, &lone, None).unwrap();
    let loaded = next_spend::load(&conn).unwrap();
    assert_eq!(loaded.len(), rows.len());
    for (vout, state, _) in &rows {
        assert_eq!(loaded[&(txid("s"), *vout)].state, *state);
    }
    // A row the app can't read is left out: as if never asked.
    conn.execute(
        "INSERT INTO next_spends (txid, vout, state, checked_height) VALUES (?1, 9, 'spent', 1)",
        [txid("s")],
    )
    .unwrap();
    assert_eq!(next_spend::load(&conn).unwrap().len(), rows.len());
}

/// Condition 4 as its sentence says it, walking every tx that spends from an input address of `t`:
/// the reference the lookup is checked against.
fn only_together_by_walking(txs: &[HistoryTx<'_>], t: usize) -> Option<bool> {
    let inputs = &txs[t].view.inputs;
    if inputs
        .iter()
        .any(|c| c.owned.is_none() || c.address.is_none())
    {
        return None;
    }
    let own: Vec<_> = inputs.iter().map(|c| c.address).collect();
    let mut answer = Some(true);
    for tx in txs {
        if !tx.view.inputs.iter().any(|c| own.contains(&c.address)) {
            continue;
        }
        for c in &tx.view.inputs {
            match c.address {
                Some(_) if !own.contains(&c.address) => return Some(false),
                Some(_) => {}
                None => answer = None,
            }
        }
    }
    answer
}

// Condition 4 is answered from sets; it must say what walking the history says, for shared,
// reused, foreign and unknown input addresses, spends without inputs and pending txs alike.
#[test]
fn inputs_only_ever_spent_together_match_the_walk() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut pick = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    let mut seen = [0usize; 3];
    let rounds = 3_000;
    for _ in 0..rounds {
        let (addresses, txs) = (1 + pick(8), 1 + pick(10));
        let rows: Vec<Rows> = (0..txs)
            .map(|t| {
                let mut row = tx(&format!("t{t}"), 100);
                if pick(6) == 0 {
                    (row.pending, row.height) = (true, None);
                }
                for _ in 0..pick(4) {
                    // Address 0 is someone else's; the rest are yours.
                    let a = pick(addresses);
                    let who = if a == 0 { EXT } else { MINE };
                    let prev = txid(&format!("p{}", pick(12)));
                    row = row.input(&prev, 0, &addr('w', u8::try_from(a).unwrap()), who);
                    if pick(12) == 0 {
                        let coin = row.ins.last_mut().unwrap();
                        coin.address = None;
                        if pick(2) == 0 {
                            (coin.owner, coin.path) = (None, None);
                        }
                    }
                }
                row
            })
            .collect();
        let txs = history(&rows);
        let (answers, _) = next_spend::only_together_of_each(&txs);
        for (t, answer) in answers.into_iter().enumerate() {
            assert_eq!(
                answer,
                only_together_by_walking(&txs, t),
                "tx {t} of {rows:#?}"
            );
            seen[answer.map_or(2, usize::from)] += 1;
        }
    }
    assert!(
        seen.iter().all(|&n| n > 500),
        "every answer is covered: {seen:?}"
    );
}

// D59: one address spent from again and again. Each spend's condition 4 looks at its own inputs,
// never at every other spend of the address.
#[test]
fn a_much_reused_address_costs_no_more_per_spend() {
    let rows: Vec<Rows> = (0..2_000)
        .map(|n| tx(&format!("t{n}"), 100 + n).input(&txid(&format!("p{n}")), 0, &a_in(), MINE))
        .collect();
    let (answers, looked_at) = next_spend::only_together_of_each(&history(&rows));
    assert!(answers.iter().all(|a| *a == Some(true)));
    assert_eq!(looked_at, 2_000);
}
