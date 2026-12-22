//! Which KYC sources are linked to a coin, and why (D67 §3) — pure: from [`HistoryTx`]s, the
//! [`Graph`], the [`HistoryIndex`] and your labels, no SQL, no I/O.
//!
//! **One level.** A source is linked to every coin of a group (D40, D41) in which it directly
//! knows at least one coin, spent or not. A source directly knows a coin when it paid it to you
//! (a withdrawal or a tag on the coin, its address or its transaction), when you paid it (a
//! coin spent in a deposit), when the coin takes the transaction tag of its two-output deposit
//! as its change, or when it is the wallet's default origin ([`Knows`], D67 §2). Plain `#kyc`
//! and a wallet default without a source name name no source: their source is `None` (*Source
//! not named*); a KYC wallet default's named source is that name. The index carries each coin's
//! direct sources ([`HistoryIndex::coin_sources`]); the report carries the distinct names once
//! ([`SourceTable`], [`super::Report::sources`]) and each coin its indexes, so a name is never
//! repeated for every coin.
//!
//! **The reason is per opened coin.** [`reasons`] is called only for the coin the page opens
//! (`GET /api/privacy/sources`): for each source linked to it, it finds the nearest coin that
//! source directly knows (breadth-first over the graph, never a path per coin and source in the
//! report), how that source knows it, and the links on [`Graph::path`] from the opened coin to
//! it. The page writes the words; this module sends data only.

use super::graph::{Graph, LinkKind};
use super::groups::LinkStep;
use super::{HistoryIndex, HistoryTx};
use crate::labels::outpoint_ref;
use serde::Serialize;
use std::collections::{BTreeSet, HashMap, VecDeque};

/// How a KYC source directly knows a coin (D67 §2). Serialized snake case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Knows {
    /// It paid you this coin: a withdrawal, or a tag on the coin, its address or its
    /// transaction (not a deposit's change).
    PaidYou,
    /// You paid it: the coin was spent in a deposit to it.
    Deposit,
    /// The coin is the change of a two-output deposit to it and takes its transaction tag
    /// (its own or its address's tag still decides first).
    DepositChange,
    /// Its wallet's default origin is KYC: the source is the wallet default's named source
    /// when it has one, else `None` (*Source not named*).
    WalletDefault,
}

/// One KYC source that directly knows a coin: its lower-cased name (`None` = Source not named,
/// from plain `#kyc` or a wallet's default) and how it knows the coin.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct KnownSource {
    /// The source's name, or `None` for *Source not named*.
    pub source: Option<String>,
    /// How the source directly knows the coin.
    pub how: Knows,
}

/// The distinct sources, named ones sorted alphabetically, then *Source not named* (`None`)
/// last (D67 §1, §3).
pub fn sorted_names(sources: impl IntoIterator<Item = Option<String>>) -> Vec<Option<String>> {
    let mut named = BTreeSet::new();
    let mut unnamed = false;
    for source in sources {
        match source {
            Some(name) => {
                named.insert(name);
            }
            None => unnamed = true,
        }
    }
    let mut names: Vec<Option<String>> = named.into_iter().map(Some).collect();
    if unnamed {
        names.push(None);
    }
    names
}

/// A KYC source in the privacy report, with the block times of its tagged withdrawals and
/// deposits (D67 §4). Serialized e.g. `{"source": "exchange-a", "first_time": 1600000000,
/// "last_time": 1600006000}`; `source` is `null` for *Source not named* and the times are absent
/// when none is dated (a pending or undated transaction, or a wallet's default only).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceInfo {
    /// The lower-cased source name, or `None` for *Source not named*.
    pub source: Option<String>,
    /// The block time (unix seconds) of its earliest tagged withdrawal or deposit; absent when
    /// none has a block time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_time: Option<u64>,
    /// The block time (unix seconds) of its latest tagged withdrawal or deposit, under the same
    /// rule as `first_time`; absent with none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_time: Option<u64>,
}

/// The KYC sources of one report (D67 §4): those linked to at least one unspent coin, and those
/// linked only to spent coins.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReportSources {
    /// Sources linked to at least one unspent coin, named sorted then *Source not named*; the
    /// indexes match each coin's `sources`.
    pub held: Vec<SourceInfo>,
    /// Sources linked only to spent coins, named sorted then *Source not named*.
    pub spent_only: Vec<SourceInfo>,
}

/// The distinct sources of one report: named sources sorted alphabetically, then the unnamed
/// source (if any), with the small index each coin's `sources` list uses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourceTable {
    names: Vec<Option<String>>,
    index: HashMap<Option<String>, usize>,
}

impl SourceTable {
    /// Build the table from every source that appears in the report.
    pub fn from_sources(sources: impl IntoIterator<Item = Option<String>>) -> Self {
        let names = sorted_names(sources);
        let index = names
            .iter()
            .enumerate()
            .map(|(i, source)| (source.clone(), i))
            .collect();
        SourceTable { names, index }
    }

    /// Consume the table and return its names in index order.
    pub fn into_names(self) -> Vec<Option<String>> {
        self.names
    }

    /// The small index of `source`, when the report has it.
    pub fn index_of(&self, source: &Option<String>) -> Option<usize> {
        self.index.get(source).copied()
    }
}

/// The sources linked to one opened coin (`GET /api/privacy/sources`): for each source, the
/// nearest coin it directly knows, how it knows it, and the links from the opened coin to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CoinSources {
    /// One entry per source linked to the coin: named sources first, then *Source not named*.
    pub sources: Vec<SourceReason>,
}

/// One source linked to an opened coin (D67 §3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SourceReason {
    /// The source's name, or `null` for *Source not named*.
    pub source: Option<String>,
    /// The nearest coin the source directly knows (`txid:vout`); the opened coin itself when
    /// the source directly knows it.
    pub nearest: String,
    /// How that source directly knows `nearest`.
    pub how: Knows,
    /// The links on the graph's path from the opened coin to `nearest`: empty when they are
    /// the same coin, `same_address` (without a txid) when they share an address.
    pub links: Vec<LinkStep>,
}

/// The sources linked to coin `(txid, vout)` and the reason for each, or `None` when that
/// outpoint is not one of your outputs in `txs`. `graph` must be built from `txs`.
pub fn reasons(
    txs: &[HistoryTx<'_>],
    graph: &Graph<'_>,
    index: &HistoryIndex,
    (txid, vout): (&str, u32),
) -> Option<CoinSources> {
    let (target_tx, target_out) = find_coin(txs, txid, vout)?;
    let txs_target = &txs[target_tx];
    let target = &txs_target.view.outputs[target_out];
    let target_node = target.address.and_then(|a| graph.node(a));
    let target_group = target.address.and_then(|a| graph.group(a));
    // Breadth-first from the opened coin's address node: the distance of every node of its
    // group, so each candidate's distance is O(1) (D59: no cap, no path per pair).
    let distances = target_node.map(|start| distances(graph, start));

    // Best candidate per source: its rank and position, and how it is known. The rank prefers
    // the opened coin itself, then another coin at its address, then graph distance.
    type Candidate = ((usize, usize, usize), Knows);
    let mut best: HashMap<Option<String>, Candidate> = HashMap::new();
    for (t, tx) in txs.iter().enumerate() {
        for (o, out) in tx.view.outputs.iter().enumerate() {
            if out.owned.is_none() {
                continue;
            }
            let in_set = match target_group {
                Some(group) => out.address.and_then(|a| graph.group(a)) == Some(group),
                // A coin without an address is alone in its set (D41).
                None => t == target_tx && o == target_out,
            };
            if !in_set {
                continue;
            }
            let direct = index.coin_sources(tx.txid, out.n, out.owned.map(|w| w.wallet));
            if direct.is_empty() {
                continue;
            }
            let rank = if t == target_tx && o == target_out {
                0
            } else {
                let Some(node) = out.address.and_then(|a| graph.node(a)) else {
                    continue;
                };
                let Some(&distance) = distances.as_ref().and_then(|d| d.get(&node)) else {
                    continue;
                };
                distance.saturating_add(1)
            };
            let key = (rank, t, o);
            for known in direct {
                let entry = best.entry(known.source.clone());
                match entry {
                    std::collections::hash_map::Entry::Vacant(v) => {
                        v.insert((key, known.how));
                    }
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        if key < e.get().0 {
                            e.insert((key, known.how));
                        }
                    }
                }
            }
        }
    }

    let mut named: BTreeSet<String> = BTreeSet::new();
    let mut unnamed = false;
    for source in best.keys() {
        match source {
            Some(name) => {
                named.insert(name.clone());
            }
            None => unnamed = true,
        }
    }
    let sources: Vec<Option<String>> = named
        .into_iter()
        .map(Some)
        .chain(unnamed.then_some(None))
        .collect();

    let mut entries = Vec::with_capacity(sources.len());
    for source in sources {
        let Some(&((_, t, o), how)) = best.get(&source) else {
            continue;
        };
        let out = &txs[t].view.outputs[o];
        let nearest = outpoint_ref(txs[t].txid, out.n);
        let links = if t == target_tx && o == target_out {
            Vec::new()
        } else if target_node.is_some() && target_node == out.address.and_then(|a| graph.node(a)) {
            vec![LinkStep {
                kind: LinkKind::SameAddress,
                txid: None,
            }]
        } else {
            match (target_node, out.address.and_then(|a| graph.node(a))) {
                (Some(a), Some(b)) => graph
                    .path(a, b)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|link| LinkStep {
                        kind: link.kind,
                        txid: Some(link.txid.to_string()),
                    })
                    .collect(),
                _ => Vec::new(),
            }
        };
        entries.push(SourceReason {
            source,
            nearest,
            how,
            links,
        });
    }
    Some(CoinSources { sources: entries })
}

/// The position of your owned output `(txid, vout)` in `txs`, or `None` when it isn't one.
fn find_coin(txs: &[HistoryTx<'_>], txid: &str, vout: u32) -> Option<(usize, usize)> {
    for (t, tx) in txs.iter().enumerate() {
        if tx.txid != txid {
            continue;
        }
        if let Some(o) = tx
            .view
            .outputs
            .iter()
            .position(|out| out.n == vout && out.owned.is_some())
        {
            return Some((t, o));
        }
    }
    None
}

/// The graph distance (in links) from `start` to every node in its set: breadth-first, one
/// lookup per edge.
fn distances(graph: &Graph<'_>, start: usize) -> HashMap<usize, usize> {
    let mut distance: HashMap<usize, usize> = HashMap::from([(start, 0)]);
    let mut queue = VecDeque::from([start]);
    while let Some(node) = queue.pop_front() {
        let next_distance = distance
            .get(&node)
            .copied()
            .unwrap_or(0_usize)
            .saturating_add(1);
        for next in graph.neighbours(node) {
            if let std::collections::hash_map::Entry::Vacant(entry) = distance.entry(next) {
                entry.insert(next_distance);
                queue.push_back(next);
            }
        }
    }
    distance
}
