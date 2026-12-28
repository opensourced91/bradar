//! What you can do about your coins as they are — pure: a function from the [`Group`]s and the
//! [`CoinPrivacy`] of every unspent coin to a list of [`Advice`], **data only** (a kind, the
//! groups or coins it is about, a [`Level`]); the page writes the sentences.
//!
//! The rules (each at most once, except where said):
//!
//! - [`AdviceKind::NeverMix`] (**Exposed**) — when you hold a set of coins tied to a KYC source
//!   (`Group.kyc`: a coin marked KYC, or one spent in a deposit to a source; spent or not) **and**
//!   a set made only of non-KYC coins: spending them together would carry your identity over to
//!   the non-KYC ones. One per named KYC group; the coins tied to no other share one. Never for
//!   two non-KYC groups, or a group of unknown origin. The named sources of the KYC side are
//!   carried in `sources` when there are any (D67 §5).
//! - [`AdviceKind::KeepApart`] (**Caution**) — a **named** group (two coins or more) that holds
//!   a coin known to a KYC source or an Exposed coin, unless a *never mix* already names it:
//!   whatever is spent with it joins what an observer already knows about it. The named sources
//!   linked to the group are carried in `sources` when there are any.
//! - [`AdviceKind::KeepSourcesApart`] (**Caution**) — when you hold two groups or more linked to
//!   named KYC sources and one of those sources is linked to one group and not to another: one
//!   item, listing the groups of each named source (unlinked coins grouped as in *never mix*).
//! - [`AdviceKind::FreezeDust`] (**Caution**) — your unspent coins with a dust note.
//! - [`AdviceKind::ChangeWithMixed`] (**Caution**) — when you hold coinjoin change and mixed
//!   coinjoin outputs.
//! - [`AdviceKind::MixedTogether`] (**Caution**) — when you hold two mixed coins or more.
//! - [`AdviceKind::CloseInTime`] (**Caution** when a KYC-tied group and a non-KYC one are among
//!   them, else **Note**) — when two of your groups were spent close in time (D52): don't spend
//!   separated groups close together. One, listing every pair the bounded analysis retained; the
//!   report's truncation flag says when that analysis stopped at a bound.
//! - [`AdviceKind::SameAddress`] (**Note**) — coins at one address: already linked, so
//!   spending them together costs nothing more. One per address, dust-noted coins left out
//!   (they stay frozen).
//!
//! Sorted by level, most serious first — a **stable** sort by the derived order of [`Level`],
//! so within a level the advice keeps the order above.

use super::coins::CoinPrivacy;
use super::graph::LinkKind;
use super::groups::{ClosePair, Group};
use super::{FindingKind, Level};
use crate::labels::{Origin, outpoint_ref};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeSet, HashMap, HashSet};

/// One piece of advice: what, about which groups or coins, and how serious. Serialized flat,
/// e.g. `{"kind": "never_mix", "kyc": [0], "non_kyc": [2], "level": "exposed"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Advice {
    /// What to do, with the groups or coins it is about.
    #[serde(flatten)]
    pub kind: AdviceKind,
    /// How much ignoring it would tell an observer.
    pub level: Level,
}

/// What to do. Groups are indexes into the report's `groups`; coins are `txid:vout`, in the
/// order the groups list them. Tagged JSON: the variant in snake case under `"kind"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AdviceKind {
    /// Never spend the `kyc` groups with the `non_kyc` ones.
    NeverMix {
        /// One named group tied to a KYC source — or every unnamed one (single coins).
        kyc: Vec<usize>,
        /// Every group made only of non-KYC coins.
        non_kyc: Vec<usize>,
        /// The named KYC sources of the `kyc` groups, sorted; empty when none is named.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sources: Vec<String>,
    },
    /// Keep this named group apart from your other coins.
    KeepApart {
        /// The group.
        group: usize,
        /// The named KYC sources linked to the group, sorted; empty when none is named.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sources: Vec<String>,
    },
    /// Keep each named source's coins apart (D67 §5).
    KeepSourcesApart {
        /// One entry per named source, sorted by name: the groups linked to it.
        by_source: Vec<SourceGroups>,
    },
    /// Keep these dust coins frozen.
    FreezeDust {
        /// The coins.
        coins: Vec<String>,
    },
    /// Don't spend your coinjoin change with your mixed coins.
    ChangeWithMixed {
        /// The change coins.
        change: Vec<String>,
        /// The mixed coins.
        mixed: Vec<String>,
    },
    /// Don't spend your mixed coins together.
    MixedTogether {
        /// The mixed coins.
        coins: Vec<String>,
    },
    /// Don't spend separated groups close together: these pairs of groups were (D52).
    CloseInTime {
        /// The pairs, as indexes into the report's `groups` (lower first).
        pairs: Vec<[usize; 2]>,
        /// One of the pairs is a KYC-tied group and a non-KYC one.
        kyc: bool,
    },
    /// These coins share one address: already linked, spending them together costs nothing.
    /// Dust-noted coins are never listed (they stay frozen).
    SameAddress {
        /// Their group.
        group: usize,
        /// The coins.
        coins: Vec<String>,
    },
    /// This wallet always puts its change in the same place (D43,
    /// [`super::fingerprint::advice`]): the fix is in the signing wallet.
    ChangePosition {
        /// The wallet's id.
        wallet: String,
        /// Where its change always is.
        position: super::fingerprint::ChangeSide,
    },
}

/// One named KYC source and the groups linked to it, for [`AdviceKind::KeepSourcesApart`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceGroups {
    /// The source's lower-cased name.
    pub source: String,
    /// The groups (indexes into the report's `groups`) linked to it, in the report's order.
    pub groups: Vec<usize>,
}

impl AdviceKind {
    /// How serious it is (module docs).
    pub fn level(&self) -> Level {
        match self {
            AdviceKind::NeverMix { .. } => Level::Exposed,
            AdviceKind::KeepApart { .. }
            | AdviceKind::KeepSourcesApart { .. }
            | AdviceKind::FreezeDust { .. }
            | AdviceKind::ChangeWithMixed { .. }
            | AdviceKind::MixedTogether { .. }
            | AdviceKind::ChangePosition { .. } => Level::Caution,
            AdviceKind::CloseInTime { kyc: true, .. } => Level::Caution,
            AdviceKind::CloseInTime { kyc: false, .. } | AdviceKind::SameAddress { .. } => {
                Level::Note
            }
        }
    }
}

/// The advice for `groups` ([`super::groups::build`]) and `coins` (the same unspent coins,
/// [`super::coins::analyze_with`]), most serious first. `sources` is the report's source list
/// (named sources sorted, then `None` for *Source not named*); `close_in_time` is the
/// one-direction pair list from the same group analysis, before its two page views are emitted.
pub fn advice(
    groups: &[Group],
    coins: &[CoinPrivacy],
    sources: &[Option<String>],
    close_in_time: &[ClosePair<'_>],
) -> Vec<Advice> {
    let by_ref: HashMap<String, &CoinPrivacy> = coins
        .iter()
        .map(|c| (outpoint_ref(&c.txid, c.vout), c))
        .collect();
    // `Option<&&CoinPrivacy>` → `Option<&CoinPrivacy>`: `copied` drops one layer of reference.
    let coin = |r: &str| by_ref.get(r).copied();
    let mut kinds: Vec<AdviceKind> = Vec::new();

    // The named KYC sources linked to the coins of `ids` (groups), sorted: each group's coins'
    // source indexes resolved through the report's `sources` list.
    let named_sources = |ids: &[usize]| -> Vec<String> {
        let mut names = BTreeSet::new();
        for &g in ids {
            if let Some(group) = groups.get(g) {
                for r in &group.coins {
                    if let Some(c) = by_ref.get(r) {
                        for &i in &c.sources {
                            if let Some(Some(name)) = sources.get(i) {
                                names.insert(name.clone());
                            }
                        }
                    }
                }
            }
        }
        names.into_iter().collect()
    };

    // Never mix: KYC-tied sets × sets of non-KYC coins only.
    let non_kyc: Vec<usize> = (0..groups.len())
        .filter(|&g| {
            let group = &groups[g];
            !group.kyc
                && group
                    .coins
                    .iter()
                    .all(|r| coin(r).is_some_and(|c| c.origin == Origin::NonKyc))
        })
        .collect();
    let mut never: HashSet<usize> = HashSet::new();
    if !non_kyc.is_empty() {
        let (named, single): (Vec<usize>, Vec<usize>) = (0..groups.len())
            .filter(|&g| groups[g].kyc)
            .partition(|&g| groups[g].letter.is_some());
        never.extend(&named);
        for g in named {
            kinds.push(AdviceKind::NeverMix {
                kyc: vec![g],
                non_kyc: non_kyc.clone(),
                sources: named_sources(&[g]),
            });
        }
        if !single.is_empty() {
            let names = named_sources(&single);
            kinds.push(AdviceKind::NeverMix {
                kyc: single,
                non_kyc,
                sources: names,
            });
        }
    }

    // Keep apart: a named group tied to a coin known to a KYC source, or holding an Exposed coin.
    for (g, group) in groups.iter().enumerate() {
        let exposed = || {
            group
                .coins
                .iter()
                .any(|r| coin(r).is_some_and(|c| c.level == Some(Level::Exposed)))
        };
        if group.letter.is_some() && !never.contains(&g) && (group.kyc || exposed()) {
            kinds.push(AdviceKind::KeepApart {
                group: g,
                sources: named_sources(&[g]),
            });
        }
    }

    // Keep each source's coins apart: you hold two groups or more linked to named sources, and
    // a named source is linked to one group and not to another. One item lists the groups of
    // each named source; unlinked coins (single-coin groups) are grouped like never mix's side.
    let group_named: Vec<BTreeSet<String>> = (0..groups.len())
        .map(|g| named_sources(&[g]).into_iter().collect())
        .collect();
    let linked: Vec<&BTreeSet<String>> = group_named.iter().filter(|set| !set.is_empty()).collect();
    if linked.len() >= 2 && linked.iter().any(|set| *set != linked[0]) {
        let all: BTreeSet<String> = linked
            .iter()
            .flat_map(|set| (*set).iter().cloned())
            .collect();
        let by_source: Vec<SourceGroups> = all
            .into_iter()
            .map(|source| SourceGroups {
                groups: group_named
                    .iter()
                    .enumerate()
                    .filter(|(_, set)| set.contains(&source))
                    .map(|(g, _)| g)
                    .collect(),
                source,
            })
            .collect();
        kinds.push(AdviceKind::KeepSourcesApart { by_source });
    }

    // The coins with a note of a kind, in the order the groups list them.
    let with_note = |wanted: fn(&FindingKind) -> bool| -> Vec<String> {
        groups
            .iter()
            .flat_map(|g| &g.coins)
            .filter(|r| coin(r).is_some_and(|c| c.notes.iter().any(|n| wanted(&n.kind))))
            .cloned()
            .collect()
    };
    let dust = with_note(|k| matches!(k, FindingKind::Dust { .. }));
    let change = with_note(|k| matches!(k, FindingKind::ToxicChange { .. }));
    let mixed = with_note(|k| matches!(k, FindingKind::CoinjoinMixed { .. }));
    if !dust.is_empty() {
        kinds.push(AdviceKind::FreezeDust { coins: dust });
    }
    if !change.is_empty() && !mixed.is_empty() {
        kinds.push(AdviceKind::ChangeWithMixed {
            change,
            mixed: mixed.clone(),
        });
    }
    if mixed.len() >= 2 {
        kinds.push(AdviceKind::MixedTogether { coins: mixed });
    }

    // Close in time: every pair once from the one-direction analysis.
    let mut pairs: Vec<[usize; 2]> = Vec::new();
    let mut kyc = false;
    for close in close_in_time {
        pairs.push(close.groups);
        kyc |= close.level(groups) == Level::Caution;
    }
    if !pairs.is_empty() {
        kinds.push(AdviceKind::CloseInTime { pairs, kyc });
    }

    // Dust stays frozen: it is left out of the same-address runs below, so no coin is told
    // both to stay frozen and that spending it with its address's other coins is fine.
    let frozen = |r: &str| {
        coin(r).is_some_and(|c| {
            c.notes
                .iter()
                .any(|n| matches!(n.kind, FindingKind::Dust { .. }))
        })
    };
    // Same address: the runs of coins a group lists joined by "same address" (the groups list
    // the coins at one address next to each other). Dust-noted coins are skipped, so a run
    // with fewer than two other coins leaves no advice.
    for (g, group) in groups.iter().enumerate() {
        let mut run: Vec<String> = Vec::new();
        for (k, r) in group.coins.iter().enumerate() {
            let joined = k > 0
                && matches!(group.links.get(k - 1).map(Vec::as_slice),
                            Some([step]) if step.kind == LinkKind::SameAddress);
            if !joined {
                flush_same_address(&mut kinds, g, &mut run);
            }
            if !frozen(r) {
                run.push(r.clone());
            }
        }
        flush_same_address(&mut kinds, g, &mut run);
    }

    let mut advice: Vec<Advice> = kinds
        .into_iter()
        .map(|kind| Advice {
            level: kind.level(),
            kind,
        })
        .collect();
    // Stable: within a level, the order of the rules above.
    advice.sort_by_key(|a| Reverse(a.level));
    advice
}

/// End a run of coins at one address: a [`AdviceKind::SameAddress`] when it holds two or more.
/// `run` is borrowed mutably to be emptied in place (`std::mem::take` leaves an empty `Vec`
/// behind and hands over the old one — no clone).
fn flush_same_address(kinds: &mut Vec<AdviceKind>, group: usize, run: &mut Vec<String>) {
    let coins = std::mem::take(run);
    if coins.len() >= 2 {
        kinds.push(AdviceKind::SameAddress { group, coins });
    }
}
