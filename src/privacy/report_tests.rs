//! Unit tests for the Privacy tab's report (D41): why addresses are linked (each kind, with its
//! txid, and the path through the tree), the group letters (oldest coin first, pending last, a
//! deterministic tie-break, never by value), each advice rule firing and not firing, the order
//! of the advice, and the JSON shapes.

use super::advice::{self, Advice, AdviceKind, SourceGroups};
use super::coin_tests::{Rows, config, funding, history, tx, tx_n};
use super::coins::{CoinNote, CoinPrivacy};
use super::graph::{self, Link, LinkKind};
use super::groups::{
    self, CLOSE_IN_TIME_BLOCKS, CloseInTime, Group, LinkStep, MAX_CLOSE_IN_TIME_COMPARISONS,
    MAX_CLOSE_IN_TIME_PAIRS,
};
use super::tests::{EXT, MINE, MY_CHANGE, W, W2, Who, addr, settings};
use super::*;
use crate::labels::{LabelIndex, LabelType, Origin};
use crate::testing::large_fixtures::{Tier, fixture};
use crate::wallet::transactions::{InputView, OutputView};
use serde_json::json;
use std::collections::HashMap;

/// The report of `rows` with `labels`.
fn report_of(rows: &[Rows], labels: &LabelIndex) -> Report {
    let txs = history(rows);
    let ix = history::coins_index(&txs, labels, &config(), &Default::default());
    report(&txs, &ix, &settings())
}

/// The links the graph of `rows` kept, as `(address, address, kind, txid)` — owned, so they
/// outlive the views.
fn links_of(rows: &[Rows]) -> Vec<(String, String, LinkKind, String)> {
    let txs = history(rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    let g = graph::build(&txs, &ix, &settings());
    // Node → address, from the history's own addresses.
    let address_of = |node: usize| {
        txs.iter()
            .flat_map(|t| t.view.inputs.iter().chain(&t.view.outputs))
            .filter_map(|c| c.address)
            .find(|a| g.node(a) == Some(node))
            .unwrap()
            .to_string()
    };
    g.links()
        .iter()
        .map(|&(a, b, Link { kind, txid })| (address_of(a), address_of(b), kind, txid.to_string()))
        .collect()
}

fn step(kind: LinkKind, txid: &str) -> LinkStep {
    LinkStep {
        kind,
        txid: Some(txid.to_string()),
    }
}

fn same_address() -> LinkStep {
    LinkStep {
        kind: LinkKind::SameAddress,
        txid: None,
    }
}

// ---------- why two addresses are linked ----------

#[test]
fn each_link_kind_is_recorded_with_its_txid() {
    let a: Vec<String> = (1..=9).map(|n| addr('w', n)).collect();
    // Spent together: two coins to one payee.
    let (f1, f2) = (funding(1, 50_000, &a[0]), funding(2, 40_000, &a[1]));
    let together = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(89_000, Some(addr('w', 0xaa)), EXT);
    // Change: a round payment, the change identifiable.
    let f4 = funding(4, 50_000, &a[2]);
    let pay = tx(5)
        .spend(&f4, 0)
        .out(30_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a[3].clone()), MY_CHANGE);
    // A single-output spend into one coin of yours.
    let f6 = funding(6, 50_000, &a[4]);
    let sweep = tx(7).spend(&f6, 0).out(49_000, Some(a[5].clone()), MINE);
    // A generic coinjoin with your unmixed change.
    let f8 = funding(8, 60_000, &a[6]);
    let mut join = tx(9).spend(&f8, 0);
    for _ in 0..3 {
        join = join.foreign(Some(50_000));
    }
    join = join.out(40_000, Some(a[7].clone()), MINE);
    for n in 0..3 {
        join = join.out(40_000, Some(addr('w', 0xb0 + n)), EXT);
    }
    join = join
        .out(19_000, Some(a[8].clone()), MY_CHANGE)
        .out(9_000, Some(addr('w', 0xbf)), EXT);
    let rows = [f1, f2, together, f4, pay, f6, sweep, f8, join];
    let links = links_of(&rows);
    let want =
        |x: &str, y: &str, kind, t: &Rows| (x.to_string(), y.to_string(), kind, t.txid.clone());
    assert_eq!(
        links,
        [
            want(&a[0], &a[1], LinkKind::SpentTogether, &rows[2]),
            want(&a[2], &a[3], LinkKind::Change, &rows[4]),
            want(&a[4], &a[5], LinkKind::SingleOutput, &rows[6]),
            want(&a[6], &a[8], LinkKind::ToxicChange, &rows[8]),
        ],
        "one link per union, in history order; the mixed output is linked to nothing"
    );
}

#[test]
fn a_union_of_two_linked_addresses_keeps_no_second_link() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let (f3, f4) = (funding(3, 50_000, &a1), funding(4, 40_000, &a2));
    let first = tx(5)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(89_000, Some(addr('w', 0xaa)), EXT);
    let again = tx(6)
        .spend(&f3, 0)
        .spend(&f4, 0)
        .out(89_000, Some(addr('w', 0xaa)), EXT);
    let rows = [f1, f2, f3, f4, first, again];
    assert_eq!(links_of(&rows).len(), 1, "a spanning forest: n - 1 links");
}

#[test]
fn coins_at_one_address_are_linked_by_the_address_and_others_by_the_path() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    // Coins at a1 and a2 spent together: 80,000 (round) to a payee, 9,000 change to a3.
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(a3.clone()), MY_CHANGE);
    // Two more coins at a2 (reuse).
    let (f4, f5) = (funding(4, 7_000, &a2), funding(5, 6_000, &a2));
    let rows = [f1, f2, spend, f4, f5];
    let r = report_of(&rows, &LabelIndex::default());
    assert_eq!(r.groups.len(), 1);
    let g = &r.groups[0];
    // The walk starts at the oldest coin (the change, at a3), then a1 (no coin left), then a2.
    assert_eq!(g.coins, [rows[2].at(1), rows[3].at(0), rows[4].at(0)]);
    assert_eq!(
        g.links,
        [
            vec![
                step(LinkKind::Change, &rows[2].txid),
                step(LinkKind::SpentTogether, &rows[2].txid)
            ],
            vec![same_address()],
        ],
        "the change → a1 → a2, in order along the way; then the same address"
    );
}

// ---------- letters ----------

#[test]
fn letters_run_like_spreadsheet_columns() {
    let names: Vec<String> = [0, 1, 25, 26, 27, 51, 52, 701, 702]
        .into_iter()
        .map(groups::letter)
        .collect();
    assert_eq!(names, ["A", "B", "Z", "AA", "AB", "AZ", "BA", "ZZ", "AAA"]);
}

#[test]
fn groups_are_named_by_their_oldest_coin_pending_last_never_by_value() {
    let a: Vec<String> = (1..=6).map(|n| addr('w', n)).collect();
    // Block 1: a coin alone (the oldest of all, but not a group).
    let alone = funding(1, 1_000, &a[0]);
    // Block 2: one tx pays a2 (vout 0) and a3 (vout 1) — a tie broken by the outpoint.
    let both = tx(2)
        .foreign(Some(100_000))
        .out(1_000, Some(a[1].clone()), MINE)
        .out(2_000, Some(a[2].clone()), MINE);
    // Block 3: a4 gets a coin; block 5 a4 again, a2 again and a3 again (each a group of two).
    let four = funding(3, 9_000_000, &a[3]);
    let later = tx(5)
        .foreign(Some(10_000_000))
        .out(9_000_000, Some(a[3].clone()), MINE)
        .out(5_000, Some(a[1].clone()), MINE)
        .out(5_000_000, Some(a[2].clone()), MINE);
    // Pending: two coins at a5 — the newest group, whatever its value.
    let pending = tx(4)
        .foreign(Some(90_000_000))
        .out(40_000_000, Some(a[4].clone()), MINE)
        .out(40_000_000, Some(a[4].clone()), MINE)
        .pending();
    let rows = [alone, both, four, later, pending];
    let r = report_of(&rows, &LabelIndex::default());
    let named: Vec<(Option<&str>, &str)> = r
        .groups
        .iter()
        .map(|g| (g.letter.as_deref(), g.coins[0].as_str()))
        .collect();
    assert_eq!(
        named,
        [
            (Some("A"), rows[1].at(0).as_str()),
            (Some("B"), rows[1].at(1).as_str()),
            (Some("C"), rows[2].at(0).as_str()),
            (Some("D"), rows[4].at(0).as_str()),
            (None, rows[0].at(0).as_str()),
        ],
        "block 2 (vout 0 before vout 1), block 3, pending; then the coin alone"
    );
    assert_eq!(r.groups[3].links, [vec![same_address()]]);
    // Recomputed per load: the same history gives the same letters.
    assert_eq!(report_of(&rows, &LabelIndex::default()).groups, r.groups);
}

#[test]
fn a_group_carries_the_origins_of_all_its_coins_spent_or_not() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(a3.clone()), MY_CHANGE);
    let f4 = funding(4, 7_000, &a1);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, f1.txid.clone(), "Exchange #kyc".into());
    labels.insert(LabelType::Output, f4.at(0), "meetup #nokyc".into());
    let rows = [f1, f2, spend, f4];
    let r = report_of(&rows, &labels);
    let g = &r.groups[0];
    assert_eq!(
        (g.letter.as_deref(), g.kyc, g.non_kyc),
        (Some("A"), true, true)
    );
    assert_eq!(
        g.coins.len(),
        2,
        "the change and the new coin; the KYC one is spent"
    );
    assert_eq!(
        (g.kyc_spent_only, g.non_kyc_spent_only),
        (true, false),
        "KYC only from the spent coin; the non-KYC coin is still held"
    );
}

#[test]
fn a_deposits_spent_coins_tie_the_group_to_a_kyc_source() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let fund = funding(1, 50_000, &a1);
    // Three outputs with an identifiable change: the tag does not pass to the change (D67 §2),
    // but the spent deposit coin is known to the source and ties the change's group to it.
    let deposit = tx(2)
        .spend(&fund, 0)
        .out(30_000, Some(addr('w', 0xaa)), EXT)
        .out(20_000, Some(addr('w', 0xab)), EXT)
        .out(19_000, Some(a2.clone()), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, deposit.txid.clone(), "#kyc".into());
    let rows = [fund, deposit];
    let r = report_of(&rows, &labels);
    assert_eq!(r.coins.len(), 1);
    assert_eq!(r.coins[0].origin, Origin::Unknown);
    assert!(r.coins[0].kyc_linked);
    assert!(r.coins[0].notes.contains(&CoinNote {
        kind: FindingKind::KycLink {
            kyc_coins: 1,
            sources: vec![]
        },
        level: Level::Caution,
    }));
    let g = &r.groups[0];
    assert_eq!(
        (g.kyc, g.non_kyc, g.kyc_spent_only),
        (true, false, true),
        "the group is tied to a KYC source only through the spent deposit coin"
    );
}

#[test]
fn an_origin_held_in_the_group_is_not_spent_only() {
    let (a1, a2) = (addr('w', 1), addr('w', 2));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    // Spent together into a1 again: the KYC coin's address keeps a coin, and so does a2's.
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(addr('w', 3)), MY_CHANGE);
    let (f4, f5) = (funding(4, 7_000, &a1), funding(5, 6_000, &a2));
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, f4.at(0), "Exchange #kyc".into());
    labels.insert(LabelType::Output, f5.at(0), "meetup #nokyc".into());
    let rows = [f1, f2, spend, f4, f5];
    let r = report_of(&rows, &labels);
    let g = &r.groups[0];
    assert_eq!(
        (g.kyc, g.non_kyc, g.kyc_spent_only, g.non_kyc_spent_only),
        (true, true, false, false),
        "both origins are among the coins listed"
    );
    // A coin linked to nothing: its origin is its own, never "spent only".
    let alone = report_of(&[funding(9, 1_000, &addr('w', 9))], &LabelIndex::default());
    assert!(
        alone
            .groups
            .iter()
            .all(|g| !g.kyc_spent_only && !g.non_kyc_spent_only)
    );
}

// ---------- advice ----------

/// A coin of `origin`, its level the most serious of `notes`.
fn coin(r: &str, origin: Origin, notes: &[(FindingKind, Level)]) -> CoinPrivacy {
    let (txid, vout) = r.split_once(':').unwrap();
    let notes: Vec<CoinNote> = notes
        .iter()
        .map(|(kind, level)| CoinNote {
            kind: kind.clone(),
            level: *level,
        })
        .collect();
    CoinPrivacy {
        txid: txid.to_string(),
        vout: vout.parse().unwrap(),
        level: notes.iter().map(|n| n.level).max(),
        notes,
        linked: vec![],
        origin,
        origin_default: false,
        origin_from: None,
        kyc_linked: false,
        sources: vec![],
        key_visible: None,
    }
}

/// A group: named when `letter` is given, its coins linked in a row by spends (not by address).
fn group(letter: Option<&str>, coins: &[&str], kyc: bool, non_kyc: bool) -> Group {
    Group {
        letter: letter.map(str::to_string),
        coins: coins.iter().map(|c| c.to_string()).collect(),
        links: (1..coins.len())
            .map(|_| vec![step(LinkKind::SpentTogether, &"ab".repeat(32))])
            .collect(),
        kyc,
        non_kyc,
        kyc_spent_only: false,
        non_kyc_spent_only: false,
        close_in_time: Vec::new(),
    }
}

fn kinds(advice: &[Advice]) -> Vec<&AdviceKind> {
    advice.iter().map(|a| &a.kind).collect()
}

const DUST: FindingKind = FindingKind::Dust { value: 546 };
const MIXED: FindingKind = FindingKind::CoinjoinMixed {
    coinjoin: CoinjoinKind::Whirlpool,
    equal_outputs: 5,
};
const TOXIC: FindingKind = FindingKind::ToxicChange {
    coinjoin: CoinjoinKind::Generic,
};

#[test]
fn never_mix_pairs_kyc_coins_only_with_coins_all_non_kyc() {
    use Origin::{Kyc, NonKyc, Unknown};
    let groups = [
        group(Some("A"), &["a:0", "a:1"], true, true), // KYC + non-KYC
        group(Some("B"), &["b:0", "b:1"], false, true), // non-KYC only
        group(Some("C"), &["c:0", "c:1"], false, false), // unknown
        group(Some("D"), &["d:0", "d:1"], false, true), // non-KYC and unknown
        group(None, &["e:0"], true, false),            // a KYC coin alone
        group(None, &["f:0"], false, true),            // a non-KYC coin alone
        group(None, &["g:0"], true, false),            // another KYC coin alone
    ];
    let coins = [
        coin("a:0", Kyc, &[]),
        coin(
            "a:1",
            NonKyc,
            &[(
                FindingKind::KycLink {
                    kyc_coins: 1,
                    sources: vec![],
                },
                Level::Exposed,
            )],
        ),
        coin("b:0", NonKyc, &[]),
        coin("b:1", NonKyc, &[]),
        coin("c:0", Unknown, &[]),
        coin("c:1", Unknown, &[]),
        coin("d:0", NonKyc, &[]),
        coin("d:1", Unknown, &[]),
        coin("e:0", Kyc, &[]),
        coin("f:0", NonKyc, &[]),
        coin("g:0", Kyc, &[]),
    ];
    let advice = advice::advice(&groups, &coins, &[], &[]);
    assert_eq!(
        kinds(&advice),
        [
            &AdviceKind::NeverMix {
                kyc: vec![0],
                non_kyc: vec![1, 5],
                sources: vec![]
            },
            &AdviceKind::NeverMix {
                kyc: vec![4, 6],
                non_kyc: vec![1, 5],
                sources: vec![]
            },
        ],
        "A with B and the lone non-KYC coin; the lone KYC coins together — nothing for C or D"
    );
    assert!(advice.iter().all(|a| a.level == Level::Exposed));
}

#[test]
fn no_never_mix_between_two_non_kyc_groups_or_without_one() {
    use Origin::{Kyc, NonKyc};
    let non_only = [
        group(Some("A"), &["a:0", "a:1"], false, true),
        group(Some("B"), &["b:0", "b:1"], false, true),
    ];
    let coins = [
        coin("a:0", NonKyc, &[]),
        coin("a:1", NonKyc, &[]),
        coin("b:0", NonKyc, &[]),
        coin("b:1", NonKyc, &[]),
    ];
    assert!(advice::advice(&non_only, &coins, &[], &[]).is_empty());
    // KYC coins and nothing non-KYC to keep them from: no "never mix" — only "keep apart".
    let kyc_only = [group(Some("A"), &["a:0", "a:1"], true, false)];
    let coins = [coin("a:0", Kyc, &[]), coin("a:1", Kyc, &[])];
    assert_eq!(
        kinds(&advice::advice(&kyc_only, &coins, &[], &[])),
        [&AdviceKind::KeepApart {
            group: 0,
            sources: vec![]
        }]
    );
}

#[test]
fn keep_apart_is_for_named_groups_tied_to_kyc_or_exposed_and_not_already_never_mixed() {
    use Origin::{Kyc, NonKyc, Unknown};
    let reuse = (
        FindingKind::AddressReuse {
            address: addr('w', 1),
            times: 2,
        },
        Level::Exposed,
    );
    let groups = [
        group(Some("A"), &["a:0", "a:1"], false, false), // an Exposed coin
        group(Some("B"), &["b:0", "b:1"], false, false), // nothing to say
        group(Some("C"), &["c:0", "c:1"], true, false),  // KYC
        group(None, &["d:0"], true, false),              // KYC, alone
        group(None, &["e:0"], false, false),             // Exposed, alone
    ];
    let coins = [
        coin("a:0", Unknown, std::slice::from_ref(&reuse)),
        coin("a:1", Unknown, &[]),
        coin("b:0", Unknown, &[]),
        coin("b:1", Unknown, &[]),
        coin("c:0", Kyc, &[]),
        coin("c:1", Kyc, &[]),
        coin("d:0", Kyc, &[]),
        coin("e:0", Unknown, &[reuse]),
    ];
    assert_eq!(
        kinds(&advice::advice(&groups, &coins, &[], &[])),
        [
            &AdviceKind::KeepApart {
                group: 0,
                sources: vec![]
            },
            &AdviceKind::KeepApart {
                group: 2,
                sources: vec![]
            }
        ]
    );
    // With a non-KYC coin to keep it from, C gets "never mix" instead.
    let mut more = groups.to_vec();
    more.push(group(None, &["f:0"], false, true));
    let mut coins = coins.to_vec();
    coins.push(coin("f:0", NonKyc, &[]));
    assert_eq!(
        kinds(&advice::advice(&more, &coins, &[], &[])),
        [
            &AdviceKind::NeverMix {
                kyc: vec![2],
                non_kyc: vec![5],
                sources: vec![]
            },
            &AdviceKind::NeverMix {
                kyc: vec![3],
                non_kyc: vec![5],
                sources: vec![]
            },
            &AdviceKind::KeepApart {
                group: 0,
                sources: vec![]
            },
        ]
    );
}

#[test]
fn dust_coinjoin_change_and_mixed_coins_each_need_their_coins() {
    use Origin::Unknown;
    let groups = [
        group(None, &["d:0"], false, false),
        group(None, &["m:0"], false, false),
        group(None, &["m:1"], false, false),
        group(None, &["t:0"], false, false),
    ];
    let all = [
        coin("d:0", Unknown, &[(DUST, Level::Caution)]),
        coin("m:0", Unknown, &[(MIXED, Level::Note)]),
        coin("m:1", Unknown, &[(MIXED, Level::Note)]),
        coin("t:0", Unknown, &[(TOXIC, Level::Caution)]),
    ];
    let strings = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        kinds(&advice::advice(&groups, &all, &[], &[])),
        [
            &AdviceKind::FreezeDust {
                coins: strings(&["d:0"])
            },
            &AdviceKind::ChangeWithMixed {
                change: strings(&["t:0"]),
                mixed: strings(&["m:0", "m:1"])
            },
            &AdviceKind::MixedTogether {
                coins: strings(&["m:0", "m:1"])
            },
        ]
    );
    // One mixed coin, no change, no dust: nothing to advise.
    let one = [coin("m:0", Unknown, &[(MIXED, Level::Note)])];
    assert!(advice::advice(&groups[1..2], &one, &[], &[]).is_empty());
    // Change and one mixed coin: only "don't spend the change with the mixed coin".
    let pair = [all[1].clone(), all[3].clone()];
    let g = [groups[1].clone(), groups[3].clone()];
    assert_eq!(
        kinds(&advice::advice(&g, &pair, &[], &[])),
        [&AdviceKind::ChangeWithMixed {
            change: strings(&["t:0"]),
            mixed: strings(&["m:0"])
        }]
    );
}

#[test]
fn same_address_runs_give_one_note_each() {
    use Origin::Unknown;
    let mut g = group(
        Some("A"),
        &["a:0", "a:1", "a:2", "a:3", "a:4"],
        false,
        false,
    );
    // a:0 = a:1 (same address), then a spend, then a:2 = a:3 = a:4.
    g.links[0] = vec![same_address()];
    g.links[2] = vec![same_address()];
    g.links[3] = vec![same_address()];
    let coins: Vec<CoinPrivacy> = g.coins.iter().map(|r| coin(r, Unknown, &[])).collect();
    let advice = advice::advice(std::slice::from_ref(&g), &coins, &[], &[]);
    let strings = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        kinds(&advice),
        [
            &AdviceKind::SameAddress {
                group: 0,
                coins: strings(&["a:0", "a:1"])
            },
            &AdviceKind::SameAddress {
                group: 0,
                coins: strings(&["a:2", "a:3", "a:4"])
            },
        ]
    );
    assert!(advice.iter().all(|a| a.level == Level::Note));
    // Linked by spends only: no note.
    let plain = group(Some("A"), &["a:0", "a:1"], false, false);
    assert!(advice::advice(&[plain], &coins, &[], &[]).is_empty());
}

/// Dust at an address that still holds your coins: the dust coin keeps its freeze advice and
/// is left out of the same-address runs, so no coin is told both to stay frozen and to be fine
/// to spend with its address's other coins.
#[test]
fn dust_at_an_address_is_left_out_of_same_address_advice() {
    let at_address = |two_other: bool| {
        let a = addr('w', 1);
        let mut rows = vec![
            funding(1, 500_000, &a),
            tx(2)
                .foreign(Some(10_000))
                .out(546, Some(a.clone()), MINE)
                .out(9_000, Some(addr('w', 0xaa)), EXT),
        ];
        if two_other {
            rows.push(funding(3, 300_000, &a));
        }
        let txs = history(&rows);
        let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
        let report = super::report(&txs, &ix, &settings());
        let refs: Vec<String> = rows.iter().map(|r| r.at(0)).collect();
        (report, refs)
    };
    let same = |report: &Report| -> Vec<Vec<String>> {
        report
            .advice
            .iter()
            .filter_map(|a| match &a.kind {
                AdviceKind::SameAddress { coins, .. } => Some(coins.clone()),
                _ => None,
            })
            .collect()
    };
    let frozen = |report: &Report| -> Vec<String> {
        report
            .advice
            .iter()
            .filter_map(|a| match &a.kind {
                AdviceKind::FreezeDust { coins } => Some(coins.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    // The dust coin and one other coin at the address: only the freeze advice stays.
    let (one, refs) = at_address(false);
    assert_eq!(frozen(&one), [refs[1].clone()]);
    assert!(
        same(&one).is_empty(),
        "leaving the dust out leaves one coin at the address: no same-address advice"
    );
    // The dust coin and two other coins: the same-address advice names those two only.
    let (two, refs) = at_address(true);
    assert_eq!(frozen(&two), [refs[1].clone()]);
    assert_eq!(
        same(&two),
        [vec![refs[0].clone(), refs[2].clone()]],
        "the dust coin stays out of the run; the other two still share the advice"
    );
}

#[test]
fn advice_is_sorted_most_serious_first_and_stable_within_a_level() {
    use Origin::{Kyc, NonKyc, Unknown};
    let mut a = group(Some("A"), &["a:0", "a:1"], false, false);
    a.links[0] = vec![same_address()];
    let groups = [
        a,
        group(Some("B"), &["b:0", "b:1"], true, false),
        group(None, &["d:0"], false, false),
        group(None, &["n:0"], false, true),
    ];
    let coins = [
        coin("a:0", Unknown, &[]),
        coin("a:1", Unknown, &[]),
        coin("b:0", Kyc, &[]),
        coin("b:1", Kyc, &[]),
        coin("d:0", Unknown, &[(DUST, Level::Caution)]),
        coin("n:0", NonKyc, &[]),
    ];
    let advice = advice::advice(&groups, &coins, &[], &[]);
    let levels: Vec<Level> = advice.iter().map(|a| a.level).collect();
    assert_eq!(levels, [Level::Exposed, Level::Caution, Level::Note]);
    assert!(matches!(advice[0].kind, AdviceKind::NeverMix { .. }));
    assert!(matches!(advice[1].kind, AdviceKind::FreezeDust { .. }));
    assert!(matches!(advice[2].kind, AdviceKind::SameAddress { .. }));
    assert!(
        advice::advice(&[], &[], &[], &[]).is_empty(),
        "no coins, no advice"
    );
}

// ---------- close in time (D52) ----------

/// A payment of 30,000 (round: its change identifiable) from coin `prev:vout` at height `tag`,
/// its change to `change` of `who`.
fn pay_from(tag: u8, prev: &Rows, vout: u32, change: &str, who: Who) -> Rows {
    let value = prev.outs[usize::try_from(vout).unwrap()].value;
    tx(tag)
        .spend(prev, vout)
        .out(30_000, Some(addr('w', 0xa0 + tag)), EXT)
        .out(value - 31_000, Some(change.to_string()), who)
}

/// Two separate groups: wallet `W`'s coin spent at block `a`, wallet `W2`'s at block `b`.
fn two_groups(a: u8, b: u8) -> Vec<Rows> {
    let w2: Who = Some((W2, 0));
    let fx = funding(1, 100_000, &addr('w', 1));
    let fy = tx(2)
        .foreign(Some(101_000))
        .out(100_000, Some(addr('w', 2)), w2);
    let px = pay_from(a, &fx, 0, &addr('w', 11), MY_CHANGE);
    let py = pay_from(b, &fy, 0, &addr('w', 12), Some((W2, 1)));
    vec![fx, fy, px, py]
}

/// The report of `rows`, with the wallets' default origins.
fn report_with_defaults(rows: &[Rows], defaults: &[(&str, Origin)]) -> Report {
    let txs = history(rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default())
        .with_wallet_origins(
            defaults
                .iter()
                .map(|(w, o)| {
                    (
                        w.to_string(),
                        WalletDefault {
                            origin: *o,
                            source: None,
                        },
                    )
                })
                .collect(),
        );
    report(&txs, &ix, &settings())
}

#[test]
fn two_groups_spent_within_six_blocks_are_close_in_time() {
    assert_eq!(CLOSE_IN_TIME_BLOCKS, 6);
    let rows = two_groups(10, 16);
    let r = report_of(&rows, &LabelIndex::default());
    assert_eq!(r.groups.len(), 2, "two separate groups (one coin each)");
    let (x, y) = (&r.groups[0], &r.groups[1]);
    assert_eq!(
        x.close_in_time,
        vec![CloseInTime {
            group: 1,
            txid: rows[2].txid.clone(),
            other_txid: rows[3].txid.clone(),
            blocks: 6,
            times: 1,
            level: Level::Note,
        }]
    );
    assert_eq!(y.close_in_time[0].group, 0);
    assert_eq!(
        y.close_in_time[0].txid, rows[3].txid,
        "each card names its own spend first"
    );
    assert_eq!(
        kinds(&r.advice),
        [&AdviceKind::CloseInTime {
            pairs: vec![[0, 1]],
            kyc: false
        }]
    );
    assert_eq!(r.advice[0].level, Level::Note);
    // Seven blocks apart: nothing, and no advice.
    let r = report_of(&two_groups(10, 17), &LabelIndex::default());
    assert!(r.groups.iter().all(|g| g.close_in_time.is_empty()));
    assert!(r.advice.is_empty());
    // The same block counts (0 blocks apart).
    let r = report_of(&two_groups(10, 10), &LabelIndex::default());
    assert_eq!(r.groups[0].close_in_time[0].blocks, 0);
}

#[test]
fn a_five_party_join_is_not_a_close_in_time_spend() {
    let a: Vec<String> = (1..=9).map(|n| addr('w', n)).collect();
    let fx = funding(1, 1_200_000, &a[0]);
    let fy = funding(2, 100_000, &a[3]);
    let mut join = tx(4).spend(&fx, 0);
    for value in [830_000, 2_410_000, 655_000, 910_000] {
        join = join.foreign(Some(value));
    }
    join = join.out(500_000, Some(a[1].clone()), MINE);
    for k in 0..4 {
        join = join.out(500_000, Some(addr('w', 0xb0 + k)), EXT);
    }
    join = join
        .out(699_000, Some(a[2].clone()), MY_CHANGE)
        .out(330_000, Some(addr('w', 0xb4)), EXT)
        .out(1_910_000, Some(addr('w', 0xb5)), EXT)
        .out(150_000, Some(addr('w', 0xb6)), EXT);
    let py = pay_from(6, &fy, 0, &a[4], MY_CHANGE);
    let rows = [fx, fy, join, py];
    let r = report_of(&rows, &LabelIndex::default());
    assert!(
        r.groups.iter().all(|g| g.close_in_time.is_empty()),
        "a coinjoin is never a close-in-time spend"
    );
    assert!(
        !r.advice
            .iter()
            .any(|a| matches!(a.kind, AdviceKind::CloseInTime { .. }))
    );
}

#[test]
fn an_own_split_is_a_close_in_time_spend() {
    let a: Vec<String> = (1..=12).map(|n| addr('w', n)).collect();
    let (f1, f2, f3, f4) = (
        funding(1, 1_000_000, &a[0]),
        funding(2, 1_000_000, &a[1]),
        funding(3, 1_000_000, &a[2]),
        funding(4, 100_000, &a[3]),
    );
    let split = tx(5)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .spend(&f3, 0)
        .out(900_000, Some(a[5].clone()), MINE)
        .out(900_000, Some(a[6].clone()), MINE)
        .out(900_000, Some(addr('w', 0xaa)), EXT)
        .out(299_000, Some(a[8].clone()), MY_CHANGE);
    let py = pay_from(7, &f4, 0, &a[9], MY_CHANGE);
    let rows = [f1, f2, f3, f4, split, py];
    let r = report_of(&rows, &LabelIndex::default());
    let pair = r
        .groups
        .iter()
        .flat_map(|g| &g.close_in_time)
        .next()
        .expect("the split and the payment are two blocks apart");
    assert_eq!(pair.blocks, 2);
    assert!(
        r.advice
            .iter()
            .any(|a| matches!(a.kind, AdviceKind::CloseInTime { .. }))
    );
}

#[test]
fn close_in_time_advice_lists_each_groups_closest_pairs_first() {
    // The extra funding coin holds each group's display order independently of its spend height.
    // Group 0 is 6 blocks from group 1 but only 1 block from group 2.
    let f0 = funding(1, 100_000, &addr('w', 1)).out(1_000, Some(addr('w', 1)), MINE);
    let f1 = funding(2, 100_000, &addr('w', 2)).out(1_000, Some(addr('w', 2)), MINE);
    let f2 = funding(3, 100_000, &addr('w', 3)).out(1_000, Some(addr('w', 3)), MINE);
    let rows = [
        f0.clone(),
        f1.clone(),
        f2.clone(),
        pay_from(10, &f0, 0, &addr('w', 11), MY_CHANGE),
        pay_from(16, &f1, 0, &addr('w', 12), MY_CHANGE),
        pay_from(11, &f2, 0, &addr('w', 13), MY_CHANGE),
    ];
    let r = report_of(&rows, &LabelIndex::default());
    let pairs = r
        .advice
        .iter()
        .find_map(|a| match &a.kind {
            AdviceKind::CloseInTime { pairs, .. } => Some(pairs),
            _ => None,
        })
        .unwrap();
    assert_eq!(pairs.as_slice(), &[[0, 2], [0, 1], [1, 2]]);
}

#[test]
fn close_in_time_is_caution_between_a_kyc_group_and_a_non_kyc_one() {
    let rows = two_groups(10, 12);
    let r = report_with_defaults(&rows, &[(W, Origin::Kyc), (W2, Origin::NonKyc)]);
    assert_eq!(
        r.groups[0].close_in_time[0].level,
        Level::Caution,
        "wallet defaults count"
    );
    assert!(r.advice.iter().any(|a| a.kind
        == AdviceKind::CloseInTime {
            pairs: vec![[0, 1]],
            kyc: true
        }
        && a.level == Level::Caution));
    // KYC and unknown, or both KYC: a Note.
    let r = report_with_defaults(&rows, &[(W, Origin::Kyc)]);
    assert_eq!(r.groups[0].close_in_time[0].level, Level::Note);
    let r = report_with_defaults(&rows, &[(W, Origin::Kyc), (W2, Origin::Kyc)]);
    assert_eq!(r.groups[0].close_in_time[0].level, Level::Note);
    // A label tag decides like everywhere else.
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, rows[0].txid.clone(), "#kyc".into());
    labels.insert(LabelType::Tx, rows[1].txid.clone(), "#nokyc".into());
    let r = report_of(&rows, &labels);
    assert_eq!(r.groups[0].close_in_time[0].level, Level::Caution);
}

#[test]
fn close_in_time_keeps_the_closest_pair_and_counts_them_all() {
    // W's group spends twice (10, then its change at 12); W2's once, at 14.
    let mut rows = two_groups(10, 14);
    let again = pay_from(12, &rows[2], 1, &addr('w', 13), MY_CHANGE);
    rows.push(again);
    let r = report_of(&rows, &LabelIndex::default());
    let x = &r
        .groups
        .iter()
        .find(|g| g.coins == [rows[4].at(1)])
        .unwrap()
        .close_in_time;
    assert_eq!(x.len(), 1, "one finding per pair of groups");
    assert_eq!((x[0].blocks, x[0].times), (2, 2));
    assert_eq!(x[0].txid, rows[4].txid);
    // A pending spend has no block: it doesn't count.
    let mut rows = two_groups(10, 14);
    rows[3] = rows[3].clone().pending();
    let r = report_of(&rows, &LabelIndex::default());
    assert!(r.groups.iter().all(|g| g.close_in_time.is_empty()));
}

/// `count` independent groups, each spending into its own unspent change in one block.
fn same_window_groups(count: u32) -> Vec<Rows> {
    let mut rows = Vec::with_capacity(count as usize * 2);
    for group in 0..count {
        let address = format!("test-group-{group}");
        let funding =
            tx_n(group * 2)
                .foreign(Some(101_000))
                .out(100_000, Some(address.clone()), MINE);
        let spend = tx_n(group * 2 + 1)
            .spend(&funding, 0)
            .out(30_000, Some(format!("test-payee-{group}")), EXT)
            .out(69_000, Some(address), MY_CHANGE);
        rows.extend([funding, spend]);
    }
    rows
}

#[test]
fn close_in_time_output_is_bounded_and_truncation_is_data() {
    let r = report_of(&same_window_groups(300), &LabelIndex::default());
    let directed: usize = r.groups.iter().map(|g| g.close_in_time.len()).sum();
    assert!(
        directed <= 64_000,
        "at most 32,000 one-direction pairs, emitted in both directions: got {directed}"
    );
    assert_eq!(r.groups.len(), 300, "the rest of the report is complete");
    assert_eq!(r.coins.len(), 300, "every unspent coin is still listed");
    assert_eq!(
        serde_json::to_value(&r).unwrap()["close_in_time_truncated"],
        json!(true),
        "an incomplete close-in-time analysis never looks complete"
    );
}

/// The large-history measurement's same-window shape: every group spends once per round, rounds
/// seven blocks apart.
fn spend_rounds(group_count: u32, rounds: u32) -> Vec<(u32, usize, &'static str)> {
    let mut spends = Vec::with_capacity(group_count as usize * rounds as usize);
    for round in 0..rounds {
        for card in 0..group_count {
            spends.push((200 + round * 7, card as usize, "synthetic-txid"));
        }
    }
    spends
}

#[test]
fn the_large_honest_fixture_fits_the_close_in_time_budget() {
    let tier = crate::testing::large_fixtures::Tier::L;
    let spends = spend_rounds(tier.groups(), tier.spends_per_group());
    let (pairs, comparisons, truncated) = groups::sweep_counts(&spends);
    assert_eq!(pairs, 31_125, "250 choose 2 group pairs");
    assert_eq!(
        comparisons, 11_796_375,
        "each pair meets once in each of 379 rounds"
    );
    assert!(!truncated, "the large honest history gets a full analysis");
    assert!(pairs <= MAX_CLOSE_IN_TIME_PAIRS);
    assert!(comparisons <= MAX_CLOSE_IN_TIME_COMPARISONS);
}

#[test]
fn every_coin_of_the_large_fixture_has_a_source_exactly_when_it_is_linked_to_kyc() {
    let tier = Tier::S;
    let honest = fixture(tier);
    let descriptor = crate::testing::fake_electrum::segwit_descriptor();
    let mut owned: HashMap<String, u32> = HashMap::new();
    for group in 0..tier.groups() {
        let address = crate::testing::fake_electrum::address(&descriptor, 0, group);
        owned.insert(address.to_string(), group);
    }
    let mut stored = Vec::new();
    for (index, txid) in honest.wallet_txids.iter().enumerate() {
        let tx = honest.chain.transaction(*txid).expect("wallet tx");
        let mut inputs = Vec::new();
        for (vin, input) in tx.input.iter().enumerate() {
            let prev = honest.chain.transaction(input.previous_output.txid);
            let prev_out = prev.and_then(|p| p.output.get(input.previous_output.vout as usize));
            let value = prev_out
                .map(|o| i64::try_from(o.value.to_sat()).unwrap_or(0))
                .unwrap_or_default();
            let address = prev_out
                .and_then(|o| {
                    bitcoin::Address::from_script(&o.script_pubkey, bitcoin::Network::Bitcoin).ok()
                })
                .map(|a| a.to_string());
            let group = address.as_deref().and_then(|a| owned.get(a).copied());
            inputs.push(InputView {
                vin: u32::try_from(vin).unwrap(),
                prev_txid: input.previous_output.txid.to_string(),
                prev_vout: input.previous_output.vout,
                value: prev_out.map(|_| value),
                address,
                owner: group.map(|_| W.to_string()),
                change: false,
                path: group.map(|g| (0, g)),
                chain: 0,
                from_your_spend: false,
                sequence: None,
                low_r: None,
            });
        }
        let mut outputs = Vec::new();
        for (vout, out) in tx.output.iter().enumerate() {
            let address =
                bitcoin::Address::from_script(&out.script_pubkey, bitcoin::Network::Bitcoin)
                    .ok()
                    .map(|a| a.to_string());
            let group = address.as_deref().and_then(|a| owned.get(a).copied());
            outputs.push(OutputView {
                vout: u32::try_from(vout).unwrap(),
                value: i64::try_from(out.value.to_sat()).unwrap_or(0),
                address,
                owner: group.map(|_| W.to_string()),
                change: false,
                path: group.map(|g| (0, g)),
                chain: 0,
            });
        }
        stored.push(history::StoredRows {
            txid: txid.to_string(),
            height: Some(u32::try_from(index + 1).unwrap()),
            time: None,
            fee: Some(1_000),
            vsize: Some(100),
            version: Some(2),
            locktime: Some(0),
            inputs,
            outputs,
        });
    }
    // A two-output deposit whose change carries its own non-KYC tag and no address (alone in
    // its set): the deposit's source knows the spent coin, never the tagged change directly.
    let extra_group = tier.groups() + 10;
    let extra_addr =
        crate::testing::fake_electrum::address(&descriptor, 0, extra_group).to_string();
    let foreign_addr = crate::testing::fake_electrum::foreign_address(0xa5).to_string();
    let fund_txid = "fa".repeat(32);
    let deposit_txid = "fb".repeat(32);
    let path = Some((0, extra_group));
    stored.push(history::StoredRows {
        txid: fund_txid.clone(),
        height: Some(10_000),
        time: None,
        fee: Some(1_000),
        vsize: Some(100),
        version: Some(2),
        locktime: Some(0),
        inputs: vec![InputView {
            vin: 0,
            prev_txid: "00".repeat(32),
            prev_vout: 0,
            value: Some(51_000),
            address: Some(foreign_addr.clone()),
            owner: None,
            change: false,
            path: None,
            chain: 0,
            from_your_spend: false,
            sequence: None,
            low_r: None,
        }],
        outputs: vec![OutputView {
            vout: 0,
            value: 50_000,
            address: Some(extra_addr.clone()),
            owner: Some(W.to_string()),
            change: false,
            path,
            chain: 0,
        }],
    });
    stored.push(history::StoredRows {
        txid: deposit_txid.clone(),
        height: Some(10_001),
        time: None,
        fee: Some(1_000),
        vsize: Some(100),
        version: Some(2),
        locktime: Some(0),
        inputs: vec![InputView {
            vin: 0,
            prev_txid: fund_txid.clone(),
            prev_vout: 0,
            value: Some(50_000),
            address: Some(extra_addr),
            owner: Some(W.to_string()),
            change: false,
            path,
            chain: 0,
            from_your_spend: false,
            sequence: None,
            low_r: None,
        }],
        outputs: vec![
            OutputView {
                vout: 0,
                value: 11_234,
                address: Some(foreign_addr),
                owner: None,
                change: false,
                path: None,
                chain: 0,
            },
            OutputView {
                vout: 1,
                value: 37_766,
                address: None,
                owner: Some(W.to_string()),
                change: false,
                path,
                chain: 0,
            },
        ],
    });
    let per_group = (tier.spends_per_group() + 1) as usize;
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Tx,
        deposit_txid.clone(),
        "#kyc:exchange-a".into(),
    );
    labels.insert(
        LabelType::Output,
        format!("{deposit_txid}:1"),
        "cash #nokyc".into(),
    );
    labels.insert(
        LabelType::Tx,
        honest.wallet_txids[0].to_string(),
        "#kyc:exchange-a".into(),
    );
    labels.insert(
        LabelType::Tx,
        honest.wallet_txids[per_group].to_string(),
        "#kyc".into(),
    );
    labels.insert(
        LabelType::Tx,
        honest.wallet_txids[2 * per_group].to_string(),
        "#kyc:Exchange-B #kyc".into(),
    );
    let pending = Vec::new();
    let txs = history::views(&stored, &pending);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let r = report(&txs, &ix, &settings());
    assert_eq!(
        r.sources
            .iter()
            .map(|s| s.source.clone())
            .collect::<Vec<_>>(),
        [
            Some("exchange-a".to_string()),
            Some("exchange-b".to_string()),
            None
        ]
    );
    let group_kyc: HashMap<String, bool> = r
        .groups
        .iter()
        .flat_map(|g| g.coins.iter().map(move |c| (c.clone(), g.kyc)))
        .collect();
    let mut linked = 0;
    let mut unlinked = 0;
    for coin in &r.coins {
        let coin_ref = format!("{}:{}", coin.txid, coin.vout);
        let kyc = *group_kyc
            .get(&coin_ref)
            .unwrap_or_else(|| panic!("{coin_ref} is in no Privacy group"));
        assert_eq!(
            !coin.sources.is_empty(),
            kyc,
            "{coin_ref} has sources {:?} but its Privacy group kyc is {kyc}",
            coin.sources
        );
        assert_eq!(coin.kyc_linked, kyc, "{coin_ref}");
        assert!(coin.sources.iter().all(|&i| i < r.sources.len()));
        if kyc {
            linked += 1;
        } else {
            unlinked += 1;
        }
    }
    let change = r
        .coins
        .iter()
        .find(|c| c.txid == deposit_txid && c.vout == 1)
        .expect("the tagged change is in the report");
    assert_eq!(change.origin, Origin::NonKyc);
    assert!(change.sources.is_empty(), "its own #nokyc tag decides");
    assert!(!change.kyc_linked);
    assert!(
        linked > 0 && unlinked > 0,
        "both sides of the property appear"
    );
}

#[test]
fn sources_carry_their_dates_and_spent_only_ones_keep_their_row() {
    let a1 = addr('w', 1);
    let time = |h: u64| 1_600_000_000 + h * 600;
    // Two withdrawals at one address (a shared group, two sources), a third source whose coin
    // is spent with no change (spent-only), a deposit to the second source, a wallet default
    // (unnamed, no date) and two pending txs (no dates).
    let f_a = funding(1, 50_000, &a1);
    let f_b = funding(2, 40_000, &a1);
    let gone = funding(3, 30_000, &addr('w', 2));
    let gone_spend = tx(4)
        .spend(&gone, 0)
        .out(29_000, Some(addr('w', 0xaa)), EXT);
    let deposit_fund = funding(5, 20_000, &addr('w', 3));
    let deposit = tx(6)
        .spend(&deposit_fund, 0)
        .out(9_000, Some(addr('w', 0xab)), EXT)
        .out(10_000, Some(a1.clone()), MY_CHANGE);
    let default_coin = tx(7)
        .foreign(Some(16_000))
        .out(15_000, Some(addr('w', 4)), Some((W2, 0)));
    let pending_a = funding(8, 12_000, &addr('w', 5)).pending();
    let pending_named = funding(9, 11_000, &addr('w', 6)).pending();
    let rows = [
        f_a,
        f_b,
        gone,
        gone_spend,
        deposit_fund,
        deposit,
        default_coin,
        pending_a,
        pending_named,
    ];
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, rows[0].at(0), "#kyc:exchange-a".into());
    labels.insert(LabelType::Output, rows[1].at(0), "#kyc:exchange-b".into());
    labels.insert(LabelType::Output, rows[2].at(0), "#kyc:gone".into());
    labels.insert(
        LabelType::Tx,
        rows[5].txid.clone(),
        "#kyc:exchange-b".into(),
    );
    labels.insert(LabelType::Output, rows[7].at(0), "#kyc:exchange-a".into());
    labels.insert(LabelType::Output, rows[8].at(0), "#kyc:pending".into());
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default())
        .with_wallet_origins(
            [(
                W2.to_string(),
                WalletDefault {
                    origin: Origin::Kyc,
                    source: None,
                },
            )]
            .into_iter()
            .collect(),
        );
    let r = report(&txs, &ix, &settings());
    let info = |source: Option<&str>, first: Option<u64>, last: Option<u64>| sources::SourceInfo {
        source: source.map(str::to_string),
        first_time: first,
        last_time: last,
    };
    assert_eq!(
        r.sources,
        [
            info(Some("exchange-a"), Some(time(1)), Some(time(1))),
            info(Some("exchange-b"), Some(time(2)), Some(time(6))),
            info(Some("pending"), None, None),
            info(None, None, None),
        ],
        "held sources by name, then Source not named; a pending tx and a wallet default give no dates"
    );
    assert_eq!(
        r.spent_sources,
        [info(Some("gone"), Some(time(3)), Some(time(3)))],
        "a source linked only to spent coins keeps its row and dates"
    );
    // A shared coin is counted in both sources' lists, each source's index pointing at its name.
    let shared = r
        .coins
        .iter()
        .find(|c| c.txid == rows[0].txid && c.vout == 0)
        .unwrap();
    assert_eq!(shared.sources, [0, 1]);
    let deposit_change = r
        .coins
        .iter()
        .find(|c| c.txid == rows[5].txid && c.vout == 1)
        .unwrap();
    assert_eq!(deposit_change.sources, [0, 1]);
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(
        json["sources"][0],
        json!({"source": "exchange-a", "first_time": time(1), "last_time": time(1)})
    );
    assert_eq!(json["sources"][3], json!({"source": null}));
    assert_eq!(
        json["spent_sources"],
        json!([{"source": "gone", "first_time": time(3), "last_time": time(3)}])
    );
}

#[test]
fn a_deposit_without_change_is_dated_by_its_own_tx() {
    let time = |h: u64| 1_600_000_000 + h * 600;
    // A whole coin sent to a source, with no change output: the only date is the deposit tx's
    // own block time (the pass over inputs), and the source has no unspent coins left.
    let fund = funding(1, 20_000, &addr('w', 3));
    let deposit = tx(2)
        .spend(&fund, 0)
        .out(19_000, Some(addr('w', 0xab)), EXT);
    let rows = [fund, deposit];
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Tx,
        rows[1].txid.clone(),
        "#kyc:exchange-b".into(),
    );
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let r = report(&txs, &ix, &settings());
    assert_eq!(
        r.spent_sources,
        [sources::SourceInfo {
            source: Some("exchange-b".to_string()),
            first_time: Some(time(2)),
            last_time: Some(time(2)),
        }]
    );
}

#[test]
fn close_in_time_comparison_work_stops_at_the_budget() {
    let tier = crate::testing::large_fixtures::Tier::L;
    // The same pairs, but 400 rather than 379 rounds: the comparison bound trips before the pair
    // bound, proving that repeated spends cannot make the sweep unbounded either.
    let spends = spend_rounds(tier.groups(), 400);
    let (pairs, comparisons, truncated) = groups::sweep_counts(&spends);
    assert!(truncated);
    assert_eq!(comparisons, MAX_CLOSE_IN_TIME_COMPARISONS);
    assert!(pairs <= MAX_CLOSE_IN_TIME_PAIRS);
}

// ---------- the report: one computation, its JSON ----------

#[test]
fn the_report_agrees_with_the_coins_analysis_and_serializes_flat() {
    let (a1, a2, a3) = (addr('w', 1), addr('w', 2), addr('w', 3));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(a3.clone()), MY_CHANGE);
    let f4 = funding(4, 7_000, &a2);
    let f5 = funding(5, 3_000, &addr('w', 9));
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, f1.txid.clone(), "#kyc".into());
    labels.insert(LabelType::Output, f5.at(0), "#nokyc".into());
    let rows = [f1, f2, spend, f4, f5];
    let r = report_of(&rows, &labels);
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    assert_eq!(r.coins, coins::analyze(&txs, &ix, &settings()));
    let json = serde_json::to_value(&r).unwrap();
    assert_eq!(
        json["groups"],
        json!([
            {"letter": "A", "coins": [rows[2].at(1), rows[3].at(0)],
             "links": [[{"kind": "change", "txid": rows[2].txid},
                        {"kind": "spent_together", "txid": rows[2].txid}]],
             "kyc": true, "non_kyc": false, "kyc_spent_only": true, "non_kyc_spent_only": false,
             "close_in_time": []},
            {"letter": null, "coins": [rows[4].at(0)], "links": [], "kyc": false, "non_kyc": true,
             "kyc_spent_only": false, "non_kyc_spent_only": false, "close_in_time": []},
        ])
    );
    assert_eq!(
        json["advice"],
        json!([{"kind": "never_mix", "kyc": [0], "non_kyc": [1], "level": "exposed"}])
    );
    let keys: Vec<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "advice",
            "coins",
            "groups",
            "next_spend",
            "sources",
            "spent_sources",
            "wallets"
        ],
        "seven parts (serde_json sorts keys)"
    );
    // The other advice kinds' JSON.
    let shapes = [
        AdviceKind::KeepApart {
            group: 2,
            sources: vec![],
        },
        AdviceKind::FreezeDust {
            coins: vec!["x:0".into()],
        },
        AdviceKind::ChangeWithMixed {
            change: vec!["x:0".into()],
            mixed: vec!["y:1".into()],
        },
        AdviceKind::MixedTogether {
            coins: vec!["y:1".into(), "y:2".into()],
        },
        AdviceKind::SameAddress {
            group: 0,
            coins: vec!["z:0".into(), "z:1".into()],
        },
        AdviceKind::KeepSourcesApart {
            by_source: vec![SourceGroups {
                source: "alpha".into(),
                groups: vec![0, 1],
            }],
        },
    ]
    .map(|kind| {
        serde_json::to_value(Advice {
            level: kind.level(),
            kind,
        })
        .unwrap()
    });
    assert_eq!(
        shapes,
        [
            json!({"kind": "keep_apart", "group": 2, "level": "caution"}),
            json!({"kind": "freeze_dust", "coins": ["x:0"], "level": "caution"}),
            json!({"kind": "change_with_mixed", "change": ["x:0"], "mixed": ["y:1"],
                   "level": "caution"}),
            json!({"kind": "mixed_together", "coins": ["y:1", "y:2"], "level": "caution"}),
            json!({"kind": "same_address", "group": 0, "coins": ["z:0", "z:1"], "level": "note"}),
            json!({"kind": "keep_sources_apart",
                   "by_source": [{"source": "alpha", "groups": [0, 1]}], "level": "caution"}),
        ]
    );
}

/// Five spends of wallet W whose change is always last (or first), so the change-position habit
/// fires; `shape` adjusts one aspect of every spend.
fn habit_history(change_last: bool, shape: impl Fn(u8, Rows) -> Rows) -> Vec<Rows> {
    (1..=5)
        .map(|n| {
            let f = funding(n, 100_000, &addr('w', n));
            let build = |change_first: bool| {
                let r = tx(100 + n).spend(&f, 0);
                let change = |r: Rows| r.out(69_000, Some(addr('w', n)), MY_CHANGE);
                if change_first {
                    change(r).out(30_000, Some(addr('w', 0xa0 + n)), EXT)
                } else {
                    r.out(30_000, Some(addr('w', 0xa0 + n)), EXT).out(
                        69_000,
                        Some(addr('w', n)),
                        MY_CHANGE,
                    )
                }
            };
            shape(n, build(!change_last))
        })
        .collect()
}

#[test]
fn a_report_computes_the_profiles_once_and_shares_the_change_habits() {
    // The fixtures the issue names: a multisig-shaped spend (two owned inputs), one whose
    // parent is missing (an input with no stored value), pending spends, and a style switch.
    let multisig = || {
        habit_history(true, |n, r| {
            let f = funding(200 + n, 50_000, &addr('w', 0x40 + n));
            r.spend(&f, 0)
        })
    };
    let missing_parent = || habit_history(true, |_, r| r.unknown_input_value());
    let pending = || habit_history(true, |_, r| r.pending());
    let switched = || {
        habit_history(true, |n, r| {
            r.built(if n <= 2 { 1 } else { 2 }, 0, u32::MAX)
        })
    };
    let cases: [(&str, Vec<Rows>); 4] = [
        ("multisig", multisig()),
        ("missing parent", missing_parent()),
        ("pending", pending()),
        ("style switch", switched()),
    ];
    for (name, rows) in cases {
        let txs = history(&rows);
        let profile = fingerprint::profiles(&txs);
        let focused = fingerprint::change_sides(&txs);
        assert_eq!(
            focused,
            fingerprint::change_sides_of(&profile),
            "{name}: the focused pass and the profiles must agree"
        );
        assert!(!focused.is_empty(), "{name}: the fixtures have a habit");
        // The report on the one-pass path (profiles, sides from them, index, report) is exactly
        // the report on the convenience path (index and report each computing what they need).
        let plain = report_of(&rows, &LabelIndex::default());
        let ix = history::coins_index_with_sides(
            &txs,
            &LabelIndex::default(),
            &config(),
            fingerprint::change_sides_of(&profile),
            &Default::default(),
        );
        let shared = report_with(
            &txs,
            &ix,
            &settings(),
            &crate::lightning::channels::ChannelIndex::default(),
            None,
            profile,
        );
        assert_eq!(
            serde_json::to_value(&plain).unwrap(),
            serde_json::to_value(&shared).unwrap(),
            "{name}: same report JSON"
        );
        assert_eq!(plain.advice, shared.advice, "{name}: same advice");
    }
}

#[test]
fn an_empty_history_gives_an_empty_report() {
    let r = report_of(&[], &LabelIndex::default());
    assert_eq!(
        serde_json::to_value(&r).unwrap(),
        json!({"sources": [], "spent_sources": [], "coins": [], "groups": [], "advice": [],
               "wallets": [], "next_spend": {"checking": false, "unchecked": 0}})
    );
}

/// A coin with the report source indexes `idxs` linked to it.
fn with_sources(mut c: CoinPrivacy, idxs: &[usize]) -> CoinPrivacy {
    c.sources = idxs.to_vec();
    c.kyc_linked = !idxs.is_empty();
    c
}

#[test]
fn never_mix_and_keep_apart_carry_the_named_kyc_sources() {
    use Origin::{Kyc, NonKyc};
    let sources = [Some("alpha".to_string()), Some("beta".to_string())];
    let groups = [
        group(Some("A"), &["a:0", "a:1"], true, true),
        group(None, &["f:0"], false, true),
    ];
    let coins = [
        with_sources(coin("a:0", Kyc, &[]), &[0]),
        with_sources(coin("a:1", NonKyc, &[]), &[0]),
        coin("f:0", NonKyc, &[]),
    ];
    assert_eq!(
        kinds(&advice::advice(&groups, &coins, &sources, &[])),
        [&AdviceKind::NeverMix {
            kyc: vec![0],
            non_kyc: vec![1],
            sources: vec!["alpha".into()],
        }]
    );
    // Keep apart: a named group tied to a named source, with no non-KYC side.
    let kyc_only = [group(Some("C"), &["c:0", "c:1"], true, false)];
    let coins = [
        with_sources(coin("c:0", Kyc, &[]), &[1]),
        with_sources(coin("c:1", Kyc, &[]), &[1]),
    ];
    assert_eq!(
        kinds(&advice::advice(&kyc_only, &coins, &sources, &[])),
        [&AdviceKind::KeepApart {
            group: 0,
            sources: vec!["beta".into()],
        }]
    );
    // An unnamed source only leaves the fields empty, as before.
    let unnamed_sources = [None];
    let coins = [
        with_sources(coin("c:0", Kyc, &[]), &[0]),
        with_sources(coin("c:1", Kyc, &[]), &[0]),
    ];
    assert_eq!(
        kinds(&advice::advice(&kyc_only, &coins, &unnamed_sources, &[])),
        [&AdviceKind::KeepApart {
            group: 0,
            sources: vec![],
        }]
    );
}

#[test]
fn keep_sources_apart_lists_groups_by_named_source() {
    use Origin::Unknown;
    let sources = [
        Some("alpha".to_string()),
        Some("beta".to_string()),
        Some("gamma".to_string()),
        None,
    ];
    let keep = |advice: &[Advice]| -> Vec<AdviceKind> {
        advice
            .iter()
            .filter_map(|a| match &a.kind {
                k @ AdviceKind::KeepSourcesApart { .. } => Some(k.clone()),
                _ => None,
            })
            .collect()
    };

    // Zero named sources: linked only to the unnamed source, or to nothing.
    let groups = [
        group(None, &["a:0"], false, false),
        group(None, &["b:0"], false, false),
    ];
    let coins = [
        with_sources(coin("a:0", Unknown, &[]), &[3]),
        coin("b:0", Unknown, &[]),
    ];
    assert!(keep(&advice::advice(&groups, &coins, &sources, &[])).is_empty());
    // One group only, linked to two named sources: not two groups.
    assert!(keep(&advice::advice(&groups[..1], &coins[..1], &sources, &[])).is_empty());
    // Two named sources, one loose coin each: Caution, one item listing both by source.
    let groups = [
        group(None, &["a:0"], false, false),
        group(None, &["b:0"], false, false),
    ];
    let coins = [
        with_sources(coin("a:0", Unknown, &[]), &[0]),
        with_sources(coin("b:0", Unknown, &[]), &[1]),
    ];
    let advice = advice::advice(&groups, &coins, &sources, &[]);
    assert_eq!(
        keep(&advice),
        [AdviceKind::KeepSourcesApart {
            by_source: vec![
                SourceGroups {
                    source: "alpha".into(),
                    groups: vec![0],
                },
                SourceGroups {
                    source: "beta".into(),
                    groups: vec![1],
                },
            ],
        }]
    );
    assert_eq!(advice[0].level, Level::Caution);
    // Three named sources; one group already has two (alpha and gamma), another has all three.
    let groups = [
        group(None, &["a:0"], false, false),
        group(None, &["b:0"], false, false),
        group(None, &["c:0"], false, false),
    ];
    let coins = [
        with_sources(coin("a:0", Unknown, &[]), &[0, 2]),
        with_sources(coin("b:0", Unknown, &[]), &[0, 1, 2]),
        with_sources(coin("c:0", Unknown, &[]), &[1]),
    ];
    assert_eq!(
        keep(&advice::advice(&groups, &coins, &sources, &[])),
        [AdviceKind::KeepSourcesApart {
            by_source: vec![
                SourceGroups {
                    source: "alpha".into(),
                    groups: vec![0, 1],
                },
                SourceGroups {
                    source: "beta".into(),
                    groups: vec![1, 2],
                },
                SourceGroups {
                    source: "gamma".into(),
                    groups: vec![0, 1],
                },
            ],
        }]
    );
    // Both groups linked to the same two sources: no source links one and not the other.
    let coins = [
        with_sources(coin("a:0", Unknown, &[]), &[0, 1]),
        with_sources(coin("b:0", Unknown, &[]), &[0, 1]),
        coin("c:0", Unknown, &[]),
    ];
    assert!(keep(&advice::advice(&groups, &coins, &sources, &[])).is_empty());
    // Mixed: one group linked to alpha only, another to alpha and beta — beta links one, not
    // the other.
    let coins = [
        with_sources(coin("a:0", Unknown, &[]), &[0]),
        with_sources(coin("b:0", Unknown, &[]), &[0, 1]),
        coin("c:0", Unknown, &[]),
    ];
    assert_eq!(
        keep(&advice::advice(&groups, &coins, &sources, &[])),
        [AdviceKind::KeepSourcesApart {
            by_source: vec![
                SourceGroups {
                    source: "alpha".into(),
                    groups: vec![0, 1],
                },
                SourceGroups {
                    source: "beta".into(),
                    groups: vec![1],
                },
            ],
        }]
    );
}
