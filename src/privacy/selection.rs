//! How your wallets pick the coins they spend (D52) — pure: from the [`HistoryTx`]s of your
//! whole history to data, no SQL, no I/O.
//!
//! **Oldest coins first.** Some wallet software always spends a wallet's oldest coins first. A
//! spend of yours with at least [`OLDEST_FIRST_MIN_INPUTS`] coins of one wallet **took the
//! oldest coins first** when every coin it chose is older than every coin of that wallet that
//! was **available and not chosen** — so the habit is a fingerprint trait, counted per wallet
//! ([`super::fingerprint::WalletProfile::oldest_first`]). With one or two inputs any choice
//! looks like it by chance: not counted.
//!
//! - **Older** = confirmed in an earlier block. Two coins of one block: their order inside the
//!   block isn't stored, so neither is older — a tie never counts against the habit; two outputs
//!   of one transaction are ordered by their output index.
//! - **Available at a spend** confirmed in block `h` = a coin of the wallet confirmed **before**
//!   `h` and not spent by a confirmed transaction in a block up to `h` (a coin another
//!   transaction of the same block spent was most likely already promised to it). Unconfirmed
//!   coins are never available; a coin only a pending transaction spends still is.
//! - **Unknown, not false**: a chosen coin that isn't a confirmed coin of your history, or
//!   nothing available but not chosen (no evidence either way), or a pending spend (no block yet)
//!   → no answer for that spend.
//!
//! **One pass, not a rescan per spend.** Rebuilding the unspent set from scratch for each spend
//! would cost O(spends × coins). Instead every coin becomes two events — *available from block
//! `c + 1`* (it confirmed in `c`) and *gone from block `x`* (spent in `x`) — and every spend one
//! *check at block `h`*. Sorted by block (events before checks), one walk keeps each wallet's
//! available coins in a [`BTreeSet`] ordered by age: its first element is the oldest available
//! coin. Each event and check costs O(log coins) (a check, one look per chosen coin), so the
//! whole history costs **O((coins + inputs) · log coins)**.

use super::HistoryTx;
use super::fingerprint::own_spend;
use std::collections::{BTreeSet, HashMap};

/// A spend's coin choice says something from this many inputs of one wallet on.
pub const OLDEST_FIRST_MIN_INPUTS: usize = 3;

/// A coin's place in time: its block, then its transaction, then its output index. Sorted as a
/// tuple, field by field. Only coins of one block **and** one transaction are told apart below
/// the block ([`younger_than`]): the txid is there to make every coin a distinct key.
type Age<'a> = (u32, &'a str, u32);

/// A coin by its outpoint (`txid`, `vout`), borrowed from the rows.
type Outpoint<'a> = (&'a str, u32);

/// A spend to check: its position in the history, the wallet, the coins it chose of it.
type Check<'a> = (usize, &'a str, Vec<Outpoint<'a>>);

/// What the walk does at a block, in this order within one block: coins arrive and leave before
/// the spends are checked (the derived order of the variants).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Event {
    /// The coin (of the wallet, the index into `wallets`) is available from this block on.
    Arrive(usize),
    /// The coin is gone from this block on.
    Leave(usize),
    /// Check the spend (its position in the history) for the wallet.
    Check(usize),
}

/// Is the chosen coin `chosen` younger than an available coin of the same wallet, given the
/// wallet's available coins? Older block first; inside one block only the outputs of one
/// transaction compare (by index) — a tie otherwise.
fn younger_than<'a>(available: &BTreeSet<Age<'a>>, chosen: Age<'a>) -> bool {
    let (height, txid, vout) = chosen;
    // The oldest available coin is the set's first element.
    let older_block = available.first().is_some_and(|a| a.0 < height);
    // An available output of the same transaction with a lower index.
    let earlier_output = available
        .range((height, txid, 0)..(height, txid, vout))
        .next();
    older_block || earlier_output.is_some()
}

/// For every spend of yours with at least [`OLDEST_FIRST_MIN_INPUTS`] coins of one wallet —
/// `(txid, wallet)` → whether it took that wallet's oldest coins first (module docs). A spend
/// where it can't be told has no entry. Borrows `txs`: every key is a `&str` of the rows.
pub fn oldest_first<'a>(txs: &[HistoryTx<'a>]) -> HashMap<(&'a str, &'a str), bool> {
    // Your confirmed coins: outpoint → (wallet, age).
    let mut coins: HashMap<Outpoint<'a>, (&'a str, Age<'a>)> = HashMap::new();
    for tx in txs {
        let Some(height) = tx.height else { continue };
        for out in &tx.view.outputs {
            if let Some(owned) = out.owned {
                coins.insert((tx.txid, out.n), (owned.wallet, (height, tx.txid, out.n)));
            }
        }
    }
    // When each coin is spent by a confirmed tx (pending spenders don't count).
    let mut spent_at: HashMap<Outpoint<'a>, u32> = HashMap::new();
    for tx in txs {
        let Some(height) = tx.height else { continue };
        for prev in tx.view.inputs.iter().filter_map(|i| i.spends) {
            if coins.contains_key(&prev) {
                spent_at.insert(prev, height);
            }
        }
    }

    // The wallets, as small integers; the coins in a list the events point into.
    let mut wallets: Vec<&'a str> = Vec::new();
    let mut wallet_of = |id: &'a str| -> usize {
        wallets.iter().position(|w| *w == id).unwrap_or_else(|| {
            wallets.push(id);
            wallets.len() - 1
        })
    };
    let mut ages: Vec<(usize, Age<'a>)> = Vec::new();
    let mut events: Vec<(u32, Event)> = Vec::new();
    for (outpoint, &(wallet, age)) in &coins {
        let from = age.0.saturating_add(1);
        let gone = spent_at.get(outpoint).copied();
        // Spent in its own block or the next: never available to any spend.
        if gone.is_some_and(|x| x <= from) {
            continue;
        }
        let c = ages.len();
        ages.push((wallet_of(wallet), age));
        events.push((from, Event::Arrive(c)));
        if let Some(x) = gone {
            events.push((x, Event::Leave(c)));
        }
    }
    // The spends to check: (position, wallet, its chosen coins).
    let mut checks: Vec<Check<'a>> = Vec::new();
    for (t, tx) in txs.iter().enumerate() {
        let Some(height) = tx.height else { continue };
        if !own_spend(&tx.view) {
            continue;
        }
        // A spend's coins per wallet, in input order.
        let mut by_wallet: Vec<(&'a str, Vec<Outpoint<'a>>)> = Vec::new();
        for (coin, owned) in tx.view.owned_inputs() {
            let Some(prev) = coin.spends else { continue };
            match by_wallet.iter_mut().find(|(w, _)| *w == owned.wallet) {
                Some((_, chosen)) => chosen.push(prev),
                None => by_wallet.push((owned.wallet, vec![prev])),
            }
        }
        for (wallet, chosen) in by_wallet {
            if chosen.len() >= OLDEST_FIRST_MIN_INPUTS {
                events.push((height, Event::Check(checks.len())));
                checks.push((t, wallet, chosen));
            }
        }
    }
    // Block by block; within a block, arrivals and departures before checks.
    events.sort_unstable();

    let mut available: Vec<BTreeSet<Age<'a>>> = vec![BTreeSet::new(); wallets.len()];
    let mut out = HashMap::new();
    for (_, event) in events {
        match event {
            Event::Arrive(c) => {
                let (w, age) = ages[c];
                available[w].insert(age);
            }
            Event::Leave(c) => {
                let (w, age) = ages[c];
                available[w].remove(&age);
            }
            Event::Check(k) => {
                let (t, wallet, chosen) = &checks[k];
                // A wallet with no coin at all in the history has no set: nothing available.
                let Some(set) = wallets
                    .iter()
                    .position(|w| w == wallet)
                    .map(|w| &available[w])
                else {
                    continue;
                };
                if set.is_empty() {
                    continue; // nothing left out: no evidence either way
                }
                // Every chosen coin must be a known confirmed coin of yours; else unknown.
                let Some(chosen_ages) = chosen
                    .iter()
                    .map(|prev| coins.get(prev).map(|&(_, age)| age))
                    .collect::<Option<Vec<Age<'a>>>>()
                else {
                    continue;
                };
                let oldest = !chosen_ages.iter().any(|&age| younger_than(set, age));
                out.insert((txs[*t].txid, *wallet), oldest);
            }
        }
    }
    out
}
