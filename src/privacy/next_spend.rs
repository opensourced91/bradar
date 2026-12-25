//! Change found by its next spend (D53) — the published *findNext2* rule (Kappos et al. 2022),
//! applied the way an observer would apply it to a spend `S` of yours.
//!
//! **The rule.** An output of `S` *qualifies* when all five hold:
//! 1. it is spent;
//! 2. its address type is in the **sender's cluster** — `S`'s input addresses and every address
//!    ever spent together with them (transitively: the common-input-ownership cluster);
//! 3. the transaction spending it has the **same settings** as `S`: version, RBF (an input's
//!    `nSequence` below `0xfffffffe`), the kind of locktime (none, a height, a time) and SegWit;
//! 4. that transaction's inputs were **only ever spent together with each other**;
//! 5. if the sender's change always sits at one position (D43's habit), it is at that position.
//!
//! **Exactly one** qualifying output is marked as change. The finding
//! ([`super::ChangeReason::NextSpend`]) fires only when that one output **is** your change
//! (D39): the pick is either your change, or nothing.
//!
//! **Your change `C` is decided locally**: its spend and every co-spend of your addresses are in
//! your history. Anything not known (a setting not stored, a foreign input) means *does not
//! qualify* — fewer findings, never a false one. **A payment output `P`** (someone else's) needs
//! your server: was it spent, and how? Its conditions 2 and 5 are local; 1 and 3 come from
//! the stored answer ([`Checked`]); 4 would need more queries, so it is **taken as satisfied**
//! (`P` may qualify → no finding). No answer yet, an error or a busy address: `P` *may*
//! qualify → no finding. Unknown is never "doesn't qualify".
//!
//! **No question unless it can matter.** A payment is only asked about ([`Ask`]) when `C`
//! already qualifies and `P` passes conditions 2 and 5 — otherwise the answer can't change the
//! verdict. Coinjoins, self-transfers, single-output spends, pending spends and spends without
//! a change of yours are skipped.
//!
//! Pure, like the rest of the module: [`assess`] reads views and the stored answers and returns
//! data. The answers themselves are asked by the live engine (`crate::chain::live`, the only network
//! code) and kept in `next_spends` (schema v14): [`load`] and [`save`] below.

use super::fingerprint::by_position;
use super::graph::{LockKind, UnionFind};
use super::heuristics::{detect_coinjoin, real_change};
use super::{Coin, HistoryIndex, HistoryTx, ScriptType};
use rusqlite::{Connection, params};
use std::collections::{HashMap, HashSet};
use std::error::Error;

/// A payment address whose history is longer than this is **busy** — most likely an exchange
/// or a service: recorded as [`State::Busy`] and never asked again.
pub const MAX_HISTORY: usize = 50;

/// At most this many candidate transactions (in the payment address's history at or after
/// your spend's block, your spend excepted) are fetched per payment output; the spender not
/// among them → [`State::Busy`] too.
pub const MAX_CANDIDATES: usize = 8;

/// At most this many payment outputs are checked per hour, per unlocked session (the live
/// engine's budget: a first catch-up and its re-checks share it).
pub const MAX_CHECKS_PER_HOUR: usize = 100;

/// An answer *not spent* (or an error) is asked again once the chain has grown this many
/// blocks (about a day).
pub const RECHECK_BLOCKS: u32 = 144;

/// A spender with at least this many confirmations is final; below it, it is asked again
/// (a reorg could move it or replace it).
pub const FINAL_CONFIRMATIONS: u32 = 6;

/// The four settings the rule compares (condition 3) — of your spend, of the spend of your
/// change, or of the tx that spent a payment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Built {
    /// `nVersion`.
    pub version: i32,
    /// An input's `nSequence` below `0xfffffffe` (BIP125).
    pub rbf: bool,
    /// The kind of `nLockTime`.
    pub locktime: LockKind,
    /// It carries witness data.
    pub segwit: bool,
}

impl Built {
    /// The settings of a raw transaction (a payment's spender, fetched from your server).
    pub fn of_raw(tx: &bitcoin::Transaction) -> Self {
        Built {
            version: tx.version.0,
            rbf: tx.input.iter().any(|i| i.sequence.0 < RBF_BELOW),
            locktime: LockKind::of(tx.lock_time.to_consensus_u32()),
            segwit: tx.input.iter().any(|i| !i.witness.is_empty()),
        }
    }

    /// The settings of a tx of your history, when every one is known: the version and the
    /// locktime stored (schema v9), every input's sequence, and SegWit read from the coins it
    /// spends — a native SegWit or Taproot input needs a witness; only legacy (`1…`) inputs
    /// can't have one; a `3…` input (nested SegWit or not) leaves it unknown.
    pub fn of_history(tx: &HistoryTx<'_>) -> Option<Self> {
        let view = &tx.view;
        let sequences: Option<Vec<u32>> = view.inputs.iter().map(|c| c.sequence).collect();
        let witness = |c: &Coin<'_>| {
            matches!(
                c.script,
                ScriptType::P2wpkh | ScriptType::P2wsh | ScriptType::P2tr
            )
        };
        let segwit = if view.inputs.iter().any(witness) {
            true
        } else if !view.inputs.is_empty()
            && view.inputs.iter().all(|c| c.script == ScriptType::P2pkh)
        {
            false
        } else {
            return None;
        };
        Some(Built {
            version: view.meta.version?,
            rbf: sequences?.iter().any(|&q| q < RBF_BELOW),
            locktime: LockKind::of(view.meta.locktime?),
            segwit,
        })
    }
}

/// `nSequence` values below this signal replace-by-fee (BIP125).
const RBF_BELOW: u32 = 0xffff_fffe;

/// What your server said of one payment output ([`Checked::state`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Not spent (as of [`Checked::checked_height`]).
    Unspent,
    /// Spent by a tx built like this; `height` = its block, `None` while in the mempool.
    Spent {
        /// The spender's settings.
        built: Built,
        /// Its block.
        height: Option<u32>,
    },
    /// The address's history is too long to tell ([`MAX_HISTORY`], [`MAX_CANDIDATES`]):
    /// never asked again.
    Busy,
    /// The server couldn't answer (or the question was cut off): asked again later.
    Error,
}

/// One stored answer: its state, and the tip it was asked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    /// What the server said.
    pub state: State,
    /// The chain tip when it was asked.
    pub checked_height: u32,
}

/// Every stored answer, by payment outpoint (`txid` = your spend, `vout` = the payment).
pub type NextSpends = HashMap<(String, u32), Checked>;

/// A payment output to ask your server about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ask {
    /// Your spend.
    pub txid: String,
    /// The payment output.
    pub vout: u32,
    /// The address it pays.
    pub address: String,
    /// Your spend's block (candidates start there).
    pub height: u32,
    /// Asked before (a re-check), not a first question.
    pub recheck: bool,
}

/// What [`assess`] concludes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Assessment {
    /// Your spend's txid → its change's `vout`, where the observer's next-spend rule picks your
    /// change and nothing else.
    pub picks: HashMap<String, u32>,
    /// How many of your payments (spends) can't be decided yet because a payment output hasn't
    /// been asked about (or the answer was an error).
    pub unchecked: u32,
    /// The payment outputs to ask about (first questions first, newest spends first), with the
    /// re-checks that are due at `tip`.
    pub asks: Vec<Ask>,
}

/// Does an output qualify? Unknown is its own answer: never "no".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Q {
    Yes,
    No,
    Maybe,
}

impl Q {
    /// All of `qs`: any No → No; else any Maybe → Maybe; else Yes. (Lazy callers check the
    /// cheap local conditions first and only then the rest.)
    fn all(qs: impl IntoIterator<Item = Q>) -> Q {
        let mut out = Q::Yes;
        for q in qs {
            match q {
                Q::No => return Q::No,
                Q::Maybe => out = Q::Maybe,
                Q::Yes => {}
            }
        }
        out
    }

    fn of(b: bool) -> Q {
        if b { Q::Yes } else { Q::No }
    }
}

/// The observer's cluster of each address that was ever an input (condition 2): a union-find
/// over every non-coinjoin tx's input addresses — yours and anyone else's in your history.
/// Per cluster, the script types it holds and whether it is **complete**: it has no address of
/// someone else (whose other co-spends aren't in your history) and no input of unknown address.
struct Clusters<'a> {
    node: HashMap<&'a str, usize>,
    root: Vec<usize>,
    types: HashMap<usize, HashSet<TypeKey>>,
    complete: HashMap<usize, bool>,
}

/// A [`ScriptType`] as a set key (the enum itself derives no `Hash`).
type TypeKey = u8;

fn type_key(t: ScriptType) -> TypeKey {
    t as u8
}

impl<'a> Clusters<'a> {
    fn build(txs: &[HistoryTx<'a>]) -> Self {
        let mut uf = UnionFind::default();
        let mut node: HashMap<&'a str, usize> = HashMap::new();
        let mut script: Vec<(ScriptType, bool)> = Vec::new(); // per node: type, owned
        let mut gaps: Vec<usize> = Vec::new(); // nodes whose tx had an input of unknown address
        for tx in txs.iter().filter(|t| detect_coinjoin(&t.view).is_none()) {
            let mut first: Option<usize> = None;
            let mut unknown = false;
            for c in &tx.view.inputs {
                let Some(address) = c.address else {
                    unknown = true;
                    continue;
                };
                let n = *node.entry(address).or_insert_with(|| {
                    script.push((c.script, c.owned.is_some()));
                    uf.add()
                });
                match first {
                    Some(f) => {
                        uf.union(f, n);
                    }
                    None => first = Some(n),
                }
            }
            if unknown && let Some(f) = first {
                gaps.push(f);
            }
        }
        let root: Vec<usize> = (0..script.len()).map(|n| uf.find(n)).collect();
        let mut types: HashMap<usize, HashSet<TypeKey>> = HashMap::new();
        let mut complete: HashMap<usize, bool> = HashMap::new();
        for (n, &(t, owned)) in script.iter().enumerate() {
            types.entry(root[n]).or_default().insert(type_key(t));
            let ok = complete.entry(root[n]).or_insert(true);
            *ok = *ok && owned && t != ScriptType::Unknown;
        }
        for g in gaps {
            complete.insert(root[g], false);
        }
        Clusters {
            node,
            root,
            types,
            complete,
        }
    }

    /// Condition 2 for an output of type `t`, in the cluster of the address `of`.
    fn holds(&self, of: &str, t: ScriptType) -> Q {
        let Some(&n) = self.node.get(of) else {
            return Q::Maybe;
        };
        let root = self.root[n];
        if t == ScriptType::Unknown {
            return Q::Maybe;
        }
        if self
            .types
            .get(&root)
            .is_some_and(|s| s.contains(&type_key(t)))
        {
            Q::Yes
        } else if self.complete.get(&root).copied().unwrap_or(false) {
            Q::No
        } else {
            Q::Maybe // someone else's co-spends may bring the type in
        }
    }
}

/// The history the rule reads, indexed once: who spent each outpoint, and the sets of input
/// addresses ever spent together.
struct Facts<'h, 'a> {
    txs: &'h [HistoryTx<'a>],
    spender: HashMap<(&'a str, u32), usize>,
    together: Together<'a>,
    clusters: Clusters<'a>,
    /// How many input coins condition 4 examined, for the cost test.
    #[cfg(test)]
    looked_at: std::cell::Cell<usize>,
}

/// The connected sets of input addresses joined by any shared tx (coinjoins included, unlike
/// [`Clusters`]): each address's set, how many addresses the set holds, and the sets a tx with
/// an input of unknown address spends from.
struct Together<'a> {
    /// Address → its set (the set's union-find root).
    set: HashMap<&'a str, usize>,
    /// How many addresses each set holds, indexed by the root.
    size: Vec<usize>,
    /// The sets a tx with an input of unknown address spends from.
    gap: HashSet<usize>,
}

impl<'a> Together<'a> {
    fn build(txs: &[HistoryTx<'a>]) -> Self {
        let mut uf = UnionFind::default();
        let mut set: HashMap<&'a str, usize> = HashMap::new();
        let mut gaps: Vec<usize> = Vec::new();
        for tx in txs {
            let mut first: Option<usize> = None;
            for a in tx.view.inputs.iter().filter_map(|c| c.address) {
                let n = *set.entry(a).or_insert_with(|| uf.add());
                match first {
                    Some(f) => {
                        uf.union(f, n);
                    }
                    None => first = Some(n),
                }
            }
            if tx.view.inputs.iter().any(|c| c.address.is_none()) {
                gaps.extend(first);
            }
        }
        let mut size = vec![0; set.len()];
        for n in set.values_mut() {
            *n = uf.find(*n);
            size[*n] += 1;
        }
        let gap = gaps.into_iter().map(|n| uf.find(n)).collect();
        Together { set, size, gap }
    }
}

impl<'h, 'a> Facts<'h, 'a> {
    fn new(txs: &'h [HistoryTx<'a>]) -> Self {
        let mut spender = HashMap::new();
        for (t, tx) in txs.iter().enumerate() {
            for prev in tx.view.inputs.iter().filter_map(|c| c.spends) {
                // Stored txs come first (`history::views`): a stored spender wins.
                spender.entry(prev).or_insert(t);
            }
        }
        Facts {
            txs,
            spender,
            together: Together::build(txs),
            clusters: Clusters::build(txs),
            #[cfg(test)]
            looked_at: std::cell::Cell::new(0),
        }
    }

    /// Condition 4 for the tx `t`: its inputs were only ever spent together with each other —
    /// every tx spending from one of its input addresses spends from those addresses only, so
    /// its input addresses are the whole of their [`Together`] set.
    /// Unknown (an input of someone else's, an address not known): `Maybe`.
    fn only_together(&self, t: usize) -> Q {
        let inputs = &self.txs[t].view.inputs;
        if inputs
            .iter()
            .any(|c| c.owned.is_none() || c.address.is_none())
        {
            return Q::Maybe;
        }
        #[cfg(test)]
        self.looked_at.set(self.looked_at.get() + inputs.len());
        let own: HashSet<&str> = inputs.iter().filter_map(|c| c.address).collect();
        let Some(&set) = own.iter().next().and_then(|a| self.together.set.get(a)) else {
            return Q::Yes; // no inputs: nothing was ever spent with them
        };
        if self.together.size[set] > own.len() {
            Q::No
        } else if self.together.gap.contains(&set) {
            Q::Maybe
        } else {
            Q::Yes
        }
    }

    /// Conditions 1, 3 and 4 for an output of yours (`txid:vout`), against `s` (your spend's
    /// settings): all decided from your history. Not spent → No (every spend of your coins is
    /// in it).
    fn spent_like(&self, txid: &str, vout: u32, s: Built) -> Q {
        let Some(&t) = self.spender.get(&(txid, vout)) else {
            return Q::No;
        };
        match Built::of_history(&self.txs[t]) {
            None => Q::Maybe,
            Some(b) if b != s => Q::No,
            Some(_) => self.only_together(t),
        }
    }
}

/// Condition 4 for every tx (`None` = unknown), and how many input coins it examined.
#[cfg(test)]
pub(super) fn only_together_of_each(txs: &[HistoryTx<'_>]) -> (Vec<Option<bool>>, usize) {
    let facts = Facts::new(txs);
    let answers = (0..txs.len())
        .map(|t| match facts.only_together(t) {
            Q::Yes => Some(true),
            Q::No => Some(false),
            Q::Maybe => None,
        })
        .collect();
    (answers, facts.looked_at.get())
}

/// The observer's next-spend verdict on every spend of yours in `txs` (module docs), with the
/// payment outputs to ask about. `index` gives your wallets' change habits (condition 5);
/// `checked` the stored answers; `tip` = the chain tip, for the re-checks that are due (`None`:
/// no re-check is listed — the page's case).
pub fn assess(
    txs: &[HistoryTx<'_>],
    index: &HistoryIndex,
    checked: &NextSpends,
    tip: Option<u32>,
) -> Assessment {
    let facts = Facts::new(txs);
    let mut out = Assessment::default();
    let mut asks: Vec<(bool, u32, Ask)> = Vec::new();
    for tx in txs {
        let (Some(height), false) = (tx.height, tx.pending) else {
            continue; // a pending spend: asked about once it confirms
        };
        let view = &tx.view;
        if detect_coinjoin(view).is_some() {
            continue;
        }
        let Some(change) = real_change(view) else {
            continue; // no change of yours, or a self-transfer
        };
        let Some(s) = Built::of_history(tx) else {
            continue; // its settings aren't known: neither are the observer's comparisons
        };
        let Some(first) = view.inputs.first().and_then(|c| c.address) else {
            continue;
        };
        let habit = by_position(view, index);
        let at_habit = |p: usize| habit.is_none_or(|h| h == p);
        let c = &view.outputs[change];
        let qc = Q::all([
            Q::of(at_habit(change)),
            facts.clusters.holds(first, c.script),
            facts.spent_like(tx.txid, c.n, s),
        ]);
        if qc != Q::Yes {
            continue; // the observer can't pick your change this way: nothing to ask
        }
        let mut verdict = Q::No; // of the payments: does any qualify (or may)?
        let mut unchecked = false;
        for (p, o) in view.outputs.iter().enumerate() {
            if p == change {
                continue;
            }
            // The local conditions first: 5, then 2.
            let local = Q::all([Q::of(at_habit(p)), facts.clusters.holds(first, o.script)]);
            let q = if local == Q::No {
                Q::No
            } else if o.owned.is_some() {
                Q::all([local, facts.spent_like(tx.txid, o.n, s)])
            } else if let Some(address) = o.address {
                let record = checked.get(&(tx.txid.to_string(), o.n));
                let (q, due, first_time) = network(record, s, tip);
                if first_time {
                    unchecked = true;
                }
                if due {
                    let ask = Ask {
                        txid: tx.txid.to_string(),
                        vout: o.n,
                        address: address.to_string(),
                        height,
                        recheck: record.is_some(),
                    };
                    asks.push((record.is_some(), height, ask));
                }
                Q::all([local, q])
            } else if o.value == Some(0) {
                Q::No // a data output (`OP_RETURN`): never spent
            } else {
                Q::Maybe
            };
            verdict = match (verdict, q) {
                (Q::Yes, _) | (_, Q::Yes) => Q::Yes,
                (Q::Maybe, _) | (_, Q::Maybe) => Q::Maybe,
                _ => Q::No,
            };
        }
        if unchecked {
            out.unchecked = out.unchecked.saturating_add(1);
        }
        if verdict == Q::No {
            out.picks.insert(tx.txid.to_string(), c.n);
        }
    }
    // First questions before re-checks; newest spends first within each.
    asks.sort_by_key(|(recheck, height, _)| (*recheck, std::cmp::Reverse(*height)));
    out.asks = asks.into_iter().map(|(_, _, a)| a).collect();
    out
}

/// [`assess`] over the whole history, with the only part of the index it reads — your wallets'
/// change habits ([`super::fingerprint::change_sides`]): the live engine's case.
pub fn assess_history(txs: &[HistoryTx<'_>], checked: &NextSpends, tip: Option<u32>) -> Assessment {
    let index = HistoryIndex::default().with_change_sides(super::fingerprint::change_sides(txs));
    assess(txs, &index, checked, tip)
}

/// A payment output's conditions 1 and 3 from its stored answer (`None` = never asked),
/// against your spend's settings `s`: `(qualifies, ask now, never asked or an error)`. Condition
/// 4 is taken as satisfied. A re-check is due — with `tip` known — for *not spent* and an error
/// after [`RECHECK_BLOCKS`], and for a spender below [`FINAL_CONFIRMATIONS`].
fn network(record: Option<&Checked>, s: Built, tip: Option<u32>) -> (Q, bool, bool) {
    let Some(record) = record else {
        return (Q::Maybe, true, true);
    };
    let aged = |blocks: u32| tip.is_some_and(|t| t >= record.checked_height.saturating_add(blocks));
    match record.state {
        State::Unspent => (Q::No, aged(RECHECK_BLOCKS), false),
        State::Error => (Q::Maybe, aged(RECHECK_BLOCKS), true),
        State::Busy => (Q::Maybe, false, false),
        State::Spent { built, height } => {
            let confirmations = match (tip, height) {
                (Some(t), Some(h)) => t.saturating_sub(h).saturating_add(1),
                _ => 0,
            };
            let due = tip.is_some() && confirmations < FINAL_CONFIRMATIONS;
            (Q::of(built == s), due, false)
        }
    }
}

/// What the next-spend rule adds to a [`HistoryIndex`]: the picks, and what the Privacy tab
/// says about the checks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NextSpendIndex {
    /// Your spend's txid → its change's `vout` ([`Assessment::picks`]).
    pub picks: HashMap<String, u32>,
    /// Payments not decided yet ([`Assessment::unchecked`]).
    pub unchecked: u32,
    /// The setting (Settings → Privacy): your server is asked.
    pub checking: bool,
}

impl NextSpendIndex {
    /// What the Privacy tab says about the checks.
    pub fn summary(&self) -> Summary {
        Summary {
            checking: self.checking,
            unchecked: self.unchecked,
        }
    }
}

/// The [`NextSpendIndex`] of the whole history: [`assess`] over `txs` with `index` (its change
/// habits) and the stored answers `checked` — the page's case, no re-check listed. `checking`
/// = the setting. Stored answers count with the setting off too (they are what your server
/// already said); only new questions stop.
pub fn index(
    txs: &[HistoryTx<'_>],
    index: &HistoryIndex,
    checked: &NextSpends,
    checking: bool,
) -> NextSpendIndex {
    let assessed = assess(txs, index, checked, None);
    NextSpendIndex {
        picks: assessed.picks,
        unchecked: assessed.unchecked,
        checking,
    }
}

/// What the Privacy tab says about the checks (`GET /api/privacy`'s `next_spend`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct Summary {
    /// The setting is on.
    pub checking: bool,
    /// How many of your payments can't be decided yet.
    pub unchecked: u32,
}

// ---------- the table (schema v14) ----------

/// Every stored answer. Rows the app can't read (a state it doesn't know, a missing setting)
/// are left out: as if never asked.
pub fn load(conn: &Connection) -> Result<NextSpends, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT txid, vout, state, version, rbf, locktime_kind, segwit, spender_height, \
         checked_height FROM next_spends",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, Option<bool>>(4)?,
            r.get::<_, Option<String>>(5)?,
            r.get::<_, Option<bool>>(6)?,
            r.get::<_, Option<i64>>(7)?,
            r.get::<_, i64>(8)?,
        ))
    })?;
    let mut out = NextSpends::new();
    for row in rows {
        let (txid, vout, state, version, rbf, lock, segwit, height, checked) = row?;
        let (Ok(vout), Ok(checked_height)) = (u32::try_from(vout), u32::try_from(checked)) else {
            continue;
        };
        let state = match state.as_str() {
            "unspent" => State::Unspent,
            "unknown_busy" => State::Busy,
            "error" => State::Error,
            "spent" => {
                let built = (|| {
                    Some(Built {
                        version: i32::try_from(version?).ok()?,
                        rbf: rbf?,
                        locktime: lock_kind(lock.as_deref()?)?,
                        segwit: segwit?,
                    })
                })();
                let Some(built) = built else { continue };
                State::Spent {
                    built,
                    height: height
                        .and_then(|h| u32::try_from(h).ok())
                        .filter(|&h| h > 0),
                }
            }
            _ => continue,
        };
        out.insert(
            (txid, vout),
            Checked {
                state,
                checked_height,
            },
        );
    }
    Ok(out)
}

fn lock_kind(s: &str) -> Option<LockKind> {
    match s {
        "zero" => Some(LockKind::Zero),
        "height" => Some(LockKind::Height),
        "time" => Some(LockKind::Time),
        _ => None,
    }
}

fn lock_name(k: LockKind) -> &'static str {
    match k {
        LockKind::Zero => "zero",
        LockKind::Height => "height",
        LockKind::Time => "time",
    }
}

/// Store the answer for the payment `txid:vout` — only while your spend `txid` is stored (a
/// spend that vanished meanwhile gets no row). `spender` = the spending tx's id (kept, never
/// shown or logged). Replaces an earlier answer.
pub fn save(
    conn: &Connection,
    txid: &str,
    vout: u32,
    checked: &Checked,
    spender: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    let (state, built, height) = match checked.state {
        State::Unspent => ("unspent", None, None),
        State::Busy => ("unknown_busy", None, None),
        State::Error => ("error", None, None),
        State::Spent { built, height } => ("spent", Some(built), height),
    };
    conn.execute(
        "INSERT OR REPLACE INTO next_spends (txid, vout, state, spender_txid, version, rbf, \
         locktime_kind, segwit, spender_height, checked_height) \
         SELECT ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10 WHERE EXISTS (SELECT 1 FROM txs WHERE txid = ?1)",
        params![
            txid,
            vout,
            state,
            spender.filter(|_| built.is_some()),
            built.map(|b| b.version),
            built.map(|b| b.rbf),
            built.map(|b| lock_name(b.locktime)),
            built.map(|b| b.segwit),
            height,
            checked.checked_height,
        ],
    )?;
    Ok(())
}
