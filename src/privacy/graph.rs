//! Which of your addresses an observer can link, and which payments they can follow (D40) —
//! pure: built from [`HistoryTx`]s already in memory, no SQL, no I/O.
//!
//! **The unit is the address.** Every coin at one address is linked to the others by reuse
//! already, so the graph's nodes are your addresses, interned into small integers, and a
//! [`UnionFind`] merges them into **groups** following the links an observer would make —
//! graded, like every heuristic here, against what the app knows is true:
//!
//! - **merged inputs** (common-input-ownership): your inputs in one tx — **not in a coinjoin**,
//!   whose inputs have many owners by design;
//! - **identifiable change**: your inputs with your change output, **only when**
//!   [`heuristics::change_identifiable`] fires (the observer would pick the right output). A
//!   deposit to a KYC source with three or more outputs never passes its transaction tag on to
//!   its change (D67 §2), so the change is linked to the spent deposit coins only through this
//!   change link;
//! - **toxic change**: a coinjoin's unmixed output of yours, with your inputs of that coinjoin
//!   ([`heuristics::coinjoin`]);
//! - **sweep**: a spend whose single output is yours (a sweep, a small consolidation) — inputs
//!   and that output.
//!
//! A coinjoin's **mixed** outputs are never linked to anything: no rule above reaches them.
//!
//! **Why two addresses are linked.** Every union that joins two sets is kept as a [`Link`]: its
//! [`LinkKind`] and the txid that made it. A union of two addresses already in one set adds
//! nothing and isn't kept, so the kept links are exactly a **spanning forest** — one tree per
//! group, `n - 1` links for `n` addresses. Between any two addresses of a group there is then
//! exactly one path of links ([`Graph::path`]): the explanation the Privacy tab writes between
//! two coins.
//!
//! **Peel chains.** A tx whose identifiable change is spent by another tx with identifiable
//! change, and so on, lets an observer follow your payments one after the other. [`Graph`]
//! keeps, per tx with identifiable change, how many such payments lead up to its change.
//! Stricter since D52, as published chain analysis follows them: each link must be **built the
//! same way** as the one before — the same version, the same kind of locktime (zero, a height,
//! a time) and the same `nSequence` style ([`Built`]); a setting not stored (a row from before
//! schema v9) never breaks a link — unknown is not a difference. A payment whose change goes
//! back to one of its **own input addresses** is no link: that change isn't peeled off to a
//! fresh address, the chain doesn't continue through it. And the graph remembers whether every
//! payment of the longest chain paid a **whole-number fee rate** — a sign of software that pays
//! automatically ([`Graph::peel_fee_rates_whole`]).

use super::fingerprint::{SequenceStyle, TxVersion, whole_fee_rate};
use super::heuristics;
use super::{FindingKind, HistoryIndex, HistoryTx, Settings};
use bitcoin::absolute::LOCK_TIME_THRESHOLD;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Why an observer could link two of your coins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LinkKind {
    /// Spent together in one transaction (common-input ownership).
    SpentTogether,
    /// One is the identifiable change of a transaction the other paid for.
    Change,
    /// A spend whose only output is yours (a sweep, a small consolidation).
    SingleOutput,
    /// One is the unmixed change of a coinjoin the other went into.
    ToxicChange,
    /// Both sit at one address. Never a link of the graph — its nodes *are* addresses — but the
    /// reason the Privacy tab gives between two coins at the same address.
    SameAddress,
}

/// One link between two of your addresses: why, and which transaction made it (borrowed from
/// the rows, like every txid of the [`Graph`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link<'a> {
    /// Why an observer could link them.
    pub kind: LinkKind,
    /// The transaction that links them.
    pub txid: &'a str,
}

/// A union-find (disjoint-set forest) over the elements `0, 1, 2…` it has [added](UnionFind::add): each element points at a
/// parent, a root points at itself, and two elements are in one set when they share a root.
///
/// - [`UnionFind::find`] follows the parents to the root and **compresses the path** on the
///   way back (every element visited then points straight at the root), so later finds are
///   near O(1) — which is why it takes `&mut self`: even a lookup rewrites parents.
/// - [`UnionFind::union`] hangs the **smaller** tree under the larger one (union by size), so
///   no tree gets deep in the first place.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnionFind {
    /// `parent[x]`: the next element towards `x`'s root; `parent[root] == root`.
    parent: Vec<usize>,
    /// `size[root]`: how many elements its set holds (meaningful for roots only).
    size: Vec<usize>,
}

impl UnionFind {
    /// Add one element, alone in its own set; returns it.
    pub fn add(&mut self) -> usize {
        let x = self.parent.len();
        self.parent.push(x);
        self.size.push(1);
        x
    }

    /// The root of `x`'s set, compressing the path to it. `x` must have been added (an index out of
    /// range panics, like any slice index: a bug, never data).
    pub fn find(&mut self, x: usize) -> usize {
        let mut root = x;
        while self.parent[root] != root {
            root = self.parent[root];
        }
        // Second pass: point every element on the way straight at the root.
        let mut at = x;
        while self.parent[at] != root {
            let next = self.parent[at];
            self.parent[at] = root;
            at = next;
        }
        root
    }

    /// Merge the sets of `a` and `b`; `false` if they were already one.
    pub fn union(&mut self, a: usize, b: usize) -> bool {
        let (ra, rb) = (self.find(a), self.find(b));
        if ra == rb {
            return false;
        }
        let (big, small) = if self.size[ra] >= self.size[rb] {
            (ra, rb)
        } else {
            (rb, ra)
        };
        self.parent[small] = big;
        self.size[big] += self.size[small];
        true
    }
}

/// Your addresses grouped as an observer could link them, and the peel chains through your
/// history. `'a` = the rows the [`HistoryTx`]s borrow: the graph keeps borrowed addresses and
/// txids, never copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph<'a> {
    /// Address → its node (its index in `group`).
    nodes: HashMap<&'a str, usize>,
    /// Node → its group (the root of its set, frozen once linking is done).
    group: Vec<usize>,
    /// Txid → the `vout` of its identifiable change.
    change: HashMap<&'a str, u32>,
    /// Txid → how many payments in a row lead up to its identifiable change (≥ 1), and whether
    /// each of them paid a whole-number fee rate.
    peel: HashMap<&'a str, Peel>,
    /// The links that joined two sets, in the order they were found: `(node, node, link)` — a
    /// spanning forest of the groups (module docs).
    links: Vec<(usize, usize, Link<'a>)>,
    /// Node → its links: `(the node at the other end, the link's index in `links`)`, in the
    /// order they were found.
    adjacent: Vec<Vec<(usize, usize)>>,
    /// The spanning forest rooted: each node's parent towards its root (a root's parent is
    /// itself), its depth from the root, and the link to its parent. Built once
    /// ([`Graph::root_forest`]) so a path is two lifts, not a search.
    parent: Vec<usize>,
    depth: Vec<usize>,
    incoming: Vec<Option<usize>>,
}

impl<'a> Graph<'a> {
    /// The group of `address`; `None` if it isn't one of your addresses in the history.
    pub fn group(&self, address: &str) -> Option<usize> {
        self.nodes.get(address).map(|&node| self.group[node])
    }

    /// The node of `address`; `None` if it isn't one of your addresses in the history.
    pub fn node(&self, address: &str) -> Option<usize> {
        self.nodes.get(address).copied()
    }

    /// The group of `node` (a node from [`Graph::node`]).
    pub fn group_of_node(&self, node: usize) -> usize {
        self.group[node]
    }

    /// The nodes linked straight to `node`, in the order their links were found.
    pub fn neighbours(&self, node: usize) -> impl Iterator<Item = usize> + '_ {
        self.adjacent[node].iter().map(|&(other, _)| other)
    }

    /// Every link kept, in the order found: `(node, node, link)` (for tests: the server walks
    /// them through [`Graph::path`]).
    #[cfg(test)]
    pub fn links(&self) -> &[(usize, usize, Link<'a>)] {
        &self.links
    }

    /// The links on the way from node `from` to node `to`, in order: empty when they are the
    /// same node, `None` when they aren't in one group. The forest is rooted once
    /// ([`Graph::root_forest`]), so the path is `from` lifted to the deepest common ancestor
    /// and then down to `to` — no search per pair (D59).
    pub fn path(&self, from: usize, to: usize) -> Option<Vec<Link<'a>>> {
        if self.group[from] != self.group[to] {
            return None;
        }
        let (mut a, mut b) = (from, to);
        // Links from each node up to the deepest common ancestor, nearest first.
        let mut up_a = Vec::new();
        let mut up_b = Vec::new();
        while self.depth[a] > self.depth[b] {
            up_a.push(self.incoming[a]?);
            a = self.parent[a];
        }
        while self.depth[b] > self.depth[a] {
            up_b.push(self.incoming[b]?);
            b = self.parent[b];
        }
        while a != b {
            up_a.push(self.incoming[a]?);
            up_b.push(self.incoming[b]?);
            a = self.parent[a];
            b = self.parent[b];
        }
        // `up_a` already runs from `from` towards the ancestor; `up_b` was collected towards
        // it and is reversed to run down to `to`.
        up_a.extend(up_b.into_iter().rev());
        Some(up_a.into_iter().map(|link| self.links[link].2).collect())
    }

    /// How many of your payments in a row an observer can follow up to the coin `txid:vout`
    /// through identifiable change: 0 when that coin isn't identifiable change.
    pub fn peel_chain(&self, txid: &str, vout: u32) -> u32 {
        match self.change.get(txid) {
            Some(&change) if change == vout => self.peel.get(txid).map_or(0, |p| p.length),
            _ => 0,
        }
    }

    /// Every payment of the chain up to `txid`'s change paid a whole-number fee rate (an unknown
    /// rate is not whole); `false` when `txid` isn't on a chain.
    pub fn peel_fee_rates_whole(&self, txid: &str) -> bool {
        self.peel.get(txid).is_some_and(|p| p.whole)
    }
}

/// One payment's place on a peel chain: how many payments lead up to its change, itself
/// included, and whether every one of them paid a whole-number fee rate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Peel {
    length: u32,
    whole: bool,
}

/// The kind of a locktime, as a peel-chain link compares it (and the next-spend rule, D53):
/// none, a block height, a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockKind {
    /// 0.
    Zero,
    /// A block height.
    Height,
    /// A time (at least `LOCK_TIME_THRESHOLD`).
    Time,
}

impl LockKind {
    /// The kind of `locktime`.
    pub fn of(locktime: u32) -> Self {
        match locktime {
            0 => LockKind::Zero,
            1..LOCK_TIME_THRESHOLD => LockKind::Height,
            _ => LockKind::Time,
        }
    }
}

/// How a payment was built, as far as a peel-chain link compares it (`None` = not stored).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Built {
    version: Option<TxVersion>,
    locktime: Option<LockKind>,
    sequence: Option<SequenceStyle>,
}

impl Built {
    fn of(tx: &HistoryTx<'_>) -> Self {
        let sequences: Option<Vec<u32>> = tx.view.inputs.iter().map(|c| c.sequence).collect();
        Built {
            version: tx.view.meta.version.map(TxVersion::of),
            locktime: tx.view.meta.locktime.map(LockKind::of),
            sequence: sequences.as_deref().and_then(SequenceStyle::of),
        }
    }

    /// Built the same way as `other`: no setting known on both sides differs.
    fn same_as(&self, other: &Built) -> bool {
        fn agree<T: PartialEq>(a: Option<T>, b: Option<T>) -> bool {
            // `zip`: only when both are known is there anything to compare.
            a.zip(b).is_none_or(|(a, b)| a == b)
        }
        agree(self.version, other.version)
            && agree(self.locktime, other.locktime)
            && agree(self.sequence, other.sequence)
    }
}

/// Link your addresses over the whole history (the rules in the module docs) and measure its
/// peel chains. `index` and `settings` are the ones the heuristics take.
pub fn build<'a>(txs: &[HistoryTx<'a>], index: &HistoryIndex, settings: &Settings) -> Graph<'a> {
    let mut uf = UnionFind::default();
    let mut nodes: HashMap<&'a str, usize> = HashMap::new();
    let mut change: HashMap<&'a str, u32> = HashMap::new();
    let mut links: Vec<(usize, usize, Link<'a>)> = Vec::new();
    // Intern every owned address of the history: inputs' and outputs'.
    for tx in txs {
        for coin in tx.view.inputs.iter().chain(&tx.view.outputs) {
            if let (Some(address), Some(_)) = (coin.address, coin.owned) {
                nodes.entry(address).or_insert_with(|| uf.add());
            }
        }
    }
    for tx in txs {
        let view = &tx.view;
        let owned_out = |n: u32| {
            view.outputs
                .iter()
                .find(|o| o.n == n && o.owned.is_some())
                .and_then(|o| o.address)
        };
        let inputs: Vec<&'a str> = view
            .inputs
            .iter()
            .filter(|c| c.owned.is_some())
            .filter_map(|c| c.address)
            .collect();
        if inputs.is_empty() {
            continue; // nothing of yours spent: a receive links nothing
        }
        let coinjoin = heuristics::detect_coinjoin(view).is_some();
        // Every address linked to your first input, and why.
        let first = inputs[0];
        let others = || inputs[1..].iter().copied();
        let mut linked: Vec<(&'a str, LinkKind)> = Vec::new();
        if coinjoin {
            // Toxic change stays linked to your inputs; mixed outputs to nothing.
            for f in heuristics::coinjoin(view, index, settings) {
                if matches!(f.kind, FindingKind::ToxicChange { .. }) {
                    let outs = f.outputs.iter().filter_map(|&n| owned_out(n));
                    linked.extend(others().chain(outs).map(|a| (a, LinkKind::ToxicChange)));
                }
            }
        } else {
            linked.extend(others().map(|a| (a, LinkKind::SpentTogether))); // merged inputs
            if let Some(f) = heuristics::change_identifiable(view, index, settings).first()
                && let Some(&n) = f.outputs.first()
            {
                let to = owned_out(n);
                // Change back to an input's own address is no peel link (module docs).
                if !to.is_some_and(|a| inputs.contains(&a)) {
                    change.insert(tx.txid, n);
                }
                linked.extend(to.map(|a| (a, LinkKind::Change)));
            }
            if let [only] = view.outputs.as_slice()
                && only.owned.is_some()
            {
                // A sweep into one coin of yours.
                linked.extend(only.address.map(|a| (a, LinkKind::SingleOutput)));
            }
        }
        for (address, kind) in linked {
            if let (Some(&a), Some(&b)) = (nodes.get(first), nodes.get(address))
                && uf.union(a, b)
            {
                // Kept only when it joined two sets: the spanning forest.
                let txid = tx.txid;
                links.push((a, b, Link { kind, txid }));
            }
        }
    }
    let group = (0..uf.parent.len()).map(|x| uf.find(x)).collect();
    let mut adjacent: Vec<Vec<(usize, usize)>> = vec![Vec::new(); uf.parent.len()];
    for (n, &(a, b, _)) in links.iter().enumerate() {
        adjacent[a].push((b, n));
        adjacent[b].push((a, n));
    }
    let peel = peel_lengths(txs, &change);
    let mut graph = Graph {
        nodes,
        group,
        change,
        peel,
        links,
        adjacent,
        parent: Vec::new(),
        depth: Vec::new(),
        incoming: Vec::new(),
    };
    graph.root_forest();
    graph
}

impl Graph<'_> {
    /// Root every tree once: parent, depth and the link to the parent. Iterative (an explicit
    /// stack: a 95,000-address chain must not overflow), O(nodes + links).
    fn root_forest(&mut self) {
        let n = self.group.len();
        self.parent = vec![usize::MAX; n];
        self.depth = vec![0; n];
        self.incoming = vec![None; n];
        for root in 0..n {
            if self.group[root] != root || self.parent[root] != usize::MAX {
                continue;
            }
            self.parent[root] = root;
            let mut stack = vec![root];
            while let Some(at) = stack.pop() {
                for &(next, link) in &self.adjacent[at] {
                    if self.parent[next] == usize::MAX {
                        self.parent[next] = at;
                        self.depth[next] = self.depth[at].saturating_add(1);
                        self.incoming[next] = Some(link);
                        stack.push(next);
                    }
                }
            }
        }
    }
}

/// For each tx with identifiable change: 1 + the longest chain among the txs whose identifiable
/// change it spends **and that were built the same way** ([`Built::same_as`]) — with whether
/// every payment of that chain paid a whole-number fee rate (of two equally long chains, an
/// all-whole one wins). Iterative (an explicit stack, no recursion — a long chain can't
/// overflow the stack); a cycle, impossible in a real chain, counts as no parent rather than
/// looping.
fn peel_lengths<'a>(
    txs: &[HistoryTx<'a>],
    change: &HashMap<&'a str, u32>,
) -> HashMap<&'a str, Peel> {
    // How each payment on a chain was built, and whether its own fee rate is whole.
    let facts: HashMap<&'a str, (Built, bool)> = txs
        .iter()
        .filter(|t| change.contains_key(t.txid))
        .map(|t| {
            let whole = t
                .fee
                .zip(t.vsize.filter(|&v| v > 0))
                .is_some_and(|(fee, vsize)| whole_fee_rate(fee, vsize).is_some());
            (t.txid, (Built::of(t), whole))
        })
        .collect();
    let parents: HashMap<&'a str, Vec<&'a str>> = txs
        .iter()
        .filter(|t| change.contains_key(t.txid))
        .map(|t| {
            let built = facts[t.txid].0;
            let spent_changes = t
                .view
                .inputs
                .iter()
                .filter(|c| c.owned.is_some())
                .filter_map(|c| c.spends)
                .filter(|(p, v)| change.get(p) == Some(v))
                .map(|(p, _)| p)
                // A link keeps the settings of the one before.
                .filter(|p| facts.get(p).is_some_and(|(b, _)| b.same_as(&built)))
                .collect();
            (t.txid, spent_changes)
        })
        .collect();
    let no_parents: Vec<&'a str> = Vec::new();
    let mut length: HashMap<&'a str, Peel> = HashMap::new();
    let mut visiting: HashSet<&'a str> = HashSet::new();
    for &start in parents.keys() {
        let mut stack = vec![start];
        while let Some(&t) = stack.last() {
            if length.contains_key(t) {
                stack.pop();
                continue;
            }
            let ps = parents.get(t).unwrap_or(&no_parents);
            let todo: Vec<&'a str> = ps
                .iter()
                .copied()
                .filter(|p| !length.contains_key(p) && !visiting.contains(p))
                .collect();
            // First visit with parents still to measure: measure them first, come back after.
            if visiting.insert(t) && !todo.is_empty() {
                stack.extend(todo);
                continue;
            }
            // `Peel` orders by length, then whole (`false < true`): the longest, all-whole first.
            let longest = ps.iter().filter_map(|p| length.get(p)).max().copied();
            let own_whole = facts.get(t).is_some_and(|&(_, whole)| whole);
            length.insert(
                t,
                Peel {
                    length: longest.map_or(0, |p| p.length).saturating_add(1),
                    whole: own_whole && longest.is_none_or(|p| p.whole),
                },
            );
            stack.pop();
        }
    }
    length
}

#[cfg(test)]
mod tests;
