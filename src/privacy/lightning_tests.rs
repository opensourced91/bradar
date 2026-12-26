//! Unit tests for what your Lightning node shows an observer (D50): each node finding firing
//! and not (clearnet, hybrid, onion only, leaf node edge cases, invoice hints, KYC funding by
//! publicity), each coin note (a public or maybe-public funding's change, a close and a sweep,
//! Taproot vs classic read from the chain or the node), the notes merged into the report and a
//! coin's history, the advice, the JSON — and the facts gathered from a real (temporary) store,
//! the KYC origin through each label source and the wallet default.

use super::coin_tests::{Rows, config, funding, history, tx};
use super::lightning::{
    ChannelEnd, Funding, LnAdviceKind, NodeFacts, NodeFindingKind, OpenChannel, coin_notes,
    node_findings,
};
use super::tests::{EXT, MINE, MY_CHANGE, addr, settings};
use super::*;
use crate::labels::{LabelIndex, LabelType, Origin};
use crate::lightning::AddressCounts;
use crate::lightning::channels::{ChannelIndex, ChannelTx, Role};
use crate::lightning::store::InvoiceHints;
use serde_json::json;

fn peer() -> String {
    format!("02{}", "a1".repeat(32))
}

/// A channel-tx row: `txid` did `role` to the channel at `point`, with what the node said.
fn row(
    txid: &str,
    role: Role,
    point: &str,
    public: Option<bool>,
    taproot: Option<bool>,
) -> ChannelTx {
    ChannelTx {
        txid: txid.to_string(),
        role,
        channel_point: point.to_string(),
        peer: peer(),
        capacity: 1_000_000,
        public,
        taproot,
    }
}

fn kinds(findings: &[super::lightning::NodeFinding]) -> Vec<(&NodeFindingKind, Level)> {
    findings.iter().map(|f| (&f.kind, f.level)).collect()
}

fn announced(onion: u32, ipv4: u32, ipv6: u32) -> NodeFacts {
    NodeFacts {
        announced: Some(AddressCounts {
            onion,
            ipv4,
            ipv6,
            other: 0,
        }),
        ..NodeFacts::default()
    }
}

// ---------- the node ----------

#[test]
fn a_clearnet_address_is_exposed_and_with_an_onion_hybrid() {
    let ipv4 = node_findings(&announced(0, 1, 0));
    assert_eq!(
        kinds(&ipv4),
        [(
            &NodeFindingKind::ClearnetAddress { ipv4: 1, ipv6: 0 },
            Level::Exposed
        )]
    );
    let hybrid = node_findings(&announced(1, 0, 2));
    assert_eq!(
        kinds(&hybrid),
        [
            (
                &NodeFindingKind::ClearnetAddress { ipv4: 0, ipv6: 2 },
                Level::Exposed
            ),
            (
                &NodeFindingKind::Hybrid {
                    onion: 1,
                    clearnet: 2
                },
                Level::Caution
            )
        ]
    );
    // Only onion, nothing announced, or an address of another kind: nothing to say; nor
    // before the node answered.
    for facts in [
        announced(2, 0, 0),
        announced(0, 0, 0),
        NodeFacts {
            announced: Some(AddressCounts {
                other: 3,
                ..AddressCounts::default()
            }),
            ..NodeFacts::default()
        },
        NodeFacts::default(),
    ] {
        assert_eq!(node_findings(&facts), [], "{facts:?}");
    }
}

#[test]
fn a_leaf_node_has_one_channel_or_only_private_ones() {
    let open = |private: &[bool]| NodeFacts {
        channels: Some(
            private
                .iter()
                .map(|&private| OpenChannel {
                    private,
                    taproot: None,
                })
                .collect(),
        ),
        ..NodeFacts::default()
    };
    let leaf = |channels, private| {
        vec![(
            NodeFindingKind::LeafNode { channels, private },
            Level::Caution,
        )]
    };
    let owned = |f: Vec<super::lightning::NodeFinding>| {
        f.into_iter().map(|f| (f.kind, f.level)).collect::<Vec<_>>()
    };
    assert_eq!(owned(node_findings(&open(&[false]))), leaf(1, 0));
    assert_eq!(owned(node_findings(&open(&[true]))), leaf(1, 1));
    assert_eq!(owned(node_findings(&open(&[true, true]))), leaf(2, 2));
    assert_eq!(owned(node_findings(&open(&[true, false]))), []);
    assert_eq!(owned(node_findings(&open(&[false, false, false]))), []);
    assert_eq!(owned(node_findings(&open(&[]))), [], "no channel: no leaf");
    assert_eq!(
        node_findings(&NodeFacts::default()),
        [],
        "channels not read"
    );
}

#[test]
fn invoices_with_route_hints_are_a_caution() {
    let facts = |with_hints, latest, unchecked| NodeFacts {
        invoices: InvoiceHints {
            with_hints,
            latest,
            unchecked,
        },
        ..NodeFacts::default()
    };
    assert_eq!(
        kinds(&node_findings(&facts(3, Some(1_700_000_000), 0))),
        [(
            &NodeFindingKind::InvoiceHints {
                invoices: 3,
                latest: 1_700_000_000
            },
            Level::Caution
        )]
    );
    assert_eq!(node_findings(&facts(0, None, 0)), []);
    assert_eq!(
        node_findings(&facts(0, None, 9)),
        [],
        "unchecked is not a finding"
    );
}

#[test]
fn a_public_channel_funded_with_kyc_coins_links_the_node_to_them() {
    let fund = |public, yours: &[Origin]| Funding {
        txid: "aa".repeat(32),
        channel_point: format!("{}:0", "aa".repeat(32)),
        public,
        yours: yours.to_vec(),
    };
    let facts = |fundings| NodeFacts {
        fundings,
        ..NodeFacts::default()
    };
    let link = |channels, maybe_public| {
        vec![(
            NodeFindingKind::KycLink {
                channels,
                maybe_public,
            },
            Level::Caution,
        )]
    };
    let owned = |f: Vec<super::lightning::NodeFinding>| {
        f.into_iter().map(|f| (f.kind, f.level)).collect::<Vec<_>>()
    };
    let kyc = [Origin::NonKyc, Origin::Kyc];
    assert_eq!(
        owned(node_findings(&facts(vec![fund(Some(true), &kyc)]))),
        link(1, 0)
    );
    assert_eq!(
        owned(node_findings(&facts(vec![fund(None, &kyc)]))),
        link(0, 1),
        "unknown publicity: may have been public"
    );
    assert_eq!(
        owned(node_findings(&facts(vec![
            fund(Some(true), &kyc),
            fund(None, &kyc)
        ]))),
        link(1, 1)
    );
    for quiet in [
        fund(Some(false), &kyc),
        fund(Some(true), &[Origin::NonKyc, Origin::Unknown]),
        fund(Some(true), &[]),
    ] {
        assert_eq!(node_findings(&facts(vec![quiet.clone()])), [], "{quiet:?}");
    }
}

// ---------- the coins ----------

/// A funding tx: your coin `from` in, the channel output (`addr('s', …)`, someone's 2-of-2)
/// and your change out.
fn funding_tx(tag: u8, from: &Rows) -> Rows {
    tx(tag)
        .spend(from, 0)
        .out(600_000, Some(addr('s', tag)), EXT)
        .out(390_000, Some(addr('w', tag)), MY_CHANGE)
}

fn notes_of(rows: &[Rows], t: usize, vout: u32, ix: &ChannelIndex) -> Vec<(FindingKind, Level)> {
    let txs = history(rows);
    coin_notes(&txs[t], vout, ix)
        .into_iter()
        .map(|n| (n.kind, n.level))
        .collect()
}

fn public_note(from: ChannelEnd, known: bool, point: &str) -> (FindingKind, Level) {
    (
        FindingKind::LnPublicFunding {
            from,
            known,
            channel_point: point.to_string(),
            peer: peer(),
        },
        Level::Caution,
    )
}

fn close_note(point: &str) -> (FindingKind, Level) {
    (
        FindingKind::LnChannelClose {
            channel_point: point.to_string(),
            peer: peer(),
        },
        Level::Note,
    )
}

#[test]
fn a_public_or_maybe_public_fundings_change_is_noted_a_private_ones_is_not() {
    let paid = funding(1, 1_000_000, &addr('w', 1));
    let open = funding_tx(2, &paid);
    let rows = [paid.clone(), open.clone()];
    let point = open.at(0);
    for (public, want) in [
        (
            Some(true),
            vec![public_note(ChannelEnd::Funding, true, &point)],
        ),
        (None, vec![public_note(ChannelEnd::Funding, false, &point)]),
        (Some(false), vec![]),
    ] {
        let ix = ChannelIndex::new(vec![row(&open.txid, Role::Open, &point, public, None)]);
        assert_eq!(notes_of(&rows, 1, 1, &ix), want, "{public:?}");
        assert_eq!(notes_of(&rows, 0, 0, &ix), [], "an ordinary coin");
    }
    // A batch open: one private channel and one public — the change is tied to the public one.
    let batch = tx(3)
        .spend(&paid, 0)
        .out(300_000, Some(addr('s', 0x31)), EXT)
        .out(300_000, Some(addr('s', 0x32)), EXT)
        .out(390_000, Some(addr('w', 3)), MY_CHANGE);
    let ix = ChannelIndex::new(vec![
        row(&batch.txid, Role::Open, &batch.at(0), Some(false), None),
        row(&batch.txid, Role::Open, &batch.at(1), Some(true), None),
    ]);
    assert_eq!(
        notes_of(&[paid, batch.clone()], 1, 2, &ix),
        [public_note(ChannelEnd::Funding, true, &batch.at(1))]
    );
}

#[test]
fn a_coin_out_of_a_close_is_noted_by_publicity_and_by_what_the_chain_shows() {
    // Someone's funding: the channel output is a P2WSH (classic) or a P2TR (Taproot) script.
    let classic = tx(1)
        .foreign(Some(1_000_000))
        .out(999_000, Some(addr('s', 1)), EXT);
    let taproot = tx(2)
        .foreign(Some(1_000_000))
        .out(999_000, Some(addr('t', 2)), EXT);
    let close = |tag: u8, funding: &Rows| {
        tx(tag)
            .spend(funding, 0)
            .out(640_000, Some(addr('w', tag)), MINE)
            .out(358_000, Some(addr('w', tag + 0x40)), EXT)
    };
    let (c1, c2) = (close(3, &classic), close(4, &taproot));
    let rows = [classic.clone(), taproot.clone(), c1.clone(), c2.clone()];
    let (p1, p2) = (classic.at(0), taproot.at(0));
    let ix = |public: Option<bool>, stored_taproot: Option<bool>| {
        ChannelIndex::new(vec![
            row(&classic.txid, Role::Open, &p1, public, stored_taproot),
            row(&c1.txid, Role::Close, &p1, public, stored_taproot),
            row(&taproot.txid, Role::Open, &p2, public, stored_taproot),
            row(&c2.txid, Role::Close, &p2, public, stored_taproot),
        ])
    };
    // Public and classic: both notes; the chain says classic even if the node said Taproot.
    assert_eq!(
        notes_of(&rows, 2, 0, &ix(Some(true), Some(true))),
        [public_note(ChannelEnd::Close, true, &p1), close_note(&p1)]
    );
    // May have been public, Taproot on the chain: only the public note.
    assert_eq!(
        notes_of(&rows, 3, 0, &ix(None, Some(false))),
        [public_note(ChannelEnd::Close, false, &p2)]
    );
    // Private and classic: only the close.
    assert_eq!(
        notes_of(&rows, 2, 0, &ix(Some(false), None)),
        [close_note(&p1)]
    );
    assert_eq!(notes_of(&rows, 3, 0, &ix(Some(false), None)), []);
}

#[test]
fn a_sweep_is_out_of_a_channel_and_taproot_falls_back_to_the_node() {
    // A force close not in your history (its outputs aren't your addresses); the sweep spends
    // its output into your wallet. The chain doesn't show the channel's script here: what the
    // node said decides, and unknown says nothing.
    let point = format!("{}:0", "ee".repeat(32));
    let force = tx(5)
        .foreign(Some(500_000))
        .out(300_000, Some(addr('s', 5)), EXT);
    let sweep = tx(6)
        .spend(&force, 0)
        .out(299_000, Some(addr('w', 6)), MINE);
    let rows = [force.clone(), sweep];
    let ix = |taproot| {
        ChannelIndex::new(vec![row(
            &force.txid,
            Role::Close,
            &point,
            Some(true),
            taproot,
        )])
    };
    assert_eq!(
        notes_of(&rows, 1, 0, &ix(Some(false))),
        [
            public_note(ChannelEnd::Close, true, &point),
            close_note(&point)
        ]
    );
    assert_eq!(
        notes_of(&rows, 1, 0, &ix(None)),
        [public_note(ChannelEnd::Close, true, &point)]
    );
}

/// The coin a cooperative close paid you keeps its notes, while spending it in a payment takes
/// no channel note on the change; a force close's sweep (a close output that isn't yours) keeps
/// its notes too.
#[test]
fn spending_a_close_coin_that_is_yours_takes_no_channel_note() {
    let paid = funding(1, 1_000_000, &addr('w', 1));
    let open = tx(2)
        .spend(&paid, 0)
        .out(500_000, Some(addr('s', 2)), EXT)
        .out(499_000, Some(addr('w', 2)), MY_CHANGE);
    let close = tx(3)
        .spend(&open, 0)
        .out(400_000, Some(addr('w', 3)), MINE)
        .out(99_000, Some(addr('w', 0x4f)), EXT);
    let kyc = funding(6, 300_000, &addr('w', 6));
    let pay = tx(7)
        .spend(&close, 0)
        .spend(&kyc, 0)
        .out(550_000, Some(addr('w', 0xf7)), EXT)
        .out(149_000, Some(addr('w', 7)), MY_CHANGE);
    let force = tx(8)
        .foreign(Some(500_000))
        .out(300_000, Some(addr('s', 8)), EXT);
    let sweep = tx(9)
        .spend(&force, 0)
        .out(299_000, Some(addr('w', 9)), MINE);
    let rows = [paid, open.clone(), close, kyc, pay, force.clone(), sweep];
    let point = open.at(0);
    let force_point = format!("{}:0", "ee".repeat(32));
    let ix = ChannelIndex::new(vec![
        row(&open.txid, Role::Open, &point, Some(true), None),
        row(&rows[2].txid, Role::Close, &point, Some(true), None),
        row(&force.txid, Role::Close, &force_point, Some(true), None),
    ]);
    assert_eq!(
        notes_of(&rows, 2, 0, &ix),
        [
            public_note(ChannelEnd::Close, true, &point),
            close_note(&point)
        ],
        "the close's coin keeps its notes"
    );
    assert_eq!(
        notes_of(&rows, 4, 1, &ix),
        [],
        "the payment's change takes no channel note"
    );
    assert_eq!(
        notes_of(&rows, 6, 0, &ix),
        [public_note(ChannelEnd::Close, true, &force_point)],
        "a force close's sweep keeps its notes"
    );
}

/// A new channel funded with the coin a cooperative close paid you gets the funding note on its
/// change (not a close's note), and the keep-change-apart advice names it.
#[test]
fn a_channel_funded_with_a_close_coin_gets_the_funding_note_and_advice() {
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
    let channels = ChannelIndex::new(vec![
        row(&open.txid, Role::Open, &open.at(0), Some(false), None),
        row(&rows[2].txid, Role::Close, &open.at(0), Some(false), None),
        row(&reopen.txid, Role::Open, &reopen.at(0), Some(true), None),
    ]);
    let change = reopen.at(1);
    assert_eq!(
        notes_of(&rows, 3, 1, &channels),
        [public_note(ChannelEnd::Funding, true, &reopen.at(0))]
    );
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    let wallets = fingerprint::profiles(&txs);
    let r = report_with(
        &txs,
        &ix,
        &settings(),
        &channels,
        Some(&NodeFacts::default()),
        wallets,
    );
    let coins = r
        .lightning
        .as_ref()
        .unwrap()
        .advice
        .iter()
        .find_map(|a| match &a.kind {
            LnAdviceKind::KeepChangeApart { coins } => Some(coins.clone()),
            _ => None,
        });
    assert_eq!(coins, Some(vec![change]));
}

// ---------- the report ----------

/// A history with a public channel's funding (two coins of yours merged into it) and a
/// classic channel's close paying you, plus its channel index.
fn channel_history() -> (Vec<Rows>, ChannelIndex) {
    let (a, b) = (
        funding(1, 600_000, &addr('w', 1)),
        funding(2, 500_000, &addr('w', 2)),
    );
    let open = tx(3)
        .spend(&a, 0)
        .spend(&b, 0)
        .out(1_000_000, Some(addr('s', 3)), EXT)
        .out(99_000, Some(addr('w', 3)), MY_CHANGE);
    let theirs = tx(4)
        .foreign(Some(800_000))
        .out(799_000, Some(addr('s', 4)), EXT);
    let close = tx(5)
        .spend(&theirs, 0)
        .out(400_000, Some(addr('w', 5)), MINE)
        .out(398_000, Some(addr('w', 0x45)), EXT);
    let ix = ChannelIndex::new(vec![
        row(&open.txid, Role::Open, &open.at(0), Some(true), Some(false)),
        row(&theirs.txid, Role::Open, &theirs.at(0), None, None),
        row(&close.txid, Role::Close, &theirs.at(0), None, None),
    ]);
    (vec![a, b, open, theirs, close], ix)
}

#[test]
fn the_notes_join_the_coins_own_and_the_advice_follows() {
    let (rows, channels) = channel_history();
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    let open = &rows[2];
    let facts = NodeFacts {
        announced: Some(AddressCounts {
            onion: 1,
            ipv4: 1,
            ..AddressCounts::default()
        }),
        fundings: vec![Funding {
            txid: open.txid.clone(),
            channel_point: open.at(0),
            public: Some(true),
            yours: vec![Origin::Kyc, Origin::Unknown],
        }],
        ..NodeFacts::default()
    };
    let wallets = fingerprint::profiles(&txs);
    let r = report_with(
        &txs,
        &ix,
        &settings(),
        &channels,
        Some(&facts),
        wallets.clone(),
    );
    let change = r
        .coins
        .iter()
        .find(|c| c.txid == open.txid && c.vout == 1)
        .unwrap();
    assert_eq!(change.level, Some(Level::Caution));
    assert!(change.notes.iter().any(|n| matches!(
        n.kind,
        FindingKind::LnPublicFunding {
            from: ChannelEnd::Funding,
            known: true,
            ..
        }
    )));
    // Most serious first, whatever was there before.
    assert!(change.notes.windows(2).all(|w| w[0].level >= w[1].level));
    let closed = r.coins.iter().find(|c| c.txid == rows[4].txid).unwrap();
    assert_eq!(
        closed
            .notes
            .iter()
            .map(|n| (&n.kind, n.level))
            .collect::<Vec<_>>(),
        [
            (
                &FindingKind::LnPublicFunding {
                    from: ChannelEnd::Close,
                    known: false,
                    channel_point: rows[3].at(0),
                    peer: peer(),
                },
                Level::Caution
            ),
            (
                &FindingKind::LnChannelClose {
                    channel_point: rows[3].at(0),
                    peer: peer(),
                },
                Level::Note
            )
        ]
    );
    let ln = r.lightning.as_ref().unwrap();
    assert_eq!(
        ln.findings.iter().map(|f| f.level).collect::<Vec<_>>(),
        [Level::Exposed, Level::Caution, Level::Caution],
        "clearnet, hybrid, KYC link"
    );
    assert_eq!(
        ln.advice
            .iter()
            .map(|a| (&a.kind, a.level))
            .collect::<Vec<_>>(),
        [
            (&LnAdviceKind::OnionOnly, Level::Exposed),
            (&LnAdviceKind::FundNonKyc, Level::Caution),
            (
                &LnAdviceKind::PrivateOrTaproot {
                    public: true,
                    classic: true
                },
                Level::Caution
            ),
            (
                &LnAdviceKind::FundOneGroup {
                    txids: vec![open.txid.clone()]
                },
                Level::Caution
            ),
            (
                &LnAdviceKind::KeepChangeApart {
                    coins: vec![open.at(1)]
                },
                Level::Caution
            ),
        ]
    );
    // The JSON: the coin's note like any other, the node's part beside the rest.
    let json = serde_json::to_value(&r).unwrap();
    let note = json["coins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["txid"] == open.txid.as_str() && c["vout"] == 1)
        .unwrap()["notes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["kind"] == "ln_public_funding")
        .unwrap()
        .clone();
    assert_eq!(
        note,
        json!({"kind": "ln_public_funding", "from": "funding", "known": true,
               "channel_point": open.at(0), "peer": peer(), "level": "caution"})
    );
    assert_eq!(
        json["lightning"]["findings"][1],
        json!({"kind": "ln_hybrid", "onion": 1, "clearnet": 1, "level": "caution"})
    );
    assert_eq!(
        json["lightning"]["announced"],
        json!({"onion": 1, "ipv4": 1, "ipv6": 0, "other": 0})
    );
    assert_eq!(
        json["lightning"]["advice"][4],
        json!({"kind": "ln_keep_change_apart", "coins": [open.at(1)], "level": "caution"})
    );
    // Without a node: no `lightning` part, the channel notes still on the coins.
    let bare = report_with(&txs, &ix, &settings(), &channels, None, wallets);
    assert!(
        serde_json::to_value(&bare)
            .unwrap()
            .get("lightning")
            .is_none()
    );
    assert_eq!(bare.coins, r.coins);
}

#[test]
fn only_a_classic_close_advises_taproot_at_note_level() {
    let theirs = tx(4)
        .foreign(Some(800_000))
        .out(799_000, Some(addr('s', 4)), EXT);
    let close = tx(5)
        .spend(&theirs, 0)
        .out(400_000, Some(addr('w', 5)), MINE)
        .out(398_000, Some(addr('w', 0x45)), EXT);
    let channels = ChannelIndex::new(vec![row(
        &close.txid,
        Role::Close,
        &theirs.at(0),
        Some(false),
        None,
    )]);
    let rows = [theirs, close];
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    let wallets = fingerprint::profiles(&txs);
    let r = report_with(
        &txs,
        &ix,
        &settings(),
        &channels,
        Some(&NodeFacts::default()),
        wallets,
    );
    let ln = r.lightning.unwrap();
    assert_eq!(ln.findings, []);
    assert_eq!(
        ln.advice
            .iter()
            .map(|a| (&a.kind, a.level))
            .collect::<Vec<_>>(),
        [(
            &LnAdviceKind::PrivateOrTaproot {
                public: false,
                classic: true
            },
            Level::Note
        )]
    );
}

#[test]
fn a_coins_history_shows_the_lightning_note_at_the_step_that_added_it() {
    let (rows, channels) = channel_history();
    let txs = history(&rows);
    let ix = history::coins_index(&txs, &LabelIndex::default(), &config(), &Default::default());
    let open = &rows[2];
    let h = provenance::history(
        &txs,
        &ix,
        &settings(),
        &LabelIndex::default(),
        &channels,
        (&open.txid, 1),
    )
    .unwrap();
    assert!(h.steps[0].added.iter().any(|n| matches!(
        n.kind,
        FindingKind::LnPublicFunding {
            from: ChannelEnd::Funding,
            ..
        }
    )));
    let close = &rows[4];
    let h = provenance::history(
        &txs,
        &ix,
        &settings(),
        &LabelIndex::default(),
        &channels,
        (&close.txid, 0),
    )
    .unwrap();
    let added: Vec<&FindingKind> = h.steps[0].added.iter().map(|n| &n.kind).collect();
    assert!(matches!(
        added[..],
        [
            FindingKind::LnPublicFunding { known: false, .. },
            FindingKind::LnChannelClose { .. }
        ]
    ));
}

// ---------- the facts, from a real store ----------

/// The funding txs' coins get their origin as everywhere: a coin label, an address label, the
/// label of the tx that paid it, the wallet's default — and a coin with none is unknown. The
/// invoices' hints and the channels' publicity come from the store; the node's addresses and
/// channels from the view.
#[test]
fn the_facts_come_from_the_store_with_each_origin_source() {
    use crate::labels;
    use crate::lightning::history::{Batch, InvoiceStatus};
    use crate::lightning::store::{Mark, store as store_invoices};
    use crate::storage::db_key::DbKey;
    use crate::storage::store::{self, InputRow, OutputRow, OwnedAddress, TxRecord};
    use crate::util::TempPath;

    let path = TempPath::db("privacy_ln_facts");
    let mut conn = store::open(&path, &DbKey::test()).unwrap();
    // Two wallets: one with a KYC default, one without.
    let seg = crate::testing::fake_electrum::segwit_descriptor();
    let tap = crate::testing::fake_electrum::taproot_descriptor();
    let mut cfg = config();
    cfg.wallets = vec![
        crate::wallet::config::Wallet {
            origin: Some(Origin::Kyc),
            ..crate::wallet::config::Wallet::new("Exchange", seg.clone())
        },
        crate::wallet::config::Wallet::new("Own", tap.clone()),
    ];
    let (w_kyc, w_own) = (
        crate::wallet::config::wallet_id(&seg).unwrap(),
        crate::wallet::config::wallet_id(&tap).unwrap(),
    );
    let a: Vec<String> = (1..=5).map(|n| addr('w', n)).collect();
    let owned = |address: &str, wallet: &str| OwnedAddress {
        address: address.to_string(),
        wallet_id: wallet.into(),
        chain: 0,
        index: 0,
    };
    store::record_addresses(
        &mut conn,
        &[
            owned(&a[0], &w_own),
            owned(&a[1], &w_own),
            owned(&a[2], &w_own),
            owned(&a[3], &w_kyc),
            owned(&a[4], &w_own),
        ],
    )
    .unwrap();
    let id = |n: u8| format!("{n:02x}").repeat(32);
    let theirs = addr('w', 0xaa);
    let receive = |n: u8, address: &str| TxRecord {
        txid: id(n),
        height: 100 + i64::from(n),
        block_time: 1_600_000_000,
        fee: Some(1_000),
        vsize: 141,
        version: 2,
        locktime: 0,
        outputs: vec![OutputRow {
            vout: 0,
            value: 100_000,
            address: Some(address.to_string()),
        }],
        inputs: vec![InputRow {
            vin: 0,
            prev_txid: id(0xe0 + n),
            prev_vout: 0,
            spent: Some((101_000, Some(theirs.clone()))),
            sequence: u32::MAX,
            low_r: None,
        }],
    };
    // Five coins received; each funds its own channel (one input each), so each funding's
    // origin comes from one source.
    for n in 1..=5 {
        store::insert_tx_atomic(&mut conn, &receive(n, &a[usize::from(n) - 1])).unwrap();
        let fund = TxRecord {
            txid: id(0x10 + n),
            inputs: vec![InputRow {
                vin: 0,
                prev_txid: id(n),
                prev_vout: 0,
                spent: Some((100_000, Some(a[usize::from(n) - 1].clone()))),
                sequence: u32::MAX,
                low_r: None,
            }],
            outputs: vec![OutputRow {
                vout: 0,
                value: 99_000,
                address: Some(addr('s', n)),
            }],
            ..receive(0x10 + n, &theirs)
        };
        store::insert_tx_atomic(&mut conn, &fund).unwrap();
    }
    labels::store::save(
        &mut conn,
        LabelType::Output,
        &format!("{}:0", id(1)),
        "#kyc",
        None,
    )
    .unwrap();
    labels::store::save(&mut conn, LabelType::Addr, &a[1], "Bitstamp #kyc", None).unwrap();
    labels::store::save(&mut conn, LabelType::Tx, &id(3), "withdrawal #KYC", None).unwrap();
    // 4: the KYC wallet's default; 5: nothing — unknown.
    let node = format!("02{}", "11".repeat(32));
    crate::lightning::store::bind_node(&mut conn, &node).unwrap();
    let rows: Vec<ChannelTx> = (1..=5u8)
        .map(|n| {
            let public = match n {
                1 => Some(true),
                2 => None,
                _ => Some(true),
            };
            row(
                &id(0x10 + n),
                Role::Open,
                &format!("{}:0", id(0x10 + n)),
                public,
                None,
            )
        })
        .collect();
    crate::lightning::channels::store(&mut conn, &node, &rows).unwrap();
    let invoice = |index: u64, hints| crate::lightning::history::Invoice {
        index,
        hash: format!("{index:064x}"),
        amount_msat: 1_000,
        status: InvoiceStatus::Settled,
        created: 1_700_000_000 + i64::try_from(index).unwrap(),
        settled: Some(1_700_000_100),
        expires: 1_700_086_400,
        memo: None,
        keysend: false,
        route_hints: hints,
    };
    store_invoices(
        &mut conn,
        &node,
        &Batch::Invoices(vec![invoice(1, 1), invoice(2, 0), invoice(3, 1)]),
        Mark::Newer,
        1_000,
    )
    .unwrap();

    let mut view = crate::lightning::LightningView {
        node: Some(crate::testing::fake_lnd::demo_node().info),
        channels: Some(crate::testing::fake_lnd::demo_node().channels),
        ..crate::lightning::LightningView::new(crate::lightning::State::NotConfigured)
    };
    let labels = labels::store::index(&conn).unwrap();
    let channels = crate::lightning::channels::index(&conn).unwrap();
    let facts = history::lightning_facts(&conn, &view, &cfg, &labels, &channels).unwrap();
    assert_eq!(
        facts
            .fundings
            .iter()
            .map(|f| (f.public, f.yours.clone()))
            .collect::<Vec<_>>(),
        [
            (Some(true), vec![Origin::Kyc]),     // a coin label
            (None, vec![Origin::Kyc]),           // an address label
            (Some(true), vec![Origin::Kyc]),     // the paying tx's label
            (Some(true), vec![Origin::Kyc]),     // the wallet's default
            (Some(true), vec![Origin::Unknown])  // nothing
        ]
    );
    assert_eq!(
        facts.invoices,
        InvoiceHints {
            with_hints: 2,
            latest: Some(1_700_000_003),
            unchecked: 0
        }
    );
    assert_eq!(facts.announced.unwrap().onion, 1);
    assert_eq!(facts.channels.as_ref().unwrap().len(), 3);
    let link = node_findings(&facts)
        .into_iter()
        .find(|f| matches!(f.kind, NodeFindingKind::KycLink { .. }))
        .unwrap();
    assert_eq!(
        link.kind,
        NodeFindingKind::KycLink {
            channels: 3,
            maybe_public: 1
        }
    );
    // Before the node answered: no addresses, no channels — the stored facts still count.
    view.node = None;
    view.channels = None;
    let early = history::lightning_facts(&conn, &view, &cfg, &labels, &channels).unwrap();
    assert_eq!((early.announced, early.channels), (None, None));
    assert_eq!(early.fundings.len(), 5);

    // With a node configured but not answered yet, the findings stored data supports (invoice
    // hints, KYC link) are shown and never also listed as Not checked; the node-only ones are.
    cfg.lightning = Some(crate::wallet::config::LightningConfig {
        kind: crate::lightning::NodeKind::Lnd,
        onion: crate::testing::fake_electrum::FAKE_ONION.into(),
        port: 8080,
        macaroon: zeroize::Zeroizing::new(String::new()),
        rune: None,
        cert: None,
    });
    view.unavailable.push(crate::lightning::Unavailable {
        feature: "invoices",
        reason: "Your macaroon doesn't allow ListInvoices, so your invoices aren't shown.".into(),
    });
    let waiting = history::lightning_facts(&conn, &view, &cfg, &labels, &channels).unwrap();
    let shown: Vec<&str> = node_findings(&waiting)
        .iter()
        .map(|f| f.kind.tag())
        .collect();
    assert!(
        shown.contains(&"ln_invoice_hints") && shown.contains(&"ln_kyc_link"),
        "{shown:?}"
    );
    let not_checked: Vec<&str> = waiting.unavailable.iter().map(|u| u.kind).collect();
    assert!(
        !not_checked.contains(&"ln_invoice_hints") && !not_checked.contains(&"ln_kyc_link"),
        "{not_checked:?}"
    );
    assert!(
        not_checked.contains(&"ln_clearnet_address")
            && not_checked.contains(&"ln_hybrid")
            && not_checked.contains(&"ln_leaf_node"),
        "{not_checked:?}"
    );
}
