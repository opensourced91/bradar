//! Unit tests for the per-coin analysis (D40) on hand-built histories: each linking rule, no
//! link across a coinjoin, peel chains below and at the threshold, origins and the KYC notes,
//! the KYC + non-KYC merge finding, unknowns, the unspent set, the JSON shape — and the whole
//! pipeline from a real (temporary) store.

use super::coins::{self, CoinPrivacy, KeyVisible, PEEL_CHAIN_MIN};
use super::graph::{self, Graph, LinkKind};
use super::groups::LinkStep;
use super::sources::{self, KnownSource, Knows};
use super::tests::{EXT, MINE, MY_CHANGE, W, W2, Who, addr, settings};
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

/// The full report of `rows` with `labels` (including the report's source list).
fn source_report(rows: &[Rows], labels: &LabelIndex) -> Report {
    let txs = history(rows);
    let ix = history::coins_index(&txs, labels, &config(), &Default::default());
    super::report(&txs, &ix, &settings())
}

/// The source names linked to coin `c`, resolved through the report's source list.
fn names_of(r: &Report, c: &CoinPrivacy) -> Vec<Option<String>> {
    c.sources
        .iter()
        .filter_map(|&i| r.sources.get(i).map(|s| s.source.clone()))
        .collect()
}

/// The report's source names in index order (D67 §3).
fn report_source_names(r: &Report) -> Vec<Option<String>> {
    r.sources.iter().map(|s| s.source.clone()).collect()
}

/// The reason route's answer for `outpoint` over `rows` with `labels`.
fn reasons_of(rows: &[Rows], labels: &LabelIndex, outpoint: &str) -> sources::CoinSources {
    let (txid, vout) = outpoint.split_once(':').unwrap();
    let txs = history(rows);
    let ix = history::coins_index(&txs, labels, &config(), &Default::default());
    let graph = graph::build(&txs, &ix, &settings());
    sources::reasons(&txs, &graph, &ix, (txid, vout.parse().unwrap())).unwrap()
}

/// The entry of coin `outpoint` in `report`.
fn coin<'r>(report: &'r [CoinPrivacy], outpoint: &str) -> &'r CoinPrivacy {
    report
        .iter()
        .find(|c| outpoint_ref(&c.txid, c.vout) == outpoint)
        .unwrap_or_else(|| panic!("{outpoint} is not in the report"))
}

/// The coins of `outpoint`'s group in `report`, sorted; empty when it is in no group.
fn group_coins(report: &Report, outpoint: &str) -> Vec<String> {
    let mut coins = report
        .groups
        .iter()
        .find(|g| g.coins.iter().any(|c| c == outpoint))
        .map(|g| g.coins.clone())
        .unwrap_or_default();
    coins.sort_unstable();
    coins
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
fn the_change_of_a_move_to_your_own_wallet_is_linked_like_a_payment() {
    let (input, change, payee) = (addr('w', 1), addr('w', 2), addr('w', 0xaa));
    let mut seen = Vec::new();
    for to in [EXT, Some((W2, 0))] {
        let fund = funding(1, 5_000_000, &input);
        let spend = tx(2)
            .spend(&fund, 0)
            .out(3_000_000, Some(payee.clone()), to)
            .out(1_998_000, Some(change.clone()), MY_CHANGE);
        let rows = [fund, spend];
        let mut labels = LabelIndex::default();
        labels.insert(LabelType::Tx, rows[0].txid.clone(), "#kyc".into());
        let r = source_report(&rows, &labels);
        let c = coin(&r.coins, &rows[1].at(1));
        let g = graph_of(&rows);
        seen.push((
            g.group(&input) == g.group(&change),
            c.level,
            c.notes.clone(),
            group_coins(&r, &rows[1].at(1)),
            c.kyc_linked,
        ));
        if to.is_some() {
            let arrived = coin(&r.coins, &rows[1].at(0));
            assert_eq!(
                (arrived.level, &arrived.notes),
                (None, &Vec::new()),
                "the coin in your other wallet has no notes"
            );
            assert_eq!(
                group_coins(&r, &rows[1].at(0)),
                [rows[1].at(0)],
                "the coin in your other wallet is not linked to the change"
            );
            assert!(
                g.group(&payee) != g.group(&change) && g.group(&payee) != g.group(&input),
                "the arrived address is in another group"
            );
        }
    }
    assert_eq!(seen[0], seen[1], "same link and notes as a payment");
    assert!(seen[1].0, "the change is linked to the spent input");
    assert_eq!(seen[1].1, Some(Level::Caution));
    assert!(seen[1].2.iter().any(|n| matches!(
        n.kind,
        FindingKind::ChangeIdentifiable { ref reasons }
            if reasons == &vec![ChangeReason::RoundPayment]
    )));
    assert!(
        seen[1]
            .2
            .iter()
            .any(|n| matches!(n.kind, FindingKind::KycLink { kyc_coins: 1, .. }))
    );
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
    let r = source_report(&rows, &LabelIndex::default());
    let mixed = coin(&r.coins, &rows[2].at(0));
    assert_eq!(
        (mixed.level, group_coins(&r, &rows[2].at(0))),
        (Some(Level::Note), vec![rows[2].at(0)]),
        "mixed: a note, linked with nothing"
    );
    assert!(matches!(
        note_kinds(coin(&r.coins, &rows[4].at(4)))[..],
        [FindingKind::ToxicChange { .. }]
    ));
}

#[test]
fn a_five_party_join_with_distinct_input_values_links_its_toxic_change() {
    let a: Vec<String> = (1..=9).map(|n| addr('w', n)).collect();
    // One coin of yours and four of others, all different values; five 500,000 outputs (one
    // yours) and four distinct changes (one yours).
    let fund = funding(1, 1_200_000, &a[0]);
    let mut join = tx(2).spend(&fund, 0);
    for value in [830_000, 2_410_000, 655_000, 910_000] {
        join = join.foreign(Some(value));
    }
    join = join.out(500_000, Some(a[1].clone()), MINE);
    for k in 0..4 {
        join = join.out(500_000, Some(addr('w', 0xb0 + k)), EXT);
    }
    join = join
        .out(699_000, Some(a[2].clone()), MY_CHANGE)
        .out(330_500, Some(addr('w', 0xb4)), EXT)
        .out(1_910_700, Some(addr('w', 0xb5)), EXT)
        .out(155_300, Some(addr('w', 0xb6)), EXT);
    let rows = [fund, join];
    let g = graph_of(&rows);
    assert_eq!(
        g.group(&a[0]),
        g.group(&a[2]),
        "the toxic change stays linked to the coin you put in"
    );
    let path = g
        .path(g.node(&a[0]).unwrap(), g.node(&a[2]).unwrap())
        .expect("a path between input and toxic change");
    assert_eq!(path[0].kind, LinkKind::ToxicChange);
    assert_ne!(
        g.group(&a[0]),
        g.group(&a[1]),
        "the mixed output is linked to nothing"
    );
}

#[test]
fn an_own_split_links_its_inputs_as_spent_together_not_as_a_coinjoin() {
    let a: Vec<String> = (1..=7).map(|n| addr('w', n)).collect();
    let (f1, f2, f3) = (
        funding(1, 1_000_000, &a[0]),
        funding(2, 1_000_000, &a[1]),
        funding(3, 1_000_000, &a[2]),
    );
    let split = tx(4)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .spend(&f3, 0)
        .out(900_000, Some(a[3].clone()), MINE)
        .out(900_000, Some(a[4].clone()), MINE)
        .out(900_000, Some(a[5].clone()), MINE)
        .out(299_000, Some(a[6].clone()), MY_CHANGE);
    let rows = [f1, f2, f3, split];
    let g = graph_of(&rows);
    let path = g
        .path(g.node(&a[0]).unwrap(), g.node(&a[1]).unwrap())
        .expect("inputs of one spend are linked");
    assert_eq!(path[0].kind, LinkKind::SpentTogether);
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

#[test]
fn a_peel_chain_passes_through_a_move_to_your_own_wallet() {
    let fund = funding(1, 100_000, &addr('w', 1));
    let pay = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xa0)), EXT)
        .out(69_000, Some(addr('w', 2)), MY_CHANGE);
    let moved = tx(3)
        .spend(&pay, 1)
        .out(40_000, Some(addr('w', 0xaa)), Some((W2, 0)))
        .out(28_000, Some(addr('w', 3)), MY_CHANGE);
    let pay_again = tx(4)
        .spend(&moved, 1)
        .out(20_000, Some(addr('w', 0xa1)), EXT)
        .out(7_000, Some(addr('w', 4)), MY_CHANGE);
    let rows = [fund, pay, moved, pay_again];
    let g = graph_of(&rows);
    assert_eq!(
        g.peel_chain(&rows[2].txid, 1),
        2,
        "the internal move is a payment"
    );
    assert_eq!(g.peel_chain(&rows[3].txid, 1), 3);
    let r = report(&rows, &LabelIndex::default());
    let change = coin(&r, &rows[3].at(1));
    assert!(
        note_kinds(change).contains(&&FindingKind::PeelChain {
            length: 3,
            whole_fee_rates: false
        }),
        "{change:?}"
    );
    assert_eq!(
        g.group(&addr('w', 2)),
        g.group(&addr('w', 4)),
        "every change of the chain is one group"
    );
    assert_ne!(
        g.group(&addr('w', 0xaa)),
        g.group(&addr('w', 3)),
        "the coin in your other wallet stays unlinked"
    );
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
            kind: FindingKind::KycLink {
                kyc_coins: 2,
                sources: vec![]
            },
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
                kind: FindingKind::KycLink {
                    kyc_coins: 1,
                    sources: vec![]
                },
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
        kind: FindingKind::KycLink {
            kyc_coins: 1,
            sources: vec![]
        },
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
        kind: FindingKind::KycLink {
            kyc_coins: 1,
            sources: vec![]
        },
        level: Level::Caution,
    }));
    assert_eq!(coin(&r, &pending.at(1)).origin, Origin::Unknown);
}

#[test]
fn plain_and_named_tags_both_mark_a_deposit() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    for (n, tag, names) in [
        (1u8, "#kyc", Vec::new()),
        (
            3,
            "Bitstamp #KYC:Exchange-A",
            vec!["exchange-a".to_string()],
        ),
    ] {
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
                kind: FindingKind::KycLink {
                    kyc_coins: 2,
                    sources: names.clone(),
                },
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
        kind: FindingKind::KycLink {
            kyc_coins: 1,
            sources: vec![]
        },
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
    let r = source_report(&rows, &labels);
    assert_eq!(r.coins.len(), 4);
    let link = |kyc_coins| FindingKind::KycLink {
        kyc_coins,
        sources: vec![],
    };
    let swept = coin(&r.coins, &rows[2].at(0));
    assert_eq!((swept.origin, swept.kyc_linked), (Origin::Unknown, true));
    assert!(swept.notes.contains(&coins::CoinNote {
        kind: link(1),
        level: Level::Caution
    }));
    assert_eq!(
        group_coins(&r, &rows[2].at(0)),
        [rows[2].at(0), rows[3].at(0)]
    );
    let non = coin(&r.coins, &rows[3].at(0));
    assert_eq!(non.origin, Origin::NonKyc);
    assert!(non.notes.contains(&coins::CoinNote {
        kind: link(1),
        level: Level::Exposed
    }));
    assert_eq!(non.level, Some(Level::Exposed));
    assert_eq!(
        group_coins(&r, &rows[3].at(0)),
        [rows[2].at(0), rows[3].at(0)]
    );
    let kyc = coin(&r.coins, &rows[4].at(0));
    assert_eq!((kyc.origin, kyc.kyc_linked), (Origin::Kyc, true));
    assert!(
        kyc.notes.is_empty(),
        "a KYC coin isn't told it is linked to itself"
    );
    let free = coin(&r.coins, &rows[5].at(0));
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
            kind: FindingKind::KycMerge {
                kyc: 1,
                non_kyc: 1,
                sources: vec![]
            },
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

/// Wallet `W`'s default origin is KYC, without a source name.
fn kyc_default() -> HashMap<String, WalletDefault> {
    [(
        W.to_string(),
        WalletDefault {
            origin: Origin::Kyc,
            source: None,
        },
    )]
    .into_iter()
    .collect()
}

/// Wallet `W`'s default origin is KYC, naming `source`.
fn kyc_default_with(source: &str) -> HashMap<String, WalletDefault> {
    [(
        W.to_string(),
        WalletDefault {
            origin: Origin::Kyc,
            source: Some(source.to_string()),
        },
    )]
    .into_iter()
    .collect()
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
    let none = HistoryIndex::default().with_wallet_origins(
        [(
            W.to_string(),
            WalletDefault {
                origin: Origin::Unknown,
                source: None,
            },
        )]
        .into_iter()
        .collect(),
    );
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
    assert!(!note_kinds(kyc).contains(&&FindingKind::KycLink {
        kyc_coins: 1,
        sources: vec![]
    }));
    let non = coin(&r, &rows[1].at(0));
    assert_eq!((non.origin, non.origin_default), (Origin::NonKyc, false));
    assert!(non.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink {
            kyc_coins: 1,
            sources: vec![]
        },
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
            .filter(|f| {
                f.kind
                    == FindingKind::KycMerge {
                        kyc: 1,
                        non_kyc: 1,
                        sources: vec![],
                    }
            })
            .count()
    };
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    assert_eq!(merges(&ix), 0, "the first coin's origin is unknown");
    assert_eq!(merges(&ix.with_wallet_origins(kyc_default())), 1);
}

// D67 §1, §6: history::wallet_origins carries a KYC wallet default's source name (valid and
// lower-cased); a bad stored name reads as not named, and a non-KYC default carries none.
#[test]
fn wallet_origins_carries_the_named_source_and_drops_bad_stored_names() {
    let descriptor = crate::testing::fake_electrum::segwit_descriptor();
    let mut cfg = config();
    cfg.wallets = vec![crate::wallet::config::Wallet {
        name: "Exchange".into(),
        descriptor,
        origin: Some(Origin::Kyc),
        origin_source: Some("Exchange-A".into()),
        source: None,
        chain: None,
    }];
    let id = cfg.wallets[0].id().unwrap();
    let defaults = history::wallet_origins_for_tests(&cfg);
    assert_eq!(
        defaults.get(&id),
        Some(&WalletDefault {
            origin: Origin::Kyc,
            source: Some("exchange-a".into())
        })
    );
    cfg.wallets[0].origin_source = Some("bad!".into());
    assert_eq!(
        history::wallet_origins_for_tests(&cfg).get(&id),
        Some(&WalletDefault {
            origin: Origin::Kyc,
            source: None
        }),
        "a bad stored name reads as Source not named"
    );
    cfg.wallets[0].origin = Some(Origin::NonKyc);
    cfg.wallets[0].origin_source = Some("exchange-a".into());
    assert_eq!(
        history::wallet_origins_for_tests(&cfg).get(&id),
        Some(&WalletDefault {
            origin: Origin::NonKyc,
            source: None
        })
    );
}

// ---------- KYC sources of each coin (D67 §3) ----------

// D67 §1, §6: a named wallet default links its coins to that source, as the unnamed source
// did; a label tag on a coin still wins over it (non-KYC, or another named source).
#[test]
fn a_named_wallet_default_links_its_source_and_tags_still_win() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let untagged = funding(1, 50_000, &a1);
    let cash = funding(2, 40_000, &a2);
    let other = funding(3, 30_000, &a3);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, cash.at(0), "meetup #nokyc".into());
    labels.insert(LabelType::Output, other.at(0), "Kiosk #kyc:other".into());
    let rows = [untagged, cash, other];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default())
        .with_wallet_origins(kyc_default_with("exchange-a"));
    let r = super::report(&txs, &ix, &settings());
    assert_eq!(
        report_source_names(&r),
        [Some("exchange-a".to_string()), Some("other".to_string())],
        "the wallet's source and the tag's own; no unnamed source"
    );
    let from_wallet = coin(&r.coins, &rows[0].at(0));
    assert_eq!(
        (
            from_wallet.origin,
            from_wallet.origin_default,
            from_wallet.kyc_linked
        ),
        (Origin::Kyc, true, true)
    );
    assert_eq!(names_of(&r, from_wallet), [Some("exchange-a".to_string())]);
    // A #nokyc tag on a coin of that wallet wins: non-KYC, not linked to the default's source.
    let cash_coin = coin(&r.coins, &rows[1].at(0));
    assert_eq!(
        (
            cash_coin.origin,
            cash_coin.origin_default,
            cash_coin.kyc_linked
        ),
        (Origin::NonKyc, false, false)
    );
    assert!(cash_coin.sources.is_empty());
    // A #kyc:other tag wins too: linked to other, not to the wallet's exchange-a.
    let other_coin = coin(&r.coins, &rows[2].at(0));
    assert_eq!(
        (
            other_coin.origin,
            other_coin.origin_default,
            other_coin.kyc_linked
        ),
        (Origin::Kyc, false, true)
    );
    assert_eq!(names_of(&r, other_coin), [Some("other".to_string())]);
    let graph = graph::build(&txs, &ix, &settings());
    let reason = sources::reasons(&txs, &graph, &ix, (txs[0].txid, 0)).unwrap();
    assert_eq!(reason.sources[0].source, Some("exchange-a".to_string()));
    assert_eq!(reason.sources[0].how, Knows::WalletDefault);
    assert_eq!(reason.sources[0].nearest, rows[0].at(0));
    let info = r
        .sources
        .iter()
        .find(|s| s.source == Some("exchange-a".into()))
        .unwrap();
    assert_eq!(
        (info.first_time, info.last_time),
        (None, None),
        "a source known only through a wallet default has no dates"
    );
    // The one-transaction index fallback carries the same source name.
    let fallback = HistoryIndex::default().with_wallet_origins(kyc_default_with("exchange-a"));
    assert_eq!(
        fallback.coin_sources("aa", 0, Some(W)),
        [KnownSource {
            source: Some("exchange-a".into()),
            how: Knows::WalletDefault,
        }]
    );
}

#[test]
fn a_group_links_one_or_two_sources_to_every_coin_in_it() {
    let a1 = addr('w', 1);
    let a2 = addr('w', 2);
    // Two coins at one address are in one group. One names a source; the other adds a second.
    let f1 = funding(1, 50_000, &a1);
    let f2 = funding(2, 40_000, &a1);
    let (f1_ref, f2_ref) = (f1.at(0), f2.at(0));
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Output,
        f1_ref.clone(),
        "Exchange #kyc:Alpha".into(),
    );
    let rows = [f1, f2];
    let r = source_report(&rows, &labels);
    assert_eq!(report_source_names(&r), [Some("alpha".to_string())]);
    for coin_ref in [&f1_ref, &f2_ref] {
        let c = coin(&r.coins, coin_ref);
        assert!(c.kyc_linked);
        assert_eq!(names_of(&r, c), [Some("alpha".to_string())]);
    }
    // A second named source on the other coin links both sources to the group's coins.
    labels.insert(LabelType::Output, f2_ref.clone(), "#kyc:Beta".into());
    let r = source_report(&rows, &labels);
    assert_eq!(
        report_source_names(&r),
        [Some("alpha".to_string()), Some("beta".to_string())]
    );
    for coin_ref in [rows[0].at(0), rows[1].at(0)] {
        let c = coin(&r.coins, &coin_ref);
        assert_eq!(c.sources, [0, 1]);
        assert_eq!(
            names_of(&r, c),
            [Some("alpha".to_string()), Some("beta".to_string())]
        );
    }
    // A plain #kyc beside a named tag adds nothing.
    let f3 = funding(3, 30_000, &a2);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, f3.at(0), "#kyc:alpha #kyc".into());
    let r = source_report(&[f3], &labels);
    assert_eq!(names_of(&r, &r.coins[0]), [Some("alpha".to_string())]);
}

#[test]
fn a_spent_known_coin_links_its_group_and_explains_the_path() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let spend = tx(2)
        .spend(&fund, 0)
        .out(20_000, Some(addr('w', 0xaa)), EXT)
        .out(29_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Tx,
        fund.txid.clone(),
        "Exchange #kyc:exchange-a".into(),
    );
    let rows = [fund, spend];
    let r = source_report(&rows, &labels);
    assert_eq!(r.coins.len(), 1, "only the change is unspent");
    let change = &r.coins[0];
    assert!(change.kyc_linked);
    assert_eq!(names_of(&r, change), [Some("exchange-a".to_string())]);
    let reason = reasons_of(&rows, &labels, &rows[1].at(1));
    assert_eq!(reason.sources.len(), 1);
    let entry = &reason.sources[0];
    assert_eq!(entry.source, Some("exchange-a".to_string()));
    assert_eq!(entry.nearest, rows[0].at(0), "the spent coin it came from");
    assert_eq!(entry.how, Knows::PaidYou);
    assert_eq!(
        entry.links,
        [LinkStep {
            kind: LinkKind::Change,
            txid: Some(rows[1].txid.clone()),
        }]
    );
}

#[test]
fn a_named_source_and_an_unnamed_one_are_both_linked() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let named = funding(1, 50_000, &a1);
    let plain = funding(2, 40_000, &a1);
    let alone = funding(3, 30_000, &a2);
    let (named_ref, plain_ref, alone_ref) = (named.at(0), plain.at(0), alone.at(0));
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Output,
        named_ref.clone(),
        "#kyc:exchange-a".into(),
    );
    labels.insert(LabelType::Output, plain_ref.clone(), "Savings #kyc".into());
    labels.insert(LabelType::Output, alone_ref.clone(), "Cash #kyc:".into());
    let rows = [named, plain, alone];
    let r = source_report(&rows, &labels);
    assert_eq!(
        report_source_names(&r),
        [Some("exchange-a".to_string()), None]
    );
    for outpoint in [&named_ref, &plain_ref] {
        let c = coin(&r.coins, outpoint);
        assert!(c.kyc_linked);
        assert_eq!(names_of(&r, c), [Some("exchange-a".to_string()), None]);
    }
    // An invalid name counts as plain KYC: no named source, just the unnamed one.
    let c = coin(&r.coins, &alone_ref);
    assert_eq!(names_of(&r, c), [None]);
    // Opening the plain coin: the named source reaches it through the shared address; the
    // unnamed source directly paid it.
    let reason = reasons_of(&rows, &labels, &plain_ref);
    assert_eq!(reason.sources.len(), 2);
    assert_eq!(reason.sources[0].source, Some("exchange-a".to_string()));
    assert_eq!(reason.sources[0].nearest, named_ref);
    assert_eq!(reason.sources[0].how, Knows::PaidYou);
    assert_eq!(
        reason.sources[0].links,
        [LinkStep {
            kind: LinkKind::SameAddress,
            txid: None,
        }]
    );
    assert_eq!(reason.sources[1].source, None);
    assert_eq!(reason.sources[1].nearest, plain_ref);
    assert_eq!(reason.sources[1].how, Knows::PaidYou);
    assert!(reason.sources[1].links.is_empty());
}

#[test]
fn a_two_output_deposits_change_follows_its_own_label_and_agrees_with_its_group() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let deposit = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let change_ref = deposit.at(1);
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Tx,
        deposit.txid.clone(),
        "#kyc:exchange-a".into(),
    );
    labels.insert(LabelType::Output, change_ref.clone(), "cash #nokyc".into());
    let rows = [fund, deposit];
    let r = source_report(&rows, &labels);
    let change = coin(&r.coins, &change_ref);
    assert_eq!(change.origin, Origin::NonKyc);
    assert!(change.kyc_linked, "its group holds the spent deposit input");
    assert_eq!(names_of(&r, change), [Some("exchange-a".to_string())]);
    assert!(
        change.notes.contains(&coins::CoinNote {
            kind: FindingKind::KycLink {
                kyc_coins: 1,
                sources: vec!["exchange-a".into()],
            },
            level: Level::Exposed,
        }),
        "{change:?}"
    );
    let group = r
        .groups
        .iter()
        .find(|g| g.coins.iter().any(|c| c == &change_ref))
        .unwrap();
    assert_eq!((group.kyc, group.kyc_spent_only), (true, true));
    let reason = reasons_of(&rows, &labels, &change_ref);
    assert_eq!(reason.sources[0].source, Some("exchange-a".to_string()));
    assert_eq!(reason.sources[0].how, Knows::Deposit);
    assert_eq!(reason.sources[0].nearest, rows[0].at(0));
}

#[test]
fn a_coin_without_an_address_carries_its_own_sources() {
    let untagged = tx(1).foreign(Some(9_000)).out(8_000, None, MINE);
    let tagged = tx(2).foreign(Some(9_000)).out(8_000, None, MINE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, tagged.txid.clone(), "#kyc:exchange-a".into());
    let rows = [untagged, tagged];
    let r = source_report(&rows, &labels);
    assert_eq!(report_source_names(&r), [Some("exchange-a".to_string())]);
    let tagged_coin = coin(&r.coins, &rows[1].at(0));
    assert!(tagged_coin.kyc_linked);
    assert_eq!(names_of(&r, tagged_coin), [Some("exchange-a".to_string())]);
    let untagged_coin = coin(&r.coins, &rows[0].at(0));
    assert!(!untagged_coin.kyc_linked);
    assert!(untagged_coin.sources.is_empty());
    let reason = reasons_of(&rows, &labels, &rows[1].at(0));
    assert_eq!(reason.sources.len(), 1);
    assert_eq!(reason.sources[0].source, Some("exchange-a".to_string()));
    assert_eq!(reason.sources[0].nearest, rows[1].at(0));
    assert_eq!(reason.sources[0].how, Knows::PaidYou);
    assert!(reason.sources[0].links.is_empty());
}

#[test]
fn a_mixed_coinjoin_output_is_linked_to_nothing() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let fund = funding(1, 60_000, &a1);
    // A generic coinjoin: one coin of yours and three of others, four × 40,000 out (one
    // yours), your unmixed change and someone else's.
    let mut join = tx(2).spend(&fund, 0);
    for _ in 0..3 {
        join = join.foreign(Some(50_000));
    }
    join = join.out(40_000, Some(a2.clone()), MINE);
    for n in 0..3 {
        join = join.out(40_000, Some(addr('w', 0xb0 + n)), EXT);
    }
    join = join
        .out(19_000, Some(a3.clone()), MY_CHANGE)
        .out(9_000, Some(addr('w', 0xbf)), EXT);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, fund.at(0), "#kyc:exchange-a".into());
    let rows = [fund, join];
    let r = source_report(&rows, &labels);
    let mixed = coin(&r.coins, &rows[1].at(0));
    assert!(!mixed.kyc_linked);
    assert!(mixed.sources.is_empty(), "a mixed output links to nothing");
    let toxic = coin(&r.coins, &rows[1].at(4));
    assert!(toxic.kyc_linked);
    assert_eq!(names_of(&r, toxic), [Some("exchange-a".to_string())]);
}

#[test]
fn a_deposit_and_its_change_carry_their_sources_and_how_they_know() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    let deposit = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Tx,
        deposit.txid.clone(),
        "Sold #kyc:exchange-a".into(),
    );
    let rows = [fund, deposit];
    let r = source_report(&rows, &labels);
    let change = coin(&r.coins, &rows[1].at(1));
    assert_eq!(names_of(&r, change), [Some("exchange-a".to_string())]);
    let change_reason = reasons_of(&rows, &labels, &rows[1].at(1));
    assert_eq!(change_reason.sources[0].nearest, rows[1].at(1));
    assert_eq!(change_reason.sources[0].how, Knows::DepositChange);
    let spent_reason = reasons_of(&rows, &labels, &rows[0].at(0));
    assert_eq!(spent_reason.sources[0].nearest, rows[0].at(0));
    assert_eq!(spent_reason.sources[0].how, Knows::Deposit);
    // A wallet's default origin is an unnamed source, and its reason says so.
    let alone = funding(3, 10_000, &a1);
    let alone_rows = [alone];
    let txs = history(&alone_rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default())
        .with_wallet_origins(kyc_default());
    let r = super::report(&txs, &ix, &settings());
    assert_eq!(report_source_names(&r), [None]);
    assert!(r.coins[0].kyc_linked);
    let graph = graph::build(&txs, &ix, &settings());
    let reason = sources::reasons(&txs, &graph, &ix, (txs[0].txid, 0)).unwrap();
    assert_eq!(reason.sources[0].source, None);
    assert_eq!(reason.sources[0].how, Knows::WalletDefault);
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
    let r = source_report(&rows, &labels);
    // The tiny coin is dust (its own value is known); nothing else is said.
    assert!(matches!(
        note_kinds(coin(&r.coins, &rows[0].at(1)))[..],
        [FindingKind::Dust { value: 500 }]
    ));
    let lost = coin(&r.coins, &rows[1].at(0));
    assert_eq!(
        lost.origin,
        Origin::Kyc,
        "the tx's tag still names its origin"
    );
    assert!(
        lost.notes.is_empty()
            && lost.kyc_linked
            && group_coins(&r, &rows[1].at(0)) == [rows[1].at(0)],
        "its own tag links it to a source; with no address it is a group of its own"
    );
    assert_eq!(
        lost.sources,
        [0],
        "its unnamed source is the report's first"
    );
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
fn a_coin_serializes_with_its_notes_level_and_origin() {
    let c = CoinPrivacy {
        txid: "ab".repeat(32),
        vout: 1,
        level: Some(Level::Exposed),
        notes: vec![
            coins::CoinNote {
                kind: FindingKind::KycLink {
                    kyc_coins: 2,
                    sources: vec![],
                },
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
        origin: Origin::NonKyc,
        origin_default: true,
        origin_from: None,
        kyc_linked: true,
        sources: vec![0],
        key_visible: Some(KeyVisible::Taproot),
    };
    assert_eq!(
        serde_json::to_value(&c).unwrap(),
        json!({"txid": "ab".repeat(32), "vout": 1, "level": "exposed",
               "notes": [{"kind": "kyc_link", "kyc_coins": 2, "level": "exposed"},
                         {"kind": "peel_chain", "length": 4, "whole_fee_rates": false,
                          "level": "caution"}],
               "origin": "non_kyc", "origin_default": true, "kyc_linked": true,
               "sources": [0], "key_visible": "taproot"})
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
    let merge = FindingKind::KycMerge {
        kyc: 1,
        non_kyc: 2,
        sources: vec![],
    };
    assert_eq!(
        serde_json::to_value(&merge).unwrap(),
        json!({"kind": "kyc_merge", "kyc": 1, "non_kyc": 2})
    );
    let quiet = CoinPrivacy {
        level: None,
        notes: vec![],
        origin: Origin::Unknown,
        kyc_linked: false,
        sources: vec![],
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
    labels::store::save(
        &mut conn,
        LabelType::Tx,
        &id(1),
        "Exchange #kyc:exchange-a",
        None,
    )
    .unwrap();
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
    let r = super::report(&txs, &ix, &settings());
    assert_eq!(r.coins.len(), 2, "the change and the pending coin");
    let change_ref = format!("{}:1", id(3));
    let pending_ref = format!("{}:0", id(9));
    let change = coin(&r.coins, &change_ref);
    assert_eq!(
        note_kinds(change),
        [
            &FindingKind::ChangeIdentifiable {
                reasons: vec![ChangeReason::RoundPayment, ChangeReason::UnnecessaryInput]
            },
            &FindingKind::KycLink {
                kyc_coins: 1,
                sources: vec!["exchange-a".into()]
            }
        ]
    );
    assert_eq!(
        group_coins(&r, &change_ref),
        [change_ref, pending_ref],
        "linked through receive 1"
    );
    let incoming = coin(&r.coins, &format!("{}:0", id(9)));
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
        == FindingKind::KycMerge {
            kyc: 1,
            non_kyc: 1,
            sources: vec!["exchange-a".into()]
        }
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
    labels::store::save(&mut conn, LabelType::Tx, &id(2), "#kyc:exchange-a", None).unwrap();
    labels::store::save(
        &mut conn,
        LabelType::Output,
        &format!("{}:0", id(1)),
        "#nokyc",
        None,
    )
    .unwrap();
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
    assert_eq!(
        full.deposit_sources(&id(2)),
        [Some("exchange-a".to_string())]
    );
    assert_eq!(
        full.coin_sources(&id(1), 0, Some(W)),
        [sources::KnownSource {
            source: Some("exchange-a".to_string()),
            how: Knows::Deposit,
        }]
    );

    // 2. The detail's one-tx index: the coin tx 3 spends is the deposit's change.
    let detail = crate::wallet::transactions::detail(&conn, &[W.to_string()], &id(3))
        .unwrap()
        .unwrap();
    let view = TxView::new(&detail.inputs, &detail.outputs);
    let one = history::index(&conn, &view, &[], &cfg, &labels, &fundings).unwrap();
    assert_eq!(one.origin(&id(2), 2, Some(W)), Origin::Unknown);
    // The detail of the deposit itself sees its named tag and the non-KYC coin it spent.
    let detail2 = crate::wallet::transactions::detail(&conn, &[W.to_string()], &id(2))
        .unwrap()
        .unwrap();
    let view2 = TxView::new(&detail2.inputs, &detail2.outputs);
    let deposit_txid = id(2);
    let view2 = view2.with_txid(&deposit_txid);
    let one2 = history::index(&conn, &view2, &[], &cfg, &labels, &fundings).unwrap();
    let found = analyze(&view2, &one2, &settings());
    assert!(
        found.contains(&Finding {
            kind: FindingKind::NonKycDeposit {
                sources: vec!["exchange-a".into()],
                non_kyc: 1,
            },
            level: Level::Exposed,
            outputs: vec![],
            inputs: vec![0],
        }),
        "{found:?}"
    );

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

// D67 §1, §6: the detail's one-transaction index carries a wallet default's named source
// into its direct sources, so a spend with a labelled coin finds both sources.
#[test]
fn the_detail_index_names_a_wallet_default_source() {
    use crate::labels;
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;

    let mut cfg = config();
    cfg.wallets = vec![crate::wallet::config::Wallet {
        name: "Exchange".into(),
        descriptor: crate::testing::fake_electrum::segwit_descriptor(),
        origin: Some(Origin::Kyc),
        origin_source: Some("exchange-a".into()),
        source: None,
        chain: None,
    }];
    let wid = cfg.wallets[0].id().unwrap();
    let path = TempPath::db("privacy_detail_wallet_default_source");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    let (a1, a2, theirs) = (addr('w', 1), addr('w', 2), addr('w', 0xaa));
    let owned = |address: &str| OwnedAddress {
        address: address.to_string(),
        wallet_id: wid.clone(),
        chain: 0,
        index: 0,
    };
    store::record_addresses(&mut conn, &[owned(&a1), owned(&a2)]).unwrap();
    let id = |n: u8| format!("{n:02x}").repeat(32);
    let out = |vout: i64, value: i64, address: &str| OutputRow {
        vout,
        value,
        address: Some(address.to_string()),
    };
    let input = |prev: String, vin: i64, value: i64, address: &str| InputRow {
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
    // 1: an untagged receive (the wallet's default, exchange-a). 2: a #kyc:exchange-b receive.
    // 3: spends both.
    for rec in [
        record(
            1,
            vec![input(id(0xe1), 0, 51_000, &theirs)],
            vec![out(0, 50_000, &a1)],
        ),
        record(
            2,
            vec![input(id(0xe2), 0, 41_000, &theirs)],
            vec![out(0, 40_000, &a2)],
        ),
        record(
            3,
            vec![input(id(1), 0, 50_000, &a1), input(id(2), 1, 40_000, &a2)],
            vec![out(0, 89_000, &theirs)],
        ),
    ] {
        store::insert_tx_atomic(&mut conn, &rec).unwrap();
    }
    labels::store::save(&mut conn, LabelType::Tx, &id(2), "#kyc:exchange-b", None).unwrap();
    let labels = labels::store::index(&conn).unwrap();
    let detail = crate::wallet::transactions::detail(&conn, std::slice::from_ref(&wid), &id(3))
        .unwrap()
        .unwrap();
    let view = TxView::new(&detail.inputs, &detail.outputs);
    let one = history::index(&conn, &view, &[], &cfg, &labels, &Default::default()).unwrap();
    assert_eq!(
        one.coin_sources(&id(1), 0, Some(&wid)),
        [KnownSource {
            source: Some("exchange-a".into()),
            how: Knows::WalletDefault,
        }]
    );
    let found = analyze(&view, &one, &settings());
    assert!(
        found.iter().any(|f| f.kind
            == FindingKind::SourcesTogether {
                sources: vec!["exchange-a".into(), "exchange-b".into()],
            }),
        "{found:?}"
    );
}

// ---------- KYC source names in the findings (D67 §5) ----------

#[test]
fn two_named_sources_spent_together_and_a_named_deposit_from_the_history() {
    let (a1, a2, a3, a4, a5) = (
        addr('w', 1),
        addr('w', 2),
        addr('w', 3),
        addr('w', 4),
        addr('w', 5),
    );
    // Two withdrawals, each named to a different source, spent together.
    let f1 = funding(1, 50_000, &a1);
    let f2 = funding(2, 40_000, &a2);
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(a3.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, f1.txid.clone(), "#kyc:alpha".into());
    labels.insert(LabelType::Tx, f2.txid.clone(), "#kyc:beta".into());
    let rows = [f1, f2, spend];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let found = analyze(&txs[2].view, &ix, &settings());
    assert!(
        found.contains(&Finding {
            kind: FindingKind::SourcesTogether {
                sources: vec!["alpha".into(), "beta".into()],
            },
            level: Level::Caution,
            outputs: vec![],
            inputs: vec![0, 1],
        }),
        "{found:?}"
    );
    // The change's group holds both spent coins: its KycLink names both sources.
    let r = coins::analyze(&txs, &ix, &settings());
    let change = coin(&r, &rows[2].at(1));
    assert!(change.notes.contains(&coins::CoinNote {
        kind: FindingKind::KycLink {
            kyc_coins: 2,
            sources: vec!["alpha".into(), "beta".into()],
        },
        level: Level::Caution,
    }));

    // The same source on both coins, or an unnamed one beside a named one: no SourcesTogether.
    for (tag1, tag2) in [("#kyc:alpha", "#kyc:alpha"), ("#kyc:alpha", "#kyc")] {
        let f1 = funding(1, 50_000, &a1);
        let f2 = funding(2, 40_000, &a2);
        let spend = tx(3)
            .spend(&f1, 0)
            .spend(&f2, 0)
            .out(80_000, Some(addr('w', 0xaa)), EXT)
            .out(9_000, Some(a3.clone()), MY_CHANGE);
        let mut labels = LabelIndex::default();
        labels.insert(LabelType::Tx, f1.txid.clone(), tag1.into());
        labels.insert(LabelType::Tx, f2.txid.clone(), tag2.into());
        let rows = [f1, f2, spend];
        let txs = history(&rows);
        let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
        assert!(
            analyze(&txs[2].view, &ix, &settings())
                .iter()
                .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. })),
            "{tag1} + {tag2}"
        );
    }

    // A named deposit spending a coin marked non-KYC: Exposed, naming the source.
    let f3 = funding(4, 60_000, &a4);
    let deposit = tx(5)
        .spend(&f3, 0)
        .out(30_000, Some(addr('w', 0xab)), EXT)
        .out(29_000, Some(a5.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, f3.at(0), "#nokyc".into());
    labels.insert(
        LabelType::Tx,
        deposit.txid.clone(),
        "Sold #kyc:exchange-a".into(),
    );
    let rows = [f3, deposit];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let found = analyze(&txs[1].view, &ix, &settings());
    assert!(
        found.contains(&Finding {
            kind: FindingKind::NonKycDeposit {
                sources: vec!["exchange-a".into()],
                non_kyc: 1,
            },
            level: Level::Exposed,
            outputs: vec![],
            inputs: vec![0],
        }),
        "{found:?}"
    );
}

#[test]
fn a_deposit_to_one_source_is_not_two_sources_together() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let run = |tag1: &str, tag2: &str, deposit_tag: &str| -> Vec<Finding> {
        let f1 = funding(1, 50_000, &a1);
        let f2 = funding(2, 40_000, &a2);
        let deposit = tx(3)
            .spend(&f1, 0)
            .spend(&f2, 0)
            .out(80_000, Some(addr('w', 0xaa)), EXT)
            .out(9_000, Some(a3.clone()), MY_CHANGE);
        let mut labels = LabelIndex::default();
        labels.insert(LabelType::Tx, f1.txid.clone(), tag1.into());
        labels.insert(LabelType::Tx, f2.txid.clone(), tag2.into());
        labels.insert(LabelType::Tx, deposit.txid.clone(), deposit_tag.into());
        let rows = [f1, f2, deposit];
        let txs = history(&rows);
        let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
        analyze(&txs[2].view, &ix, &settings())
    };
    for tag2 in ["#kyc", "#nokyc"] {
        let found = run("#kyc:alpha", tag2, "Sold #kyc:beta");
        assert!(
            found
                .iter()
                .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. })),
            "alpha coin + {tag2} coin deposited to beta: {found:?}"
        );
        if tag2 == "#nokyc" {
            assert!(
                found.iter().any(|f| f.kind
                    == FindingKind::KycMerge {
                        kyc: 1,
                        non_kyc: 1,
                        sources: vec!["alpha".into()],
                    }),
                "the deposit's beta is not named by kyc_merge: {found:?}"
            );
            assert!(
                found.iter().any(|f| f.kind
                    == FindingKind::NonKycDeposit {
                        sources: vec!["beta".into()],
                        non_kyc: 1,
                    }),
                "{found:?}"
            );
        } else {
            assert!(
                found
                    .iter()
                    .all(|f| !matches!(f.kind, FindingKind::NonKycDeposit { .. })),
                "{found:?}"
            );
        }
    }
    // Two sources that knew the inputs before the deposit still warn; the deposit's beta is not
    // one of them.
    let found = run("#kyc:alpha", "#kyc:gamma", "Sold #kyc:beta");
    assert!(
        found.contains(&Finding {
            kind: FindingKind::SourcesTogether {
                sources: vec!["alpha".into(), "gamma".into()],
            },
            level: Level::Caution,
            outputs: vec![],
            inputs: vec![0, 1],
        }),
        "{found:?}"
    );
    // Two coins of the same source deposited to beta stay silent.
    let found = run("#kyc:alpha", "#kyc:alpha", "Sold #kyc:beta");
    assert!(
        found
            .iter()
            .all(|f| !matches!(f.kind, FindingKind::SourcesTogether { .. })),
        "{found:?}"
    );
}

/// Many unspent coins at one reused address: the report grows with the coins, not with the
/// square of their count — 600 coins at one address must not be far larger than 300.
#[test]
fn the_report_stays_proportional_with_many_coins_at_one_address() {
    let json_len = |n: u32| {
        let rows: Vec<Rows> = (0..n)
            .map(|k| {
                let mut t = tx_n(k + 1)
                    .foreign(Some(60_000))
                    .out(50_000, Some(addr('w', 1)), MINE);
                t.ins[0].prev_txid = format!("{:064x}", k + 1_000_000);
                t
            })
            .collect();
        let txs = history(&rows);
        let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
        serde_json::to_vec(&super::report(&txs, &ix, &settings()))
            .unwrap()
            .len()
    };
    let small = json_len(300);
    let large = json_len(600);
    assert!(
        large <= small * 5 / 2,
        "600 coins at one address: {large} bytes against {small} for 300 (growth is not linear)"
    );
}
