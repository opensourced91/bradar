//! The groups the Privacy tab shows — pure: from the [`Graph`], the unspent coins and the
//! [`HistoryIndex`], no SQL, no I/O.
//!
//! A **group** is the unspent coins of one set of the graph: coins an observer could link to
//! one owner. Every unspent coin is in exactly one group; a coin linked to no other unspent coin
//! (or without an address) is a group of its own.
//!
//! - **Letters.** Groups of two coins or more are named `A`, `B`, `C`… (then `AA`, `AB`…) in
//!   the order of **their oldest coin**: the lowest block height first, pending coins last, ties
//!   broken by the coin's `txid:vout` — never by value, which would give away which group is
//!   the largest while amounts are hidden. Groups of one coin come after them, unnamed, in the
//!   same order. The letters are recomputed on every request.
//! - **Order inside a group** — a walk (depth-first, preorder) of the group's spanning tree
//!   ([`Graph::path`]), from the address of its oldest coin, following links in the order they
//!   were found; the coins at one address are listed together, oldest first. Neighbours in a
//!   tree walk are close to each other, so the explanation between two listed coins is short.
//! - **Links.** Between each pair of listed coins, the links on the tree's path from one to the
//!   other — [`LinkKind::SameAddress`] when they share an address. `links[i]` explains
//!   `coins[i]` and `coins[i + 1]`.
//! - **Origins and KYC knowledge.** `kyc` / `non_kyc` say whether the group holds a coin of
//!   that fact — spent or not, from every coin of yours in the group:
//!   - `kyc` = a coin **known to a KYC source** (D67 §2): one whose origin is KYC, or one spent
//!     in a deposit to a KYC source (a coin marked non-KYC and deposited stays non-KYC and is
//!     known). A spent KYC-known coin still ties the coins linked to it to a source.
//!   - `non_kyc` = a coin whose origin is non-KYC (what its labels say).
//!     Since the card shows only the unspent coins, `kyc_spent_only` / `non_kyc_spent_only` say
//!     when that fact comes **only** from spent coins (none of the listed coins has it).
//! - **Close in time (D52).** Two groups whose coins were spent in transactions at most
//!   [`CLOSE_IN_TIME_BLOCKS`] blocks apart (about an hour) can be linked by their timing alone —
//!   one person spending from two wallets in one sitting. Each group lists the others it was
//!   spent close to ([`CloseInTime`]): the closest pair of spends, and how many pairs were that
//!   close. **Caution** when one group is tied to a KYC source and the other holds only non-KYC
//!   ones (the origins of D40, wallet defaults included); **Note** otherwise. Only confirmed
//!   spends count (a pending one has no block yet), and never a coinjoin — its coordinator sets
//!   the timing, and its inputs belong to many people. The sweep is one pass over your spends in
//!   block order, looking back over a window of 6 blocks. It keeps one borrowed record per
//!   unordered group pair, stopping at [`MAX_CLOSE_IN_TIME_COMPARISONS`] comparisons or
//!   [`MAX_CLOSE_IN_TIME_PAIRS`] pairs and marking the analysis truncated. The two directed views
//!   the page reads are emitted from that one record only after the advice is built.

use super::graph::{Graph, LinkKind};
use super::heuristics::detect_coinjoin;
use super::{HistoryIndex, HistoryTx, Level};
use crate::labels::{Origin, outpoint_ref};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Two of your groups spent at most this many blocks apart (about an hour at one block every
/// ten minutes) could be one person's — the published "close in time" rule.
pub const CLOSE_IN_TIME_BLOCKS: u32 = 6;

/// At most 12 million spend pairs are compared in one report. The large-history measurement's
/// honest fixture needs 11,796,375 (250 groups × 249 / 2 × 379 spend rounds), so its close-in-time
/// analysis is complete; a still larger same-window history gets a partial analysis marked as
/// truncated.
pub const MAX_CLOSE_IN_TIME_COMPARISONS: usize = 12_000_000;

/// At most 32,000 unordered group pairs are retained in one report. The large-history measurement's
/// honest fixture needs 31,125 (250 groups × 249 / 2). Each retained pair produces at most two
/// directed views.
pub const MAX_CLOSE_IN_TIME_PAIRS: usize = 32_000;

/// Another group this one was spent close in time to (module docs). Serialized e.g.
/// `{"group": 2, "txid": "…", "other_txid": "…", "blocks": 1, "times": 3, "level": "note"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CloseInTime {
    /// The other group: its index in the report's `groups`.
    pub group: usize,
    /// This group's spend of the closest pair.
    pub txid: String,
    /// The other group's spend of that pair.
    pub other_txid: String,
    /// How many blocks apart those two spends are (0 = the same block).
    pub blocks: u32,
    /// How many pairs of spends of the two groups were at most [`CLOSE_IN_TIME_BLOCKS`] apart.
    pub times: u32,
    /// Caution for a KYC-tied group and a non-KYC one; Note otherwise.
    pub level: Level,
}

/// One close-in-time pair, in one direction only: the lower group index and its spend first.
/// The txids borrow the history; strings are allocated only when [`GroupAnalysis::emit`] creates
/// the two views the page reads.
pub struct ClosePair<'a> {
    /// The two group indexes, lower first.
    pub groups: [usize; 2],
    /// Their closest spends, in the same order as `groups`.
    txids: [&'a str; 2],
    /// How many blocks apart those two spends are.
    blocks: u32,
    /// How many spend pairs of these groups were close.
    times: u32,
}

impl ClosePair<'_> {
    /// The pair's level, from the two groups' origins.
    pub fn level(&self, groups: &[Group]) -> Level {
        if kyc_against_non_kyc(&groups[self.groups[0]], &groups[self.groups[1]]) {
            Level::Caution
        } else {
            Level::Note
        }
    }
}

/// The groups and their one-direction close-in-time analysis. The cards' `close_in_time` lists
/// stay empty while advice reads [`ClosePair`]; [`GroupAnalysis::emit`] then fills both views.
pub struct GroupAnalysis<'a> {
    groups: Vec<Group>,
    close_in_time: Vec<ClosePair<'a>>,
    close_in_time_truncated: bool,
}

impl<'a> GroupAnalysis<'a> {
    /// The group cards, before their directed close-in-time views are emitted.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// Each close-in-time pair once: lower group index first, then closest distance and higher
    /// group index, the order in which advice lists them.
    pub fn close_in_time(&self) -> &[ClosePair<'a>] {
        &self.close_in_time
    }

    /// Emit both directed views of each retained pair for the page, and whether the sweep stopped
    /// at a bound. This consumes the borrowed analysis; the returned cards own all their strings.
    pub fn emit(mut self) -> (Vec<Group>, bool) {
        for pair in self.close_in_time {
            let [a, b] = pair.groups;
            let [tx_a, tx_b] = pair.txids;
            let level = pair.level(&self.groups);
            let tx_a = tx_a.to_string();
            let tx_b = tx_b.to_string();
            self.groups[a].close_in_time.push(CloseInTime {
                group: b,
                txid: tx_a.clone(),
                other_txid: tx_b.clone(),
                blocks: pair.blocks,
                times: pair.times,
                level,
            });
            self.groups[b].close_in_time.push(CloseInTime {
                group: a,
                txid: tx_b,
                other_txid: tx_a,
                blocks: pair.blocks,
                times: pair.times,
                level,
            });
        }
        for group in &mut self.groups {
            group.close_in_time.sort_by_key(|c| (c.blocks, c.group));
        }
        (self.groups, self.close_in_time_truncated)
    }
}

/// One step of the explanation between two listed coins.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LinkStep {
    /// Why an observer could link them.
    pub kind: LinkKind,
    /// The transaction that links them; absent for [`LinkKind::SameAddress`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub txid: Option<String>,
}

/// One group of unspent coins an observer could link to one owner. Serialized e.g.
/// `{"letter": "A", "coins": ["…:0", "…:1"], "links": [[{"kind": "change", "txid": "…"}]],
/// "kyc": true, "non_kyc": false, "kyc_spent_only": true, "non_kyc_spent_only": false,
/// "close_in_time": []}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Group {
    /// `A`, `B`… for a group of two coins or more; `None` for a coin linked to no other.
    pub letter: Option<String>,
    /// Its coins (`txid:vout`), in display order (module docs).
    pub coins: Vec<String>,
    /// `links[i]`: why `coins[i]` and `coins[i + 1]` are linked, in order along the way.
    pub links: Vec<Vec<LinkStep>>,
    /// The group holds a coin known to a KYC source (D67 §2) — spent or not.
    pub kyc: bool,
    /// The group holds a coin of non-KYC origin — spent or not.
    pub non_kyc: bool,
    /// `kyc`, and every coin known to a KYC source in the group is spent: none of `coins` is
    /// known to one.
    pub kyc_spent_only: bool,
    /// `non_kyc`, and every non-KYC coin of the group is spent: none of `coins` is non-KYC.
    pub non_kyc_spent_only: bool,
    /// The other groups it was spent close in time to (D52), closest first.
    pub close_in_time: Vec<CloseInTime>,
}

/// A coin's place in time: confirmed before pending, then by block height, then by outpoint.
/// A tuple compares field by field, so the derived order of `(bool, u32, &str, u32)` is
/// exactly that (`false < true`: confirmed first).
type Age<'a> = (bool, u32, &'a str, u32);

/// The age of output `vout` of `tx`.
fn age<'a>(tx: &HistoryTx<'a>, vout: u32) -> Age<'a> {
    (tx.height.is_none(), tx.height.unwrap_or(0), tx.txid, vout)
}

/// The name of the `n`-th group (from 0): `A`…`Z`, then `AA`, `AB`… — like spreadsheet columns
/// (bijective base 26).
pub fn letter(n: usize) -> String {
    let mut n = n + 1;
    let mut out = Vec::new();
    while n > 0 {
        n -= 1;
        // `n % 26` is below 26: the conversion can't fail.
        out.push(char::from(b'A' + u8::try_from(n % 26).unwrap_or(0)));
        n /= 26;
    }
    out.iter().rev().collect()
}

/// Which set a coin belongs to: a group of the graph, or (a coin without an address) its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum SetKey {
    Graph(usize),
    Alone(usize),
}

/// One unspent coin, as the grouping sees it.
struct Member<'a> {
    outpoint: String,
    node: Option<usize>,
    age: Age<'a>,
    origin: Origin,
    known: bool,
}

/// The groups of the unspent `coins` ([`super::coins::unspent`] of `txs`), letters assigned,
/// in display order: named groups first, then the coins linked to no other, plus the bounded
/// one-direction close-in-time analysis. `graph` must be built from `txs`.
pub fn build<'a>(
    txs: &[HistoryTx<'a>],
    graph: &Graph<'_>,
    coins: &[(usize, usize)],
    index: &HistoryIndex,
) -> GroupAnalysis<'a> {
    // The facts in each graph group, over every coin of yours, spent or not: a coin known to a
    // KYC source (D67 §2 — the one rule, [`super::HistoryIndex::coin_sources`]), and a non-KYC
    // origin.
    let mut origins: HashMap<usize, (bool, bool)> = HashMap::new();
    for tx in txs {
        for out in tx.view.outputs.iter() {
            let (Some(owned), Some(group)) = (out.owned, out.address.and_then(|a| graph.group(a)))
            else {
                continue;
            };
            let origin = index.origin(tx.txid, out.n, Some(owned.wallet));
            let known = !index
                .coin_sources(tx.txid, out.n, Some(owned.wallet))
                .is_empty();
            let seen = origins.entry(group).or_default();
            if known {
                seen.0 = true;
            }
            if origin == Origin::NonKyc {
                seen.1 = true;
            }
        }
    }

    // The unspent coins of each set.
    let mut sets: HashMap<SetKey, Vec<Member<'_>>> = HashMap::new();
    for (k, &(t, o)) in coins.iter().enumerate() {
        let (tx, out) = (&txs[t], &txs[t].view.outputs[o]);
        let node = out.address.and_then(|a| graph.node(a));
        let key = node.map_or(SetKey::Alone(k), |n| SetKey::Graph(graph.group_of_node(n)));
        let origin = index.origin(tx.txid, out.n, out.owned.map(|w| w.wallet));
        sets.entry(key).or_default().push(Member {
            outpoint: outpoint_ref(tx.txid, out.n),
            node,
            age: age(tx, out.n),
            origin,
            known: !index
                .coin_sources(tx.txid, out.n, out.owned.map(|w| w.wallet))
                .is_empty(),
        });
    }

    let mut groups: Vec<(Age<'_>, SetKey, Group)> = sets
        .into_iter()
        .map(|(key, mut members)| {
            members.sort_by_key(|m| m.age);
            let oldest = members[0].age;
            // The facts of the coins listed (unspent): a borrow of each member is enough.
            let held_known = members.iter().any(|m| m.known);
            let held_non_kyc = members.iter().any(|m| m.origin == Origin::NonKyc);
            let (kyc, non_kyc) = match key {
                SetKey::Graph(g) => origins.get(&g).copied().unwrap_or_default(),
                // A coin without an address: its own facts are the set's.
                SetKey::Alone(_) => (held_known, held_non_kyc),
            };
            let members = in_walk_order(graph, members);
            let links = members
                .windows(2)
                .map(|pair| explain(graph, &pair[0], &pair[1]))
                .collect();
            let group = Group {
                letter: None,
                coins: members.into_iter().map(|m| m.outpoint).collect(),
                links,
                kyc,
                non_kyc,
                kyc_spent_only: kyc && !held_known,
                non_kyc_spent_only: non_kyc && !held_non_kyc,
                close_in_time: Vec::new(),
            };
            (oldest, key, group)
        })
        .collect();
    // Named groups first, then single coins; each by its oldest coin.
    groups.sort_by_key(|(oldest, _, g)| (g.coins.len() < 2, *oldest));
    let mut named = 0;
    // The card of each graph group, for the timing below.
    let mut card_of: HashMap<usize, usize> = HashMap::new();
    let out: Vec<Group> = groups
        .into_iter()
        .enumerate()
        .map(|(i, (_, key, mut g))| {
            if let SetKey::Graph(set) = key {
                card_of.insert(set, i);
            }
            if g.coins.len() >= 2 {
                g.letter = Some(letter(named));
                named += 1;
            }
            g
        })
        .collect();
    let Sweep {
        pairs: close_in_time,
        truncated: close_in_time_truncated,
        ..
    } = close_in_time(txs, graph, &card_of);
    GroupAnalysis {
        groups: out,
        close_in_time,
        close_in_time_truncated,
    }
}

/// The closest pair of spends of two groups, and how many pairs were close.
struct Pair<'a> {
    /// `(blocks apart, spend of the first group, spend of the second)` of the closest pair.
    closest: (u32, &'a str, &'a str),
    times: u32,
}

/// The bounded sweep's one-direction pairs and its work count.
struct Sweep<'a> {
    pairs: Vec<ClosePair<'a>>,
    #[cfg(test)]
    comparisons: usize,
    truncated: bool,
}

/// Collect each card's confirmed, non-coinjoin spends and run the bounded close-in-time sweep.
/// `card_of` maps from the graph's groups to report cards.
fn close_in_time<'a>(
    txs: &[HistoryTx<'a>],
    graph: &Graph<'_>,
    card_of: &HashMap<usize, usize>,
) -> Sweep<'a> {
    // Every confirmed spend of each card's set: (block, card, txid), one per card and tx.
    let mut spends: Vec<(u32, usize, &str)> = Vec::new();
    for tx in txs {
        let Some(height) = tx.height else { continue };
        if detect_coinjoin(&tx.view).is_some() {
            continue;
        }
        let mut cards: Vec<usize> = tx
            .view
            .inputs
            .iter()
            .filter(|c| c.owned.is_some())
            .filter_map(|c| c.address.and_then(|a| graph.group(a)))
            .filter_map(|set| card_of.get(&set).copied())
            .collect();
        cards.sort_unstable();
        cards.dedup();
        spends.extend(cards.into_iter().map(|card| (height, card, tx.txid)));
    }
    spends.sort_unstable();
    sweep(&spends)
}

/// Compare spends in block order, looking back over the six-block window. Each unordered group
/// pair has one record throughout; reaching either bound stops the whole sweep and marks it
/// truncated, so partial `times` counts can never be mistaken for a complete analysis.
fn sweep<'a>(spends: &[(u32, usize, &'a str)]) -> Sweep<'a> {
    // BTreeMap: a stable pair order. Txids stay borrowed until the report is emitted.
    let mut pairs: BTreeMap<(usize, usize), Pair<'_>> = BTreeMap::new();
    let mut comparisons = 0;
    let mut truncated = false;
    'spends: for (i, &(height, card, txid)) in spends.iter().enumerate() {
        for &(h, other, other_txid) in spends[..i].iter().rev() {
            let blocks = height - h; // sorted: never below 0
            if blocks > CLOSE_IN_TIME_BLOCKS {
                break;
            }
            if comparisons == MAX_CLOSE_IN_TIME_COMPARISONS {
                truncated = true;
                break 'spends;
            }
            comparisons += 1;
            if other == card {
                continue;
            }
            // The pair in a fixed order: (lower card, higher card), their spends alike.
            let (key, closest) = if other < card {
                ((other, card), (blocks, other_txid, txid))
            } else {
                ((card, other), (blocks, txid, other_txid))
            };
            if pairs.len() == MAX_CLOSE_IN_TIME_PAIRS && !pairs.contains_key(&key) {
                truncated = true;
                break 'spends;
            }
            pairs
                .entry(key)
                .and_modify(|p| {
                    p.times += 1;
                    // The closest pair wins; of two equally close, the earlier one stays.
                    if closest.0 < p.closest.0 {
                        p.closest = closest;
                    }
                })
                .or_insert(Pair { closest, times: 1 });
        }
    }

    let mut pairs: Vec<_> = pairs
        .into_iter()
        .map(|((a, b), pair)| {
            let (blocks, tx_a, tx_b) = pair.closest;
            ClosePair {
                groups: [a, b],
                txids: [tx_a, tx_b],
                blocks,
                times: pair.times,
            }
        })
        .collect();
    // Advice reads each lower-indexed group's pairs closest first, as its directed cards do.
    pairs.sort_by_key(|p| (p.groups[0], p.blocks, p.groups[1]));
    Sweep {
        pairs,
        #[cfg(test)]
        comparisons,
        truncated,
    }
}

/// Test access to the sweep's bounds without building a wallet-sized graph.
#[cfg(test)]
pub(super) fn sweep_counts(spends: &[(u32, usize, &str)]) -> (usize, usize, bool) {
    let swept = sweep(spends);
    (swept.pairs.len(), swept.comparisons, swept.truncated)
}

/// One group tied to a coin known to a KYC source and the other holding only non-KYC ones
/// (spent or not).
fn kyc_against_non_kyc(a: &Group, b: &Group) -> bool {
    let non_kyc_only = |g: &Group| g.non_kyc && !g.kyc;
    (a.kyc && non_kyc_only(b)) || (b.kyc && non_kyc_only(a))
}

/// `members` (sorted oldest first) in the order of a depth-first walk of their group's tree from
/// the oldest coin's address; coins at one address together, oldest first. A coin without an
/// address is alone in its set: nothing to walk.
fn in_walk_order<'a>(graph: &Graph<'_>, members: Vec<Member<'a>>) -> Vec<Member<'a>> {
    let Some(start) = members.first().and_then(|m| m.node) else {
        return members;
    };
    // The coins at each node, still oldest first (`members` is sorted). `members` is moved in:
    // each coin moves into the map, then out of it into the result — no copy of a string.
    let mut at: HashMap<usize, Vec<Member<'a>>> = HashMap::new();
    for m in members {
        // Every coin of a graph set has a node.
        at.entry(m.node.unwrap_or(start)).or_default().push(m);
    }
    let mut ordered = Vec::new();
    let mut seen: HashSet<usize> = HashSet::from([start]);
    let mut stack = vec![start];
    while let Some(node) = stack.pop() {
        ordered.extend(at.remove(&node).unwrap_or_default());
        let next: Vec<usize> = graph
            .neighbours(node)
            .filter(|n| !seen.contains(n))
            .collect();
        // Pushed in reverse, so the first-found neighbour is walked first.
        for &n in next.iter().rev() {
            seen.insert(n);
            stack.push(n);
        }
    }
    ordered
}

/// Why `a` and `b` (two coins of one set) are linked: the same address, or the tree's path.
fn explain(graph: &Graph<'_>, a: &Member<'_>, b: &Member<'_>) -> Vec<LinkStep> {
    match (a.node, b.node) {
        (Some(x), Some(y)) if x == y => vec![LinkStep {
            kind: LinkKind::SameAddress,
            txid: None,
        }],
        (Some(x), Some(y)) => graph
            .path(x, y)
            .unwrap_or_default()
            .into_iter()
            .map(|link| LinkStep {
                kind: link.kind,
                txid: Some(link.txid.to_string()),
            })
            .collect(),
        _ => Vec::new(),
    }
}
