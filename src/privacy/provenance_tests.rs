//! Unit tests for a coin's history (D42, revised by D58) on hand-built histories: every coin
//! spent is followed, largest first (and its tie-breaks); branches that fork again; a shared
//! step (a diamond) kept once; the stop at a coin from outside, per leaf; a coinjoin's gain and
//! its held change; the cap of 50 steps across branches (which steps survive), a consolidation
//! of many coins, and a 10,000-step chain (no stack overflow); spent and pending coins; which
//! findings each step adds; the strict coin reference; and the JSON shape.

use super::coin_tests::{Rows, config, funding, history, tx, tx_n};
use super::provenance::{
    self, CoinHistory, End, GainKind, MAX_STEPS, Role, Step, StepKind, largest_first, parse_coin,
};
use super::tests::{EXT, MINE, MY_CHANGE, W2, addr, settings};
use super::*;
use crate::labels::{LabelIndex, LabelType, Origin};
use serde_json::json;
use std::collections::HashSet;

/// The history of coin `txid:vout` in `rows` with `labels`.
fn history_with(rows: &[Rows], labels: &LabelIndex, coin: &str) -> Option<CoinHistory> {
    let txs = history(rows);
    let ix = history::coins_index(&txs, labels, &config(), &Default::default());
    provenance::history(
        &txs,
        &ix,
        &settings(),
        labels,
        &crate::lightning::channels::ChannelIndex::default(),
        parse_coin(coin).unwrap(),
    )
}

fn history_of(rows: &[Rows], coin: &str) -> CoinHistory {
    history_with(rows, &LabelIndex::default(), coin).expect("a coin of yours")
}

/// The largest coin's line, newest first: step 0, then each first parent.
fn main_line(h: &CoinHistory) -> Vec<&Step> {
    let mut line = Vec::new();
    let mut at = Some(0);
    while let Some(n) = at {
        line.push(&h.steps[n]);
        at = h.steps[n].parents.first().copied();
    }
    line
}

/// Where the largest coin's line stops.
fn end_of(h: &CoinHistory) -> Option<End> {
    main_line(h).last().and_then(|s| s.end)
}

/// The arena's txids, in order.
fn txids(h: &CoinHistory) -> Vec<&str> {
    h.steps.iter().map(|s| s.txid.as_str()).collect()
}

fn kinds(h: &CoinHistory) -> Vec<StepKind> {
    main_line(h).iter().map(|s| s.kind.clone()).collect()
}

fn added(step: &Step) -> Vec<&FindingKind> {
    step.added.iter().map(|n| &n.kind).collect()
}

/// A payment of a round 10,000 from `prev`'s output `vout` (`value` sats) with the rest, less a
/// 1,000 fee, as change to `to`.
fn pay(tag: u8, prev: &Rows, vout: u32, value: i64, to: &str) -> Rows {
    tx(tag)
        .spend(prev, vout)
        .out(10_000, Some(addr('w', 0xa0)), EXT)
        .out(value - 11_000, Some(to.to_string()), MY_CHANGE)
}

// ---------- the main line and the side branches ----------

#[test]
fn every_coin_spent_is_followed_the_largest_first() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    // a1's coin has a history of its own: a payment's change.
    let f0 = funding(1, 90_000, &addr('w', 9));
    let p1 = pay(2, &f0, 0, 90_000, &a1); // 79,000 at a1
    let f2 = funding(3, 70_000, &a2);
    let f3 = funding(4, 20_000, &a3);
    let together = tx(5)
        .spend(&p1, 1)
        .spend(&f2, 0)
        .spend(&f3, 0)
        .out(140_000, Some(addr('w', 0xaa)), EXT)
        .out(28_000, Some(a4), MY_CHANGE);
    let rows = [f0, p1, f2, f3, together];
    let h = history_of(&rows, &rows[4].at(1));
    let s0 = &h.steps[0];
    assert_eq!(s0.kind, StepKind::SpentTogether { count: 3 });
    let roles: Vec<Role> = s0.inputs.iter().map(|c| c.role).collect();
    assert_eq!(
        roles,
        [Role::History, Role::AlsoSpent, Role::AlsoSpent],
        "79,000 is the largest coin"
    );
    // Three branches, largest first; breadth first: the level of the three, then f0.
    assert_eq!(s0.parents, [1, 2, 3]);
    assert_eq!(
        txids(&h),
        [
            &rows[4].txid,
            &rows[1].txid,
            &rows[2].txid,
            &rows[3].txid,
            &rows[0].txid
        ]
    );
    assert_eq!(h.steps[1].parents, [4], "the 79,000 coin's own history");
    assert_eq!(s0.end, None, "every coin it spent is traced");
    // Each leaf carries its own end.
    for leaf in [2, 3, 4] {
        assert!(h.steps[leaf].parents.is_empty());
        assert_eq!(h.steps[leaf].end, Some(End::Outside));
    }
    assert_eq!(h.steps[2].kind, StepKind::Received);
}

#[test]
fn a_branch_is_followed_to_its_own_start() {
    // The smaller coin spent together came from a payment, which came from a funding: both
    // are on its branch (D42 showed only the payment).
    let f0 = funding(1, 30_000, &addr('w', 1));
    let small = pay(2, &f0, 0, 30_000, &addr('w', 2)); // 19,000
    let big = funding(3, 70_000, &addr('w', 3));
    let spend = tx(4)
        .spend(&small, 1)
        .spend(&big, 0)
        .out(50_000, Some(addr('w', 0xaa)), EXT)
        .out(38_000, Some(addr('w', 4)), MY_CHANGE);
    let rows = [f0, small, big, spend];
    let h = history_of(&rows, &rows[3].at(1));
    let branch = &h.steps[h.steps[0].parents[1]];
    assert_eq!(branch.txid, rows[1].txid);
    assert_eq!(branch.kind, StepKind::PaymentWithChange);
    assert_eq!(h.steps[branch.parents[0]].txid, rows[0].txid);
    assert_eq!(h.steps[branch.parents[0]].end, Some(End::Outside));
    assert_eq!(h.steps.len(), 4);
}

#[test]
fn a_branch_that_forks_again_splits_again() {
    // top spends m's change (≈99,000) and f3 (20,000); m merged f1 (60,000) and f2 (50,000).
    let f1 = funding(1, 60_000, &addr('w', 1));
    let f2 = funding(2, 50_000, &addr('w', 2));
    let f3 = funding(3, 20_000, &addr('w', 3));
    let m = tx(4)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(10_000, Some(addr('w', 0xaa)), EXT)
        .out(99_000, Some(addr('w', 4)), MY_CHANGE);
    let top = tx(5)
        .spend(&f3, 0)
        .spend(&m, 1)
        .out(100_000, Some(addr('w', 0xab)), EXT)
        .out(18_000, Some(addr('w', 5)), MY_CHANGE);
    let rows = [f1, f2, f3, m, top];
    let h = history_of(&rows, &rows[4].at(1));
    // Level 1: m (the larger), f3; level 2: m's f1, f2.
    assert_eq!(
        txids(&h),
        [
            &rows[4].txid,
            &rows[3].txid,
            &rows[2].txid,
            &rows[0].txid,
            &rows[1].txid
        ]
    );
    assert_eq!(h.steps[0].parents, [1, 2]);
    assert_eq!(
        h.steps[1].parents,
        [3, 4],
        "the fork splits its branch again"
    );
    assert_eq!(h.steps[1].kind, StepKind::SpentTogether { count: 2 });
    assert!(h.steps[2..].iter().all(|s| s.end == Some(End::Outside)));
}

#[test]
fn a_step_shared_by_two_branches_is_kept_once() {
    // A diamond: f0 paid you two coins; each paid someone (b, c); d spent both changes.
    let f0 = tx(1)
        .foreign(Some(100_000))
        .out(50_000, Some(addr('w', 1)), MINE)
        .out(40_000, Some(addr('w', 2)), MINE);
    let b = pay(2, &f0, 0, 50_000, &addr('w', 3)); // 39,000
    let c = pay(3, &f0, 1, 40_000, &addr('w', 4)); // 29,000
    let d = tx(4)
        .spend(&b, 1)
        .spend(&c, 1)
        .out(60_000, Some(addr('w', 0xaa)), EXT)
        .out(7_000, Some(addr('w', 5)), MY_CHANGE);
    let rows = [f0, b, c, d];
    let h = history_of(&rows, &rows[3].at(1));
    assert_eq!(h.steps.len(), 4, "f0 once, not twice");
    assert_eq!(
        txids(&h),
        [&rows[3].txid, &rows[1].txid, &rows[2].txid, &rows[0].txid]
    );
    assert_eq!(h.steps[0].parents, [1, 2]);
    assert_eq!(h.steps[1].parents, [3]);
    assert_eq!(
        h.steps[2].parents,
        [3],
        "the second branch points at the same entry"
    );
    // The shared step follows the coin it was first reached by (b's, the larger branch).
    assert_eq!(h.steps[3].coin, rows[0].at(0));
    assert_eq!(h.steps[3].end, Some(End::Outside));
    assert_eq!(h.steps[1].end, None);
}

#[test]
fn a_tie_goes_to_the_oldest_coin_then_to_the_smaller_outpoint() {
    // Equal values: the older coin (block 1) wins over the newer (block 3).
    let older = funding(1, 30_000, &addr('w', 1));
    let newer = funding(3, 30_000, &addr('w', 2));
    let spend = tx(5)
        .spend(&newer, 0)
        .spend(&older, 0)
        .out(50_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(addr('w', 3)), MY_CHANGE);
    let rows = [older, newer, spend];
    let h = history_of(&rows, &rows[2].at(1));
    assert_eq!(h.steps[h.steps[0].parents[0]].txid, rows[0].txid);
    assert_eq!(
        h.steps[h.steps[0].parents[1]].txid, rows[1].txid,
        "then the newer"
    );

    // Equal values and one block: the smaller txid:vout wins, whatever the input order.
    let both = tx(1)
        .foreign(Some(70_000))
        .out(30_000, Some(addr('w', 1)), MINE)
        .out(30_000, Some(addr('w', 2)), MINE);
    let spend = tx(2)
        .spend(&both, 1)
        .spend(&both, 0)
        .out(50_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(addr('w', 3)), MY_CHANGE);
    let rows = [both, spend];
    let h = history_of(&rows, &rows[1].at(1));
    let history_input = h.steps[0].inputs.iter().find(|c| c.role == Role::History);
    assert_eq!(
        history_input.unwrap().coin.as_deref(),
        Some(rows[0].at(0).as_str())
    );
    assert_eq!(h.steps[0].parents, [1], "two coins of one step: one parent");

    // A pending coin counts as the newest.
    let stored = funding(3, 30_000, &addr('w', 1));
    let pending = funding(1, 30_000, &addr('w', 2)).pending();
    let spend = tx(4)
        .spend(&pending, 0)
        .spend(&stored, 0)
        .out(50_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(addr('w', 3)), MY_CHANGE)
        .pending();
    let rows = [stored, pending, spend];
    let h = history_of(&rows, &rows[2].at(1));
    assert_eq!(h.steps[h.steps[0].parents[0]].txid, rows[0].txid);
}

#[test]
fn largest_first_compares_by_value_first_and_ignores_coins_not_yours() {
    let rows = [
        funding(1, 10_000, &addr('w', 1)),
        funding(2, 90_000, &addr('w', 2)),
    ];
    let spend = tx(3)
        .spend(&rows[0], 0)
        .foreign(Some(500_000)) // the largest input, someone else's
        .spend(&rows[1], 0)
        .out(1_000, Some(addr('w', 0xaa)), EXT);
    let all = [rows[0].clone(), rows[1].clone(), spend];
    let txs = history(&all);
    let order = largest_first(&txs[2].view.inputs, |_| Some(1));
    assert_eq!(
        order,
        [(rows[1].txid.as_str(), 0), (rows[0].txid.as_str(), 0)]
    );
    assert!(
        largest_first(&txs[0].view.inputs, |_| None).is_empty(),
        "a receive"
    );
}

// ---------- where it stops ----------

#[test]
fn the_history_stops_at_a_coin_from_outside_with_its_origin_and_label() {
    let fund = funding(1, 100_000, &addr('w', 1));
    let rows = [fund.clone(), pay(2, &fund, 0, 100_000, &addr('w', 2))];
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, rows[0].txid.clone(), "Kraken #kyc".into());
    let h = history_with(&rows, &labels, &rows[1].at(1)).unwrap();
    assert_eq!(kinds(&h), [StepKind::PaymentWithChange, StepKind::Received]);
    assert_eq!(end_of(&h), Some(End::Outside));
    let received = main_line(&h)[1];
    assert_eq!(received.label.as_deref(), Some("Kraken #kyc"));
    let followed = received
        .outputs
        .iter()
        .find(|c| c.role == Role::Followed)
        .unwrap();
    assert_eq!(followed.origin, Some(Origin::Kyc));
    assert_eq!(
        received.inputs.iter().map(|c| c.role).collect::<Vec<_>>(),
        [Role::External]
    );
    // The step after it spent that KYC coin: its input says so too.
    let spent = &h.steps[0].inputs[0];
    assert_eq!(
        (spent.role, spent.origin),
        (Role::History, Some(Origin::Kyc))
    );
    assert_eq!(
        spent.label.as_ref().map(|l| l.text.as_str()),
        Some("Kraken #kyc")
    );
}

#[test]
fn the_main_line_is_capped_at_fifty_steps() {
    let mut rows = vec![funding(1, 10_000_000, &addr('w', 1))];
    for n in 0..60u8 {
        let prev = rows.last().unwrap().clone();
        let vout = if n == 0 { 0 } else { 1 };
        let value = 10_000_000 - i64::from(n) * 11_000;
        rows.push(pay(10 + n, &prev, vout, value, &addr('w', 2)));
    }
    let last = rows.last().unwrap().at(1);
    let h = history_of(&rows, &last);
    assert_eq!(main_line(&h).len(), MAX_STEPS);
    assert_eq!(end_of(&h), Some(End::OlderNotShown));
}

#[test]
fn a_ten_thousand_step_chain_neither_overflows_the_stack_nor_shows_more_than_fifty() {
    // One coin moved to yourself 10,000 times (a loop builds it; the walk is a loop too).
    let n = 10_000u32;
    let mut rows = vec![
        tx_n(0)
            .foreign(Some(1_000_000))
            .out(900_000, Some(addr('w', 1)), MINE),
    ];
    for i in 1..=n {
        let next = tx_n(i)
            .spend(rows.last().unwrap(), 0)
            .out(900_000, Some(addr('w', 1)), MINE);
        rows.push(next);
    }
    let last = rows.last().unwrap().at(0);
    let h = history_of(&rows, &last);
    assert_eq!(h.steps.len(), MAX_STEPS);
    assert_eq!(end_of(&h), Some(End::OlderNotShown));
    assert!(main_line(&h).iter().all(|s| s.kind == StepKind::ToYourself));
}

/// A chain of `len` payments starting at a funding of `value` (tags from `tag`): the rows,
/// oldest first; the newest's change is its output 1.
fn chain(tag: u8, len: u8, value: i64, prefix: char) -> Vec<Rows> {
    let mut rows = vec![funding(tag, value, &addr(prefix, 0))];
    for n in 0..len {
        let prev = rows.last().unwrap().clone();
        let vout = if n == 0 { 0 } else { 1 };
        let left = value - i64::from(n) * 11_000;
        rows.push(pay(tag + 1 + n, &prev, vout, left, &addr(prefix, n + 1)));
    }
    rows
}

#[test]
fn the_cap_counts_every_branch_and_keeps_the_newest_of_each() {
    // Two chains of 40 payments (41 steps each with the funding), merged: 83 steps in all.
    let big = chain(1, 40, 2_000_000, 'w');
    let small = chain(60, 40, 1_000_000, 's');
    let merge = tx(120)
        .spend(big.last().unwrap(), 1)
        .spend(small.last().unwrap(), 1)
        .out(100_000, Some(addr('w', 0xaa)), EXT)
        .out(1_000_000, Some(addr('w', 0xab)), MY_CHANGE);
    let mut rows = big.clone();
    rows.extend(small.iter().cloned());
    rows.push(merge);
    let h = history_of(&rows, &rows.last().unwrap().at(1));
    assert_eq!(h.steps.len(), MAX_STEPS, "50 steps across both branches");
    // Breadth first: the merge, then one level at a time, the larger chain first — 25 steps
    // of the larger branch, 24 of the smaller; the oldest of both are left out.
    let line = |first: usize| {
        let mut n = 0;
        let mut at = Some(first);
        while let Some(i) = at {
            n += 1;
            at = h.steps[i].parents.first().copied();
        }
        n
    };
    assert_eq!(h.steps[0].parents.len(), 2);
    assert_eq!(line(h.steps[0].parents[0]), 25);
    assert_eq!(line(h.steps[0].parents[1]), 24);
    let kept: HashSet<&str> = txids(&h).into_iter().collect();
    assert!(
        kept.contains(big[40 - 24].txid.as_str()) && !kept.contains(big[40 - 25].txid.as_str())
    );
    assert!(
        kept.contains(small[40 - 23].txid.as_str()) && !kept.contains(small[40 - 24].txid.as_str())
    );
    // Each cut branch ends in "older steps not shown", on its own last step.
    let leaves: Vec<&Step> = h.steps.iter().filter(|s| s.parents.is_empty()).collect();
    assert_eq!(leaves.len(), 2);
    assert!(leaves.iter().all(|s| s.end == Some(End::OlderNotShown)));
    // Same input, same steps in the same order.
    assert_eq!(history_of(&rows, &rows.last().unwrap().at(1)), h);
}

#[test]
fn a_consolidation_of_many_coins_keeps_the_largest_up_to_the_cap() {
    // 120 coins merged: the step and the 49 largest coins' steps; the rest cut.
    let fundings: Vec<Rows> = (1..=120u8)
        .map(|n| funding(n, 10_000 + i64::from(n) * 100, &addr('w', n)))
        .collect();
    let mut merge = tx(200);
    for f in &fundings {
        merge = merge.spend(f, 0);
    }
    let merge = merge.out(1_000_000, Some(addr('w', 200)), MINE);
    let mut rows = fundings.clone();
    rows.push(merge);
    let h = history_of(&rows, &rows[120].at(0));
    assert_eq!(h.steps.len(), MAX_STEPS);
    assert_eq!(h.steps[0].kind, StepKind::Consolidation { count: 120 });
    assert_eq!(h.steps[0].parents.len(), MAX_STEPS - 1);
    assert_eq!(
        h.steps[0].end,
        Some(End::OlderNotShown),
        "some coins not traced"
    );
    // The largest are kept, largest first: funding 120 (22,000), 119, …, 72.
    let kept: Vec<&str> = h.steps[0]
        .parents
        .iter()
        .map(|&p| h.steps[p].txid.as_str())
        .collect();
    let want: Vec<&str> = (72..=120)
        .rev()
        .map(|n| rows[n - 1].txid.as_str())
        .collect();
    assert_eq!(kept, want);
    assert!(h.steps[1..].iter().all(|s| s.end == Some(End::Outside)));
}

// ---------- coinjoins ----------

/// A generic coinjoin: your 60,000 coin and three of 50,000 from others in; four of 40,000 out
/// (one yours), your 19,000 change and someone's 9,000.
fn generic_join(fund: &Rows) -> Rows {
    let mut join = tx(9).spend(fund, 0);
    for _ in 0..3 {
        join = join.foreign(Some(50_000));
    }
    join = join.out(40_000, Some(addr('w', 7)), MINE);
    for n in 0..3 {
        join = join.out(40_000, Some(addr('w', 0xb0 + n)), EXT);
    }
    join.out(19_000, Some(addr('w', 8)), MY_CHANGE)
        .out(9_000, Some(addr('w', 0xbf)), EXT)
}

#[test]
fn a_coinjoin_gains_privacy_for_its_mixed_coin_and_points_at_the_change_you_hold() {
    let fund = funding(8, 60_000, &addr('w', 6));
    let join = generic_join(&fund);
    let rows = [fund, join];
    let h = history_of(&rows, &rows[1].at(0));
    let s0 = &h.steps[0];
    assert_eq!(
        s0.kind,
        StepKind::Coinjoin {
            coinjoin: CoinjoinKind::Generic,
            equal_outputs: 4
        }
    );
    assert_eq!(s0.gained, Some(GainKind::Mixed));
    assert!(
        !added(s0)
            .iter()
            .any(|k| matches!(k, FindingKind::CoinjoinMixed { .. })),
        "the mix is the gain, not a note"
    );
    assert_eq!(s0.held_change, [rows[1].at(4)], "you still hold its change");
    assert_eq!(kinds(&h)[1], StepKind::Received);

    // The change's own history: no gain; its toxic-change note.
    let h = history_of(&rows, &rows[1].at(4));
    assert_eq!(h.steps[0].gained, None);
    assert!(matches!(
        added(&h.steps[0])[..],
        [FindingKind::ToxicChange { .. }]
    ));
    assert!(
        h.steps[0].held_change.is_empty(),
        "the coin followed isn't pointed at"
    );

    // Once the change is spent, nothing to point at.
    let spend = tx(10)
        .spend(&rows[1], 4)
        .out(18_000, Some(addr('w', 0xcc)), EXT);
    let rows = [rows[0].clone(), rows[1].clone(), spend];
    let h = history_of(&rows, &rows[1].at(0));
    assert!(h.steps[0].held_change.is_empty());
}

#[test]
fn a_five_party_join_is_a_coinjoin_step_for_the_mixed_coin_and_its_change() {
    let fund = funding(8, 1_200_000, &addr('w', 6));
    let mut join = tx(9).spend(&fund, 0);
    for value in [830_000, 2_410_000, 655_000, 910_000] {
        join = join.foreign(Some(value));
    }
    join = join.out(500_000, Some(addr('w', 7)), MINE);
    for k in 0..4 {
        join = join.out(500_000, Some(addr('w', 0xc0 + k)), EXT);
    }
    join = join.out(699_000, Some(addr('w', 8)), MY_CHANGE);
    for (value, tag) in [(330_500, 0xd0), (1_910_700, 0xd1), (155_300, 0xd2)] {
        join = join.out(value, Some(addr('w', tag)), EXT);
    }
    let rows = [fund, join];
    let h = history_of(&rows, &rows[1].at(0));
    let s0 = &h.steps[0];
    assert_eq!(
        s0.kind,
        StepKind::Coinjoin {
            coinjoin: CoinjoinKind::Generic,
            equal_outputs: 5
        }
    );
    assert_eq!(s0.gained, Some(GainKind::Mixed));
    assert_eq!(s0.held_change, [rows[1].at(5)], "you still hold the change");

    // The change's own history: no gain; its toxic-change note.
    let h = history_of(&rows, &rows[1].at(5));
    assert_eq!(
        h.steps[0].kind,
        StepKind::Coinjoin {
            coinjoin: CoinjoinKind::Generic,
            equal_outputs: 5
        }
    );
    assert_eq!(h.steps[0].gained, None);
    assert!(matches!(
        added(&h.steps[0])[..],
        [FindingKind::ToxicChange { .. }]
    ));
}

#[test]
fn a_whirlpool_step_names_its_kind_and_pool() {
    let fund = funding(1, 1_000_500, &addr('w', 1));
    let mut mix = tx(2).spend(&fund, 0);
    for _ in 0..4 {
        mix = mix.foreign(Some(1_000_500));
    }
    mix = mix.out(1_000_000, Some(addr('w', 2)), MINE);
    for n in 0..4 {
        mix = mix.out(1_000_000, Some(addr('w', 0xb0 + n)), EXT);
    }
    let rows = [fund, mix];
    let h = history_of(&rows, &rows[1].at(0));
    assert_eq!(
        h.steps[0].kind,
        StepKind::Coinjoin {
            coinjoin: CoinjoinKind::Whirlpool,
            equal_outputs: 5
        }
    );
    assert_eq!(h.steps[0].gained, Some(GainKind::Mixed));
}

// ---------- spent and pending coins ----------

#[test]
fn a_spent_coin_has_a_history_too() {
    let fund = funding(1, 50_000, &addr('w', 1));
    let spend = tx(2)
        .spend(&fund, 0)
        .out(49_000, Some(addr('w', 0xaa)), EXT);
    let rows = [fund, spend];
    let h = history_of(&rows, &rows[0].at(0));
    assert!(h.coin.spent);
    assert_eq!(kinds(&h), [StepKind::Received]);
    assert_eq!(h.coin.value, Some(50_000));
}

#[test]
fn pending_transactions_are_part_of_the_history() {
    let fund = funding(1, 50_000, &addr('w', 1)).pending();
    let pay = pay(2, &fund, 0, 50_000, &addr('w', 2)).pending();
    let rows = [fund, pay];
    let h = history_of(&rows, &rows[1].at(1));
    assert!(h.coin.pending && !h.coin.spent);
    let line = main_line(&h);
    assert_eq!(line.len(), 2);
    assert!(
        line.iter()
            .all(|s| s.pending && s.time.is_none() && s.height.is_none())
    );
}

#[test]
fn a_coin_not_yours_or_unknown_has_no_history() {
    let fund = funding(1, 50_000, &addr('w', 1));
    let spend = tx(2)
        .spend(&fund, 0)
        .out(49_000, Some(addr('w', 0xaa)), EXT);
    let rows = [fund, spend];
    assert!(
        history_with(&rows, &LabelIndex::default(), &rows[1].at(0)).is_none(),
        "someone else's"
    );
    assert!(
        history_with(&rows, &LabelIndex::default(), &rows[0].at(5)).is_none(),
        "no such output"
    );
    let unknown = format!("{}:0", "ab".repeat(32));
    assert!(
        history_with(&rows, &LabelIndex::default(), &unknown).is_none(),
        "unknown tx"
    );
}

// ---------- the notes each step added ----------

#[test]
fn each_step_adds_the_findings_of_its_own_transaction() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    // a1 receives twice (reuse); one of those coins pays a round amount (change identifiable).
    let f1 = funding(1, 50_000, &a1);
    let f2 = funding(2, 7_000, &a1);
    let p = pay(3, &f1, 0, 50_000, &a2); // change 39,000 at a2
    // That change, tagged KYC, spent with a coin tagged non-KYC from another wallet: merged
    // coins and KYC + non-KYC merged — findings about the whole spend.
    let meetup = tx(4)
        .foreign(Some(30_000))
        .out(25_000, Some(a3), Some((W2, 0)));
    let merge = tx(5)
        .spend(&p, 1)
        .spend(&meetup, 0)
        .out(40_000, Some(addr('w', 0xaa)), EXT)
        .out(23_000, Some(a4), MY_CHANGE);
    let rows = [f1, f2, p, meetup, merge];
    let mut labels = LabelIndex::default();
    labels.insert(
        LabelType::Output,
        rows[2].at(1),
        "Exchange change #kyc".into(),
    );
    labels.insert(LabelType::Output, rows[3].at(0), "Meetup #nokyc".into());
    let h = history_with(&rows, &labels, &rows[4].at(1)).unwrap();
    let line = main_line(&h);
    assert_eq!(line.len(), 3);
    // The merge: merged coins (two wallets: Exposed), KYC + non-KYC, change identifiable.
    let merge_notes = added(line[0]);
    assert!(merge_notes.iter().any(|k| matches!(
        k,
        FindingKind::KycMerge {
            kyc: 1,
            non_kyc: 1,
            ..
        }
    )));
    assert!(
        merge_notes
            .iter()
            .any(|k| matches!(k, FindingKind::MergedCoins { count: 2, .. }))
    );
    assert!(
        merge_notes
            .iter()
            .any(|k| matches!(k, FindingKind::ChangeIdentifiable { .. }))
    );
    assert_eq!(line[0].added[0].level, Level::Exposed, "most serious first");
    // The payment: its change identifiable — and not the reuse of a1, the coin it spent.
    assert!(matches!(
        added(line[1])[..],
        [FindingKind::ChangeIdentifiable { .. }]
    ));
    // The funding: the reuse of a1 belongs here, where the coin was paid to it.
    assert!(matches!(
        added(line[2])[..],
        [FindingKind::AddressReuse { times: 2, .. }]
    ));
    // The second branch (the meetup coin): what its receive added — nothing.
    let branch = &h.steps[line[0].parents[1]];
    assert!(branch.added.is_empty());
    let meetup_in = line[0]
        .inputs
        .iter()
        .find(|c| c.role == Role::AlsoSpent)
        .unwrap();
    assert_eq!(meetup_in.origin, Some(Origin::NonKyc));
}

#[test]
fn a_step_adds_two_sources_together_and_a_non_kyc_deposit() {
    let (a1, a2, a3, a4) = (addr('w', 1), addr('w', 2), addr('w', 3), addr('w', 4));
    let (f1, f2) = (funding(1, 50_000, &a1), funding(2, 40_000, &a2));
    let spend = tx(3)
        .spend(&f1, 0)
        .spend(&f2, 0)
        .out(80_000, Some(addr('w', 0xaa)), EXT)
        .out(9_000, Some(a3), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, f1.txid.clone(), "#kyc:alpha".into());
    labels.insert(LabelType::Tx, f2.txid.clone(), "#kyc:beta".into());
    let rows = [f1, f2, spend];
    let h = history_with(&rows, &labels, &rows[2].at(1)).unwrap();
    assert!(
        added(&h.steps[0])
            .iter()
            .any(|k| matches!(k, FindingKind::SourcesTogether { .. })),
        "{:?}",
        added(&h.steps[0])
    );
    // A named deposit spending a coin marked non-KYC.
    let f3 = funding(4, 60_000, &a4);
    let deposit = tx(5)
        .spend(&f3, 0)
        .out(30_000, Some(addr('w', 0xab)), EXT)
        .out(29_000, Some(addr('w', 5)), MY_CHANGE);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Output, f3.at(0), "#nokyc".into());
    labels.insert(
        LabelType::Tx,
        deposit.txid.clone(),
        "#kyc:exchange-a".into(),
    );
    let rows = [f3, deposit];
    let h = history_with(&rows, &labels, &rows[1].at(1)).unwrap();
    assert!(
        added(&h.steps[0])
            .iter()
            .any(|k| matches!(k, FindingKind::NonKycDeposit { .. })),
        "{:?}",
        added(&h.steps[0])
    );
}

#[test]
fn a_peel_chain_shows_on_the_step_where_it_reaches_three_payments() {
    let fund = funding(1, 100_000, &addr('w', 1));
    let p1 = pay(2, &fund, 0, 100_000, &addr('w', 2));
    let p2 = pay(3, &p1, 1, 89_000, &addr('w', 3));
    let p3 = pay(4, &p2, 1, 78_000, &addr('w', 4));
    let rows = [fund, p1, p2, p3];
    let h = history_of(&rows, &rows[3].at(1));
    let line = main_line(&h);
    assert!(added(line[0]).contains(&&FindingKind::PeelChain {
        length: 3,
        whole_fee_rates: false
    }));
    assert!(
        !added(line[1])
            .iter()
            .any(|k| matches!(k, FindingKind::PeelChain { .. })),
        "two payments in a row are no chain yet"
    );
}

#[test]
fn step_kinds_follow_your_inputs_and_outputs() {
    let (f1, f2, f3) = (
        funding(1, 50_000, &addr('w', 1)),
        funding(2, 40_000, &addr('w', 2)),
        funding(3, 30_000, &addr('w', 3)),
    );
    let consolidate =
        tx(4)
            .spend(&f1, 0)
            .spend(&f2, 0)
            .spend(&f3, 0)
            .out(119_000, Some(addr('w', 4)), MINE);
    let moved = tx(5)
        .spend(&consolidate, 0)
        .out(118_000, Some(addr('w', 5)), Some((W2, 0)));
    let rows = [f1, f2, f3, consolidate, moved];
    let h = history_of(&rows, &rows[4].at(0));
    assert_eq!(
        kinds(&h),
        [
            StepKind::ToYourself,
            StepKind::Consolidation { count: 3 },
            StepKind::Received
        ]
    );
    assert!(matches!(
        added(main_line(&h)[1])[..],
        [FindingKind::Consolidation { count: 3 }]
    ));
}

// ---------- the coin reference ----------

#[test]
fn a_coin_reference_is_parsed_strictly() {
    let txid = "ab".repeat(32);
    assert_eq!(parse_coin(&format!("{txid}:0")), Ok((txid.as_str(), 0)));
    assert_eq!(
        parse_coin(&format!("{txid}:4294967295")),
        Ok((txid.as_str(), u32::MAX))
    );
    for bad in [
        format!("{txid}:4294967296"),
        format!("{txid}:"),
        format!("{txid}:01"),
        format!("{txid}:+1"),
        format!("{txid}:-1"),
        format!("{txid}: 1"),
        format!("{txid}:1:2"),
        format!("{}:0", txid.to_uppercase()),
        format!("{}:0", &txid[1..]),
        txid.clone(),
        String::new(),
    ] {
        assert!(parse_coin(&bad).is_err(), "{bad:?}");
    }
}

// ---------- the JSON ----------

#[test]
fn the_json_shape() {
    let fund = funding(1, 50_000, &addr('w', 1));
    let rows = [fund.clone(), pay(2, &fund, 0, 50_000, &addr('w', 2))];
    let h = history_of(&rows, &rows[1].at(1));
    let v = serde_json::to_value(&h).unwrap();
    assert_eq!(
        v["coin"],
        json!({"txid": rows[1].txid, "vout": 1, "value": 39_000, "address": addr('w', 2),
               "wallet": "wallet1a", "origin": "unknown", "origin_default": false,
               "label": null, "spent": false, "pending": false})
    );
    assert!(
        v.get("end").is_none(),
        "the end is per leaf, not per history"
    );
    let s0 = &v["steps"][0];
    assert_eq!(
        (
            &s0["kind"],
            &s0["coin"],
            &s0["parents"],
            &s0["end"],
            &s0["gained"]
        ),
        (
            &json!("payment_with_change"),
            &json!(rows[1].at(1)),
            &json!([1]),
            &json!(null),
            &json!(null)
        )
    );
    assert_eq!(
        s0["added"],
        json!([{"kind": "change_identifiable", "reasons": ["round_payment"], "level": "caution"}])
    );
    assert_eq!(
        s0["inputs"][0],
        json!({"n": 0, "value": 50_000, "address": addr('w', 1), "role": "history",
               "coin": rows[0].at(0), "origin": "unknown", "label": null})
    );
    assert_eq!(
        s0["outputs"][0],
        json!({"n": 0, "value": 10_000, "address": addr('w', 0xa0), "role": "external",
               "coin": null, "origin": null, "label": null})
    );
    assert_eq!(s0["time"], 1_600_000_000 + 2 * 600);
    let s1 = &v["steps"][1];
    assert_eq!(
        (&s1["kind"], &s1["parents"], &s1["end"]),
        (&json!("received"), &json!([]), &json!("outside"))
    );
    let join = generic_join(&funding(8, 60_000, &addr('w', 6)));
    let rows = [funding(8, 60_000, &addr('w', 6)), join];
    let v = serde_json::to_value(history_of(&rows, &rows[1].at(0))).unwrap();
    assert_eq!(
        (
            &v["steps"][0]["kind"],
            &v["steps"][0]["coinjoin"],
            &v["steps"][0]["equal_outputs"],
            &v["steps"][0]["gained"]
        ),
        (
            &json!("coinjoin"),
            &json!("generic"),
            &json!(4),
            &json!("mixed")
        )
    );
}

// ---------- channel steps (D48) ----------

/// A channel txs index over `rows`: `open` funded the channel at its output 0 (peer 0xa1,
/// 500,000), `close` closed it; `force` closed another channel (its sweep is found by spend).
fn channel_index(
    open: &Rows,
    close: &Rows,
    force: &Rows,
) -> crate::lightning::channels::ChannelIndex {
    use crate::lightning::channels::{ChannelIndex, ChannelTx, Role as R};
    let peer = format!("02{}", "a1".repeat(32));
    let row = |txid: &str, role, point: String| ChannelTx {
        txid: txid.to_string(),
        role,
        channel_point: point,
        peer: peer.clone(),
        capacity: 500_000,
        public: None,
        taproot: None,
    };
    ChannelIndex::new(vec![
        row(&open.txid, R::Open, open.at(0)),
        row(&close.txid, R::Close, open.at(0)),
        row(&force.txid, R::Close, format!("{}:3", "ee".repeat(32))),
    ])
}

/// A coin that came out of a channel: the close spends the channel point — *from a channel*,
/// and the history stops there. The funding tx's change: *channel open*, then on as usual.
/// A sweep of a force close's output: *from a channel* too.
#[test]
fn channel_steps_name_the_open_and_stop_at_the_close() {
    let f0 = funding(1, 1_000_000, &addr('w', 1));
    let open = tx(2)
        .spend(&f0, 0)
        .out(500_000, Some(addr('w', 0xf0)), EXT) // the funding output: not a coin of yours
        .out(499_000, Some(addr('w', 2)), MY_CHANGE);
    let close = tx(3)
        .spend(&open, 0)
        .out(400_000, Some(addr('w', 3)), MINE)
        .out(99_000, Some(addr('w', 0xf1)), EXT);
    let force = tx(4).out(300_000, Some(addr('w', 0xf2)), EXT);
    let sweep = tx(5)
        .spend(&force, 0)
        .out(299_000, Some(addr('w', 5)), MINE);
    let rows = [f0, open, close, force, sweep];
    let channels = channel_index(&rows[1], &rows[2], &rows[3]);
    let txs = history(&rows);
    let labels = LabelIndex::default();
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let walk = |coin: &str| {
        provenance::history(
            &txs,
            &ix,
            &settings(),
            &labels,
            &channels,
            parse_coin(coin).unwrap(),
        )
        .expect("a coin of yours")
    };
    let peer = format!("02{}", "a1".repeat(32));
    let from = StepKind::FromChannel {
        peer: peer.clone(),
        capacity: 500_000,
        channel_point: rows[1].at(0),
    };
    let closed = walk(&rows[2].at(0));
    assert_eq!(kinds(&closed), [from]);
    assert_eq!(end_of(&closed), Some(End::Channel));
    let change = walk(&rows[1].at(1));
    assert_eq!(
        kinds(&change),
        [
            StepKind::ChannelOpen {
                peer: peer.clone(),
                capacity: 500_000,
                channel_point: rows[1].at(0)
            },
            StepKind::Received
        ]
    );
    assert_eq!(end_of(&change), Some(End::Outside));
    let swept = walk(&rows[4].at(0));
    assert!(
        matches!(&kinds(&swept)[..], [StepKind::FromChannel { channel_point, .. }] if channel_point.ends_with(":3"))
    );
    assert_eq!(end_of(&swept), Some(End::Channel));
    // The JSON: the kind's fields flattened into the step, like a coinjoin's.
    let v = serde_json::to_value(&closed).unwrap();
    assert_eq!(v["steps"][0]["kind"], "from_channel");
    assert_eq!(v["steps"][0]["capacity"], 500_000);
    assert_eq!(v["steps"][0]["end"], "channel");
    // Without the channel txs (no node), the same coins are an ordinary history.
    assert_eq!(
        kinds(&history_of(&rows, &rows[2].at(0))),
        [StepKind::Received]
    );
}

/// A payment spending the coin a cooperative close paid you is an ordinary spend: its
/// change's history goes on through it and shows the KYC coin spent beside it, while the
/// close's own coin and a force close's sweep still come from a channel and stop there.
#[test]
fn a_payment_spending_a_close_coin_keeps_going_and_shows_the_kyc_coin_beside_it() {
    let f0 = funding(1, 1_000_000, &addr('w', 1));
    let open = tx(2)
        .spend(&f0, 0)
        .out(500_000, Some(addr('w', 0xf0)), EXT)
        .out(499_000, Some(addr('w', 2)), MY_CHANGE);
    let close = tx(3)
        .spend(&open, 0)
        .out(400_000, Some(addr('w', 3)), MINE)
        .out(99_000, Some(addr('w', 0xf1)), EXT);
    let kyc = funding(6, 300_000, &addr('w', 6));
    let pay = tx(7)
        .spend(&close, 0)
        .spend(&kyc, 0)
        .out(550_000, Some(addr('w', 0xf7)), EXT)
        .out(149_000, Some(addr('w', 7)), MY_CHANGE);
    let force = tx(9)
        .foreign(Some(500_000))
        .out(300_000, Some(addr('s', 9)), EXT);
    let sweep = tx(10)
        .spend(&force, 0)
        .out(299_000, Some(addr('w', 10)), MINE);
    let rows = [
        f0,
        open.clone(),
        close.clone(),
        kyc.clone(),
        pay.clone(),
        force.clone(),
        sweep.clone(),
    ];
    let channels = channel_index(&rows[1], &rows[2], &rows[5]);
    let mut labels = LabelIndex::default();
    labels.insert(LabelType::Tx, kyc.txid.clone(), "Exchange #kyc".into());
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let walk = |coin: &str| {
        provenance::history(
            &txs,
            &ix,
            &settings(),
            &labels,
            &channels,
            parse_coin(coin).unwrap(),
        )
        .expect("a coin of yours")
    };
    let h = walk(&pay.at(1));
    let payment = &h.steps[0];
    assert_eq!(payment.kind, StepKind::SpentTogether { count: 2 });
    assert_eq!(payment.parents.len(), 2);
    let input = |coin: &str| {
        payment
            .inputs
            .iter()
            .find(|c| c.coin.as_deref() == Some(coin))
            .unwrap()
    };
    assert_eq!(input(&close.at(0)).role, Role::History);
    let beside = input(&kyc.at(0));
    assert_eq!(beside.role, Role::AlsoSpent);
    assert_eq!(
        beside.origin,
        Some(Origin::Kyc),
        "the KYC coin spent beside the close's coin"
    );
    let parent = |txid: &str| h.steps.iter().find(|s| s.txid == txid).unwrap();
    assert_eq!(parent(&kyc.txid).kind, StepKind::Received);
    let closed = parent(&close.txid);
    assert!(matches!(
        &closed.kind,
        StepKind::FromChannel { channel_point, .. } if channel_point == &open.at(0)
    ));
    assert_eq!(closed.end, Some(End::Channel));
    // The close's own coin and the force close's sweep still come from a channel and stop.
    let own = walk(&close.at(0));
    assert!(matches!(kinds(&own)[..], [StepKind::FromChannel { .. }]));
    assert_eq!(end_of(&own), Some(End::Channel));
    let swept = walk(&sweep.at(0));
    assert!(matches!(
        &kinds(&swept)[..],
        [StepKind::FromChannel { channel_point, .. }] if channel_point.ends_with(":3")
    ));
    assert_eq!(end_of(&swept), Some(End::Channel));
}

/// A new channel funded with the coin a cooperative close paid you is a channel open: its
/// change's history starts with the open and then follows the close's coin to the channel.
#[test]
fn a_channel_funded_with_a_close_coin_opens_then_shows_where_the_coin_came_from() {
    use crate::lightning::channels::{ChannelIndex, ChannelTx, Role as R};
    let paid = funding(1, 1_000_000, &addr('w', 1));
    let open = tx(2)
        .spend(&paid, 0)
        .out(500_000, Some(addr('s', 2)), EXT)
        .out(499_000, Some(addr('w', 2)), MY_CHANGE);
    let close = tx(3)
        .spend(&open, 0)
        .out(400_000, Some(addr('w', 3)), MINE)
        .out(99_000, Some(addr('w', 0xf1)), EXT);
    let reopen = tx(4)
        .spend(&close, 0)
        .out(300_000, Some(addr('s', 4)), EXT)
        .out(99_000, Some(addr('w', 4)), MY_CHANGE);
    let rows = [paid, open.clone(), close, reopen.clone()];
    let peer = format!("02{}", "a1".repeat(32));
    let row = |txid: &str, role, point: String, capacity| ChannelTx {
        txid: txid.into(),
        role,
        channel_point: point,
        peer: peer.clone(),
        capacity,
        public: None,
        taproot: None,
    };
    let channels = ChannelIndex::new(vec![
        row(&open.txid, R::Open, open.at(0), 500_000),
        row(&rows[2].txid, R::Close, open.at(0), 500_000),
        row(&reopen.txid, R::Open, reopen.at(0), 300_000),
    ]);
    let txs = history(&rows);
    let labels = LabelIndex::default();
    let ix = history::coins_index(&txs, &labels, &config(), &Default::default());
    let h = provenance::history(
        &txs,
        &ix,
        &settings(),
        &labels,
        &channels,
        (&reopen.txid, 1),
    )
    .unwrap();
    assert_eq!(
        kinds(&h),
        [
            StepKind::ChannelOpen {
                peer: peer.clone(),
                capacity: 300_000,
                channel_point: reopen.at(0),
            },
            StepKind::FromChannel {
                peer,
                capacity: 500_000,
                channel_point: open.at(0),
            }
        ]
    );
    assert_eq!(end_of(&h), Some(End::Channel));
}
