//! What a transaction means **for you** (D25) — stored, or pending in memory (D31) — pure: no
//! SQL, no I/O.
//!
//! The caller hands over a tx's inputs and outputs, each already tagged with its owner (which
//! configured wallet, which chain) or `None` for someone else's; [`classify`] decides the type,
//! the per-wallet and all-wallets nets, whether the fee is shown and shared, and which coins are
//! change. The rules (D25):
//!
//! - **Received** — none of the inputs is yours (this includes a coinbase paying you);
//! - **To yourself** — some inputs are yours, every output is yours, one wallet involved;
//! - **Between wallets** — the same, with two or more wallets involved;
//! - inputs of yours **and** some outputs to others → **Sent** if the all-wallets net is
//!   negative, else **Received** (a payjoin can pay you while spending a coin of yours).
//!
//! The type is a property of the whole tx and never depends on a wallet filter; the amount does
//! (see [`Classification::net_for`]).

use serde::Serialize;
use std::collections::BTreeMap;
use std::error::Error;

/// The change chain of a descriptor (`…/<0;1>/*` → chain 1). The one definition: the privacy
/// analysis uses it too.
pub const CHANGE_CHAIN: u32 = 1;

/// **The change rule (D25)** — the one place it is decided, for Activity's outputs and inputs
/// and for the Coins view alike (D44): a coin is change when it pays your change chain AND the
/// transaction that created it spends coins of yours. A stranger paying one of your change
/// addresses doesn't make change. `chain` = the coin's chain when it is yours (`None`:
/// someone else's); `made_by_your_spend` = its creating tx has an input of yours.
pub fn is_change(chain: Option<u32>, made_by_your_spend: bool) -> bool {
    made_by_your_spend && chain == Some(CHANGE_CHAIN)
}

const OVERFLOW: &str = "classify: an amount overflowed";

/// Which configured wallet owns a coin, and on which chain. Borrows the wallet id from the row it
/// was read from, so classifying copies no strings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Owner<'a> {
    /// The owning wallet's [`crate::wallet::config::Wallet::id`].
    pub wallet_id: &'a str,
    /// 0 = receive, 1 = change.
    pub chain: u32,
}

/// One input as the classifier sees it.
pub struct Input<'a> {
    /// Value of the coin it spends, in sats; `None` = unknown (an external input stored before
    /// schema v2, or a coinbase).
    pub value: Option<i64>,
    /// `Some` when the spent coin was yours.
    pub owner: Option<Owner<'a>>,
    /// The tx that created the spent coin spends coins of yours too — with `owner`, what
    /// [`is_change`] needs to call the spent coin change.
    pub from_your_spend: bool,
}

/// One output as the classifier sees it.
pub struct Output<'a> {
    /// Value in sats.
    pub value: i64,
    /// `Some` when it pays one of your addresses.
    pub owner: Option<Owner<'a>>,
}

/// The four kinds of transaction, from your point of view.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TxType {
    /// No input is yours.
    Received,
    /// Yours paid someone else (all-wallets net < 0).
    Sent,
    /// Your inputs, all outputs yours, one wallet.
    ToYourself,
    /// Your inputs, all outputs yours, two or more wallets.
    BetweenWallets,
}

/// The result of [`classify`]. Borrows the wallet ids of the input/output owners it was given.
#[derive(Debug, PartialEq)]
pub struct Classification<'a> {
    /// The type of the whole tx.
    pub tx_type: TxType,
    /// Net per involved wallet: Σ its outputs − Σ the coins of it this tx spends. A wallet is
    /// involved when it owns at least one input or output (its net may still be 0).
    pub nets: BTreeMap<&'a str, i64>,
    /// All-wallets net: the sum of [`Classification::nets`].
    pub net: i64,
    /// The tx's fee — only when at least one input is yours (otherwise someone else paid it).
    pub fee: Option<i64>,
    /// The fee is shown and some inputs are someone else's, so they paid part of it.
    pub fee_shared: bool,
    /// Per input, in order: does it spend one of your change coins ([`is_change`])?
    pub input_change: Vec<bool>,
    /// Per output, in order: is it change — paid to your change chain by a tx spending your coins?
    pub output_change: Vec<bool>,
}

impl Classification<'_> {
    /// The amount to show under a wallet filter: that wallet's net, or the all-wallets net
    /// without one. A wallet the tx doesn't involve nets 0.
    pub fn net_for(&self, wallet: Option<&str>) -> i64 {
        match wallet {
            Some(id) => self.nets.get(id).copied().unwrap_or(0),
            None => self.net,
        }
    }
}

/// Classify one transaction (rules in the module docs). `fee` is the stored `txs.fee`.
///
/// An owned input must have a known value (the store always resolves it: from `inputs.value` or
/// the stored output it spends); one without is an inconsistent graph and an error. Every sum is
/// checked.
pub fn classify<'a>(
    inputs: &[Input<'a>],
    outputs: &[Output<'a>],
    fee: Option<i64>,
) -> Result<Classification<'a>, Box<dyn Error>> {
    let mut nets: BTreeMap<&'a str, i64> = BTreeMap::new();
    for input in inputs {
        if let Some(owner) = input.owner {
            let value = input
                .value
                .ok_or("classify: an input of yours has no known value")?;
            let net = nets.entry(owner.wallet_id).or_insert(0);
            *net = net.checked_sub(value).ok_or(OVERFLOW)?;
        }
    }
    for output in outputs {
        if let Some(owner) = output.owner {
            let net = nets.entry(owner.wallet_id).or_insert(0);
            *net = net.checked_add(output.value).ok_or(OVERFLOW)?;
        }
    }
    let net = nets
        .values()
        .try_fold(0i64, |sum, n| sum.checked_add(*n))
        .ok_or(OVERFLOW)?;

    let spends_yours = inputs.iter().any(|i| i.owner.is_some());
    let tx_type = if !spends_yours {
        TxType::Received
    } else if outputs.iter().all(|o| o.owner.is_some()) {
        if nets.len() == 1 {
            TxType::ToYourself
        } else {
            TxType::BetweenWallets
        }
    } else if net < 0 {
        TxType::Sent
    } else {
        TxType::Received
    };

    let chain = |owner: Option<Owner>| owner.map(|o| o.chain);
    Ok(Classification {
        tx_type,
        nets,
        net,
        fee: if spends_yours { fee } else { None },
        fee_shared: spends_yours && inputs.iter().any(|i| i.owner.is_none()),
        input_change: inputs
            .iter()
            .map(|i| is_change(chain(i.owner), i.from_your_spend))
            .collect(),
        output_change: outputs
            .iter()
            .map(|o| is_change(chain(o.owner), spends_yours))
            .collect(),
    })
}

#[cfg(test)]
mod tests;
