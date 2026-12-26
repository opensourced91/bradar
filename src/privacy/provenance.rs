//! The history of one coin (D42, revised by D58) — the transactions of yours it came through,
//! newest first, back to where each part of it came from outside. Pure: from [`HistoryTx`]s,
//! the [`HistoryIndex`], the [`Settings`] and your labels, no SQL, no I/O.
//!
//! **A tree, every branch followed.** Start at the transaction that created the coin. Every coin
//! of yours that a step spent is traced back to the step that created it — each its own branch,
//! ordered **largest coin first** (by value; a tie goes to the **oldest** — the lower block,
//! pending last — then to the smaller `txid:vout`, [`largest_first`]) — until a step spent no
//! coin of yours (*from outside*) or the cap is reached (*older steps not shown*).
//!
//! **A worklist, not recursion.** [`history`] keeps a queue ([`VecDeque`]) of steps whose coins
//! are still to trace. Each turn takes the oldest entry off the front and adds the steps that
//! created its coins at the back, so the walk goes **breadth first, level by level, largest
//! coin first**: the newest steps of every branch are found before the oldest of any. A chain
//! of 10,000 transactions costs at most [`MAX_STEPS`] turns and never the call stack.
//!
//! **The cap counts every step.** At most [`MAX_STEPS`] steps in all branches together; because
//! of the order above, what the cap leaves out is always the oldest. A step with a coin left
//! out says so in its own [`Step::end`] — every leaf carries its own end, not one for the whole
//! history.
//!
//! **A step reached twice is one step.** A map from txid to arena index (the visited set):
//! when two branches share an earlier transaction, the second one only points at the entry
//! the first made (it follows the coin it was first reached by). It also guarantees the walk
//! ends even on a history that came back on itself (impossible on a real chain).
//!
//! **An arena, not a tree of `Box`es.** Every step is one entry of a flat `Vec<Step>`, and the
//! links between them are **indexes** into it ([`Step::parents`]). The walk pushes a step, then
//! writes its index into the entry that spent its coin: a tree of `Box<Step>` would need that
//! entry borrowed mutably while its parents are still being built, and a step shared by two
//! branches would need two owners. Indexes are plain numbers, so the borrow checker has
//! nothing to object to, and the JSON is a flat list.
//!
//! **Invariants:** `steps[0]` created the coin; `steps.len() <= MAX_STEPS`; every index in
//! `parents` is in the arena; each txid appears once; the worklist never holds more entries
//! than the arena; the same input gives the same steps in the same order.
//!
//! **Notes per step reuse the per-transaction and per-coin findings** — no new heuristic: each step lists the
//! findings of its transaction that point at the coin it made (address reuse, change
//! identifiable, dust, toxic change, consolidation) or concern the whole spend (merged coins,
//! KYC and non-KYC merged, two sources together, a non-KYC deposit, script fingerprint), plus a
//! peel chain at the coin when there is one ([`coins::PEEL_CHAIN_MIN`]). A coinjoin's mixed
//! output carries [`GainKind::Mixed`] instead of its note: privacy **gained**, as data. The page
//! writes every sentence.

use super::coins::{self, CoinNote};
use super::graph::{self, Graph};
use super::heuristics;
use super::{Coin, CoinjoinKind, FindingKind, HistoryIndex, HistoryTx, Settings};
use crate::labels::{CoinLabel, LabelIndex, Origin, outpoint_ref};
use crate::lightning::channels::{ChannelIndex, ChannelTag};
use crate::util;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet, VecDeque};

/// The most steps a history shows, all branches together; older ones are left out (the page
/// says so).
pub const MAX_STEPS: usize = 50;

/// A coin's history (`GET /api/privacy/history`). Serialized as `{"coin": {…}, "steps": […]}`:
/// `steps[0]` is the transaction that created the coin; each step names the steps that created
/// the coins of yours it spent in `parents`, and where its branch stops in `end`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CoinHistory {
    /// The coin itself.
    pub coin: ThisCoin,
    /// Every step of every branch, in one arena (module docs): index 0 first.
    pub steps: Vec<Step>,
}

/// The coin whose history this is.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThisCoin {
    /// The tx that created it.
    pub txid: String,
    /// Its output index there.
    pub vout: u32,
    /// Its value in sats (`None` = unknown).
    pub value: Option<u64>,
    /// Its address (`None` = no address form).
    pub address: Option<String>,
    /// The owning wallet's id.
    pub wallet: String,
    /// Its effective origin (label tag, else the wallet's default).
    pub origin: Origin,
    /// That origin is the wallet's default.
    pub origin_default: bool,
    /// Its label as the Coins tab shows it (own, else address, else transaction).
    pub label: Option<CoinLabel>,
    /// Already spent (by a stored transaction, or a pending one spending a pending coin).
    pub spent: bool,
    /// Created by a pending transaction.
    pub pending: bool,
}

/// Where a branch stops, on the step it stops at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum End {
    /// The step spent no coin of yours: its coins came from outside, nothing is known before.
    Outside,
    /// At least one coin of yours the step spent wasn't traced: [`MAX_STEPS`] steps were
    /// already shown.
    OlderNotShown,
    /// A coin of yours the step spent isn't in your history (never seen in practice: every coin
    /// of yours was created by a stored or pending transaction).
    Unknown,
    /// The step brought the coin out of a Lightning channel of your node (D48): what happened
    /// inside the channel isn't on the chain.
    Channel,
}

/// What kind of transaction a step is. Tagged JSON like a finding: `{"kind": "coinjoin",
/// "coinjoin": "whirlpool", "equal_outputs": 5, …}`. New kinds slot in as new variants — the
/// page reads its words and icon from one table.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StepKind {
    /// No coin of yours went in: someone paid you.
    Received,
    /// One coin of yours paid someone else; the coin followed is its change.
    PaymentWithChange,
    /// Several coins of yours paid someone else together.
    SpentTogether {
        /// How many coins of yours.
        count: u32,
    },
    /// Several coins of yours merged, every output yours.
    Consolidation {
        /// How many coins of yours.
        count: u32,
    },
    /// One coin of yours moved, every output yours.
    ToYourself,
    /// A coinjoin shape (the per-transaction detection).
    Coinjoin {
        /// Which kind of coinjoin.
        coinjoin: CoinjoinKind,
        /// How many outputs share the followed coin's value (or the largest mixed set when the
        /// coin followed isn't mixed).
        equal_outputs: u32,
    },
    /// It funded a channel of your Lightning node; the coin followed is its change (D48).
    ChannelOpen {
        /// The channel's peer (66 hex; the page shows its alias when it knows one).
        peer: String,
        /// The channel's capacity, sats.
        capacity: u64,
        channel_point: String,
    },
    /// It brought the coin out of a channel of your node: a close spending the channel point,
    /// or a sweep of a close's output that isn't yours (D48). The history stops here.
    FromChannel {
        peer: String,
        capacity: u64,
        channel_point: String,
    },
}

impl StepKind {
    fn channel_open(tag: ChannelTag) -> Self {
        StepKind::ChannelOpen {
            peer: tag.peer,
            capacity: tag.capacity,
            channel_point: tag.channel_point,
        }
    }
    fn from_channel(tag: ChannelTag) -> Self {
        StepKind::FromChannel {
            peer: tag.peer,
            capacity: tag.capacity,
            channel_point: tag.channel_point,
        }
    }
}

/// Privacy a step gained for the coin followed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GainKind {
    /// It is a mixed coinjoin output: linked to nothing before.
    Mixed,
}

/// The part one input or output plays in a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// An input: the largest coin of yours spent ([`largest_first`]) — the first branch.
    History,
    /// An input: another coin of yours spent in the step — a branch of its own too.
    AlsoSpent,
    /// An output: the coin this step made that the history follows.
    Followed,
    /// An output: another coin of yours.
    Yours,
    /// Someone else's input or output.
    External,
}

/// One input or output of a step.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepCoin {
    /// `vin` or `vout`.
    pub n: u32,
    /// Value in sats (`None` = unknown).
    pub value: Option<u64>,
    /// Address (`None` = unknown or no address form).
    pub address: Option<String>,
    /// Its part in the step.
    pub role: Role,
    /// For a coin of yours, its `txid:vout` — an input's, the coin it spends; `None` otherwise.
    pub coin: Option<String>,
    /// For a coin of yours, its effective origin.
    pub origin: Option<Origin>,
    /// For a coin of yours, its label (own, else address, else transaction).
    pub label: Option<CoinLabel>,
}

/// One transaction on a coin's way.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Step {
    /// The transaction id.
    pub txid: String,
    /// In the mempool, not confirmed yet.
    pub pending: bool,
    /// Its block height (`None` while pending).
    pub height: Option<u32>,
    /// Its block time, unix seconds (`None` while pending or unknown).
    pub time: Option<u64>,
    /// Its fee in sats (`None` = unknown).
    pub fee: Option<u64>,
    /// Its virtual size in vB (`None` = unknown).
    pub vsize: Option<u64>,
    /// What kind of transaction it is.
    #[serde(flatten)]
    pub kind: StepKind,
    /// The transaction's own label.
    pub label: Option<String>,
    /// The coin it made that the history follows (`txid:vout`).
    pub coin: String,
    /// Every input, in order.
    pub inputs: Vec<StepCoin>,
    /// Every output, in order.
    pub outputs: Vec<StepCoin>,
    /// The notes this step added (module docs), most serious first.
    pub added: Vec<CoinNote>,
    /// Privacy it gained for the coin followed.
    pub gained: Option<GainKind>,
    /// A coinjoin's unmixed change of yours that you still hold (`txid:vout`).
    pub held_change: Vec<String>,
    /// The steps that created the coins of yours spent here (indexes into the arena), the
    /// largest coin first ([`largest_first`]); one entry per step, even when it made two of
    /// them. Empty for a leaf.
    pub parents: Vec<usize>,
    /// Why this branch stops here, or doesn't go on in full (`None` = every coin of yours it
    /// spent is traced in `parents`).
    pub end: Option<End>,
}

/// Parse a coin reference `<txid>:<vout>` strictly: 64 lowercase hex, a colon, a decimal
/// `u32` without sign or leading zeros. The txid is **borrowed** from `raw` (the elided
/// lifetime ties the result to the input).
pub fn parse_coin(raw: &str) -> Result<(&str, u32), &'static str> {
    const BAD: &str = "malformed coin (expected <64 lowercase hex>:<output index>)";
    let (txid, vout) = raw.split_once(':').ok_or(BAD)?;
    let digits = !vout.is_empty() && vout.bytes().all(|b| b.is_ascii_digit());
    if !util::is_txid(txid) || !digits || (vout.len() > 1 && vout.starts_with('0')) {
        return Err(BAD);
    }
    let vout = vout.parse::<u32>().map_err(|_| BAD)?;
    Ok((txid, vout))
}

/// What every step needs, gathered once: the history, where each tx sits in it, the graph
/// (for peel chains), the coins still held, the index, the settings and the labels.
struct Ctx<'h, 'a> {
    txs: &'h [HistoryTx<'a>],
    at: HashMap<&'a str, usize>,
    graph: Graph<'a>,
    held: HashSet<(&'a str, u32)>,
    index: &'h HistoryIndex,
    settings: &'h Settings,
    labels: &'h LabelIndex,
    /// Your node's channel txs (D48), to name a channel open or close.
    channels: &'h ChannelIndex,
}

/// One step as built, before the walk links it: the step, and the coins of yours it spent,
/// the largest first — the branches still to trace.
struct Built<'a> {
    step: Step,
    spent: Vec<(&'a str, u32)>,
}

/// The coins of yours a transaction spent, **largest first** (D42's tie rule, kept by D58): a
/// tie goes to the **oldest** (lower block; pending, or a creating tx not in the history,
/// counts as newest), then to the smaller `txid:vout`. `height_of` = the block of the tx that
/// created a coin. Empty = no coin of yours went in. This is the order of a step's branches.
///
/// The sort key `(value, Reverse(height), Reverse(outpoint))` compares the value first;
/// [`Reverse`] flips the order of what should win a tie on *smaller*. Sorting by that key in
/// reverse (`b` before `a`) puts the largest value first, then the lowest height, then the
/// smallest outpoint. Every outpoint is distinct, so the order is total: same input, same
/// order.
pub fn largest_first<'a>(
    inputs: &[Coin<'a>],
    height_of: impl Fn(&str) -> Option<u32>,
) -> Vec<(&'a str, u32)> {
    let mut mine: Vec<((&'a str, u32), Option<u64>)> = inputs
        .iter()
        .filter(|c| c.owned.is_some())
        .filter_map(|c| Some((c.spends?, c.value)))
        .collect();
    // `|&((txid, vout), value)|` copies the pair out of the `&` the closure is handed: the key
    // holds a `&'a str` from the rows, not a borrow of the vector being sorted. "Cached": each
    // coin's height is looked up once, not at every comparison.
    mine.sort_by_cached_key(|&((txid, vout), value)| {
        let height = height_of(txid).unwrap_or(u32::MAX);
        Reverse((value, Reverse(height), Reverse((txid, vout))))
    });
    mine.into_iter().map(|(spends, _)| spends).collect()
}

impl<'a> Ctx<'_, 'a> {
    /// The position in the history of the tx that created coin `(txid, vout)`, with that
    /// output's position — if it is there and the output is yours.
    fn coin_at(&self, (txid, vout): (&str, u32)) -> Option<(usize, usize)> {
        let t = *self.at.get(txid)?;
        let o = self.txs[t]
            .view
            .outputs
            .iter()
            .position(|o| o.n == vout && o.owned.is_some())?;
        Some((t, o))
    }

    /// The label and origin of coin `txid:vout` of yours at `address`, owned by `wallet`.
    fn coin_facts(
        &self,
        txid: &str,
        vout: u32,
        coin: &Coin<'_>,
    ) -> (Option<CoinLabel>, Option<Origin>) {
        let wallet = coin.owned.map(|o| o.wallet);
        (
            self.labels.coin_inherited(txid, vout, coin.address),
            Some(self.index.origin(txid, vout, wallet)),
        )
    }

    /// Build the step of tx `t` that follows its output at position `o` (not linked yet).
    fn step(&self, t: usize, o: usize) -> Built<'a> {
        let tx = &self.txs[t];
        let view = &tx.view;
        let vout = view.outputs[o].n;
        let height_of = |txid: &str| self.at.get(txid).and_then(|&p| self.txs[p].height);
        let spent = largest_first(&view.inputs, height_of);
        let history = spent.first().copied();
        let inputs = view
            .inputs
            .iter()
            .map(|c| {
                let (role, coin, (label, origin)) = match (c.owned, c.spends) {
                    (Some(_), Some(spends)) => {
                        let role = if Some(spends) == history {
                            Role::History
                        } else {
                            Role::AlsoSpent
                        };
                        let facts = self.coin_facts(spends.0, spends.1, c);
                        (role, Some(outpoint_ref(spends.0, spends.1)), facts)
                    }
                    _ => (Role::External, None, (None, None)),
                };
                StepCoin {
                    n: c.n,
                    value: c.value,
                    address: c.address.map(str::to_string),
                    role,
                    coin,
                    origin,
                    label,
                }
            })
            .collect();
        let outputs = view
            .outputs
            .iter()
            .map(|c| {
                let (role, coin, (label, origin)) = match c.owned {
                    Some(_) => {
                        let role = if c.n == vout {
                            Role::Followed
                        } else {
                            Role::Yours
                        };
                        let facts = self.coin_facts(tx.txid, c.n, c);
                        (role, Some(outpoint_ref(tx.txid, c.n)), facts)
                    }
                    None => (Role::External, None, (None, None)),
                };
                StepCoin {
                    n: c.n,
                    value: c.value,
                    address: c.address.map(str::to_string),
                    role,
                    coin,
                    origin,
                    label,
                }
            })
            .collect();

        let kind = self.channel_kind(tx).unwrap_or_else(|| kind_of(tx, o));
        let findings = super::analyze(view, self.index, self.settings);
        let gained = findings
            .iter()
            .any(|f| {
                matches!(f.kind, FindingKind::CoinjoinMixed { .. }) && f.outputs.contains(&vout)
            })
            .then_some(GainKind::Mixed);
        let mut added: Vec<CoinNote> = findings
            .iter()
            .filter(|f| added_by_step(&f.kind, &f.outputs, vout))
            // The mixed note is the gain itself, carried by `gained`.
            .filter(|f| !matches!(f.kind, FindingKind::CoinjoinMixed { .. }))
            .map(|f| CoinNote {
                kind: f.kind.clone(),
                level: f.level,
            })
            .collect();
        added.extend(coins::peel_note(&self.graph, tx.txid, vout));
        // D50: a public channel's funding change, a coin out of a close — added at this step.
        added.extend(super::lightning::coin_notes(tx, vout, self.channels));
        added.sort_by_key(|n| Reverse(n.level));
        let held_change = findings
            .iter()
            .filter(|f| matches!(f.kind, FindingKind::ToxicChange { .. }))
            .flat_map(|f| f.outputs.iter().copied())
            .filter(|&n| n != vout && self.held.contains(&(tx.txid, n)))
            .map(|n| outpoint_ref(tx.txid, n))
            .collect();

        Built {
            step: Step {
                txid: tx.txid.to_string(),
                pending: tx.pending,
                height: tx.height,
                time: tx.time,
                fee: tx.fee,
                vsize: tx.vsize,
                kind,
                label: self.labels.tx.get(tx.txid).cloned(),
                coin: outpoint_ref(tx.txid, vout),
                inputs,
                outputs,
                added,
                gained,
                held_change,
                parents: Vec::new(),
                end: None,
            },
            spent,
        }
    }
}

impl Ctx<'_, '_> {
    /// A channel step (D48), if `tx` is one: it spends a channel point, or sweeps a close's
    /// output that isn't yours → *from a channel*; it funds a channel → *channel open*.
    fn channel_kind(&self, tx: &HistoryTx<'_>) -> Option<StepKind> {
        let spends = || tx.view.inputs.iter().filter_map(|c| c.spends);
        if let Some(tag) = spends().find_map(|(t, v)| self.channels.channel_at(t, v)) {
            return Some(StepKind::from_channel(tag));
        }
        // A close's output that is already yours is an ordinary coin: spending it is no sweep.
        let mut foreign = tx.view.inputs.iter().filter(|c| c.owned.is_none());
        if let Some(tag) = foreign.find_map(|c| self.channels.close(c.spends?.0)) {
            return Some(StepKind::from_channel(tag));
        }
        if let Some(tag) = self.channels.close(tx.txid) {
            return Some(StepKind::from_channel(tag));
        }
        self.channels.open(tx.txid).map(StepKind::channel_open)
    }
}

/// Does a finding of a step's transaction belong to the coin it made (output `vout`)? Those
/// that point at that output, and those about the whole spend.
fn added_by_step(kind: &FindingKind, outputs: &[u32], vout: u32) -> bool {
    outputs.contains(&vout)
        || matches!(
            kind,
            FindingKind::MergedCoins { .. }
                | FindingKind::KycMerge { .. }
                | FindingKind::SourcesTogether { .. }
                | FindingKind::NonKycDeposit { .. }
                | FindingKind::ScriptFingerprint { .. }
        )
}

/// The kind of tx `tx`, following its output at position `o`: a coinjoin shape first, then by
/// your inputs and outputs.
fn kind_of(tx: &HistoryTx<'_>, o: usize) -> StepKind {
    let view = &tx.view;
    if let Some(cj) = heuristics::detect_coinjoin(view) {
        let own_set = view.outputs[o]
            .value
            .and_then(|v| cj.mixed.get(&v))
            .copied();
        let largest = cj.mixed.values().max().copied().unwrap_or(0);
        return StepKind::Coinjoin {
            coinjoin: cj.kind,
            equal_outputs: own_set.unwrap_or(largest),
        };
    }
    let mine = view.inputs.iter().filter(|c| c.owned.is_some()).count();
    let count = u32::try_from(mine).unwrap_or(u32::MAX);
    let all_yours = view.outputs.iter().all(|c| c.owned.is_some());
    match (mine, all_yours) {
        (0, _) => StepKind::Received,
        (1, true) => StepKind::ToYourself,
        (_, true) => StepKind::Consolidation { count },
        (1, false) => StepKind::PaymentWithChange,
        (_, false) => StepKind::SpentTogether { count },
    }
}

/// The history of your coin `txid:vout` (module docs), or `None` when it isn't a coin of yours
/// in `txs` (unknown tx, no such output, or someone else's). Held or spent, stored or pending.
/// `index` must cover the whole history ([`super::history::coins_index`]).
///
/// `channels` = your node's channel txs (D48): a step that funded a channel reads *channel
/// open*; one that took the coin out of a channel reads *from a channel*, and the walk stops
/// there ([`End::Channel`]).
pub fn history(
    txs: &[HistoryTx<'_>],
    index: &HistoryIndex,
    settings: &Settings,
    labels: &LabelIndex,
    channels: &ChannelIndex,
    (txid, vout): (&str, u32),
) -> Option<CoinHistory> {
    let mut ctx = Ctx {
        txs,
        at: txs.iter().enumerate().map(|(n, t)| (t.txid, n)).collect(),
        graph: graph::build(txs, index, settings),
        held: HashSet::new(),
        index,
        settings,
        labels,
        channels,
    };
    let start = ctx.coin_at((txid, vout))?;
    ctx.held = coins::unspent(txs)
        .into_iter()
        .map(|(t, o)| (txs[t].txid, txs[t].view.outputs[o].n))
        .collect();
    let coin = {
        let (t, o) = start;
        let (tx, out) = (&txs[t], &txs[t].view.outputs[o]);
        let wallet = out.owned.map(|w| w.wallet);
        let origin = index.coin_origin(tx.txid, out.n, wallet);
        ThisCoin {
            txid: tx.txid.to_string(),
            vout: out.n,
            value: out.value,
            address: out.address.map(str::to_string),
            wallet: wallet.unwrap_or_default().to_string(),
            origin: origin.origin,
            origin_default: origin.wallet_default,
            label: labels.coin_inherited(tx.txid, out.n, out.address),
            spent: !ctx.held.contains(&(tx.txid, out.n)),
            pending: tx.pending,
        }
    };

    // The walk (module docs): a worklist of steps whose coins are still to trace, breadth
    // first. `steps` is the arena; `seen` maps a txid to its entry (the visited set).
    let mut steps: Vec<Step> = Vec::new();
    let mut seen: HashMap<&str, usize> = HashMap::new();
    let mut work: VecDeque<(usize, Vec<(&str, u32)>)> = VecDeque::new();
    let (t, o) = start;
    seen.insert(txs[t].txid, 0);
    add_step(&mut steps, &mut work, ctx.step(t, o));
    while let Some((me, spent)) = work.pop_front() {
        // `spent` was moved out of the queue: this turn owns it, and the loop consumes it.
        let mut end = None;
        for coin in spent {
            let Some((t, o)) = ctx.coin_at(coin) else {
                end = end.or(Some(End::Unknown));
                continue;
            };
            let parent = match seen.get(txs[t].txid) {
                Some(&shared) => shared, // reached before: point at it, no new entry
                None if steps.len() == MAX_STEPS => {
                    end = Some(End::OlderNotShown);
                    continue;
                }
                None => {
                    let added = add_step(&mut steps, &mut work, ctx.step(t, o));
                    seen.insert(txs[t].txid, added);
                    added
                }
            };
            // Index links: write into an earlier entry by position — no borrow of it is held
            // across the `add_step` above. Two coins from one tx: one parent.
            if !steps[me].parents.contains(&parent) {
                steps[me].parents.push(parent);
            }
        }
        steps[me].end = end;
    }
    Some(CoinHistory { coin, steps })
}

/// Push `built`'s step onto the arena and return its index; queue its coins to trace — unless
/// it is a leaf, whose end is known at once (*from outside*, *from a channel*).
///
/// `steps` and `work` are borrowed mutably (`&mut`) for the call only; `built` is moved in —
/// its step moves into the arena, its coin list into the queue, nothing is copied.
fn add_step<'a>(
    steps: &mut Vec<Step>,
    work: &mut VecDeque<(usize, Vec<(&'a str, u32)>)>,
    built: Built<'a>,
) -> usize {
    let Built { mut step, spent } = built;
    let me = steps.len();
    if matches!(step.kind, StepKind::FromChannel { .. }) {
        step.end = Some(End::Channel); // inside the channel, nothing is on the chain
    } else if spent.is_empty() {
        step.end = Some(End::Outside);
    } else {
        work.push_back((me, spent));
    }
    steps.push(step);
    me
}
