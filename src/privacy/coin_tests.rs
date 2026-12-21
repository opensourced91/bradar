//! Unit tests for the per-coin analysis (D40) on hand-built histories: each linking rule, no
//! link across a coinjoin, peel chains below and at the threshold, origins and the KYC notes,
//! the KYC + non-KYC merge finding, unknowns, the unspent set, the JSON shape — and the whole
//! pipeline from a real (temporary) store.

use super::coins::{self, CoinPrivacy, KeyVisible, PEEL_CHAIN_MIN};
use super::graph::{self, Graph};
use super::tests::{EXT, MINE, MY_CHANGE, W, Who, addr, settings};
use super::*;
use crate::labels::{LabelIndex, LabelType, Origin, OriginFrom, outpoint_ref};
use crate::wallet::config::Config;
use crate::wallet::transactions::{InputView, OutputView};
use serde_json::json;

/// One transaction's rows, owning their strings; [`history`] lends them out as views.
#[derive(Clone, Debug)]
pub(super) struct Rows {
    tag: u8,
    pub(super) txid: String,
    pending: bool,
    ins: Vec<InputView>,
    pub(super) outs: Vec<OutputView>,
    /// What the raw tx says (D43, D52); unknown unless set.
    pub(super) meta: fingerprint::TxMeta,
}

/// A new transaction, its txid made of `tag`.
pub(super) fn tx(tag: u8) -> Rows {
    Rows {
        tag,
        txid: format!("{tag:02x}").repeat(32),
        pending: false,
        ins: Vec::new(),
        outs: Vec::new(),
        meta: fingerprint::TxMeta::default(),
    }
}

/// A new transaction with txid `n` in hex (for histories longer than 255 txs), at height 1.
pub(super) fn tx_n(n: u32) -> Rows {
    Rows {
        tag: 1,
        txid: format!("{n:064x}"),
        pending: false,
        ins: Vec::new(),
        outs: Vec::new(),
        meta: fingerprint::TxMeta::default(),
    }
}

impl Rows {
    /// An input spending `prev`'s output `vout`: its value, address and owner as that output's.
    pub(super) fn spend(mut self, prev: &Rows, vout: u32) -> Self {
        let o = prev
            .outs
            .iter()
            .find(|o| o.vout == vout)
            .expect("no such output");
        self.ins.push(InputView {
            vin: u32::try_from(self.ins.len()).unwrap(),
            prev_txid: prev.txid.clone(),
            prev_vout: vout,
            value: Some(o.value),
            address: o.address.clone(),
            owner: o.owner.clone(),
            change: false,
            from_your_spend: false,
            path: o.path,
            chain: o.chain,
            sequence: None,
            low_r: None,
        });
        self
    }

    /// Someone else's input, of `value` (`None` = unknown, like an unresolved pending input).
    pub(super) fn foreign(mut self, value: Option<i64>) -> Self {
        let vin = u32::try_from(self.ins.len()).unwrap();
        self.ins.push(InputView {
            vin,
            prev_txid: format!("{:02x}{:02x}", self.tag, 0xf0 + vin).repeat(16),
            prev_vout: 0,
            value,
            address: value.map(|_| addr('w', 0xe0 + u8::try_from(vin).unwrap())),
            owner: None,
            change: false,
            from_your_spend: false,
            path: None,
            chain: 0,
            sequence: None,
            low_r: None,
        });
        self
    }

    /// An output of `value` to `address`, owned by `who`.
    pub(super) fn out(mut self, value: i64, address: Option<String>, who: Who) -> Self {
        self.outs.push(OutputView {
            vout: u32::try_from(self.outs.len()).unwrap(),
            value,
            address,
            owner: who.map(|(w, _)| w.to_string()),
            change: false,
            path: who.map(|(_, chain)| (chain, 0)),
            chain: who.map_or(0, |(_, chain)| chain),
        });
        self
    }

    /// Built with `version`, `locktime` and every input's `sequence` (D43's settings).
    pub(super) fn built(mut self, version: i32, locktime: u32, sequence: u32) -> Self {
        self.meta.version = Some(version);
        self.meta.locktime = Some(locktime);
        for i in &mut self.ins {
            i.sequence = Some(sequence);
        }
        self
    }

    /// Its fee and virtual size.
    pub(super) fn rate(mut self, fee: u64, vsize: u64) -> Self {
        self.meta.fee = Some(fee);
        self.meta.vsize = Some(vsize);
        self
    }

    /// Its first input's value unknown, as a row loaded before the parent was stored.
    pub(super) fn unknown_input_value(mut self) -> Self {
        self.ins[0].value = None;
        self
    }

    /// Mark it pending (in the mempool).
    pub(super) fn pending(mut self) -> Self {
        self.pending = true;
        self
    }

    /// Its block height: its tag (the rows are built oldest first), `None` while pending.
    pub(super) fn height(&self) -> Option<u32> {
        (!self.pending).then_some(u32::from(self.tag))
    }

    /// `txid:vout` of its output `vout`.
    pub(super) fn at(&self, vout: u32) -> String {
        outpoint_ref(&self.txid, vout)
    }
}

/// The views of `rows`, borrowing them.
pub(super) fn history(rows: &[Rows]) -> Vec<HistoryTx<'_>> {
    rows.iter()
        .map(|r| HistoryTx {
            txid: &r.txid,
            pending: r.pending,
            height: r.height(),
            time: r.height().map(|h| 1_600_000_000 + u64::from(h) * 600),
            fee: r.meta.fee,
            vsize: r.meta.vsize,
            view: TxView::new(&r.ins, &r.outs)
                .with_meta(r.meta)
                .with_txid(&r.txid),
        })
        .collect()
}

/// A config without wallets: the per-coin index only reads the wallets' script kinds from it.
pub(super) fn config() -> Config {
    Config::for_tests(Vec::new())
}

/// The graph of `rows`. It borrows the rows (`'r`), not the vector of views made here — so it
/// can be returned after that vector is dropped.
fn graph_of(rows: &[Rows]) -> Graph<'_> {
    let txs = history(rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    graph::build(&txs, &ix, &settings())
}

/// The coins report of `rows` with `labels`.
fn report(rows: &[Rows], labels: &LabelIndex) -> Vec<CoinPrivacy> {
    let txs = history(rows);
    let ix = history::coins_index(&txs, labels, &config(), &Default::default());
    coins::analyze(&txs, &ix, &settings())
}

/// The entry of coin `outpoint` in `report`.
fn coin<'r>(report: &'r [CoinPrivacy], outpoint: &str) -> &'r CoinPrivacy {
    report
        .iter()
        .find(|c| outpoint_ref(&c.txid, c.vout) == outpoint)
        .unwrap_or_else(|| panic!("{outpoint} is not in the report"))
}

fn note_kinds(c: &CoinPrivacy) -> Vec<&FindingKind> {
    c.notes.iter().map(|n| &n.kind).collect()
}

/// A coin of yours of `value` at `address`, paid by someone else.
pub(super) fn funding(tag: u8, value: i64, address: &str) -> Rows {
    tx(tag)
        .foreign(Some(value + 1_000))
        .out(value, Some(address.to_string()), MINE)
}

// ---------- the linking rules ----------

#[test]
fn inputs_spent_together_are_linked_and_a_receive_links_nothing() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let (fa, fb, fc) = (
        funding(1, 50_000, &a1),
        funding(2, 40_000, &a2),
        funding(3, 30_000, &a3),
    );
    // Both coins to one payee, no change.
    let spend = tx(4)
        .spend(&fa, 0)
        .spend(&fb, 0)
        .out(89_000, Some(addr('w', 0xaa)), EXT);
    let rows = [fa, fb, fc, spend];
    let g = graph_of(&rows);
    assert!(g.group(&a1).is_some());
    assert_eq!(g.group(&a1), g.group(&a2), "merged inputs");
    assert_ne!(g.group(&a1), g.group(&a3), "a receive alone links nothing");
    assert_eq!(
        g.group(&addr('w', 0xaa)),
        None,
        "someone else's address isn't a node"
    );
}

#[test]
fn change_is_linked_only_when_the_observer_would_pick_it() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    let fund = funding(1, 50_000, &a1);
    // A round payment: the observer picks the change, and is right.
    let pay = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    // Nothing gives this change away (two odd amounts, one script type, one input).
    let fund2 = funding(3, 50_000, &a3);
    let unclear = tx(4)
        .spend(&fund2, 0)
        .out(31_234, Some(addr('w', 0xab)), EXT)
        .out(17_766, Some(a4.clone()), MY_CHANGE);
    let rows = [fund, pay, fund2, unclear];
    let g = graph_of(&rows);
    assert_eq!(g.group(&a1), g.group(&a2));
    assert_eq!(g.peel_chain(&rows[1].txid, 1), 1, "one payment leads to it");
    assert_eq!(
        g.peel_chain(&rows[1].txid, 0),
        0,
        "the payment isn't change"
    );
    assert_ne!(
        g.group(&a3),
        g.group(&a4),
        "an unidentifiable change stays apart"
    );
    assert_eq!(g.peel_chain(&rows[3].txid, 1), 0);
    let r = report(&rows, &LabelIndex::default());
    assert_eq!(
        note_kinds(coin(&r, &rows[1].at(1))),
        [&FindingKind::ChangeIdentifiable {
            reasons: vec![ChangeReason::RoundPayment]
        }]
    );
    assert!(coin(&r, &rows[3].at(1)).notes.is_empty());
    assert_eq!(coin(&r, &rows[3].at(1)).level, None);
}

#[test]
fn a_sweep_links_the_inputs_with_its_one_output() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let sweep = tx(2).spend(&fund, 0).out(49_000, Some(a2.clone()), MINE);
    let rows = [fund, sweep];
    let g = graph_of(&rows);
    assert_eq!(g.group(&a1), g.group(&a2));
}

#[test]
fn coinjoins_skip_merged_inputs_keep_mixed_outputs_apart_and_link_toxic_change() {
    let a: Vec<String> = (1..=7).map(|n| addr('w', n)).collect();
    // Whirlpool: two coins of yours and three of others in, five × 1,000,000 out, two yours.
    let (f1, f3) = (funding(1, 1_000_500, &a[0]), funding(3, 1_000_500, &a[2]));
    let mut pool = tx(4).spend(&f1, 0).spend(&f3, 0);
    for _ in 0..3 {
        pool = pool.foreign(Some(1_000_500));
    }
    pool = pool
        .out(1_000_000, Some(a[1].clone()), MINE)
        .out(1_000_000, Some(a[3].clone()), MINE);
    for n in 0..3 {
        pool = pool.out(1_000_000, Some(addr('w', 0xa0 + n)), EXT);
    }
    // A generic coinjoin: one coin of yours and three of others, four × 40,000 out (one
    // yours), your unmixed change and someone else's.
    let f5 = funding(5, 60_000, &a[4]);
    let mut join = tx(6).spend(&f5, 0);
    for _ in 0..3 {
        join = join.foreign(Some(50_000));
    }
    join = join.out(40_000, Some(a[5].clone()), MINE);
    for n in 0..3 {
        join = join.out(40_000, Some(addr('w', 0xb0 + n)), EXT);
    }
    join = join
        .out(19_000, Some(a[6].clone()), MY_CHANGE)
        .out(9_000, Some(addr('w', 0xbf)), EXT);
    let rows = [f1, f3, pool, f5, join];
    let g = graph_of(&rows);
    assert_ne!(
        g.group(&a[0]),
        g.group(&a[2]),
        "no common-input link in a coinjoin"
    );
    for mixed in [&a[1], &a[3], &a[5]] {
        let others = a.iter().filter(|x| *x != mixed);
        assert!(
            others.into_iter().all(|x| g.group(x) != g.group(mixed)),
            "a mixed output is linked to nothing"
        );
    }
    assert_eq!(
        g.group(&a[4]),
        g.group(&a[6]),
        "toxic change stays with its input"
    );
    let r = report(&rows, &LabelIndex::default());
    let mixed = coin(&r, &rows[2].at(0));
    assert_eq!(
        (mixed.level, mixed.linked.len()),
        (Some(Level::Note), 0),
        "mixed: a note, linked with nothing"
    );
    assert!(matches!(
        note_kinds(coin(&r, &rows[4].at(4)))[..],
        [FindingKind::ToxicChange { .. }]
    ));
}

// ---------- peel chains ----------

/// A coin of 100,000 at receive 1, then `n` payments in a row (30,000, 20,000, 10,000 —
/// round), each from the previous change.
fn peel(n: usize) -> Vec<Rows> {
    let mut rows = vec![funding(1, 100_000, &addr('w', 1))];
    for (k, pay) in [30_000, 20_000, 10_000].into_iter().take(n).enumerate() {
        let prev = rows.last().unwrap();
        let (vout, value) = if k == 0 {
            (0, 100_000)
        } else {
            (1, prev.outs[1].value)
        };
        let tag = 2 + u8::try_from(k).unwrap();
        let next = tx(tag)
            .spend(prev, vout)
            .out(pay, Some(addr('w', 0xa0 + tag)), EXT)
            .out(value - pay - 1_000, Some(addr('w', 10 + tag)), MY_CHANGE);
        rows.push(next);
    }
    rows
}

#[test]
fn two_payments_in_a_row_say_nothing_more_three_are_a_peel_chain() {
    assert_eq!(PEEL_CHAIN_MIN, 3);
    let two = peel(2);
    let r = report(&two, &LabelIndex::default());
    assert_eq!(r.len(), 1, "only the last change is unspent");
    let last = coin(&r, &two[2].at(1));
    assert!(matches!(
        note_kinds(last)[..],
        [FindingKind::ChangeIdentifiable { .. }]
    ));
    assert_eq!(graph_of(&two).peel_chain(&two[2].txid, 1), 2);

    let three = peel(3);
    let r = report(&three, &LabelIndex::default());
    let last = coin(&r, &three[3].at(1));
    assert!(last.notes.contains(&coins::CoinNote {
        kind: FindingKind::PeelChain {
            length: 3,
            whole_fee_rates: false
        },
        level: Level::Caution,
    }));
    assert_eq!(last.level, Some(Level::Caution));
    // Every address of the chain is one group.
    let g = graph_of(&three);
    let first = g.group(&addr('w', 1));
    assert!((12..=14).all(|t| g.group(&addr('w', t)) == first));
}

#[test]
fn a_peel_chain_link_keeps_the_settings_of_the_one_before() {
    // Three payments in a row, each built the same way: a chain of 3.
    let same = |rows: Vec<Rows>| -> Vec<Rows> {
        rows.into_iter()
            .map(|r| r.built(2, 0, 0xffff_fffd))
            .collect()
    };
    let three = same(peel(3));
    assert_eq!(graph_of(&three).peel_chain(&three[3].txid, 1), 3);
    // The middle one with another version, locktime kind or sequence style: the chain breaks
    // there — the last payment is only one or two in a row.
    for (version, locktime, sequence, what) in [
        (1, 0, 0xffff_fffd, "version"),
        (2, 800_000, 0xffff_fffd, "a height locktime"),
        (2, 1_700_000_000, 0xffff_fffd, "a time locktime"),
        (2, 0, 0xffff_ffff, "final inputs"),
    ] {
        let mut rows = same(peel(3));
        rows[2] = rows[2].clone().built(version, locktime, sequence);
        assert_eq!(graph_of(&rows).peel_chain(&rows[3].txid, 1), 1, "{what}");
    }
    // Two height locktimes are the same kind, whatever the height.
    let mut heights = peel(3);
    for (k, r) in heights.iter_mut().enumerate() {
        *r = r
            .clone()
            .built(2, 800_000 + u32::try_from(k).unwrap() * 7, 0xffff_fffd);
    }
    assert_eq!(graph_of(&heights).peel_chain(&heights[3].txid, 1), 3);
    // Settings not stored (rows from before schema v9) never break a link.
    let mut unknown = same(peel(3));
    unknown[2].meta = fingerprint::TxMeta::default();
    for i in &mut unknown[2].ins {
        i.sequence = None;
    }
    assert_eq!(graph_of(&unknown).peel_chain(&unknown[3].txid, 1), 3);
}

#[test]
fn change_back_to_the_inputs_own_address_does_not_continue_a_chain() {
    // The middle payment sends its change back to the address it spent from.
    let mut rows = peel(3);
    let back = rows[2].ins[0].address.clone();
    rows[2].outs[1].address = back;
    let g = graph_of(&rows);
    assert_eq!(g.peel_chain(&rows[2].txid, 1), 0, "no link itself");
    assert_eq!(
        g.peel_chain(&rows[3].txid, 1),
        1,
        "the chain starts again after it"
    );
}

#[test]
fn a_chain_of_whole_number_fee_rates_says_so() {
    // 1,130 sats for 113 vB: 10 sat/vB at every link.
    let whole: Vec<Rows> = peel(3).into_iter().map(|r| r.rate(1_130, 113)).collect();
    let r = report(&whole, &LabelIndex::default());
    assert!(coin(&r, &whole[3].at(1)).notes.contains(&coins::CoinNote {
        kind: FindingKind::PeelChain {
            length: 3,
            whole_fee_rates: true
        },
        level: Level::Caution,
    }));
    // One link at 8.85 sat/vB, or one with no fee stored: not every rate is whole.
    let mut odd = whole.clone();
    odd[2] = odd[2].clone().rate(1_000, 113);
    assert!(!graph_of(&odd).peel_fee_rates_whole(&odd[3].txid));
    let mut unknown = whole;
    unknown[1].meta.fee = None;
    assert!(!graph_of(&unknown).peel_fee_rates_whole(&unknown[3].txid));
    assert_eq!(graph_of(&unknown).peel_chain(&unknown[3].txid, 1), 3);
}

// ---------- origins and KYC ----------

// ---------- deposits to a KYC source (D67 §2) ----------

#[test]
fn a_tagged_payment_is_a_deposit_and_its_spent_coins_are_known() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let later = funding(2, 10_000, &a1);
    // Two outputs: the payment to someone else and the change.
    let deposit = tx(3)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, deposit.txid.clone(), "#kyc".into());
    let rows = [fund, later, deposit];
    let r = report(&rows, &labels);
    // With two outputs the change is KYC through the transaction's tag.
    assert_eq!(coin(&r, &rows[2].at(1)).origin, Origin::Kyc);
    // The spent coin is known to the source: the unspent coin at its address is linked to two
    // known coins — the spent deposit input and the change.
    let reused = coin(&r, &rows[1].at(0));
    assert_eq!(reused.origin, Origin::Unknown);
    assert!(reused.kyc_linked);
    assert!(
        reused.notes.contains(&coins::CoinNote {
            kind: FindingKind::KycLink { kyc_coins: 2 },
            level: Level::Caution,
        }),
        "{reused:?}"
    );
}

#[test]
fn a_deposit_with_three_outputs_does_not_pass_its_tag_to_the_change() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    // Three outputs with no identifiable change: the tag does not reach the change at all.
    let fund = funding(1, 50_000, &a1);
    let unclear = tx(2)
        .spend(&fund, 0)
        .out(31_234, Some(addr('w', 0xaa)), EXT)
        .out(17_766, Some(a2.clone()), MY_CHANGE)
        .out(1_000, Some(addr('w', 0xab)), EXT);
    // Three outputs where change detection identifies the change: it is linked to the deposit
    // input, but its origin is still not KYC through the transaction's tag.
    let fund2 = funding(3, 50_000, &a3);
    let identified = tx(4)
        .spend(&fund2, 0)
        .out(30_000, Some(addr('w', 0xac)), EXT)
        .out(20_000, Some(addr('w', 0xad)), EXT)
        .out(19_000, Some(a4.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, unclear.txid.clone(), "#kyc".into());
    labels.insert(LabelType::Tx, identified.txid.clone(), "#kyc".into());
    let rows = [fund, unclear, fund2, identified];
    let r = report(&rows, &labels);
    let alone = coin(&r, &rows[1].at(1));
    assert_eq!(
        (alone.origin, alone.kyc_linked, &alone.notes),
        (Origin::Unknown, false, &vec![]),
        "an unidentifiable 3-output change is not marked KYC"
    );
    let change = coin(&r, &rows[3].at(2));
    assert_eq!(
        (change.origin, change.kyc_linked),
        (Origin::Unknown, true),
        "the identified change is linked through the spent deposit input"
    );
    assert_eq!(
        change.notes,
        [
            coins::CoinNote {
                kind: FindingKind::ChangeIdentifiable {
                    reasons: vec![ChangeReason::RoundPayment]
                },
                level: Level::Caution,
            },
            coins::CoinNote {
                kind: FindingKind::KycLink { kyc_coins: 1 },
                level: Level::Caution,
            }
        ]
    );
}

#[test]
fn tags_on_the_change_or_its_address_still_decide() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    let fund = funding(1, 50_000, &a1);
    let with_tag = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(20_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let fund2 = funding(3, 50_000, &a3);
    let with_non_kyc = tx(4)
        .spend(&fund2, 0)
        .out(30_000, Some(addr('w', 0xac)), EXT)
        .out(20_000, Some(addr('w', 0xad)), EXT)
        .out(19_000, Some(a4.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, with_tag.txid.clone(), "#kyc".into());
    labels.insert(LabelType::Tx, with_non_kyc.txid.clone(), "#kyc".into());
    labels.insert(LabelType::Addr, a2.clone(), "savings #kyc".into());
    labels.insert(LabelType::Addr, a4.clone(), "cash #nokyc".into());
    let rows = [fund, with_tag, fund2, with_non_kyc];
    let r = report(&rows, &labels);
    let kyc = coin(&r, &rows[1].at(2));
    assert_eq!(
        (kyc.origin, kyc.origin_from, kyc.notes.len()),
        (Origin::Kyc, Some(OriginFrom::Address), 1),
        "the address tag decides the origin; only the change note remains"
    );
    let non = coin(&r, &rows[3].at(2));
    assert_eq!(
        (non.origin, non.origin_from),
        (Origin::NonKyc, Some(OriginFrom::Address))
    );
    assert!(non.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink { kyc_coins: 1 },
        level: Level::Exposed,
    }));
}

#[test]
fn a_self_payment_keeps_the_tags_inheritance() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let fund = funding(1, 50_000, &a1);
    let own = tx(2)
        .spend(&fund, 0)
        .out(20_000, Some(a2.clone()), MINE)
        .out(29_000, Some(a3.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, own.txid.clone(), "#kyc".into());
    let rows = [fund, own];
    let r = report(&rows, &labels);
    for out in [0, 1] {
        assert_eq!(coin(&r, &rows[1].at(out)).origin, Origin::Kyc);
    }
}

#[test]
fn a_tagged_coinjoin_keeps_the_tags_inheritance() {
    let a: Vec<String> = (1..=7).map(|n| addr('w', n)).collect();
    let f1 = funding(1, 1_000_500, &a[0]);
    let f3 = funding(2, 1_000_500, &a[1]);
    let mut pool = tx(3).spend(&f1, 0).spend(&f3, 0);
    for _ in 0..3 {
        pool = pool.foreign(Some(1_000_500));
    }
    pool =
        pool.out(1_000_000, Some(a[2].clone()), MINE)
            .out(1_000_000, Some(a[3].clone()), MY_CHANGE);
    for n in 0..3 {
        pool = pool.out(1_000_000, Some(addr('w', 0xa0 + n)), EXT);
    }
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, pool.txid.clone(), "#kyc".into());
    let rows = [f1, f3, pool];
    let r = report(&rows, &labels);
    for out in [0, 1] {
        assert_eq!(
            coin(&r, &rows[2].at(out)).origin,
            Origin::Kyc,
            "a coinjoin's outputs inherit the transaction's tag as before"
        );
    }
}

#[test]
fn a_contradicted_tag_is_not_a_deposit() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let later = funding(2, 10_000, &a1);
    let payment = tx(3)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, payment.txid.clone(), "#kyc #nokyc".into());
    let rows = [fund, later, payment];
    let r = report(&rows, &labels);
    assert_eq!(coin(&r, &rows[2].at(1)).origin, Origin::Unknown);
    let reused = coin(&r, &rows[1].at(0));
    assert!(
        !reused.kyc_linked
            && !reused
                .notes
                .iter()
                .any(|n| matches!(n.kind, FindingKind::KycLink { .. })),
        "{reused:?}"
    );
}

#[test]
fn a_pending_deposit_counts() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let pending = tx(2)
        .spend(&fund, 0)
        .out(31_234, Some(addr('w', 0xaa)), EXT)
        .out(17_766, Some(a2.clone()), MY_CHANGE)
        .out(1_000, Some(addr('w', 0xab)), EXT)
        .pending();
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, pending.txid.clone(), "#kyc".into());
    let rows = [fund.clone(), pending.clone()];
    let r = report(&rows, &labels);
    // The stored coin spent by the pending deposit is still listed (as spending); it is known
    // to the source.
    let spent = coin(&r, &fund.at(0));
    assert_eq!((spent.origin, spent.kyc_linked), (Origin::Unknown, true));
    assert!(spent.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink { kyc_coins: 1 },
        level: Level::Caution,
    }));
    assert_eq!(coin(&r, &pending.at(1)).origin, Origin::Unknown);
}

#[test]
fn plain_and_named_tags_both_mark_a_deposit() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    for (n, tag) in [(1u8, "#kyc"), (3, "Bitstamp #KYC:Exchange-A")] {
        let fund = funding(n, 50_000, &a1);
        let later = funding(n + 1, 10_000, &a1);
        let deposit = tx(n + 2)
            .spend(&fund, 0)
            .out(30_000, Some(addr('w', 0xaa)), EXT)
            .out(19_000, Some(a2.clone()), MY_CHANGE);
        let mut labels = LabelIndex::default();
        labels.insert(LabelType::Tx, deposit.txid.clone(), tag.into());
        let rows = [fund, later, deposit];
        let r = report(&rows, &labels);
        assert_eq!(coin(&r, &rows[2].at(1)).origin, Origin::Kyc, "{tag}");
        let reused = coin(&r, &rows[1].at(0));
        assert!(reused.kyc_linked, "{tag}");
        assert!(
            reused.notes.contains(&coins::CoinNote {
                kind: FindingKind::KycLink { kyc_coins: 2 },
                level: Level::Caution,
            }),
            "{tag}: {reused:?}"
        );
    }
}

#[test]
fn a_deposited_non_kyc_coin_stays_non_kyc_and_its_change_is_exposed() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let deposit = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(20_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, fund.at(0), "cash #nokyc".into());
    labels.insert(LabelType::Tx, deposit.txid.clone(), "#kyc".into());
    labels.insert(LabelType::Addr, a2.clone(), "cash #nokyc".into());
    let rows = [fund, deposit];
    let r = report(&rows, &labels);
    let change = coin(&r, &rows[1].at(2));
    assert_eq!(change.origin, Origin::NonKyc);
    assert_eq!(change.level, Some(Level::Exposed));
    assert!(change.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink { kyc_coins: 1 },
        level: Level::Exposed,
    }));
}

#[test]
fn a_channel_opening_of_your_node_is_not_a_deposit() {
    use std::collections::HashSet;
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let opening = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(20_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, opening.txid.clone(), "#kyc".into());
    let fundings: HashSet<String> = [opening.txid.clone()].into_iter().collect();
    let rows = [fund.clone(), opening.clone()];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &fundings);
    let r = coins::analyze(&txs, &ix, &settings());
    assert_eq!(
        coin(&r, &opening.at(2)).origin,
        Origin::Kyc,
        "the tag keeps today's meaning: it passes to the change"
    );
    assert!(!ix.is_deposit_input(&fund.txid, 0));
}

#[test]
fn kyc_links_are_exposed_for_non_kyc_coins_and_caution_for_unknown_ones() {
    let a: Vec<String> = (1..=6).map(|n| addr('w', n)).collect();
    let kyc_fund = funding(1, 50_000, &a[0]);
    let non_fund = funding(2, 40_000, &a[1]);
    // Both swept into one coin at a[2] (unknown origin), then a[2] reused by a non-KYC payment.
    let merge = tx(3)
        .spend(&kyc_fund, 0)
        .spend(&non_fund, 0)
        .out(89_000, Some(a[2].clone()), MINE);
    let tagged_non = funding(4, 20_000, &a[2]);
    let lone_kyc = funding(5, 10_000, &a[4]);
    let plain = funding(6, 15_000, &a[5]);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, kyc_fund.txid.clone(), "Bitstamp #kyc".into());
    labels.insert(LabelType::Output, non_fund.at(0), "cash #NOKYC".into());
    labels.insert(LabelType::Output, tagged_non.at(0), "#nokyc meetup".into());
    labels.insert(LabelType::Addr, a[4].clone(), "#Kyc".into());
    let rows = [kyc_fund, non_fund, merge, tagged_non, lone_kyc, plain];
    let r = report(&rows, &labels);
    assert_eq!(r.len(), 4);
    let link = |kyc_coins| FindingKind::KycLink { kyc_coins };
    let swept = coin(&r, &rows[2].at(0));
    assert_eq!((swept.origin, swept.kyc_linked), (Origin::Unknown, true));
    assert!(swept.notes.contains(&coins::CoinNote {
        kind: link(1),
        level: Level::Caution
    }));
    assert_eq!(swept.linked, [rows[3].at(0)]);
    let non = coin(&r, &rows[3].at(0));
    assert_eq!(non.origin, Origin::NonKyc);
    assert!(non.notes.contains(&coins::CoinNote {
        kind: link(1),
        level: Level::Exposed
    }));
    assert_eq!(non.level, Some(Level::Exposed));
    assert_eq!(non.linked, [rows[2].at(0)]);
    let kyc = coin(&r, &rows[4].at(0));
    assert_eq!((kyc.origin, kyc.kyc_linked), (Origin::Kyc, true));
    assert!(
        kyc.notes.is_empty(),
        "a KYC coin isn't told it is linked to itself"
    );
    let free = coin(&r, &rows[5].at(0));
    assert_eq!(
        (free.origin, free.kyc_linked, free.level, free.notes.len()),
        (Origin::Unknown, false, None, 0)
    );

    // The merge itself, in Activity: KYC and non-KYC coins spent together.
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let found = analyze(&txs[2].view, &ix, &settings());
    let merge = found
        .iter()
        .find(|f| matches!(f.kind, FindingKind::KycMerge { .. }));
    assert_eq!(
        merge,
        Some(&Finding {
            kind: FindingKind::KycMerge { kyc: 1, non_kyc: 1 },
            level: Level::Exposed,
            outputs: vec![],
            inputs: vec![0, 1],
        })
    );
}

#[test]
fn a_merge_needs_both_origins_and_no_coinjoin() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let (f1, f2) = (funding(1, 1_000_500, &a1), funding(2, 1_000_500, &a2));
    let plain = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(1_500_000, Some(addr('w', 0xaa)), EXT);
    let mut pool = tx(4).spend(&f1, 0).spend(&f2, 0);
    for _ in 0..3 {
        pool = pool.foreign(Some(1_000_500));
    }
    for n in 0..5 {
        pool = pool.out(
            1_000_000,
            Some(addr('w', 0xa0 + n)),
            if n == 0 { MINE } else { EXT },
        );
    }
    let origins = |o1, o2| {
        HistoryIndex::default().with_origins(
            [
                (f1.at(0), (o1, OriginFrom::Coin)),
                (f2.at(0), (o2, OriginFrom::Coin)),
            ]
            .into_iter()
            .collect::<HashMap<_, _>>(),
        )
    };
    let merges = |rows: &Rows, ix: &HistoryIndex| {
        analyze(&TxView::new(&rows.ins, &rows.outs), ix, &settings())
            .into_iter()
            .filter(|f| matches!(f.kind, FindingKind::KycMerge { .. }))
            .count()
    };
    assert_eq!(merges(&plain, &origins(Origin::Kyc, Origin::NonKyc)), 1);
    assert_eq!(merges(&plain, &origins(Origin::Kyc, Origin::Unknown)), 0);
    assert_eq!(merges(&plain, &origins(Origin::NonKyc, Origin::NonKyc)), 0);
    assert_eq!(
        merges(&plain, &HistoryIndex::default()),
        0,
        "no tags, no finding"
    );
    assert_eq!(
        merges(&pool, &origins(Origin::Kyc, Origin::NonKyc)),
        0,
        "a coinjoin's inputs aren't linked"
    );
}

// ---------- a wallet's default origin ----------

/// Wallet `W`'s default origin is KYC.
fn kyc_default() -> HashMap<String, Origin> {
    [(W.to_string(), Origin::Kyc)].into_iter().collect()
}

#[test]
fn a_wallet_default_comes_only_after_every_label_tag() {
    let a: Vec<String> = (1..=6).map(|n| addr('w', n)).collect();
    let plain = funding(1, 10_000, &a[0]);
    let tx_non = funding(2, 10_000, &a[1]);
    let addr_both = funding(3, 10_000, &a[2]);
    let untagged = funding(4, 10_000, &a[3]);
    // A payment of yours: its change (chain 1) is a coin of the same wallet.
    let pay = tx(5)
        .spend(&plain, 0)
        .out(4_000, Some(addr('w', 0xaa)), EXT)
        .out(5_000, Some(a[4].clone()), MY_CHANGE);
    let other_wallet =
        tx(6)
            .foreign(Some(9_000))
            .out(8_000, Some(a[5].clone()), Some(("wallet2b", 0)));
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, tx_non.txid.clone(), "meetup #nokyc".into());
    labels.insert(LabelType::Addr, a[2].clone(), "#kyc #NOKYC".into());
    labels.insert(LabelType::Output, untagged.at(0), "Savings".into());
    let rows = [plain, tx_non, addr_both, untagged, pay, other_wallet];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default())
        .with_wallet_origins(kyc_default());
    let at = |r: &Rows, vout: u32| {
        let owner = r.outs[usize::try_from(vout).unwrap()].owner.as_deref();
        ix.coin_origin(&r.txid, vout, owner)
    };
    let from_wallet = |origin| CoinOrigin {
        origin,
        wallet_default: true,
        tag_from: None,
    };
    let from_label = |origin, from| CoinOrigin {
        origin,
        wallet_default: false,
        tag_from: Some(from),
    };
    let unknown = CoinOrigin {
        origin: Origin::Unknown,
        wallet_default: false,
        tag_from: None,
    };
    // No label at all: the wallet's default.
    assert_eq!(at(&rows[0], 0), from_wallet(Origin::Kyc));
    // A `#nokyc` tag (here on the transaction) beats a KYC default — and says whose it is.
    assert_eq!(
        at(&rows[1], 0),
        from_label(Origin::NonKyc, OriginFrom::Transaction)
    );
    // A label carrying both tags is unknown — and still decides before the default.
    assert_eq!(
        at(&rows[2], 0),
        from_label(Origin::Unknown, OriginFrom::Address)
    );
    // An untagged label decides nothing: the default applies.
    assert_eq!(at(&rows[3], 0), from_wallet(Origin::Kyc));
    // Change is a coin of the wallet like any other.
    assert_eq!(at(&rows[4], 1), from_wallet(Origin::Kyc));
    // A wallet without a default: unknown, never a guess; nor without an owner.
    assert_eq!(at(&rows[5], 0), unknown);
    assert_eq!(ix.coin_origin(&rows[0].txid, 0, None), unknown);
    // An "unknown" default is no default.
    let none = HistoryIndex::default()
        .with_wallet_origins([(W.to_string(), Origin::Unknown)].into_iter().collect());
    assert_eq!(none.coin_origin(&rows[0].txid, 0, Some(W)), unknown);
}

#[test]
fn a_coin_of_a_kyc_wallet_exposes_a_linked_non_kyc_coin() {
    let a1 = addr('w', 1);
    // Two coins at one address (linked by reuse): one untagged in a KYC-default wallet, one
    // tagged `#nokyc`.
    let from_exchange = funding(1, 50_000, &a1);
    let cash = funding(2, 40_000, &a1);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, cash.at(0), "cash #nokyc".into());
    let rows = [from_exchange, cash];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default())
        .with_wallet_origins(kyc_default());
    let r = coins::analyze(&txs, &ix, &settings());
    let kyc = coin(&r, &rows[0].at(0));
    assert_eq!(
        (kyc.origin, kyc.origin_default, kyc.kyc_linked),
        (Origin::Kyc, true, true)
    );
    assert!(!note_kinds(kyc).contains(&&FindingKind::KycLink { kyc_coins: 1 }));
    let non = coin(&r, &rows[1].at(0));
    assert_eq!((non.origin, non.origin_default), (Origin::NonKyc, false));
    assert!(non.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink { kyc_coins: 1 },
        level: Level::Exposed
    }));
    assert_eq!(non.level, Some(Level::Exposed));
    // Without the default, nothing ties either coin to a KYC one.
    let plain = history::coins_index(&txs, &labels, &config(), &Default::default());
    let r = coins::analyze(&txs, &plain, &settings());
    assert!(r.iter().all(|c| !c.kyc_linked && !c.origin_default));
}

#[test]
fn spending_a_defaulted_kyc_coin_with_a_non_kyc_one_is_a_kyc_merge() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(85_000, Some(addr('w', 0xaa)), EXT);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Addr, a2.clone(), "P2P #nokyc".into());
    let rows = [f1, f2, spend];
    let txs = history(&rows);
    let merges = |ix: &HistoryIndex| {
        analyze(&txs[2].view, ix, &settings())
            .into_iter()
            .filter(|f| f.kind == FindingKind::KycMerge { kyc: 1, non_kyc: 1 })
            .count()
    };
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    assert_eq!(merges(&ix), 0, "the first coin's origin is unknown");
    assert_eq!(merges(&ix.with_wallet_origins(kyc_default())), 1);
}

// ---------- unknowns, the unspent set, the JSON ----------

#[test]
fn unknown_values_and_addresses_never_make_a_note() {
    let a1 = addr('w', 1);
    // A pending payment whose inputs are unresolved (no value, no address, no owner), to you;
    // a coin of yours without an address; and the KYC tag on the latter's transaction.
    let unresolved = tx(1)
        .foreign(None)
        .foreign(None)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(500, Some(a1.clone()), MINE)
        .pending();
    let no_address = tx(2).foreign(Some(9_000)).out(8_000, None, MINE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, no_address.txid.clone(), "#kyc".into());
    let rows = [unresolved, no_address];
    let r = report(&rows, &labels);
    // The tiny coin is dust (its own value is known); nothing else is said.
    assert!(matches!(
        note_kinds(coin(&r, &rows[0].at(1)))[..],
        [FindingKind::Dust { value: 500 }]
    ));
    let lost = coin(&r, &rows[1].at(0));
    assert_eq!(
        lost.origin,
        Origin::Kyc,
        "the tx's tag still names its origin"
    );
    assert!(lost.notes.is_empty() && lost.linked.is_empty() && !lost.kyc_linked);
    assert!(
        graph_of(&rows).group(&a1).is_some(),
        "the dust's address is still a node"
    );
}

#[test]
fn the_unspent_set_matches_the_portfolio() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let fund = funding(1, 50_000, &a1);
    let other = funding(2, 40_000, &a2);
    // Stored: `other` is spent. Pending: `fund` is being spent, and that pending change is
    // spent again by another pending tx.
    let stored_spend = tx(3)
        .spend(&other, 0)
        .out(39_000, Some(addr('w', 0xaa)), EXT);
    let pending = tx(4)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a3.clone()), MY_CHANGE)
        .pending();
    let child = tx(5)
        .spend(&pending, 1)
        .out(18_000, Some(addr('w', 0xac)), EXT)
        .pending();
    let rows = [fund, other, stored_spend, pending, child];
    let txs = history(&rows);
    let left: Vec<String> = coins::unspent(&txs)
        .into_iter()
        .map(|(t, o)| outpoint_ref(txs[t].txid, txs[t].view.outputs[o].n))
        .collect();
    assert_eq!(
        left,
        [rows[0].at(0)],
        "a stored coin being spent stays (as 'spending')"
    );
}

#[test]
fn a_coin_serializes_with_its_notes_level_links_and_origin() {
    let c = CoinPrivacy {
        txid: "ab".repeat(32),
        vout: 1,
        level: Some(Level::Exposed),
        notes: vec![
            coins::CoinNote {
                kind: FindingKind::KycLink { kyc_coins: 2 },
                level: Level::Exposed,
            },
            coins::CoinNote {
                kind: FindingKind::PeelChain {
                    length: 4,
                    whole_fee_rates: false,
                },
                level: Level::Caution,
            },
        ],
        linked: vec![format!("{}:0", "cd".repeat(32))],
        origin: Origin::NonKyc,
        origin_default: true,
        origin_from: None,
        kyc_linked: true,
        key_visible: Some(KeyVisible::Taproot),
    };
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({"txid": "ab".repeat(32), "vout": 1, "level": "exposed",
               "notes": [{"kind": "kyc_link", "kyc_coins": 2, "level": "exposed"},
                         {"kind": "peel_chain", "length": 4, "whole_fee_rates": false,
                          "level": "caution"}],
               "linked": [format!("{}:0", "cd".repeat(32))],
               "origin": "non_kyc", "origin_default": true, "kyc_linked": true,
               "key_visible": "taproot"})
    );
    // D44: whose label decided the origin, when a tag did.
    let tagged = CoinPrivacy {
        origin_default: false,
        origin_from: Some(OriginFrom::Transaction),
        ..c.clone()
    };
    assert_eq!(
        serde_json::to_value(&tagged).unwrap()["origin_from"],
        "transaction"
    );
    let merge = FindingKind::KycMerge { kyc: 1, non_kyc: 2 };
    assert_eq!(
        serde_json::to_value(&merge).unwrap(),
        json!({"kind": "kyc_merge", "kyc": 1, "non_kyc": 2})
    );
    let quiet = CoinPrivacy {
        level: None,
        notes: vec![],
        linked: vec![],
        origin: Origin::Unknown,
        kyc_linked: false,
        key_visible: None,
        ..c
    };
    let quiet_json = serde_json::to_value(&quiet).unwrap();
    assert_eq!(quiet_json["level"], json!(null));
    assert_eq!(quiet_json["key_visible"], json!(null));
}

// ---------- visible public keys (D66) ----------

/// A coin's `key_visible` JSON value (`null` when none).
fn key_visible(r: &[CoinPrivacy], outpoint: &str) -> serde_json::Value {
    serde_json::to_value(coin(r, outpoint)).unwrap()["key_visible"].clone()
}

#[test]
fn public_key_visibility_follows_the_script_type_and_spends() {
    // Taproot: the output key is in the output itself.
    let tr = funding(1, 50_000, &addr('t', 1));
    let r = report(std::slice::from_ref(&tr), &LabelIndex::default());
    assert_eq!(key_visible(&r, &tr.at(0)), json!("taproot"));

    // Every hashed kind: a single never-spent coin has no visible public key.
    for (tag, kind) in [(2, 'w'), (3, 'l'), (4, 'h'), (5, 's')] {
        let a = addr(kind, tag);
        let fund = funding(tag, 50_000, &a);
        let r = report(std::slice::from_ref(&fund), &LabelIndex::default());
        assert_eq!(
            key_visible(&r, &fund.at(0)),
            json!(null),
            "{kind}: never spent, only a hash"
        );
    }

    // Once the address has been an input of a stored tx, its key or script is visible.
    for (tag, kind) in [(10, 'w'), (11, 'l'), (12, 'h'), (13, 's')] {
        let a = addr(kind, tag);
        let first = funding(tag, 30_000, &a);
        let spend = tx(tag + 1)
            .spend(&first, 0)
            .out(29_000, Some(addr('w', 0xaa)), EXT);
        let later = funding(tag + 2, 20_000, &a);
        let r = report(&[first, spend, later.clone()], &LabelIndex::default());
        assert_eq!(
            key_visible(&r, &later.at(0)),
            json!("spent_from"),
            "{kind}: an earlier spend from the address"
        );
    }
}

#[test]
fn a_pending_spend_and_coins_at_one_address_show_the_key_rule() {
    // Two unspent P2WPKH coins at a never-spent address: the next spend shows the key for
    // the coins left there, unless they are spent together.
    let a = addr('w', 20);
    let first = funding(1, 30_000, &a);
    let second = funding(2, 20_000, &a);
    let r = report(&[first.clone(), second.clone()], &LabelIndex::default());
    assert_eq!(
        key_visible(&r, &first.at(0)),
        json!("revealed_by_next_spend")
    );
    assert_eq!(
        key_visible(&r, &second.at(0)),
        json!("revealed_by_next_spend")
    );

    // One is spent by a pending tx: the one left at the address is spent_from.
    let pending = tx(3)
        .spend(&first, 0)
        .out(29_000, Some(addr('w', 0xbb)), EXT)
        .pending();
    let r = report(&[first, second.clone(), pending], &LabelIndex::default());
    assert_eq!(
        key_visible(&r, &second.at(0)),
        json!("spent_from"),
        "a pending spend reveals the key for the coin left"
    );

    // A single coin at an address with a pending spend is spent_from too.
    let lone = funding(4, 15_000, &addr('w', 21));
    let spend = tx(5)
        .spend(&lone, 0)
        .out(14_000, Some(addr('w', 0xbc)), EXT)
        .pending();
    let r = report(&[lone.clone(), spend], &LabelIndex::default());
    assert_eq!(key_visible(&r, &lone.at(0)), json!("spent_from"));
}

#[test]
fn an_unknown_output_type_shows_no_key_visibility() {
    let no_address = tx(1).foreign(Some(9_000)).out(8_000, None, MINE);
    let r = report(std::slice::from_ref(&no_address), &LabelIndex::default());
    assert_eq!(key_visible(&r, &no_address.at(0)), json!(null));
}

#[test]
fn visible_key_does_not_change_a_coins_level_or_notes() {
    // A tiny incoming coin is Dust (Caution) whether its key is visible (Taproot) or hashed.
    let tr = funding(1, 500, &addr('t', 1));
    let wit = funding(2, 500, &addr('w', 2));
    let r = report(&[tr.clone(), wit.clone()], &LabelIndex::default());
    let a = coin(&r, &tr.at(0));
    let b = coin(&r, &wit.at(0));
    assert_eq!(key_visible(&r, &tr.at(0)), json!("taproot"));
    assert_eq!(key_visible(&r, &wit.at(0)), json!(null));
    assert_eq!(a.level, Some(Level::Caution));
    assert_eq!(note_kinds(a), [&FindingKind::Dust { value: 500 }]);
    assert_eq!((a.level, note_kinds(a)), (b.level, note_kinds(b)));
}

// ---------- the whole pipeline, from a real store ----------

#[test]
fn the_coins_report_from_a_store_with_labels_and_a_pending_tx() {
    use crate::labels;
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;
    use crate::wallet::pending_tx::PendingTx;

    let path = TempPath::db("privacy_coins");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let (a1, a2, a3, theirs) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 0xaa));
    let owned = |address: &str, chain| OwnedAddress {
        address: address.to_string(),
        wallet_id: W.into(),
        chain,
        index: 0,
    };
    store::record_addresses(&mut conn, &[owned(&a1, 0), owned(&a2, 0), owned(&a3, 1)]).unwrap();
    let id = |n: u8| format!("{n:02x}").repeat(32);
    let out = |vout: i64, value: i64, address: &str| OutputRow {
        vout,
        value,
        address: Some(address.to_string()),
    };
    let input = |vin: i64, prev: String, value: i64, address: &str| InputRow {
        vin,
        prev_txid: prev,
        prev_vout: 0,
        spent: Some((value, Some(address.to_string()))),
        sequence: u32::MAX,
        low_r: None,
    };
    let record = |n: u8, inputs: Vec<InputRow>, outputs: Vec<OutputRow>| TxRecord {
        txid: id(n),
        height: 100 + i64::from(n),
        block_time: 1_600_000_000,
        fee: Some(1_000),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs,
        inputs,
    };
    // Two coins paid to you; then both spent together: 80,000 (round) to someone, 9,000
    // change — smaller than either coin, and the only odd amount.
    for rec in [
        record(
            1,
            vec![input(0, id(0xe1), 51_000, &theirs)],
            vec![out(0, 50_000, &a1)],
        ),
        record(
            2,
            vec![input(0, id(0xe2), 41_000, &theirs)],
            vec![out(0, 40_000, &a2)],
        ),
        record(
            3,
            vec![input(0, id(1), 50_000, &a1), input(1, id(2), 40_000, &a2)],
            vec![out(0, 80_000, &theirs), out(1, 9_000, &a3)],
        ),
    ] {
        store::insert_tx_atomic(&mut conn, &rec).unwrap();
    }
    labels::store::save(&mut conn, LabelType::Tx, &id(1), "Exchange #kyc", None).unwrap();
    labels::store::save(
        &mut conn,
        LabelType::Output,
        &format!("{}:0", id(2)),
        "#nokyc",
        None,
    )
    .unwrap();

    let stored = history::load(&conn).unwrap();
    assert_eq!(stored.len(), 3);
    assert_eq!(
        stored[0].height,
        Some(101),
        "the block height, for the group letters"
    );
    let spend = &stored[2];
    assert_eq!(
        (
            spend.inputs.len(),
            spend.outputs.len(),
            spend.inputs[1].owner.as_deref()
        ),
        (2, 2, Some(W))
    );
    assert_eq!(
        spend.outputs[1].path,
        Some((1, 0)),
        "owner and path from `addresses`"
    );
    assert_eq!(spend.outputs[0].owner, None);

    // A pending payment to receive 1 again (the engine's snapshot).
    let pending = vec![PendingTx {
        txid: id(9),
        height: 0,
        first_seen: 0,
        replaceable: true,
        vsize: 141,
        fee: None,
        inputs: vec![],
        outputs: tx(9).out(5_000, Some(a1.clone()), MINE).outs,
        version: 2,
        locktime: 0,
        tip: 140,
    }];
    let labels = labels::store::index(&conn).unwrap();
    let txs = history::views(&stored, &pending);
    assert_eq!(txs.len(), 4);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    assert_eq!(ix.receives(&a1), Some(2));
    assert_eq!(ix.origin(&id(1), 0, Some(W)), Origin::Kyc);
    assert_eq!(ix.origin(&id(2), 0, Some(W)), Origin::NonKyc);
    let r = coins::analyze(&txs, &ix, &settings());
    assert_eq!(r.len(), 2, "the change and the pending coin");
    let change = coin(&r, &format!("{}:1", id(3)));
    assert_eq!(
        note_kinds(change),
        [
            &FindingKind::ChangeIdentifiable {
                reasons: vec![ChangeReason::RoundPayment, ChangeReason::UnnecessaryInput]
            },
            &FindingKind::KycLink { kyc_coins: 1 }
        ]
    );
    assert_eq!(
        change.linked,
        [format!("{}:0", id(9))],
        "linked through receive 1"
    );
    let incoming = coin(&r, &format!("{}:0", id(9)));
    assert_eq!(incoming.level, Some(Level::Exposed), "address reuse");
    // A pending tx that is also stored is taken once.
    let again = vec![PendingTx {
        txid: id(3),
        ..pending[0].clone()
    }];
    assert_eq!(history::views(&stored, &again).len(), 3);

    // The detail of the spend reads the origins of the coins it spends: KYC + non-KYC.
    let detail = crate::wallet::transactions::detail(&conn, &[W.to_string()], &id(3))
        .unwrap()
        .unwrap();
    let view = TxView::new(&detail.inputs, &detail.outputs);
    let dix = history::index(&conn, &view, &[], &config(), &labels, &Default::default()).unwrap();
    assert!(analyze(&view, &dix, &settings()).iter().any(|f| f.kind
        == FindingKind::KycMerge { kyc: 1, non_kyc: 1 }
        && f.level == Level::Exposed));
}

#[test]
fn the_three_loading_paths_agree_on_a_deposits_change() {
    use crate::labels;
    use crate::lightning::channels::{ChannelIndex, ChannelTx, Role};
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;

    let path = TempPath::db("privacy_deposit_paths");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let (a1, a2, theirs) = (addr('w', 1), addr('w', 2), addr('w', 0xaa));
    let owned = |address: &str, chain| OwnedAddress {
        address: address.to_string(),
        wallet_id: W.into(),
        chain,
        index: 0,
    };
    store::record_addresses(&mut conn, &[owned(&a1, 0), owned(&a2, 1)]).unwrap();
    let id = |n: u8| format!("{n:02x}").repeat(32);
    let out = |vout: i64, value: i64, address: &str| OutputRow {
        vout,
        value,
        address: Some(address.to_string()),
    };
    let input = |vin: i64, prev: String, vout: i64, value: i64, address: &str| InputRow {
        vin,
        prev_txid: prev,
        prev_vout: vout,
        spent: Some((value, Some(address.to_string()))),
        sequence: u32::MAX,
        low_r: None,
    };
    let record = |n: u8, inputs: Vec<InputRow>, outputs: Vec<OutputRow>| TxRecord {
        txid: id(n),
        height: 100 + i64::from(n),
        block_time: 1_600_000_000,
        fee: Some(1_000),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs,
        inputs,
    };
    // 1: receive 50,000. 2: a tagged deposit with three outputs (round payment 30,000 and
    // 20,000, odd change 19,000 — the change heuristic identifies it, but the tag does not
    // pass to it). 3: a channel funding spends that change.
    for rec in [
        record(
            1,
            vec![input(0, id(0xe1), 0, 51_000, &theirs)],
            vec![out(0, 50_000, &a1)],
        ),
        record(
            2,
            vec![input(0, id(1), 0, 50_000, &a1)],
            vec![
                out(0, 30_000, &theirs),
                out(1, 20_000, &addr('w', 0xab)),
                out(2, 19_000, &a2),
            ],
        ),
        record(
            3,
            vec![input(0, id(2), 2, 19_000, &a2)],
            vec![out(0, 18_000, &theirs)],
        ),
    ] {
        store::insert_tx_atomic(&mut conn, &rec).unwrap();
    }
    labels::store::save(&mut conn, LabelType::Tx, &id(2), "#kyc", None).unwrap();
    let channels = ChannelIndex::new(vec![ChannelTx {
        txid: id(3),
        role: Role::Open,
        channel_point: format!("{}:0", id(3)),
        peer: format!("02{}", "11".repeat(32)),
        capacity: 1_000_000,
        public: Some(true),
        taproot: None,
    }]);
    let labels = labels::store::index(&conn).unwrap();
    let cfg = config();
    let fundings = history::fundings(&channels);

    // 1. The whole-history index (Coins, Privacy, a coin's history).
    let stored = history::load(&conn).unwrap();
    let txs = history::views(&stored, &[]);
    let full = history::coins_index(&txs, &labels, &cfg, &fundings);
    assert_eq!(full.origin(&id(2), 2, Some(W)), Origin::Unknown);
    assert_eq!(full.origin(&id(2), 0, Some(W)), Origin::Unknown);
    assert!(full.is_deposit_input(&id(1), 0));
    assert!(!full.is_deposit_input(&id(2), 2));

    // 2. The detail's one-tx index: the coin tx 3 spends is the deposit's change.
    let detail = crate::wallet::transactions::detail(&conn, &[W.to_string()], &id(3))
        .unwrap()
        .unwrap();
    let view = TxView::new(&detail.inputs, &detail.outputs);
    let one = history::index(&conn, &view, &[], &cfg, &labels, &fundings).unwrap();
    assert_eq!(one.origin(&id(2), 2, Some(W)), Origin::Unknown);

    // 3. Lightning facts: the funding coin's origin.
    let ln_view = crate::lightning::LightningView::new(crate::lightning::State::NotConfigured);
    let facts = history::lightning_facts(&conn, &ln_view, &cfg, &labels, &channels).unwrap();
    assert_eq!(
        facts
            .fundings
            .iter()
            .map(|f| (f.txid.as_str(), f.yours.clone()))
            .collect::<Vec<_>>(),
        [(id(3).as_str(), vec![Origin::Unknown])]
    );
}
