//! The per-transaction heuristics (D37, D52). Each is a plain function over a [`TxView`], the
//! [`HistoryIndex`] and the [`Settings`], listed in [`super::HEURISTICS`]. Each rule, its
//! thresholds and why, sits on its function.

use super::sources::Knows;
use super::{
    CHANGE_CHAIN, ChangeReason, Coin, CoinjoinKind, Finding, FindingKind, HistoryIndex, Level,
    Settings, TxView, WalletScript,
};
use crate::labels::Origin;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// A "round" amount: a multiple of 10,000 sats (0.0001 BTC). People and invoices pay round
/// amounts; change, being what's left over, almost never is.
pub const ROUND_SATS: u64 = 10_000;

/// Whirlpool's pool denominations in sats (0.001, 0.01, 0.05 and 0.5 BTC).
pub const WHIRLPOOL_POOLS: [u64; 4] = [100_000, 1_000_000, 5_000_000, 50_000_000];

/// Whirlpool's fixed shape: 5 inputs, 5 outputs.
const WHIRLPOOL_SIZE: usize = 5;

/// A WabiSabi round has at least this many inputs **and** this many outputs. Real Wasabi 2
/// rounds have hundreds; 50 still admits a small coordinator's round while ruling out the
/// shapes that also repeat values — an exchange's batched withdrawal (many outputs, few inputs)
/// and a small JoinMarket join (left to the generic rule).
pub const WABISABI_MIN_COINS: usize = 50;

/// …and at least this many distinct values each repeated [`WABISABI_MIN_REPEATS`] times: Wasabi
/// splits every coin into standard denominations, so a round repeats many values at once, while
/// a batch of payments repeats one or two at most.
const WABISABI_MIN_VALUES: usize = 5;

/// See [`WABISABI_MIN_VALUES`].
const WABISABI_MIN_REPEATS: u32 = 3;

/// The generic *n equal outputs* coinjoin (JoinMarket among them): at least this many outputs
/// of one value. Two equal outputs happen by chance (a payment and a change that match); three,
/// with at least as many inputs, is the coinjoin pattern observers flag.
pub const COINJOIN_MIN_EQUAL: u32 = 3;

/// The generic coinjoin's inputs-to-outputs ratio stays between 1:5 and 5:1 (D52): a payout
/// from a few inputs to many outputs is a batch, not a join.
pub const COINJOIN_MAX_RATIO: usize = 5;

/// An exchange-type payout pays **more than** this many outputs (D52) — the published batch
/// payout rule's default.
pub const PAYOUT_MIN_OUTPUTS: usize = 20;

/// …to at least this many address types: a service pays whatever address each customer gave.
pub const PAYOUT_MIN_TYPES: usize = 2;

/// The indexes (`n`: `vin` / `vout`) of `coins`.
fn ns<'c>(coins: impl Iterator<Item = &'c Coin<'c>>) -> Vec<u32> {
    coins.map(|c| c.n).collect()
}

// ---------- address reuse ----------

/// **Address reuse — Exposed.** For each address of yours in this tx (as an input's or an
/// output's), in order of appearance: if it has received **more than one** coin in your
/// history (stored and pending, counted by the [`HistoryIndex`]), one finding with `times` —
/// everything ever paid to it is linked to the same owner. An address the index didn't count
/// is skipped.
pub fn address_reuse(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let mut seen: Vec<&str> = Vec::new();
    for coin in tx.inputs.iter().chain(&tx.outputs) {
        if let (Some(address), Some(_)) = (coin.address, coin.owned)
            && !seen.contains(&address)
        {
            seen.push(address);
        }
    }
    seen.into_iter()
        .filter_map(|address| {
            let times = index.receives(address).filter(|t| *t > 1)?;
            let at = |c: &&Coin| c.address == Some(address);
            Some(Finding {
                kind: FindingKind::AddressReuse {
                    address: address.to_string(),
                    times,
                },
                level: Level::Exposed,
                outputs: ns(tx.outputs.iter().filter(at)),
                inputs: ns(tx.inputs.iter().filter(at)),
            })
        })
        .collect()
}

// ---------- merged coins and consolidation ----------

/// **Merged coins (common-input-ownership) — Caution**, **Exposed** when the coins come from
/// two or more of your wallets: two or more of your coins spent in one tx. Observers assume
/// every input of a tx has one owner, so the coins — and their histories — are now linked; two
/// wallets you keep apart are linked to each other. Not for a coinjoin (its inputs have many
/// owners, by design).
pub fn merged_coins(tx: &TxView<'_>, _: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let owned: Vec<_> = tx.owned_inputs().collect();
    if owned.len() < 2 || detect_coinjoin(tx).is_some() {
        return Vec::new();
    }
    let mut wallets: Vec<String> = Vec::new();
    for (_, o) in &owned {
        if !wallets.iter().any(|w| w == o.wallet) {
            wallets.push(o.wallet.to_string());
        }
    }
    let level = if wallets.len() >= 2 {
        Level::Exposed
    } else {
        Level::Caution
    };
    vec![Finding {
        kind: FindingKind::MergedCoins {
            count: count(owned.len()),
            wallets,
        },
        level,
        outputs: Vec::new(),
        inputs: owned.iter().map(|(c, _)| c.n).collect(),
    }]
}

/// **KYC and non-KYC merged — Exposed** (D40): among your inputs, at least one coin whose origin
/// is KYC and one whose origin is non-KYC (your `#kyc` / `#nokyc` label tags, else the wallet's
/// default origin — via the index, [`HistoryIndex::coin_origin`]). The named sources that
/// directly knew the KYC inputs before this spend are carried along when there are any (D67 §5);
/// a source that learns the coins only from this deposit (`Knows::Deposit`) does not count.
/// Observers assume the inputs have one owner, and whoever holds the KYC records (an exchange,
/// anyone it shares them with) knows that owner's name — now for the non-KYC coins too. A coin
/// of unknown origin counts as neither. Not for a coinjoin (its inputs aren't linked).
pub fn kyc_merge(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    if detect_coinjoin(tx).is_some() {
        return Vec::new();
    }
    let (mut kyc, mut non_kyc) = (Vec::new(), Vec::new());
    let mut sources = BTreeSet::new();
    for (coin, owned) in tx.owned_inputs() {
        let Some((txid, vout)) = coin.spends else {
            continue;
        };
        match index.origin(txid, vout, Some(owned.wallet)) {
            Origin::Kyc => {
                kyc.push(coin.n);
                for known in index.coin_sources(txid, vout, Some(owned.wallet)) {
                    if known.how == Knows::Deposit {
                        continue;
                    }
                    if let Some(name) = known.source {
                        sources.insert(name);
                    }
                }
            }
            Origin::NonKyc => non_kyc.push(coin.n),
            Origin::Unknown => {}
        }
    }
    if kyc.is_empty() || non_kyc.is_empty() {
        return Vec::new();
    }
    let mut inputs: Vec<u32> = kyc.iter().chain(&non_kyc).copied().collect();
    inputs.sort_unstable();
    vec![Finding {
        kind: FindingKind::KycMerge {
            kyc: count(kyc.len()),
            non_kyc: count(non_kyc.len()),
            sources: sources.into_iter().collect(),
        },
        level: Level::Exposed,
        outputs: Vec::new(),
        inputs,
    }]
}

/// **Two sources together — Caution** (D67 §5): your inputs include coins directly known to two
/// or more named KYC sources, and at least one of those sources does not directly know every
/// input that has a named source. Spending the coins together lets a source that knows one link
/// the coins only another knew. Reads each input's direct sources
/// ([`HistoryIndex::coin_sources`]) as they stood before this spend — a source that learns a coin
/// only from this deposit (`Knows::Deposit`) does not count; unnamed sources do not count either.
/// Not for a coinjoin (its inputs aren't linked).
pub fn sources_together(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    if detect_coinjoin(tx).is_some() {
        return Vec::new();
    }
    let mut known_by_input: Vec<(u32, BTreeSet<String>)> = Vec::new();
    let mut all: BTreeSet<String> = BTreeSet::new();
    for (coin, owned) in tx.owned_inputs() {
        let Some((txid, vout)) = coin.spends else {
            continue;
        };
        let known: BTreeSet<String> = index
            .coin_sources(txid, vout, Some(owned.wallet))
            .into_iter()
            .filter(|known| known.how != Knows::Deposit)
            .filter_map(|known| known.source)
            .collect();
        if known.is_empty() {
            continue;
        }
        all.extend(known.iter().cloned());
        known_by_input.push((coin.n, known));
    }
    if all.len() < 2 {
        return Vec::new();
    }
    // Every named source already knowing every input with a named source adds nothing.
    let all_known = all.iter().all(|source| {
        known_by_input
            .iter()
            .all(|(_, known)| known.contains(source))
    });
    if all_known {
        return Vec::new();
    }
    let mut inputs: Vec<u32> = known_by_input.iter().map(|(n, _)| *n).collect();
    inputs.sort_unstable();
    vec![Finding {
        kind: FindingKind::SourcesTogether {
            sources: all.into_iter().collect(),
        },
        level: Level::Caution,
        outputs: Vec::new(),
        inputs,
    }]
}

/// **Non-KYC deposit — Exposed** (D67 §5): `tx` is a deposit (D67 §2: a tagged payment spending
/// at least one coin of yours, with an output that isn't yours, not a coinjoin or channel
/// opening) whose transaction label names at least one KYC source, and at least one owned input
/// has non-KYC origin (a label tag, else the wallet's default — [`HistoryIndex::origin`]).
/// Paying a source with non-KYC coins shows that source those coins are yours. It reads the
/// deposit facts in [`HistoryIndex::deposit_sources`]; an unknown txid, an unnamed deposit and a
/// deposit of KYC coins stay silent.
pub fn non_kyc_deposit(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let Some(txid) = tx.txid else {
        return Vec::new();
    };
    let sources: BTreeSet<&str> = index
        .deposit_sources(txid)
        .iter()
        .filter_map(|source| source.as_deref())
        .collect();
    if sources.is_empty() {
        return Vec::new();
    }
    let non_kyc: Vec<u32> = tx
        .owned_inputs()
        .filter(|(coin, owned)| {
            coin.spends.is_some_and(|(txid, vout)| {
                index.origin(txid, vout, Some(owned.wallet)) == Origin::NonKyc
            })
        })
        .map(|(coin, _)| coin.n)
        .collect();
    if non_kyc.is_empty() {
        return Vec::new();
    }
    vec![Finding {
        kind: FindingKind::NonKycDeposit {
            sources: sources.into_iter().map(str::to_string).collect(),
            non_kyc: count(non_kyc.len()),
        },
        level: Level::Exposed,
        inputs: non_kyc,
        outputs: Vec::new(),
    }]
}

/// **Consolidation — Caution**: three or more of your coins and exactly one output, yours. It
/// links those coins for good (like [merged coins](merged_coins), which it supersedes in
/// [`super::analyze`]); the usual advice is to consolidate only coins that are already linked.
pub fn consolidation(tx: &TxView<'_>, _: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let owned: Vec<u32> = tx.owned_inputs().map(|(c, _)| c.n).collect();
    match tx.outputs.as_slice() {
        [only] if owned.len() >= 3 && only.owned.is_some() => vec![Finding {
            kind: FindingKind::Consolidation {
                count: count(owned.len()),
            },
            level: Level::Caution,
            outputs: vec![only.n],
            inputs: owned,
        }],
        _ => Vec::new(),
    }
}

/// A count as `u32` (a tx's inputs fit easily; saturate rather than panic).
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

// ---------- change identifiable ----------

/// Your real change output, as the app knows it (never shown to the heuristics below): in a
/// spend with at least one input of yours and at least one external output, the one owned
/// output — or, if several are yours, the one on the change chain. `None` otherwise.
pub(super) fn real_change(tx: &TxView<'_>) -> Option<usize> {
    if tx.owned_inputs().next().is_none() || tx.outputs.iter().all(|o| o.owned.is_some()) {
        return None;
    }
    let owned: Vec<usize> = positions(&tx.outputs, |o| o.owned.is_some());
    match owned.as_slice() {
        [only] => Some(*only),
        _ => match positions(&tx.outputs, |o| {
            o.owned.is_some_and(|w| w.chain == CHANGE_CHAIN)
        })
        .as_slice()
        {
            [only] => Some(*only),
            _ => None,
        },
    }
}

/// The change of a move between your own addresses: every output is yours (at least two)
/// and exactly one sits on the change chain. An observer sees an ordinary payment and can pick
/// it as well.
fn self_transfer_change(tx: &TxView<'_>) -> Option<usize> {
    if tx.owned_inputs().next().is_none()
        || tx.outputs.len() < 2
        || tx.outputs.iter().any(|o| o.owned.is_none())
    {
        return None;
    }
    single(positions(&tx.outputs, |o| {
        o.owned.is_some_and(|w| w.chain == CHANGE_CHAIN)
    }))
}

/// Positions (not `n`) of the coins matching `pred`.
fn positions(coins: &[Coin<'_>], pred: impl Fn(&Coin<'_>) -> bool) -> Vec<usize> {
    coins
        .iter()
        .enumerate()
        .filter(|(_, c)| pred(c))
        .map(|(i, _)| i)
        .collect()
}

/// The one position in `candidates`, if there is exactly one.
fn single(candidates: Vec<usize>) -> Option<usize> {
    match candidates.as_slice() {
        [only] => Some(*only),
        _ => None,
    }
}

/// (a) **Script type**: every input has the same known script type, every output's is known,
/// and exactly one output has the inputs' type — wallets send change back to their own type.
fn by_script_type(tx: &TxView<'_>) -> Option<usize> {
    let first = tx.inputs.first()?.script;
    let known = |c: &Coin<'_>| c.script != super::ScriptType::Unknown;
    if tx.outputs.len() < 2
        || !tx.inputs.iter().all(|i| known(i) && i.script == first)
        || !tx.outputs.iter().all(known)
    {
        return None;
    }
    single(positions(&tx.outputs, |o| o.script == first))
}

/// (b) **Round payment**: exactly one output isn't a multiple of [`ROUND_SATS`] and every other
/// output is a (non-zero) one — the round ones look like payments, the odd one like change.
fn by_round_payment(tx: &TxView<'_>) -> Option<usize> {
    let round = |c: &Coin<'_>| c.value.is_some_and(|v| v > 0 && v % ROUND_SATS == 0);
    if tx.outputs.len() < 2 {
        return None;
    }
    single(positions(&tx.outputs, |o| !round(o)))
}

/// (c) **Unnecessary input** — the "optimal change" heuristic (Nick, *Data-Driven
/// De-anonymization in Bitcoin*, ETH Zürich 2015; as implemented in BlockSci, Kalodner et al.,
/// USENIX Security 2020): with two or more inputs, an output **smaller than the smallest
/// input** is likely the change — had it been the payment, a wallet could have paid it without
/// that input. Every input value must be known; exactly one output must qualify.
fn by_unnecessary_input(tx: &TxView<'_>) -> Option<usize> {
    if tx.inputs.len() < 2 || tx.outputs.len() < 2 {
        return None;
    }
    let smallest = tx
        .inputs
        .iter()
        .map(|i| i.value)
        .collect::<Option<Vec<u64>>>()?
        .into_iter()
        .min()?;
    single(positions(&tx.outputs, |o| {
        o.value.is_some_and(|v| v < smallest)
    }))
}

/// (d) **Reused address**: exactly one output pays an address that is reused — one of this
/// tx's input addresses, or one of yours that received in another transaction too (the index
/// counts only your addresses: someone else's reuse is unknown, so never used).
fn by_reused_address(tx: &TxView<'_>, index: &HistoryIndex) -> Option<usize> {
    if tx.outputs.len() < 2 {
        return None;
    }
    let reused = |o: &Coin<'_>| {
        o.address.is_some_and(|a| {
            tx.inputs.iter().any(|i| i.address == Some(a))
                || index.receives(a).is_some_and(|t| t > 1)
        })
    };
    single(positions(&tx.outputs, reused))
}

/// **Change identifiable — Caution.** For a spend with one real change output of yours — one
/// owned output beside an external output ([`real_change`]), or the single output on the change
/// chain when every output is yours (a move between your own wallets;
/// [`self_transfer_change`]) — run the observer's four change heuristics **without** using
/// ownership — [script type](by_script_type),
/// [round payment](by_round_payment), [unnecessary input](by_unnecessary_input),
/// [reused address](by_reused_address), and your wallet's
/// [change position](super::fingerprint::by_position) habit (D43). Each either picks one output
/// or abstains. Reported
/// **only when at least one picks and every pick is the real change**: the observer would
/// guess right, and the finding lists the reasons. When a pick points at another output, the
/// heuristics disagree or are wrong about you — nothing is reported. Not for a coinjoin.
pub fn change_identifiable(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let Some(change) = real_change(tx).or_else(|| self_transfer_change(tx)) else {
        return Vec::new();
    };
    if detect_coinjoin(tx).is_some() {
        return Vec::new();
    }
    let picks = [
        (ChangeReason::ScriptType, by_script_type(tx)),
        (ChangeReason::RoundPayment, by_round_payment(tx)),
        (ChangeReason::UnnecessaryInput, by_unnecessary_input(tx)),
        (ChangeReason::ReusedAddress, by_reused_address(tx, index)),
        (
            ChangeReason::Position,
            super::fingerprint::by_position(tx, index),
        ),
        (ChangeReason::NextSpend, by_next_spend(tx, index)),
    ];
    let mut reasons = Vec::new();
    for (reason, pick) in picks {
        match pick {
            Some(p) if p == change => reasons.push(reason),
            Some(_) => return Vec::new(), // a wrong pick: the observer can't be sure
            None => {}
        }
    }
    if reasons.is_empty() {
        return Vec::new();
    }
    vec![Finding {
        kind: FindingKind::ChangeIdentifiable { reasons },
        level: Level::Caution,
        outputs: vec![tx.outputs[change].n],
        inputs: Vec::new(),
    }]
}

/// The output the next-spend rule picks (D53): looked up by the tx's id in the index, where
/// [`super::next_spend::assess`] worked it out over the whole history.
fn by_next_spend(tx: &TxView<'_>, index: &HistoryIndex) -> Option<usize> {
    let vout = index.next_spend_pick(tx.txid?)?;
    tx.outputs.iter().position(|o| o.n == vout)
}

// ---------- dust ----------

/// **Dust — Caution**: a coin of yours below [`Settings::dust_threshold_sats`] in a tx where
/// none of the inputs is yours (and that isn't a coinbase): someone else sent you a tiny coin,
/// possibly to see which coins you spend it with (a *dusting attack*). One finding per coin.
pub fn dust(tx: &TxView<'_>, _: &HistoryIndex, settings: &Settings) -> Vec<Finding> {
    if tx.coinbase || tx.owned_inputs().next().is_some() {
        return Vec::new();
    }
    tx.outputs
        .iter()
        .filter(|o| o.owned.is_some())
        .filter_map(|o| {
            let value = o.value.filter(|v| *v < settings.dust_threshold_sats)?;
            Some(Finding {
                kind: FindingKind::Dust { value },
                level: Level::Caution,
                outputs: vec![o.n],
                inputs: Vec::new(),
            })
        })
        .collect()
}

// ---------- exchange-type payout ----------

/// **Exchange-type payout — Note** (D52): a transaction that pays you, spends none of your
/// coins, and has more than [`PAYOUT_MIN_OUTPUTS`] outputs of at least [`PAYOUT_MIN_TYPES`]
/// address types (unknown types not counted) — the shape of a batched payout by an exchange or
/// a service, which keeps records of whom it paid. Not for a coinjoin or a coinbase. One
/// finding, pointing at your outputs; your coins it made inherit it (and the page offers to
/// mark the transaction KYC — a suggestion, never applied by itself).
pub fn exchange_payout(tx: &TxView<'_>, _: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let yours = ns(tx.outputs.iter().filter(|o| o.owned.is_some()));
    if tx.coinbase
        || yours.is_empty()
        || tx.owned_inputs().next().is_some()
        || tx.outputs.len() <= PAYOUT_MIN_OUTPUTS
    {
        return Vec::new();
    }
    let mut types: Vec<super::ScriptType> = Vec::new();
    for o in &tx.outputs {
        if o.script != super::ScriptType::Unknown && !types.contains(&o.script) {
            types.push(o.script);
        }
    }
    if types.len() < PAYOUT_MIN_TYPES || detect_coinjoin(tx).is_some() {
        return Vec::new();
    }
    vec![Finding {
        kind: FindingKind::ExchangePayout {
            payees: count(tx.outputs.len()),
            types: count(types.len()),
        },
        level: Level::Note,
        outputs: yours,
        inputs: Vec::new(),
    }]
}

// ---------- coinjoin ----------

/// A coinjoin recognised by its shape: which kind, and the output values that count as
/// **mixed** with how many outputs share each.
#[derive(Debug, PartialEq)]
pub(super) struct Coinjoin {
    pub kind: CoinjoinKind,
    pub mixed: HashMap<u64, u32>,
}

/// How many outputs have each value.
fn value_counts(outputs: &[Coin<'_>]) -> HashMap<u64, u32> {
    let mut counts = HashMap::new();
    for value in outputs.iter().filter_map(|o| o.value) {
        *counts.entry(value).or_insert(0) += 1;
    }
    counts
}

/// The coinjoin shape of `tx`, if any — checked in this order:
/// - **never when every input is yours**: no one else took part, so a split of your own coins
///   is not a coinjoin whatever its outputs look like (D39);
/// - **Whirlpool**: exactly 5 inputs and 5 outputs, all of one value in [`WHIRLPOOL_POOLS`];
/// - **WabiSabi**: at least [`WABISABI_MIN_COINS`] inputs and outputs, with at least 5 distinct
///   values each repeated at least 3 times; an output is mixed when its value appears twice or
///   more;
/// - **generic** (JoinMarket and others): at least [`COINJOIN_MIN_EQUAL`] outputs of one value,
///   at least as many inputs, and one of those outputs yours — **and** the shape of a join, not
///   of a payout ([`join_shaped`], D52). Of several such values, the one with the most outputs
///   (then the larger value).
pub(super) fn detect_coinjoin(tx: &TxView<'_>) -> Option<Coinjoin> {
    // Every input yours: no one else took part, whatever the shape.
    if tx.inputs.iter().all(|i| i.owned.is_some()) {
        return None;
    }
    let counts = value_counts(&tx.outputs);
    let (n_in, n_out) = (tx.inputs.len(), tx.outputs.len());
    if n_in == WHIRLPOOL_SIZE
        && n_out == WHIRLPOOL_SIZE
        && counts.len() == 1
        && let Some((&value, &n)) = counts.iter().next()
        && usize::try_from(n) == Ok(WHIRLPOOL_SIZE)
        && WHIRLPOOL_POOLS.contains(&value)
    {
        return Some(Coinjoin {
            kind: CoinjoinKind::Whirlpool,
            mixed: HashMap::from([(value, n)]),
        });
    }
    if n_in >= WABISABI_MIN_COINS
        && n_out >= WABISABI_MIN_COINS
        && counts
            .values()
            .filter(|n| **n >= WABISABI_MIN_REPEATS)
            .count()
            >= WABISABI_MIN_VALUES
    {
        return Some(Coinjoin {
            kind: CoinjoinKind::Wabisabi,
            mixed: counts.into_iter().filter(|(_, n)| *n >= 2).collect(),
        });
    }
    if !join_shaped(tx, &counts) {
        return None;
    }
    let owned_values: Vec<u64> = tx
        .outputs
        .iter()
        .filter(|o| o.owned.is_some())
        .filter_map(|o| o.value)
        .collect();
    let (value, n) = counts
        .into_iter()
        .filter(|(v, n)| {
            *n >= COINJOIN_MIN_EQUAL
                && usize::try_from(*n).is_ok_and(|n| n_in >= n)
                && owned_values.contains(v)
        })
        .max_by_key(|(v, n)| (*n, *v))?;
    Some(Coinjoin {
        kind: CoinjoinKind::Generic,
        mixed: HashMap::from([(value, n)]),
    })
}

/// Does `tx` have the shape of a coinjoin rather than of a batched payment (D52)? The
/// published coinjoin rule (the one the reviewed analysis tool documents, taken from an
/// open-source block explorer): these conditions always hold —
/// - **no output address twice**, and none equal to an input's address (participants of a
///   join each bring fresh addresses; a payout may pay one customer twice);
/// - **no `OP_RETURN` output** (a data output marks a protocol or a service, not a join) — the
///   store keeps no scripts, so an output with no address and a value of 0 is taken as one;
/// - **inputs : outputs between 1:5 and 5:1** ([`COINJOIN_MAX_RATIO`]);
///
/// plus **one of** these two shapes:
/// - **distinct values**: the distinct input values plus the distinct output values are at
///   most **half** of all inputs and outputs — participants bring and take equal amounts, a
///   payout is a list of different ones. An input of unknown value counts as a distinct value
///   (unknown never makes a coinjoin more likely);
/// - **equal majority** ([`equal_majority`]): inputs of yours **and** of someone else, at least
///   [`COINJOIN_MIN_EQUAL`] equal outputs of one value with one yours and at least two not, at
///   least as many inputs as equal outputs, and equal outputs at least half of all outputs.
///   Ownership keeps an ordinary payment, which never spends your coin with a stranger's, out.
///
/// The ratio test runs first, and addresses are hashed in a `HashSet`, so a large payout stays
/// linear in its inputs and outputs. Addresses the store doesn't know (`None`) never count as a
/// repeat. The rule's other condition, at least 5 inputs and 5 outputs, is left out:
/// [`COINJOIN_MIN_EQUAL`] already admits smaller joins, and Whirlpool and WabiSabi have their
/// own rules above.
fn join_shaped(tx: &TxView<'_>, counts: &HashMap<u64, u32>) -> bool {
    ratio_ok(tx) && (distinct_values_ok(tx) || equal_majority(tx, counts)) && fresh_addresses(tx)
}

/// Inputs to outputs between 1:5 and 5:1 ([`COINJOIN_MAX_RATIO`]).
fn ratio_ok(tx: &TxView<'_>) -> bool {
    let (n_in, n_out) = (tx.inputs.len(), tx.outputs.len());
    n_in.saturating_mul(COINJOIN_MAX_RATIO) >= n_out
        && n_out.saturating_mul(COINJOIN_MAX_RATIO) >= n_in
}

/// The distinct input values plus the distinct output values are at most half of all inputs
/// and outputs; an input of unknown value counts as one more distinct value.
fn distinct_values_ok(tx: &TxView<'_>) -> bool {
    let known_in: HashSet<u64> = tx.inputs.iter().filter_map(|i| i.value).collect();
    let unknown_in = tx.inputs.iter().filter(|i| i.value.is_none()).count();
    let distinct_out: HashSet<u64> = tx.outputs.iter().filter_map(|o| o.value).collect();
    let distinct = known_in.len() + unknown_in + distinct_out.len();
    distinct.saturating_mul(2) <= tx.inputs.len() + tx.outputs.len()
}

/// A join of one denomination plus change: inputs of yours **and** of someone else, at least
/// [`COINJOIN_MIN_EQUAL`] equal outputs of one value of which one is yours and at least two are
/// not, at least as many inputs as equal outputs, and equal outputs at least half of all
/// outputs. Owned outputs are counted once per value, so the check is linear in the
/// transaction's size.
fn equal_majority(tx: &TxView<'_>, counts: &HashMap<u64, u32>) -> bool {
    let mine = tx.inputs.iter().any(|i| i.owned.is_some());
    let other = tx.inputs.iter().any(|i| i.owned.is_none());
    if !mine || !other {
        return false;
    }
    let mut owned: HashMap<u64, u32> = HashMap::new();
    for value in tx
        .outputs
        .iter()
        .filter(|o| o.owned.is_some())
        .filter_map(|o| o.value)
    {
        *owned.entry(value).or_insert(0) += 1;
    }
    counts.iter().any(|(&value, &n)| {
        let Some(&mine) = owned.get(&value) else {
            return false;
        };
        n >= COINJOIN_MIN_EQUAL
            && n.saturating_sub(mine) >= 2
            && usize::try_from(n)
                .is_ok_and(|n| n <= tx.inputs.len() && n.saturating_mul(2) >= tx.outputs.len())
    })
}

/// No output address twice, none equal to an input's, and no `OP_RETURN` output. Addresses the
/// store doesn't know (`None`) never count as a repeat.
fn fresh_addresses(tx: &TxView<'_>) -> bool {
    let mut seen: HashSet<&str> = tx.inputs.iter().filter_map(|i| i.address).collect();
    tx.outputs.iter().all(|o| match o.address {
        Some(a) => seen.insert(a),
        None => o.value != Some(0),
    })
}

/// **Coinjoin.** In a tx with a coinjoin shape ([`detect_coinjoin`]): each value of your
/// **mixed** outputs → [`FindingKind::CoinjoinMixed`], a **Note** (an observer can't tell which
/// of the equal outputs is yours — `equal_outputs` of them); your outputs that aren't mixed →
/// one [`FindingKind::ToxicChange`], **Caution** (change from a coinjoin is linked to the coins
/// you put in, and spending it with mixed coins undoes the mix).
pub fn coinjoin(tx: &TxView<'_>, _: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let Some(cj) = detect_coinjoin(tx) else {
        return Vec::new();
    };
    // BTreeMap: one finding per mixed value, in a stable (value) order.
    let mut mixed: BTreeMap<u64, Vec<u32>> = BTreeMap::new();
    let mut toxic = Vec::new();
    for o in tx.outputs.iter().filter(|o| o.owned.is_some()) {
        match o.value.filter(|v| cj.mixed.contains_key(v)) {
            Some(v) => mixed.entry(v).or_default().push(o.n),
            None => toxic.push(o.n),
        }
    }
    let mut findings: Vec<Finding> = mixed
        .into_iter()
        .map(|(value, outputs)| Finding {
            kind: FindingKind::CoinjoinMixed {
                coinjoin: cj.kind,
                equal_outputs: cj.mixed[&value],
            },
            level: Level::Note,
            outputs,
            inputs: Vec::new(),
        })
        .collect();
    if !toxic.is_empty() {
        findings.push(Finding {
            kind: FindingKind::ToxicChange { coinjoin: cj.kind },
            level: Level::Caution,
            outputs: toxic,
            inputs: Vec::new(),
        });
    }
    findings
}

// ---------- script fingerprint ----------

/// **Script fingerprint — Note**: inputs of yours spend from a wallet whose script kind stands
/// out ([`WalletScript`]: multisig, nested SegWit — from the wallet's descriptor, via the
/// index). Few wallets use these, so an observer can tell such spends apart and follow them.
/// One finding per script kind.
pub fn script_fingerprint(tx: &TxView<'_>, index: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    let mut by_script: BTreeMap<WalletScript, Vec<u32>> = BTreeMap::new();
    for (coin, owned) in tx.owned_inputs() {
        if let Some(script) = index.wallet_script(owned.wallet) {
            by_script.entry(script).or_default().push(coin.n);
        }
    }
    by_script
        .into_iter()
        .map(|(script, inputs)| Finding {
            kind: FindingKind::ScriptFingerprint { script },
            level: Level::Note,
            outputs: Vec::new(),
            inputs,
        })
        .collect()
}
