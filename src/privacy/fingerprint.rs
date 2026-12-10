//! Wallet fingerprinting (D43) — what the way a spend is **built** tells an observer about the
//! wallet software that built it. Pure: from borrowed views ([`TxView`], [`HistoryTx`]) to data,
//! no SQL, no I/O; the page writes every sentence, and **no wallet software is ever named** —
//! the app reports traits, never a guess at a product.
//!
//! **Only your own spends** are read (a tx with at least one input of yours, not a coinbase,
//! not a coinjoin — a coordinator builds those): a payment you receive carries its sender's
//! fingerprint, not yours.
//!
//! **The traits of a spend** ([`traits`]):
//! - its **version** (1, 2, 3 or another);
//! - its **locktime**: 0, **at the block height** (a height at most
//!   [`ANTI_FEE_SNIPING_WINDOW`] blocks below the block that confirmed it — or the tip, while
//!   pending: the anti-fee-sniping habit), another height, or a time;
//! - **RBF** — an input's `nSequence` below `0xfffffffe` signals replace-by-fee (BIP125) — and
//!   the sequence style: every input `0xffffffff`, `0xfffffffe`, `0xfffffffd`, another single
//!   value, or mixed;
//! - **BIP69 order** of the inputs (previous txid as shown, i.e. its bytes reversed, then
//!   output index) and of the outputs (value, then `scriptPubKey` bytes) — not applicable to a
//!   list of fewer than two;
//! - **low-R signatures**: whether every ECDSA signature of your inputs has an `r` that fits in
//!   32 bytes without DER's sign byte ([`low_r`], read when the tx is stored). Taproot's Schnorr
//!   signatures have no such choice: owned Taproot inputs are not applicable and are skipped. One
//!   unknown answer from any other owned input makes the aggregate unknown;
//! - a **whole-number fee rate**: fee / vsize within [`WHOLE_FEE_RATE_TOLERANCE`] of a whole
//!   number of sat/vB, 1 or more ([`whole_fee_rate`]) — people and default settings pick round
//!   rates, so the same whole number every time hints at a fixed setting. Unknown when the fee or
//!   the size isn't stored.
//!
//! A spend whose details aren't stored (a row from before schema v9) has **no** traits: unknown
//! is never guessed.
//!
//! **Per wallet** ([`profiles`]): each trait counted over the wallet's spends, where its change
//! sits (first / middle / last output, from the spends with exactly one change of that wallet
//! and an external output), and two findings: [`FindingKind::ChangePosition`] (**Caution**)
//! when the change takes the same place in every one of at least
//! [`CHANGE_POSITION_MIN_SPENDS`] spends — an observer who notices can pick the change in the
//! next one too, so the same fact becomes a change reason ([`by_position`]); and
//! [`FindingKind::FingerprintChanged`] (**Note**) when the spends show one style, then another
//! (each for at least [`SWITCH_MIN_SPENDS`] spends) — the date the wallet's software changed.
//! The profile also counts the spends with a whole-number fee rate (and names the rate when it
//! is the same one in every spend, at least [`SAME_FEE_RATE_MIN_SPENDS`] of them), the spends
//! of three inputs or more that took the **oldest coins first** ([`super::selection`]), and
//! the block times of the first and last confirmed spend it counts (`first_time` / `last_time`)
//! — the page prints them as the month range the card's habits were formed over.

use super::advice::{Advice, AdviceKind};
use super::heuristics::{detect_coinjoin, real_change};
use super::{
    Coin, Finding, FindingKind, HistoryIndex, HistoryTx, Level, ScriptType, Settings, TxView,
};
use bitcoin::TxIn;
use bitcoin::absolute::LOCK_TIME_THRESHOLD;
use bitcoin::script::Instruction;
use serde::Serialize;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::str::FromStr;

/// How far below the confirming block (or the tip, while pending) a height locktime may sit and
/// still count as **at the block height**. Wallets that fight fee sniping set the locktime to
/// the tip when they sign; Bitcoin Core also picks a height up to 100 blocks lower one time in
/// ten, and a tx may wait a few blocks to confirm — 100 covers both.
pub const ANTI_FEE_SNIPING_WINDOW: u32 = 100;

/// The change in the same place in this many spends with change, and every one of them, is a
/// habit an observer can rely on (four could be chance: with two outputs, one in eight).
pub const CHANGE_POSITION_MIN_SPENDS: u32 = 5;

/// A switch of style counts when each side has at least this many spends: one odd spend is a
/// one-off setting, not a new wallet.
pub const SWITCH_MIN_SPENDS: u32 = 2;

/// A fee rate counts as a whole number of sat/vB when it is within **1/20 = 0.05** of one —
/// the published rule (a fee is a whole number of sats, so a rate set to 7 sat/vB rarely comes
/// out at exactly 7.00). Kept as the denominator: the test is exact integer arithmetic
/// ([`whole_fee_rate`]), never a float compared with `==`.
pub const WHOLE_FEE_RATE_TOLERANCE: u64 = 20;

/// The same whole-number fee rate in every spend says "a fixed setting" only from this many
/// spends on: two equal rates happen by chance.
pub const SAME_FEE_RATE_MIN_SPENDS: u32 = 3;

/// `nSequence` of a final input: no RBF, and the locktime is not enforced.
const SEQUENCE_FINAL: u32 = 0xffff_ffff;
/// `nSequence` that enforces the locktime without signalling RBF.
const SEQUENCE_NO_RBF: u32 = 0xffff_fffe;
/// `nSequence` that signals RBF — the highest value that does.
const SEQUENCE_RBF: u32 = 0xffff_fffd;
/// BIP125: an input with an `nSequence` **below** this signals replace-by-fee.
const RBF_BELOW: u32 = SEQUENCE_NO_RBF;
/// A compressed public key's length: the second witness element of a single-key SegWit spend.
const COMPRESSED_KEY_LEN: usize = 33;
/// An uncompressed public key's length (legacy spends may use one).
const UNCOMPRESSED_KEY_LEN: usize = 65;
/// The top bit of `r`'s first byte: set = high R, which DER pads with a zero byte.
const HIGH_BIT: u8 = 0x80;

/// What the raw transaction says beyond its coins (schema v9, D43). `None` = not stored (a row
/// from before v9), or not known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TxMeta {
    /// `nVersion`.
    pub version: Option<i32>,
    /// `nLockTime`.
    pub locktime: Option<u32>,
    /// The height a height locktime is compared to: the confirming block, or the tip while
    /// pending.
    pub height: Option<u32>,
    /// The fee in sats (whoever paid it); `None` when not known.
    pub fee: Option<u64>,
    /// The virtual size in vB; `None` when not stored.
    pub vsize: Option<u64>,
}

/// A transaction's version, as the fingerprint reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TxVersion {
    /// Version 1 — the original format.
    V1,
    /// Version 2 (BIP68) — most wallets today.
    V2,
    /// Version 3 (TRUC, BIP431).
    V3,
    /// Any other number.
    Other,
}

impl TxVersion {
    /// The version `n` as a trait.
    pub fn of(n: i32) -> Self {
        match n {
            1 => TxVersion::V1,
            2 => TxVersion::V2,
            3 => TxVersion::V3,
            _ => TxVersion::Other,
        }
    }
}

/// A transaction's locktime, as the fingerprint reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Locktime {
    /// No locktime (0).
    Zero,
    /// A height within [`ANTI_FEE_SNIPING_WINDOW`] below the confirming block (or the tip).
    AtHeight,
    /// Any other block height.
    OtherHeight,
    /// A time (unix seconds): at least `LOCK_TIME_THRESHOLD`.
    Time,
}

impl Locktime {
    /// The trait of `locktime`, compared with `height` (the confirming block, or the tip). A
    /// height locktime with no height to compare to is unknown (`None`).
    pub fn of(locktime: u32, height: Option<u32>) -> Option<Self> {
        match locktime {
            0 => Some(Locktime::Zero),
            1..LOCK_TIME_THRESHOLD => {
                let height = height?;
                // `checked_sub` is `None` when the locktime is above the height (it can't be
                // for a confirmed tx; it would be another height anyway).
                let below = height.checked_sub(locktime);
                Some(match below {
                    Some(gap) if gap <= ANTI_FEE_SNIPING_WINDOW => Locktime::AtHeight,
                    _ => Locktime::OtherHeight,
                })
            }
            _ => Some(Locktime::Time),
        }
    }
}

/// How a spend's inputs set their `nSequence`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SequenceStyle {
    /// Every input `0xffffffff`.
    Final,
    /// Every input `0xfffffffe`.
    NoRbf,
    /// Every input `0xfffffffd`.
    Rbf,
    /// Every input one other value (a relative timelock, say).
    Other,
    /// Not every input the same.
    Mixed,
}

impl SequenceStyle {
    /// The style of `sequences` (every input's); `None` for an empty list.
    pub fn of(sequences: &[u32]) -> Option<Self> {
        let (first, rest) = sequences.split_first()?;
        if rest.iter().any(|s| s != first) {
            return Some(SequenceStyle::Mixed);
        }
        // `*first`: match on the `u32` itself, not on the reference `split_first` gave.
        Some(match *first {
            SEQUENCE_FINAL => SequenceStyle::Final,
            SEQUENCE_NO_RBF => SequenceStyle::NoRbf,
            SEQUENCE_RBF => SequenceStyle::Rbf,
            _ => SequenceStyle::Other,
        })
    }
}

/// Whether a list (inputs or outputs) is in BIP69 order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Order {
    /// In BIP69 order.
    Sorted,
    /// Not in BIP69 order.
    Unsorted,
    /// Fewer than two: any order is "sorted", so it tells nothing.
    NotApplicable,
}

/// The traits of one spend ([`traits`]); `None` = unknown, and left out of the JSON.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Traits {
    /// Its version.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<TxVersion>,
    /// Its locktime.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locktime: Option<Locktime>,
    /// An input signals replace-by-fee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rbf: Option<bool>,
    /// How its inputs set their `nSequence`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sequence: Option<SequenceStyle>,
    /// BIP69 order of its inputs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inputs_order: Option<Order>,
    /// BIP69 order of its outputs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outputs_order: Option<Order>,
    /// Every ECDSA signature of your inputs is low-R. `None` when no owned input may carry ECDSA,
    /// or when any owned non-Taproot input's low-R answer is unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub low_r: Option<bool>,
    /// Its fee rate is a whole number of sat/vB ([`whole_fee_rate`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub whole_fee_rate: Option<bool>,
    /// That whole number, when `whole_fee_rate` is `true`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee_rate: Option<u32>,
}

impl Traits {
    /// No trait is known.
    pub fn is_empty(&self) -> bool {
        *self == Traits::default()
    }

    /// Sorted under BIP69, counting only the lists of two or more: `None` when a list is
    /// unknown or neither applies.
    fn sorted(&self) -> Option<bool> {
        let lists = [self.inputs_order?, self.outputs_order?];
        let applicable: Vec<Order> = lists
            .into_iter()
            .filter(|o| *o != Order::NotApplicable)
            .collect();
        if applicable.is_empty() {
            return None;
        }
        Some(applicable.iter().all(|o| *o == Order::Sorted))
    }

    /// The traits that make a wallet's **style** ([`Style`]), when all are known.
    fn style(&self) -> Option<Style> {
        Some(Style {
            version: self.version?,
            locktime: self.locktime?,
            sequence: self.sequence?,
        })
    }
}

/// The traits a wallet software sets the same way every time — compared over time to see a
/// switch ([`FindingKind::FingerprintChanged`]). RBF on/off alone, the output order and low-R
/// are left out: they vary by chance or by a per-payment choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Style {
    /// The version.
    pub version: TxVersion,
    /// The locktime.
    pub locktime: Locktime,
    /// How the inputs set their `nSequence`.
    pub sequence: SequenceStyle,
}

/// Where a wallet's change sits among a spend's outputs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeSide {
    /// The first output.
    First,
    /// Neither first nor last.
    Middle,
    /// The last output.
    Last,
}

// ---------- reading a raw input (when a tx is stored) ----------

/// Are the ECDSA signatures of `input` all **low-R**? `spent` = the type of the coin it spends,
/// which says where the signatures are: the first witness element (P2WPKH, P2SH-P2WPKH), the
/// first push of the `scriptSig` (P2PKH), or the elements between the dummy and the script of a
/// multisig (P2WSH, P2SH). Each signature is parsed **by the `bitcoin` crate** (strict DER, a
/// standard sighash byte) — a low R is one whose 32-byte value has its top bit clear, so DER
/// needs no padding byte (71-byte signatures and shorter). `None` for Taproot (Schnorr: no such
/// choice), an unknown type, a shape that doesn't match, or a signature that doesn't parse.
pub fn low_r(input: &TxIn, spent: ScriptType) -> Option<bool> {
    // Borrowed views of the witness elements: no byte is copied.
    let witness: Vec<&[u8]> = input.witness.iter().collect();
    let sigs: Vec<&[u8]> = match spent {
        ScriptType::P2wpkh => single_key(&witness)?,
        ScriptType::P2pkh => match pushes(input)?.as_slice() {
            [sig, key] if [COMPRESSED_KEY_LEN, UNCOMPRESSED_KEY_LEN].contains(&key.len()) => {
                vec![*sig]
            }
            _ => return None,
        },
        ScriptType::P2sh if witness.is_empty() => multisig(&pushes(input)?)?,
        ScriptType::P2sh => single_key(&witness).or_else(|| multisig(&witness))?,
        ScriptType::P2wsh => multisig(&witness)?,
        ScriptType::P2tr | ScriptType::Unknown => return None,
    };
    let mut all_low = true;
    for sig in sigs {
        // `ok()?`: a signature the crate can't parse makes the answer unknown, not "high".
        let parsed = bitcoin::ecdsa::Signature::from_slice(sig).ok()?;
        all_low &= parsed.signature.serialize_compact()[0] < HIGH_BIT;
    }
    Some(all_low)
}

/// A single-key spend's signature: `[signature, compressed key]`.
fn single_key<'a>(elements: &[&'a [u8]]) -> Option<Vec<&'a [u8]>> {
    match elements {
        [sig, key] if key.len() == COMPRESSED_KEY_LEN => Some(vec![*sig]),
        _ => None,
    }
}

/// A multisig spend's signatures: `[empty dummy, signature…, script]` — at least one.
fn multisig<'a>(elements: &[&'a [u8]]) -> Option<Vec<&'a [u8]>> {
    match elements {
        [dummy, sigs @ .., _script] if dummy.is_empty() && !sigs.is_empty() => Some(sigs.to_vec()),
        _ => None,
    }
}

/// The data pushes of a `scriptSig`, in order; `None` if it runs any other opcode.
fn pushes(input: &TxIn) -> Option<Vec<&[u8]>> {
    input
        .script_sig
        .instructions()
        .map(|i| match i {
            Ok(Instruction::PushBytes(bytes)) => Some(bytes.as_bytes()),
            _ => None,
        })
        .collect()
}

// ---------- the traits of one spend ----------

/// Is `tx` a spend of yours the fingerprint reads? At least one input of yours, not a
/// coinbase, not a coinjoin (its builder is the coordinator, not your wallet).
pub(super) fn own_spend(tx: &TxView<'_>) -> bool {
    !tx.coinbase && tx.owned_inputs().next().is_some() && detect_coinjoin(tx).is_none()
}

/// The traits of `tx` ([`Traits`], module docs) — `None` when it isn't a spend of yours
/// ([`own_spend`]) or its details aren't stored (no version: a row from before schema v9).
pub fn traits(tx: &TxView<'_>) -> Option<Traits> {
    if !own_spend(tx) {
        return None;
    }
    let meta = tx.meta;
    // No version: stored before its details were (schema v9) — unknown, so no traits at all.
    meta.version?;
    // Every input's sequence, or unknown if one is missing.
    let sequences: Option<Vec<u32>> = tx.inputs.iter().map(|c| c.sequence).collect();
    let signed: Option<Vec<bool>> = tx
        .owned_inputs()
        .filter(|(c, _)| c.script != ScriptType::P2tr)
        .map(|(c, _)| c.low_r)
        .collect();
    // Both known (`zip`), or the rate is unknown — never "not whole".
    let rate = meta.fee.zip(meta.vsize).filter(|&(_, vsize)| vsize > 0);
    Some(Traits {
        version: meta.version.map(TxVersion::of),
        locktime: meta.locktime.and_then(|l| Locktime::of(l, meta.height)),
        rbf: sequences.as_ref().map(|s| s.iter().any(|&q| q < RBF_BELOW)),
        sequence: sequences.as_deref().and_then(SequenceStyle::of),
        inputs_order: inputs_order(&tx.inputs),
        outputs_order: outputs_order(&tx.outputs),
        low_r: signed
            .and_then(|signed| (!signed.is_empty()).then(|| signed.iter().all(|&low| low))),
        whole_fee_rate: rate.map(|(fee, vsize)| whole_fee_rate(fee, vsize).is_some()),
        fee_rate: rate.and_then(|(fee, vsize)| whole_fee_rate(fee, vsize)),
    })
}

/// The whole number of sat/vB that `fee` / `vsize` is within [`WHOLE_FEE_RATE_TOLERANCE`] of
/// (the nearest one, 1 or more), or `None` when the rate isn't that close to one. Integers
/// only: `|fee − n·vsize| / vsize ≤ 1/20` is the same test as `20·|fee − n·vsize| ≤ vsize`, with
/// no rounding error at the boundary (5.05 is whole, 5.06 isn't). `vsize` must be above 0.
pub fn whole_fee_rate(fee: u64, vsize: u64) -> Option<u32> {
    // The nearest whole number: `fee / vsize` rounded half up, in integers.
    let n = fee.checked_add(vsize / 2)? / vsize;
    let off = fee.abs_diff(n.checked_mul(vsize)?);
    let close = off.checked_mul(WHOLE_FEE_RATE_TOLERANCE)? <= vsize;
    // A rate below 1 sat/vB (0.03, say) is not "a whole number someone picked".
    if close && n >= 1 {
        u32::try_from(n).ok()
    } else {
        None
    }
}

/// BIP69 order of `inputs`: by the previous txid **as shown** (hex of the reversed hash bytes —
/// BIP69's "reversed byte-order"; the store keeps it in that form, lowercase, so comparing the
/// text compares those bytes), then by output index.
fn inputs_order(inputs: &[Coin<'_>]) -> Option<Order> {
    if inputs.len() < 2 {
        return Some(Order::NotApplicable);
    }
    let keys: Vec<(&str, u32)> = inputs.iter().map(|c| c.spends).collect::<Option<_>>()?;
    Some(if keys.is_sorted() {
        Order::Sorted
    } else {
        Order::Unsorted
    })
}

/// BIP69 order of `outputs`: by value, then by `scriptPubKey` bytes. A script is needed only to
/// break a tie of values; one that can't be rebuilt from its address makes the order unknown.
fn outputs_order(outputs: &[Coin<'_>]) -> Option<Order> {
    if outputs.len() < 2 {
        return Some(Order::NotApplicable);
    }
    for pair in outputs.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        let by_script = || Some(script_of(a.address)?.cmp(&script_of(b.address)?));
        let ordering = match a.value?.cmp(&b.value?) {
            Ordering::Equal => by_script()?,
            by_value => by_value,
        };
        if ordering == Ordering::Greater {
            return Some(Order::Unsorted);
        }
    }
    Some(Order::Sorted)
}

/// The `scriptPubKey` bytes an address stands for.
fn script_of(address: Option<&str>) -> Option<Vec<u8>> {
    let address = bitcoin::Address::from_str(address?).ok()?.assume_checked();
    Some(address.script_pubkey().into_bytes())
}

/// **Wallet fingerprint — Note**: the traits of a spend of yours ([`traits`]), unless none is
/// known. An observer who knows which wallets build transactions which way can narrow down the
/// software you use — and follow your spends by it. In [`super::HEURISTICS`].
pub fn wallet_fingerprint(tx: &TxView<'_>, _: &HistoryIndex, _: &Settings) -> Vec<Finding> {
    match traits(tx) {
        Some(traits) if !traits.is_empty() => vec![Finding {
            kind: FindingKind::WalletFingerprint { traits },
            level: Level::Note,
            outputs: Vec::new(),
            inputs: Vec::new(),
        }],
        _ => Vec::new(),
    }
}

/// (e) **Change position** — an observer's change heuristic, fed by your wallets' habits: when
/// every wallet spending in `tx` always puts its change first, last, or in the middle
/// ([`HistoryIndex`], from [`change_sides`]), the observer picks that output — for "in the
/// middle" only when `tx` has exactly 3 outputs, the one case where the middle is a single
/// output. Abstains for a wallet without such a habit, or wallets that disagree.
pub(super) fn by_position(tx: &TxView<'_>, index: &HistoryIndex) -> Option<usize> {
    if tx.outputs.len() < 2 {
        return None;
    }
    let mut side = None;
    for (_, owned) in tx.owned_inputs() {
        let habit = index.change_side(owned.wallet)?;
        if side.is_some_and(|s| s != habit) {
            return None;
        }
        side = Some(habit);
    }
    match side? {
        ChangeSide::First => Some(0),
        ChangeSide::Last => Some(tx.outputs.len() - 1),
        ChangeSide::Middle => (tx.outputs.len() == 3).then_some(1),
    }
}

/// Where `wallet`'s change sits in `tx`: its real change ([`real_change`]) when that output is
/// `wallet`'s.
fn change_side(tx: &TxView<'_>, wallet: &str) -> Option<ChangeSide> {
    let at = real_change(tx)?;
    if tx.outputs[at].owned?.wallet != wallet {
        return None;
    }
    Some(if at == 0 {
        ChangeSide::First
    } else if at + 1 == tx.outputs.len() {
        ChangeSide::Last
    } else {
        ChangeSide::Middle
    })
}

// ---------- per wallet ----------

/// How many spends show a trait, of those where it is known.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Share {
    /// Spends with the trait.
    pub yes: u32,
    /// Spends where it is known.
    pub of: u32,
}

impl Share {
    /// Count one spend, if the trait is known there.
    fn count(&mut self, known: Option<bool>) {
        if let Some(yes) = known {
            self.of += 1;
            self.yes += u32::from(yes);
        }
    }
}

/// One finding about a wallet: a kind with its data, and its level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WalletNote {
    /// What was found ([`FindingKind::ChangePosition`], [`FindingKind::FingerprintChanged`]).
    #[serde(flatten)]
    pub kind: FindingKind,
    /// How much it tells an observer.
    pub level: Level,
}

/// A wallet's fingerprint across its spends. Serialized e.g. `{"wallet": "3r0wrtd9",
/// "spends": 12, "missing": 0, "first_time": 1600000000, "last_time": 1700000000,
/// "version": {"v2": 12}, "locktime": {"at_height": 12},
/// "sequence": {"rbf": 12}, "rbf":
/// {"yes": 12, "of": 12}, "sorted": {"yes": 0, "of": 12}, "low_r": {"yes": 12, "of": 12},
/// "whole_fee_rate": {"yes": 12, "of": 12}, "same_fee_rate": 5, "oldest_first": {"yes": 3, "of":
/// 3}, "change": {"last": 9}, "notes": [{"kind": "change_position", "position": "last",
/// "spends": 9, "level": "caution"}]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct WalletProfile {
    /// The wallet's id.
    pub wallet: String,
    /// Its spends (pending included; not coinjoins).
    pub spends: u32,
    /// Of those, how many have no details stored (no fingerprint).
    pub missing: u32,
    /// The block time (unix seconds) of the earliest confirmed spend counted in `spends` —
    /// including one with no details stored. Absent while it has no confirmed spend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_time: Option<u64>,
    /// The block time (unix seconds) of the latest confirmed spend counted in `spends`, under
    /// the same rule as `first_time`; absent with no confirmed spend.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_time: Option<u64>,
    /// Spends per version.
    pub version: BTreeMap<TxVersion, u32>,
    /// Spends per locktime kind.
    pub locktime: BTreeMap<Locktime, u32>,
    /// Spends per sequence style (D43's "how the inputs set their `nSequence`").
    pub sequence: BTreeMap<SequenceStyle, u32>,
    /// Spends signalling RBF.
    pub rbf: Share,
    /// Spends in BIP69 order (counting those with a list of two or more).
    pub sorted: Share,
    /// Spends whose signatures are all low-R.
    pub low_r: Share,
    /// Spends whose fee rate is a whole number of sat/vB (counting those where it is known).
    pub whole_fee_rate: Share,
    /// The whole-number fee rate of **every** spend where the rate is known, when it is one and
    /// the same in at least [`SAME_FEE_RATE_MIN_SPENDS`] spends; absent otherwise.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub same_fee_rate: Option<u32>,
    /// Spends of three inputs or more of this wallet that took its oldest coins first
    /// ([`super::selection::oldest_first`]), counting those where it could be told.
    pub oldest_first: Share,
    /// Spends with change, per place of the change.
    pub change: BTreeMap<ChangeSide, u32>,
    /// What an observer could make of it.
    pub notes: Vec<WalletNote>,
}

/// One spend of a wallet, as [`profiles`] collects them before the switch is looked for.
struct Spend<'a> {
    txid: &'a str,
    height: Option<u32>,
    time: Option<u64>,
    style: Option<Style>,
}

/// The fingerprint of every wallet with a spend in `txs` (your whole history), by wallet id. A
/// spend from two wallets counts for each. `first_time` / `last_time` span **every** spend
/// counted in `spends`, details stored or not; a pending spend has no block time and leaves
/// them alone.
pub fn profiles(txs: &[HistoryTx<'_>]) -> Vec<WalletProfile> {
    // One pass over the history for every spend's coin selection (`&`: only read).
    let oldest = super::selection::oldest_first(txs);
    // BTreeMap: wallets in a stable (id) order; the page puts them in config order.
    let mut acc: BTreeMap<&str, (WalletProfile, Vec<Spend<'_>>, BTreeSet<u32>)> = BTreeMap::new();
    for tx in txs.iter().filter(|t| own_spend(&t.view)) {
        let traits = traits(&tx.view);
        let wallets: BTreeSet<&str> = tx.view.owned_inputs().map(|(_, o)| o.wallet).collect();
        for wallet in wallets {
            let (p, spends, rates) = acc
                .entry(wallet)
                .or_insert_with(|| (empty_profile(wallet), Vec::new(), BTreeSet::new()));
            p.spends += 1;
            // The card's span, over every spend counted — including one without details below.
            // A pending spend carries no block time (`HistoryTx::time`), so it leaves it alone.
            if let Some(time) = tx.time {
                p.first_time = Some(p.first_time.map_or(time, |first| first.min(time)));
                p.last_time = Some(p.last_time.map_or(time, |last| last.max(time)));
            }
            if let Some(side) = change_side(&tx.view, wallet) {
                *p.change.entry(side).or_insert(0) += 1;
            }
            // From the coins, not the raw details: counted even for a spend without them.
            p.oldest_first
                .count(oldest.get(&(tx.txid, wallet)).copied());
            let Some(t) = traits else {
                p.missing += 1;
                continue;
            };
            if let Some(v) = t.version {
                *p.version.entry(v).or_insert(0) += 1;
            }
            if let Some(l) = t.locktime {
                *p.locktime.entry(l).or_insert(0) += 1;
            }
            if let Some(q) = t.sequence {
                *p.sequence.entry(q).or_insert(0) += 1;
            }
            p.rbf.count(t.rbf);
            p.sorted.count(t.sorted());
            p.low_r.count(t.low_r);
            p.whole_fee_rate.count(t.whole_fee_rate);
            rates.extend(t.fee_rate);
            spends.push(Spend {
                txid: tx.txid,
                height: tx.height,
                time: tx.time,
                style: t.style(),
            });
        }
    }
    acc.into_values()
        .map(|(mut p, mut spends, rates)| {
            p.same_fee_rate = same_fee_rate(&p.whole_fee_rate, &rates);
            if let Some((position, n)) = habit(&p.change) {
                p.notes.push(WalletNote {
                    kind: FindingKind::ChangePosition {
                        position,
                        spends: n,
                    },
                    level: Level::Caution,
                });
            }
            if let Some(kind) = switch(&mut spends) {
                p.notes.push(WalletNote {
                    kind,
                    level: Level::Note,
                });
            }
            p
        })
        .collect()
}

/// A profile with nothing counted yet.
fn empty_profile(wallet: &str) -> WalletProfile {
    WalletProfile {
        wallet: wallet.to_string(),
        spends: 0,
        missing: 0,
        first_time: None,
        last_time: None,
        version: BTreeMap::new(),
        locktime: BTreeMap::new(),
        sequence: BTreeMap::new(),
        rbf: Share::default(),
        sorted: Share::default(),
        low_r: Share::default(),
        whole_fee_rate: Share::default(),
        same_fee_rate: None,
        oldest_first: Share::default(),
        change: BTreeMap::new(),
        notes: Vec::new(),
    }
}

/// The one whole-number fee rate of every spend whose rate is known (`share`: how many are
/// whole, of how many known; `rates`: the whole numbers seen), from
/// [`SAME_FEE_RATE_MIN_SPENDS`] spends on.
fn same_fee_rate(share: &Share, rates: &BTreeSet<u32>) -> Option<u32> {
    let mut seen = rates.iter();
    match (seen.next(), seen.next()) {
        (Some(&rate), None) if share.yes == share.of && share.of >= SAME_FEE_RATE_MIN_SPENDS => {
            Some(rate)
        }
        _ => None,
    }
}

/// The one place the change always took, in at least [`CHANGE_POSITION_MIN_SPENDS`] spends.
fn habit(change: &BTreeMap<ChangeSide, u32>) -> Option<(ChangeSide, u32)> {
    // Exactly one entry: the first, and no second.
    let mut places = change.iter();
    match (places.next(), places.next()) {
        (Some((&side, &n)), None) if n >= CHANGE_POSITION_MIN_SPENDS => Some((side, n)),
        _ => None,
    }
}

/// A switch of style in `spends`: sorted oldest first (pending last), the spends whose style is
/// known make exactly **two** runs of one style each, both of at least [`SWITCH_MIN_SPENDS`].
/// More runs means the style varies from spend to spend — not a switch. `&mut`: sorted in place.
fn switch(spends: &mut [Spend<'_>]) -> Option<FindingKind> {
    spends.sort_by_key(|s| (s.height.unwrap_or(u32::MAX), s.txid));
    let known: Vec<(&Spend<'_>, Style)> = spends
        .iter()
        .filter_map(|s| s.style.map(|style| (s, style)))
        .collect();
    let first = known.first()?.1;
    let at = known.iter().position(|(_, style)| *style != first)?;
    let (before, after) = known.split_at(at);
    let to = after[0].1;
    let enough = |n: usize| u32::try_from(n).is_ok_and(|n| n >= SWITCH_MIN_SPENDS);
    if after.iter().any(|(_, style)| *style != to) || !enough(before.len()) || !enough(after.len())
    {
        return None;
    }
    let (spend, _) = after[0];
    Some(FindingKind::FingerprintChanged {
        from: first,
        to,
        txid: spend.txid.to_string(),
        height: spend.height,
        time: spend.time,
    })
}

/// Each wallet's change habit ([`FindingKind::ChangePosition`]) by wallet id, for the
/// [`HistoryIndex`] — so the change heuristics can use it ([`by_position`]). A focused pass over
/// the spends that counts only where each wallet's change sits: the detail and next-spend paths
/// need this one answer, not the traits, fee rates and selection of [`profiles`]. A full report
/// already has [`profiles`] and uses [`change_sides_of`] instead.
pub fn change_sides(txs: &[HistoryTx<'_>]) -> HashMap<String, ChangeSide> {
    // BTreeMap: stable order, as in `profiles`; the answer is a map, but tests compare it.
    let mut acc: BTreeMap<&str, BTreeMap<ChangeSide, u32>> = BTreeMap::new();
    for tx in txs.iter().filter(|t| own_spend(&t.view)) {
        let wallets: BTreeSet<&str> = tx.view.owned_inputs().map(|(_, o)| o.wallet).collect();
        for wallet in wallets {
            if let Some(side) = change_side(&tx.view, wallet) {
                *acc.entry(wallet).or_default().entry(side).or_insert(0) += 1;
            }
        }
    }
    acc.into_iter()
        .filter_map(|(wallet, change)| Some((wallet.to_string(), habit(&change)?.0)))
        .collect()
}

/// The same answer as [`change_sides`] from profiles a report has already computed — one full
/// pass over the history, not two.
pub fn change_sides_of(profiles: &[WalletProfile]) -> HashMap<String, ChangeSide> {
    profiles
        .iter()
        .filter_map(|p| Some((p.wallet.clone(), habit(&p.change)?.0)))
        .collect()
}

/// What you can do about your wallets' fingerprints: [`AdviceKind::ChangePosition`] for each
/// wallet whose change always takes the same place.
pub fn advice(profiles: &[WalletProfile]) -> Vec<Advice> {
    profiles
        .iter()
        .filter_map(|p| {
            let (position, _) = habit(&p.change)?;
            let kind = AdviceKind::ChangePosition {
                wallet: p.wallet.clone(),
                position,
            };
            Some(Advice {
                level: kind.level(),
                kind,
            })
        })
        .collect()
}
