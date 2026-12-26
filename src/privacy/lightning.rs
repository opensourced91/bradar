//! What your Lightning node shows an observer (D50) — pure: from [`NodeFacts`] (gathered by
//! [`super::history::lightning_facts`]), your history's [`HistoryTx`]s and the channel txs
//! ([`ChannelIndex`]), no SQL, no I/O, no network.
//!
//! ```text
//!   the node's announced addresses ─► AddressCounts ─┐
//!   open channels (private, Taproot) ────────────────┼─► NodeFacts ─► node_findings ─►
//!   invoice route hints (from stored invoices) ─────┤   + unavailable ─► the "Your Lightning node"
//!   funding txs' inputs (origins) ───────────────────┘   + advice ─► section (and the count on
//!                                                                    the Lightning tab)
//!   ln_channel_txs (public, taproot) ─► coin_notes ─► merged into each coin's notes (Coins,
//!                                                     groups, a coin's history)
//! ```
//!
//! A finding whose source the node doesn't provide (or a credential doesn't allow) is reported
//! in [`NodeFacts::unavailable`], never silently dropped as fine (D62). `ChannelCounts.taproot`
//! is `None` when the node doesn't report the type (Core Lightning), not zero classic channels.
//!
//! **Node findings** (the node itself, not a coin):
//! - [`NodeFindingKind::ClearnetAddress`] (**Exposed**) — the node announces a clearnet IP:
//!   anyone can locate it.
//! - [`NodeFindingKind::Hybrid`] (**Caution**) — an onion **and** a clearnet address: whoever
//!   sees one can tie it to the other. (Only an onion is fine: not a finding; the report's
//!   [`LightningReport::announced`] lets the page say so.)
//! - [`NodeFindingKind::LeafNode`] (**Caution**) — exactly one open channel, or only private
//!   ones: every payment through it starts or ends at your node.
//! - [`NodeFindingKind::InvoiceHints`] (**Caution**) — invoices you issued carried route
//!   hints, which name a private channel to whoever is shown the invoice.
//! - [`NodeFindingKind::KycLink`] (**Caution**) — a public (or maybe public) channel funded
//!   with coins of KYC origin (D40's rules: a label tag, else the wallet's default).
//!
//! **Coin notes** ([`coin_notes`], merged into the coins' own notes):
//! - [`FindingKind::LnPublicFunding`] (**Caution**) — the coin is the change of a public channel's
//!   funding, or came out of such a channel's close (or the sweep of one); a channel closed
//!   before its publicity was recorded *may have been public* — never assumed private.
//! - [`FindingKind::LnChannelClose`] (**Note**) — the coin came out of the close of a
//!   **classic** channel: its 2-of-2 script shows on the chain. Taproot or classic is read from
//!   the chain first (the script type of the funding output the close spends), else from what
//!   the node said while the channel was open; unknown → nothing said.
//!
//! The funding tx's own merge of your coins is already a finding (common-input ownership,
//! D37) — no second one here.

use super::coins::{CoinNote, CoinPrivacy};
use super::{FindingKind, HistoryTx, Level, ScriptType};
use crate::labels::{Origin, outpoint_ref};
use crate::lightning::AddressCounts;
use crate::lightning::channels::{ChannelIndex, ChannelTag};
use crate::lightning::store::InvoiceHints;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::BTreeSet;

/// One open channel, as the findings need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenChannel {
    /// Not announced to the network.
    pub private: bool,
    /// Taproot (`true`) or classic; `None` = the node didn't say.
    pub taproot: Option<bool>,
}

/// One channel your node funded, with the origins of your coins its funding tx spent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Funding {
    /// The funding tx.
    pub txid: String,
    /// The channel's outpoint, `txid:vout`.
    pub channel_point: String,
    /// Announced (`Some(true)`), private, or not known (`None`: may have been public).
    pub public: Option<bool>,
    /// The effective origin of each coin of yours the funding tx spent (empty: the tx isn't in
    /// your history, or spent none of your watched coins).
    pub yours: Vec<Origin>,
}

/// Everything the node findings read, gathered before any rule runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NodeFacts {
    /// The node's announced addresses, by kind; `None` = the node hasn't answered yet.
    pub announced: Option<AddressCounts>,
    /// The open channels; `None` = not read (not answered yet, or the credential doesn't allow
    /// it).
    pub channels: Option<Vec<OpenChannel>>,
    /// Your stored invoices' route hints.
    pub invoices: InvoiceHints,
    /// Every channel your node funded (from the stored channel txs).
    pub fundings: Vec<Funding>,
    /// Findings that couldn't be checked from the data this node provides, with the reason
    /// (D62: a finding with no Core Lightning source is reported unavailable, never as fine).
    pub unavailable: Vec<UnavailableFinding>,
}

/// A D50 node finding that couldn't be checked, and why: a backend with no source for it (D62)
/// or a read its credential doesn't allow. The `kind` uses the same tag as the finding's
/// [`NodeFindingKind`] variant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnavailableFinding {
    /// The finding's tag, e.g. `"ln_invoice_hints"`.
    pub kind: &'static str,
    /// What the user can read about why it isn't checked.
    pub reason: String,
}

/// One thing an observer could learn from your node. Tagged JSON like a [`super::Finding`],
/// e.g. `{"kind": "ln_hybrid", "onion": 1, "clearnet": 1, "level": "caution"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NodeFinding {
    /// What was found, with its data.
    #[serde(flatten)]
    pub kind: NodeFindingKind,
    /// How much it tells an observer.
    pub level: Level,
}

/// What a node finding is (module docs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind")]
pub enum NodeFindingKind {
    /// The node announces clearnet IP addresses.
    #[serde(rename = "ln_clearnet_address")]
    ClearnetAddress {
        /// How many IPv4 addresses.
        ipv4: u32,
        /// How many IPv6 addresses.
        ipv6: u32,
    },
    /// The node announces an onion and a clearnet address.
    #[serde(rename = "ln_hybrid")]
    Hybrid {
        /// How many onion addresses.
        onion: u32,
        /// How many clearnet IP addresses.
        clearnet: u32,
    },
    /// One open channel, or only private ones.
    #[serde(rename = "ln_leaf_node")]
    LeafNode {
        /// Open channels.
        channels: u32,
        /// How many of them are private.
        private: u32,
    },
    /// Invoices you issued carried route hints.
    #[serde(rename = "ln_invoice_hints")]
    InvoiceHints {
        /// How many invoices.
        invoices: u32,
        /// When the newest was made (unix seconds).
        latest: i64,
    },
    /// Public channels funded with KYC coins.
    #[serde(rename = "ln_kyc_link")]
    KycLink {
        /// Channels known to be public.
        channels: u32,
        /// Channels that may have been public (closed before it was recorded).
        maybe_public: u32,
    },
}

impl NodeFindingKind {
    /// Its JSON tag, e.g. `"ln_invoice_hints"`.
    pub fn tag(&self) -> &'static str {
        match self {
            NodeFindingKind::ClearnetAddress { .. } => "ln_clearnet_address",
            NodeFindingKind::Hybrid { .. } => "ln_hybrid",
            NodeFindingKind::LeafNode { .. } => "ln_leaf_node",
            NodeFindingKind::InvoiceHints { .. } => "ln_invoice_hints",
            NodeFindingKind::KycLink { .. } => "ln_kyc_link",
        }
    }

    /// How serious it is (module docs).
    pub fn level(&self) -> Level {
        match self {
            NodeFindingKind::ClearnetAddress { .. } => Level::Exposed,
            NodeFindingKind::Hybrid { .. }
            | NodeFindingKind::LeafNode { .. }
            | NodeFindingKind::InvoiceHints { .. }
            | NodeFindingKind::KycLink { .. } => Level::Caution,
        }
    }
}

/// Where a coin with a Lightning note comes from ([`FindingKind::LnPublicFunding`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelEnd {
    /// The change of the tx that funded the channel.
    Funding,
    /// Out of the channel's close (or the sweep of one of its outputs).
    Close,
}

/// What you can do about your node. Tagged JSON like [`super::advice::Advice`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LnAdvice {
    /// What to do, with what it is about.
    #[serde(flatten)]
    pub kind: LnAdviceKind,
    /// How much ignoring it would tell an observer.
    pub level: Level,
}

/// What to do — each only when a finding or a note makes it relevant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind")]
pub enum LnAdviceKind {
    /// Fund channels with non-KYC coins ([`NodeFindingKind::KycLink`]).
    #[serde(rename = "ln_fund_non_kyc")]
    FundNonKyc,
    /// Announce only your onion address ([`NodeFindingKind::ClearnetAddress`]).
    #[serde(rename = "ln_onion_only")]
    OnionOnly,
    /// Prefer private or Taproot channels — `public`: a coin of yours is tied to a public
    /// channel; `classic`: a coin of yours came out of a classic channel's close.
    #[serde(rename = "ln_private_or_taproot")]
    PrivateOrTaproot {
        /// A [`FindingKind::LnPublicFunding`] note on a coin you hold.
        public: bool,
        /// A [`FindingKind::LnChannelClose`] note on a coin you hold.
        classic: bool,
    },
    /// Don't fund a channel with coins from separate groups: these funding txs spent two or
    /// more of your coins together.
    #[serde(rename = "ln_fund_one_group")]
    FundOneGroup {
        /// The funding txs.
        txids: Vec<String>,
    },
    /// Keep the change of a public channel's funding apart from your other coins.
    #[serde(rename = "ln_keep_change_apart")]
    KeepChangeApart {
        /// The coins (`txid:vout`) you still hold.
        coins: Vec<String>,
    },
}

/// The `lightning` part of `GET /api/privacy`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LightningReport {
    /// The announced addresses by kind; `None` until the node answers.
    pub announced: Option<AddressCounts>,
    /// The open channels counted; `None` when not read.
    pub channels: Option<ChannelCounts>,
    /// Invoices stored before their route hints were recorded (a rescan fetches them).
    pub invoices_unchecked: u32,
    /// The node findings, most serious first.
    pub findings: Vec<NodeFinding>,
    /// Findings that couldn't be checked, with why (D62); omitted when empty.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unavailable: Vec<UnavailableFinding>,
    /// What you can do, most serious first.
    pub advice: Vec<LnAdvice>,
}

/// The open channels, counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ChannelCounts {
    /// Announced to the network.
    pub public: u32,
    /// Not announced.
    pub private: u32,
    /// Taproot channels (of either kind); `None` when the node doesn't report the type (Core
    /// Lightning has no Taproot marker, D62 §6), never read as zero classic channels.
    pub taproot: Option<u32>,
}

/// A `usize` count as a `u32` for the JSON (saturating: no node has 4 billion of anything).
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// The findings about your node (module docs), most serious first.
pub fn node_findings(facts: &NodeFacts) -> Vec<NodeFinding> {
    let mut kinds = Vec::new();
    if let Some(a) = facts.announced
        && a.clearnet() > 0
    {
        kinds.push(NodeFindingKind::ClearnetAddress {
            ipv4: a.ipv4,
            ipv6: a.ipv6,
        });
        if a.onion > 0 {
            kinds.push(NodeFindingKind::Hybrid {
                onion: a.onion,
                clearnet: a.clearnet(),
            });
        }
    }
    if let Some(channels) = &facts.channels {
        let private = count(channels.iter().filter(|c| c.private).count());
        let total = count(channels.len());
        if total == 1 || (total > 0 && private == total) {
            kinds.push(NodeFindingKind::LeafNode {
                channels: total,
                private,
            });
        }
    }
    if let (n @ 1.., Some(latest)) = (facts.invoices.with_hints, facts.invoices.latest) {
        kinds.push(NodeFindingKind::InvoiceHints {
            invoices: n,
            latest,
        });
    }
    let kyc = |public: Option<bool>| {
        count(
            facts
                .fundings
                .iter()
                .filter(|f| f.public == public && f.yours.contains(&Origin::Kyc))
                .count(),
        )
    };
    let (channels, maybe_public) = (kyc(Some(true)), kyc(None));
    if channels + maybe_public > 0 {
        kinds.push(NodeFindingKind::KycLink {
            channels,
            maybe_public,
        });
    }
    let mut findings: Vec<NodeFinding> = kinds
        .into_iter()
        .map(|kind| NodeFinding {
            level: kind.level(),
            kind,
        })
        .collect();
    findings.sort_by_key(|f| Reverse(f.level)); // stable: the order above within a level
    findings
}

/// The Lightning notes of your coin `vout` of `tx` (module docs): a funding's change, or a
/// coin out of a close. Empty for any other coin.
///
/// Borrowing: `tx` and `channels` are only read; the notes own their strings (copied from the
/// [`ChannelTag`]s the index hands out), so they outlive both.
pub fn coin_notes(tx: &HistoryTx<'_>, vout: u32, channels: &ChannelIndex) -> Vec<CoinNote> {
    let note = |kind: FindingKind| CoinNote {
        level: match &kind {
            FindingKind::LnChannelClose { .. } => Level::Note,
            _ => Level::Caution,
        },
        kind,
    };
    // Out of a channel: the close spends the channel point (its input shows the funding
    // output's script), or a sweep spends a close's output that isn't yours, or the tx is a
    // recorded close.
    let from_channel = tx
        .view
        .inputs
        .iter()
        .find_map(|c| {
            let (txid, n) = c.spends?;
            channels
                .channel_at(txid, n)
                .map(|tag| (tag, Some(c.script)))
        })
        .or_else(|| {
            // A close's output that is already yours is an ordinary coin: spending it is no
            // sweep and takes no channel note of its own.
            tx.view
                .inputs
                .iter()
                .filter(|c| c.owned.is_none())
                .find_map(|c| channels.close(c.spends?.0).map(|tag| (tag, None)))
        })
        .or_else(|| {
            // A recorded close: its input on the channel point still shows the script.
            let tag = channels.close(tx.txid)?;
            let script = tx.view.inputs.iter().find_map(|c| {
                let (txid, n) = c.spends?;
                (outpoint_ref(txid, n) == tag.channel_point).then_some(c.script)
            });
            Some((tag, script))
        });
    if let Some((tag, script)) = from_channel {
        let mut notes = Vec::new();
        let public = channels.public(&tag.channel_point);
        if public != Some(false) {
            notes.push(note(FindingKind::LnPublicFunding {
                from: ChannelEnd::Close,
                known: public.is_some(),
                channel_point: tag.channel_point.clone(),
                peer: tag.peer.clone(),
            }));
        }
        let taproot = match script {
            Some(ScriptType::P2wsh) => Some(false),
            Some(ScriptType::P2tr) => Some(true),
            _ => channels.taproot(&tag.channel_point),
        };
        if taproot == Some(false) {
            notes.push(note(FindingKind::LnChannelClose {
                channel_point: tag.channel_point,
                peer: tag.peer,
            }));
        }
        return notes;
    }
    // A funding's change: the "most public" of the channels the tx funds (a batch funds several).
    let funded: Vec<(ChannelTag, Option<bool>)> = channels
        .opens(tx.txid)
        .filter(|tag| tag.channel_point != outpoint_ref(tx.txid, vout))
        .map(|tag| {
            let public = channels.public(&tag.channel_point);
            (tag, public)
        })
        .collect();
    let pick = funded
        .iter()
        .find(|(_, p)| *p == Some(true))
        .or_else(|| funded.iter().find(|(_, p)| p.is_none()));
    pick.map(|(tag, public)| {
        note(FindingKind::LnPublicFunding {
            from: ChannelEnd::Funding,
            known: public.is_some(),
            channel_point: tag.channel_point.clone(),
            peer: tag.peer.clone(),
        })
    })
    .into_iter()
    .collect()
}

/// Add `tx`'s Lightning notes to `coin` (one of its outputs) and set its level again: the notes
/// stay most serious first (a stable sort), the level the most serious of them.
///
/// Borrowing: `coin` is `&mut` — changed in place, nothing copied; `tx` and `channels` are `&`.
pub fn add_notes(coin: &mut CoinPrivacy, tx: &HistoryTx<'_>, channels: &ChannelIndex) {
    let notes = coin_notes(tx, coin.vout, channels);
    if notes.is_empty() {
        return;
    }
    coin.notes.extend(notes);
    coin.notes.sort_by_key(|n| Reverse(n.level));
    coin.level = coin.notes.iter().map(|n| n.level).max();
}

/// The advice for your node and your coins (`coins` with their Lightning notes already added),
/// most serious first.
pub fn advice(facts: &NodeFacts, findings: &[NodeFinding], coins: &[CoinPrivacy]) -> Vec<LnAdvice> {
    let mut kinds = Vec::new();
    let found = |want: fn(&NodeFindingKind) -> bool| findings.iter().any(|f| want(&f.kind));
    if found(|k| matches!(k, NodeFindingKind::KycLink { .. })) {
        kinds.push(LnAdviceKind::FundNonKyc);
    }
    if found(|k| matches!(k, NodeFindingKind::ClearnetAddress { .. })) {
        kinds.push(LnAdviceKind::OnionOnly);
    }
    let notes = || coins.iter().flat_map(|c| c.notes.iter().map(|n| &n.kind));
    let public = notes().any(|k| matches!(k, FindingKind::LnPublicFunding { .. }));
    let classic = notes().any(|k| matches!(k, FindingKind::LnChannelClose { .. }));
    if public || classic {
        kinds.push(LnAdviceKind::PrivateOrTaproot { public, classic });
    }
    // A BTreeSet: each funding tx once (a batch open is several channels), in txid order.
    let merged: BTreeSet<&str> = facts
        .fundings
        .iter()
        .filter(|f| f.yours.len() >= 2)
        .map(|f| f.txid.as_str())
        .collect();
    if !merged.is_empty() {
        kinds.push(LnAdviceKind::FundOneGroup {
            txids: merged.into_iter().map(str::to_string).collect(),
        });
    }
    let change: Vec<String> = coins
        .iter()
        .filter(|c| {
            c.notes.iter().any(|n| {
                matches!(
                    n.kind,
                    FindingKind::LnPublicFunding {
                        from: ChannelEnd::Funding,
                        ..
                    }
                )
            })
        })
        .map(|c| outpoint_ref(&c.txid, c.vout))
        .collect();
    if !change.is_empty() {
        kinds.push(LnAdviceKind::KeepChangeApart { coins: change });
    }
    let mut advice: Vec<LnAdvice> = kinds
        .into_iter()
        .map(|kind| LnAdvice {
            level: match &kind {
                LnAdviceKind::OnionOnly => Level::Exposed,
                LnAdviceKind::PrivateOrTaproot { public: false, .. } => Level::Note,
                _ => Level::Caution,
            },
            kind,
        })
        .collect();
    advice.sort_by_key(|a| Reverse(a.level));
    advice
}

/// The `lightning` part of the report: the node findings, the advice, the counts the page
/// states (an onion-only node is told it is fine from `announced`).
pub fn report(facts: &NodeFacts, coins: &[CoinPrivacy]) -> LightningReport {
    let findings = node_findings(facts);
    let advice = advice(facts, &findings, coins);
    LightningReport {
        announced: facts.announced,
        channels: facts.channels.as_ref().map(|cs| ChannelCounts {
            public: count(cs.iter().filter(|c| !c.private).count()),
            private: count(cs.iter().filter(|c| c.private).count()),
            taproot: if !cs.is_empty() && cs.iter().all(|c| c.taproot.is_none()) {
                None
            } else {
                Some(count(cs.iter().filter(|c| c.taproot == Some(true)).count()))
            },
        }),
        invoices_unchecked: facts.invoices.unchecked,
        findings,
        unavailable: facts.unavailable.clone(),
        advice,
    }
}
