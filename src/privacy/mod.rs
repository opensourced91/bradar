//! Privacy findings for one transaction (D37) — what a chain observer could learn from it, and
//! what to avoid next time. A **mirror, not a judge**: findings at three levels, no score.
//!
//! **Data flow.** The detail endpoint already loads the tx's inputs and outputs, each tagged with
//! its owner ([`crate::wallet::transactions::InputView`] / [`crate::wallet::transactions::OutputView`]). This
//! module **borrows** them into a [`TxView`] (no copy of an address or a wallet id), builds a
//! small [`HistoryIndex`] of what the app knows beyond this one tx (a couple of indexed counts
//! from the store, the wallets' script kinds from the config — [`history::load_index`] and
//! [`history::index_from`]), and
//! [`analyze`] runs every heuristic of [`HEURISTICS`] over them. The result is a list of
//! [`Finding`]s — a kind with its data, a [`Level`], the inputs/outputs it points at — sent as
//! tagged JSON. **The page writes the sentences**; the backend never sends prose.
//!
//! **Pure.** Every heuristic is a plain `fn(&TxView, &HistoryIndex, &Settings) -> Vec<Finding>`:
//! no SQL, no I/O, no clock, so each is unit-tested on hand-built views. Only
//! [`history::load_index`] reads the store. Nothing is persisted: findings are computed on request
//! and never leave this machine (no network request is made).
//!
//! **Honest about the unknown.** A value or address the app doesn't have (`None`) never yields
//! a finding: a rule that needs it is skipped.
//!
//! **The same rules, further** — each file's header says what it adds:
//! - [`heuristics`] — the per-transaction rules ([`HEURISTICS`]), one `fn` each (D37, D52).
//! - [`history`] — the only part that reads the store: one tx's [`HistoryIndex`], the whole
//!   history in one pass, the Lightning facts.
//! - [`graph`] — which of your addresses an observer links, and why; peel chains (D40, D52).
//! - [`coins`] — each unspent coin's notes, level, linked coins and origin (D40).
//! - [`sources`] — which KYC sources are linked to a coin, and why (D67).
//! - [`groups`] and [`advice`] — the Privacy tab's groups `A`, `B`… and what you can do, as data
//!   ([`report_with`], `GET /api/privacy`, D41).
//! - [`fingerprint`] and [`selection`] — what the way your spends are built tells (D43, D52).
//! - [`next_spend`] — change found by its next spend (D53).
//! - [`provenance`] — a coin's history, back to where it came from outside (D42,
//!   `GET /api/privacy/history`).
//! - [`lightning`] — what your Lightning node shows an observer (D50).

pub mod advice;
pub mod coins;
pub mod fingerprint;
pub mod graph;
pub mod groups;
mod heuristics;
pub mod history;
pub mod lightning;
pub mod next_spend;
pub mod provenance;
pub mod selection;
pub mod sources;

use crate::labels::{Origin, OriginFrom, outpoint_ref};
use crate::wallet::config;
use crate::wallet::transactions::{InputView, OutputView};
use fingerprint::{ChangeSide, Style, Traits, TxMeta};
use miniscript::descriptor::ShInner;
use miniscript::{Descriptor, DescriptorPublicKey};
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use crate::wallet::classify::CHANGE_CHAIN;

/// How much a finding tells an observer. Ordered: `Note < Caution < Exposed` (the order of
/// the variants below), so findings sort by level and `max()` gives the most serious one.
/// Shown in amber, never red (red is for errors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    /// Worth knowing; nothing an observer learns that hurts by itself.
    Note,
    /// An observer could plausibly link or guess something about your coins.
    Caution,
    /// An observer can link your coins with near certainty.
    Exposed,
}

/// One thing an observer could learn from a transaction. Serialized flat, e.g.
/// `{"kind":"address_reuse","address":"bc1q…","times":3,"level":"exposed","outputs":[1],"inputs":[]}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// What was found, with its data.
    #[serde(flatten)]
    pub kind: FindingKind,
    /// How much it tells an observer.
    pub level: Level,
    /// Output indexes (`vout`) it is about.
    pub outputs: Vec<u32>,
    /// Input indexes (`vin`) it is about.
    pub inputs: Vec<u32>,
}

/// What a finding is, each with the data the page needs to write its sentence. Tagged JSON:
/// the variant name in snake case under `"kind"`, its fields beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum FindingKind {
    /// An address of yours in this tx received more than once in your history.
    AddressReuse {
        /// The address.
        address: String,
        /// How many coins it has received (stored and pending).
        times: u32,
    },
    /// Two or more of your coins spent together (common-input-ownership heuristic).
    MergedCoins {
        /// How many of your coins.
        count: u32,
        /// The wallets they came from (ids, in input order).
        wallets: Vec<String>,
    },
    /// Three or more of your coins merged into one coin of yours.
    Consolidation {
        /// How many of your coins.
        count: u32,
    },
    /// An observer's change heuristics pick out your real change output.
    ChangeIdentifiable {
        /// Which heuristics point at it.
        reasons: Vec<ChangeReason>,
    },
    /// A tiny coin from someone else — possibly a dusting attack.
    Dust {
        /// Its value in sats.
        value: u64,
    },
    /// Your coins of KYC origin and of non-KYC origin spent together (D40): the observer who
    /// knows the KYC ones' owner now knows the others'.
    KycMerge {
        /// How many of the inputs are KYC coins of yours.
        kyc: u32,
        /// How many are non-KYC coins of yours.
        non_kyc: u32,
        /// The named KYC sources that directly know the KYC inputs (D67 §5), sorted; empty
        /// when none is named.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sources: Vec<String>,
    },
    /// Two or more named KYC sources directly know coins spent together here, and at least one
    /// of them does not already know every input known to a named source (D67 §5): it could
    /// now link coins only another source knew. Caution; not for a coinjoin; unnamed sources
    /// do not count.
    SourcesTogether {
        /// The named sources that directly know at least one spent coin (sorted, lower-cased).
        sources: Vec<String>,
    },
    /// A deposit to a named KYC source spends at least one coin of non-KYC origin (D67 §5):
    /// Exposed. Wallet defaults count; a deposit spending only KYC coins does not raise it.
    NonKycDeposit {
        /// The named sources on the deposit's transaction label (sorted, lower-cased).
        sources: Vec<String>,
        /// How many of the inputs are non-KYC coins of yours.
        non_kyc: u32,
    },
    /// Per coin (D40): an observer can follow this many of your payments in a row, each
    /// through its identifiable change, up to this coin.
    PeelChain {
        /// How many payments in a row (at least [`coins::PEEL_CHAIN_MIN`]).
        length: u32,
        /// Every payment of the chain paid a whole-number fee rate
        /// ([`fingerprint::whole_fee_rate`]) — the mark of software that pays automatically.
        whole_fee_rates: bool,
    },
    /// Per coin (D40): the coin is linked to coins known to a KYC source — the observer who
    /// knows their owner can put a name on this one too.
    KycLink {
        /// How many coins known to a KYC source (spent or not) share its group.
        kyc_coins: u32,
        /// The named KYC sources linked to the coin (D67 §5), sorted; empty when none is named.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        sources: Vec<String>,
    },
    /// Your coin is one of several identical coinjoin outputs.
    CoinjoinMixed {
        /// Which kind of coinjoin.
        coinjoin: CoinjoinKind,
        /// How many outputs share its value (its anonymity set in this tx).
        equal_outputs: u32,
    },
    /// Your coinjoin change: not mixed, still linked to the coins you put in.
    ToxicChange {
        /// Which kind of coinjoin.
        coinjoin: CoinjoinKind,
    },
    /// A payment to you from a transaction with more than [`heuristics::PAYOUT_MIN_OUTPUTS`]
    /// outputs of two or more address types — the shape of an exchange's or a service's batched
    /// payout (D52). Points at your outputs; your coins it made inherit it.
    ExchangePayout {
        /// How many outputs the transaction has (`payees`: a finding's own `outputs` are the
        /// indexes it points at).
        payees: u32,
        /// How many address types they use.
        types: u32,
    },
    /// Your coins spend from a script few wallets use, which makes them stand out.
    ScriptFingerprint {
        /// The wallet's script kind.
        script: WalletScript,
    },
    /// The way your spend is built — version, locktime, sequences, order, signatures — narrows
    /// down which wallet software made it (D43, [`fingerprint::traits`]).
    WalletFingerprint {
        /// What the spend shows (unknown traits left out).
        traits: Traits,
    },
    /// Per wallet (D43): its change took the same place in every one of its spends with change
    /// (at least [`fingerprint::CHANGE_POSITION_MIN_SPENDS`]) — an observer can pick it out.
    ChangePosition {
        /// Where the change always is.
        position: ChangeSide,
        /// In how many spends.
        spends: u32,
    },
    /// Per coin (D50): the change of a public Lightning channel's funding, or a coin out of such
    /// a channel's close — the channel's announcement names its funding outpoint and your node,
    /// so an observer can tie this coin to your node ([`lightning::coin_notes`]).
    LnPublicFunding {
        /// The funding's change, or out of the close.
        from: lightning::ChannelEnd,
        /// The channel is known to be public; `false`: it closed before that was recorded — it
        /// may have been.
        known: bool,
        /// The channel's outpoint.
        channel_point: String,
        /// The channel's peer (66 hex; the page shows its alias when it knows one).
        peer: String,
    },
    /// Per coin (D50): out of the close of a classic (non-Taproot) channel, whose 2-of-2 script
    /// shows on the chain: an observer can tell the coin came from a Lightning channel.
    LnChannelClose {
        /// The channel's outpoint.
        channel_point: String,
        /// The channel's peer (66 hex).
        peer: String,
    },
    /// Per wallet (D43): its spends were built one way, then another — as when the software
    /// that signs them changes.
    FingerprintChanged {
        /// The style before.
        from: Style,
        /// The style after.
        to: Style,
        /// The first spend in the new style.
        txid: String,
        /// Its block; `None` while pending.
        height: Option<u32>,
        /// Its block's time (unix seconds); `None` while pending.
        time: Option<u64>,
    },
}

/// One of the observer's change heuristics ([`FindingKind::ChangeIdentifiable`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeReason {
    /// The change has the inputs' script type; the payment doesn't.
    ScriptType,
    /// The payment is a round amount; the change isn't.
    RoundPayment,
    /// The change is smaller than the smallest input: a wallet paying the other output wouldn't
    /// have needed that input.
    UnnecessaryInput,
    /// The change goes to an address that is reused (an input's, or one that received before).
    ReusedAddress,
    /// The change is where the wallet always puts it — first, last, or the middle one of
    /// three outputs (D43, [`FindingKind::ChangePosition`]).
    Position,
    /// The change was spent next by a tx built like this one; the payment wasn't spent that way
    /// (or wasn't spent) — the published *findNext2* rule (D53, [`next_spend`]).
    NextSpend,
}

/// The coinjoin designs recognised by their shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CoinjoinKind {
    /// Samourai/Sparrow Whirlpool: 5 inputs, 5 outputs of one pool denomination.
    Whirlpool,
    /// Wasabi 2 (WabiSabi): large rounds with many repeated standard values.
    Wabisabi,
    /// Any other *n equal outputs* shape — JoinMarket among them.
    Generic,
}

/// A wallet script kind that stands out on chain ([`FindingKind::ScriptFingerprint`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WalletScript {
    /// `multi` / `sortedmulti` / `multi_a`, under any script type.
    Multisig,
    /// Single-key SegWit wrapped in P2SH (`sh(wpkh(…))`).
    NestedSegwit,
}

/// The script kind of a wallet's descriptor, when it is one that stands out; `None` for the
/// common single-key kinds (and anything else). Read from the parsed structure
/// ([`config::wallet_kind`]), never from the spelling.
pub fn wallet_script(descriptor: &Descriptor<DescriptorPublicKey>) -> Option<WalletScript> {
    if config::wallet_kind(descriptor).multisig {
        Some(WalletScript::Multisig)
    } else if let Descriptor::Sh(sh) = descriptor
        && matches!(sh.as_inner(), ShInner::Wpkh(_))
    {
        Some(WalletScript::NestedSegwit)
    } else {
        None
    }
}

/// A coin's script type, as anyone reading the chain sees it — derived from its address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptType {
    /// Legacy pay-to-pubkey-hash (`1…`).
    P2pkh,
    /// Pay-to-script-hash (`3…`): nested SegWit, legacy multisig, …
    P2sh,
    /// Native SegWit v0, single key (`bc1q…`, 20-byte program).
    P2wpkh,
    /// Native SegWit v0, script (`bc1q…`, 32-byte program).
    P2wsh,
    /// Taproot (`bc1p…`).
    P2tr,
    /// No address, or a kind not listed.
    Unknown,
}

impl ScriptType {
    /// The type of `address` (mainnet text form); [`ScriptType::Unknown`] if absent or not
    /// one of the above.
    pub fn of(address: Option<&str>) -> Self {
        use bitcoin::AddressType;
        let kind = address
            .and_then(|a| bitcoin::Address::from_str(a).ok())
            .and_then(|a| a.assume_checked().address_type());
        match kind {
            Some(AddressType::P2pkh) => ScriptType::P2pkh,
            Some(AddressType::P2sh) => ScriptType::P2sh,
            Some(AddressType::P2wpkh) => ScriptType::P2wpkh,
            Some(AddressType::P2wsh) => ScriptType::P2wsh,
            Some(AddressType::P2tr) => ScriptType::P2tr,
            _ => ScriptType::Unknown,
        }
    }
}

/// Which wallet owns a coin, and on which chain. Borrows the wallet id from the row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owned<'a> {
    /// The owning wallet's id.
    pub wallet: &'a str,
    /// 0 = receive, 1 = change.
    pub chain: u32,
}

/// One input or output as the heuristics see it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Coin<'a> {
    /// Its index in the tx: `vin` for an input, `vout` for an output.
    pub n: u32,
    /// Value in sats; `None` = unknown (an input whose spent coin isn't stored or resolved).
    pub value: Option<u64>,
    /// Address, borrowed from the row; `None` = unknown, coinbase or no address form.
    pub address: Option<&'a str>,
    /// Script type, from the address.
    pub script: ScriptType,
    /// `Some` when the coin is yours.
    pub owned: Option<Owned<'a>>,
    /// For an input, the coin it spends (`txid`, `vout`) — borrowed from the row; `None` for an
    /// output.
    pub spends: Option<(&'a str, u32)>,
    /// For an input, its `nSequence`; `None` for an output, or not stored (D43).
    pub sequence: Option<u32>,
    /// For an input, whether its ECDSA signatures are all low-R; `None` = unknown, not ECDSA, or
    /// an output (D43).
    pub low_r: Option<bool>,
}

/// A read-only view of one transaction, **borrowing** the rows the detail endpoint loaded:
/// `'a` is the lifetime of those rows — the view (and every `&'a str` in it) can't outlive
/// them, and building it copies no string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxView<'a> {
    /// Every input, in order.
    pub inputs: Vec<Coin<'a>>,
    /// Every output, in order.
    pub outputs: Vec<Coin<'a>>,
    /// It is a coinbase (newly mined coins): nobody sent them.
    pub coinbase: bool,
    /// What the raw tx says beyond its coins (D43); all `None` unless [`TxView::with_meta`].
    pub meta: TxMeta,
    /// Its txid, borrowed; `None` unless [`TxView::with_txid`]. Only the next-spend pick (D53)
    /// and the deposit rule (D67) read it — never the per-transaction heuristics.
    pub txid: Option<&'a str>,
}

/// The previous txid of a coinbase input.
const COINBASE_PREV: &str = "0000000000000000000000000000000000000000000000000000000000000000";

impl<'a> TxView<'a> {
    /// Borrow a detail's rows (stored or pending). A negative value (never stored for a real
    /// tx) is treated as unknown.
    pub fn new(inputs: &'a [InputView], outputs: &'a [OutputView]) -> Self {
        let owned = |owner: &'a Option<String>, path: Option<(u32, u32)>| {
            owner
                .as_deref()
                .zip(path)
                .map(|(wallet, (chain, _))| Owned { wallet, chain })
        };
        TxView {
            inputs: inputs
                .iter()
                .map(|i| Coin {
                    n: i.vin,
                    value: i.value.and_then(|v| u64::try_from(v).ok()),
                    address: i.address.as_deref(),
                    script: ScriptType::of(i.address.as_deref()),
                    owned: owned(&i.owner, i.path),
                    spends: Some((i.prev_txid.as_str(), i.prev_vout)),
                    sequence: i.sequence,
                    low_r: i.low_r,
                })
                .collect(),
            outputs: outputs
                .iter()
                .map(|o| Coin {
                    n: o.vout,
                    value: u64::try_from(o.value).ok(),
                    address: o.address.as_deref(),
                    script: ScriptType::of(o.address.as_deref()),
                    owned: owned(&o.owner, o.path),
                    spends: None,
                    sequence: None,
                    low_r: None,
                })
                .collect(),
            coinbase: inputs.len() == 1 && inputs[0].prev_txid == COINBASE_PREV,
            meta: TxMeta::default(),
            txid: None,
        }
    }

    /// The same view, knowing its txid (D53).
    pub fn with_txid(mut self, txid: &'a str) -> Self {
        self.txid = Some(txid);
        self
    }

    /// The same view, with what the raw tx says beyond its coins (D43).
    pub fn with_meta(mut self, meta: TxMeta) -> Self {
        self.meta = meta;
        self
    }

    /// Your inputs, in order.
    fn owned_inputs(&self) -> impl Iterator<Item = (&Coin<'a>, Owned<'a>)> {
        self.inputs.iter().filter_map(|c| c.owned.map(|o| (c, o)))
    }
}

/// Is `tx` a **deposit** to a KYC source (D67 §2)? A payment you made to a source: `txid` is
/// its transaction id, `tx` spends at least one coin of yours, pays at least one output that
/// isn't yours, carries a KYC tag on its transaction label that `#nokyc` doesn't contradict
/// ([`crate::labels::origin_tag`] = `Some(Origin::Kyc)`), is not a coinjoin, and does not fund
/// a channel of your own node (`fundings` = [`crate::lightning::channels::ChannelIndex::fundings`],
/// as txids). A tagged payment to yourself, a coinjoin and a channel opening keep D40's
/// inheritance.
pub fn is_deposit(
    txid: &str,
    tx: &TxView<'_>,
    tag: Option<Origin>,
    fundings: &HashSet<String>,
) -> bool {
    tag == Some(Origin::Kyc)
        && tx.owned_inputs().next().is_some()
        && tx.outputs.iter().any(|o| o.owned.is_none())
        && heuristics::detect_coinjoin(tx).is_none()
        && !fundings.contains(txid)
}

/// What the app knows beyond this one transaction, gathered **before** the heuristics run so
/// that none of them touches the store or the config: how many coins each of the tx's owned
/// addresses has received, which wallets use a script that stands out, the origin your label
/// tags give your coins, and your wallets' default origins (D40). Built by
/// [`history::load_index`] under the DB lock and [`history::index_from`] after it.
/// for one tx and [`history::coins_index`] for the whole history; [`HistoryIndex::new`] for
/// tests.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryIndex {
    receives: HashMap<String, u32>,
    wallet_scripts: HashMap<String, WalletScript>,
    /// `txid:vout` → the origin a label tag gives it ([`crate::labels::LabelIndex::tagged_origin_from`]),
    /// for your coins that have one. [`Origin::Unknown`] here = a label carrying both tags: it
    /// still decides, before the wallet's default.
    origins: HashMap<String, (Origin, OriginFrom)>,
    /// `txid:vout` → it was spent in a deposit to a KYC source (D67 §2): known to that source
    /// whatever its own origin says (a coin marked non-KYC and deposited stays non-KYC and is
    /// known).
    deposit_inputs: HashSet<String>,
    /// Deposit txid → the sources on its transaction label (D67 §2; `None` = unnamed), for
    /// the non-KYC deposit finding and the detail's direct sources. Only deposits are here.
    deposit_label_sources: HashMap<String, Vec<Option<String>>>,
    /// `txid:vout` → the KYC sources that directly know each coin of yours, and how each knows
    /// it (D67 §2). Only directly known coins have an entry; the whole-history index fills it
    /// with the names from labels and deposits. Small hand-built indexes fall back to the
    /// origins, deposit facts and wallet defaults in [`HistoryIndex::coin_sources`].
    direct_sources: HashMap<String, Vec<sources::KnownSource>>,
    /// Wallet id → its default origin from Settings → Wallets and, with a KYC default, the KYC
    /// source name it names (D67 §1, §6): a [`WalletDefault`]. Never [`Origin::Unknown`].
    wallet_origins: HashMap<String, WalletDefault>,
    /// Wallet id → where it always puts its change, for wallets with that habit (D43,
    /// [`fingerprint::change_sides`]).
    change_sides: HashMap<String, ChangeSide>,
    /// The next-spend rule's picks and checks (D53, [`next_spend::index`]).
    next_spends: next_spend::NextSpendIndex,
}

/// A wallet's default origin from Settings → Wallets (D40) and, with a KYC default, the KYC
/// source name it names (D67 §1, §6): the valid, lower-cased name, or `None` for *Source not
/// named* (plain `#kyc` or a default without a name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WalletDefault {
    /// [`Origin::Kyc`] or [`Origin::NonKyc`]; never [`Origin::Unknown`] once loaded.
    pub origin: Origin,
    /// The named KYC source of a KYC default, lower-cased.
    pub source: Option<String>,
}

/// A coin's effective origin, and whether it is its wallet's default (no label tag decided it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CoinOrigin {
    /// KYC, non-KYC or unknown.
    pub origin: Origin,
    /// It comes from the owning wallet's default origin, not from a label tag.
    pub wallet_default: bool,
    /// Whose label's tag decided it; `None` = no tag did (the wallet default, or unknown).
    pub tag_from: Option<OriginFrom>,
}

impl HistoryIndex {
    /// From its two maps: owned address → coins it received; wallet id → its script kind (only
    /// wallets with one).
    pub fn new(
        receives: HashMap<String, u32>,
        wallet_scripts: HashMap<String, WalletScript>,
    ) -> Self {
        HistoryIndex {
            receives,
            wallet_scripts,
            origins: HashMap::new(),
            deposit_inputs: HashSet::new(),
            deposit_label_sources: HashMap::new(),
            direct_sources: HashMap::new(),
            wallet_origins: HashMap::new(),
            change_sides: HashMap::new(),
            next_spends: next_spend::NextSpendIndex::default(),
        }
    }

    /// The same index, with the next-spend rule's picks (D53, [`next_spend::index`]).
    pub fn with_next_spends(mut self, next_spends: next_spend::NextSpendIndex) -> Self {
        self.next_spends = next_spends;
        self
    }

    /// The `vout` the next-spend rule marks as the change of your spend `txid` — always your
    /// change ([`next_spend::assess`]).
    pub fn next_spend_pick(&self, txid: &str) -> Option<u32> {
        self.next_spends.picks.get(txid).copied()
    }

    /// The same index, with your wallets' change habits (wallet id → where its change always
    /// is, [`fingerprint::change_sides`] over the whole history).
    pub fn with_change_sides(mut self, sides: HashMap<String, ChangeSide>) -> Self {
        self.change_sides = sides;
        self
    }

    /// Where wallet `id` always puts its change, if it has that habit.
    pub fn change_side(&self, id: &str) -> Option<ChangeSide> {
        self.change_sides.get(id).copied()
    }

    /// The same index, with the origins your label tags give your coins (`txid:vout` → origin,
    /// and whose label carried the tag). Only coins whose labels carry a tag belong here; an
    /// [`Origin::Unknown`] entry (a label with both tags) is kept: it decides before the
    /// wallet's default.
    pub fn with_origins(mut self, origins: HashMap<String, (Origin, OriginFrom)>) -> Self {
        self.origins = origins;
        self
    }

    /// The same index, with the coins spent in a deposit to a KYC source (`txid:vout`, D67 §2):
    /// facts apart from their origin.
    pub fn with_deposit_inputs(mut self, deposit_inputs: HashSet<String>) -> Self {
        self.deposit_inputs = deposit_inputs;
        self
    }

    /// The same index, with each deposit's transaction label sources by txid (D67 §2; `None` =
    /// unnamed).
    pub fn with_deposit_label_sources(
        mut self,
        deposit_label_sources: HashMap<String, Vec<Option<String>>>,
    ) -> Self {
        self.deposit_label_sources = deposit_label_sources;
        self
    }

    /// The sources on deposit `txid`'s transaction label (D67 §2), or empty when `txid` is not a
    /// deposit.
    pub fn deposit_sources(&self, txid: &str) -> &[Option<String>] {
        self.deposit_label_sources
            .get(txid)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    /// The same index, with the KYC sources that directly know each coin of yours
    /// (`txid:vout` → the sources and how each knows it, D67 §2). Only directly known coins
    /// belong here.
    pub fn with_direct_sources(
        mut self,
        direct_sources: HashMap<String, Vec<sources::KnownSource>>,
    ) -> Self {
        self.direct_sources = direct_sources;
        self
    }

    /// The same index, with your wallets' default origins and their KYC source names (wallet
    /// id → [`WalletDefault`], D40, D67 §1, §6). An [`Origin::Unknown`] entry is dropped: no
    /// default and an unknown default mean the same.
    pub fn with_wallet_origins(mut self, defaults: HashMap<String, WalletDefault>) -> Self {
        self.wallet_origins = defaults
            .into_iter()
            .filter(|(_, d)| d.origin != Origin::Unknown)
            .collect();
        self
    }

    /// The effective origin of your coin `txid:vout`, owned by `wallet` (`None` = owner
    /// unknown). The order (D40): a **label tag** (coin → address → transaction, already
    /// resolved into the index), else the **wallet's default**, else [`Origin::Unknown`].
    /// An explicit tag always wins, `#nokyc` and a both-tags label included.
    pub fn coin_origin(&self, txid: &str, vout: u32, wallet: Option<&str>) -> CoinOrigin {
        let tagged = self
            .origins
            .get(&outpoint_ref(txid, vout))
            .map(|&(origin, from)| CoinOrigin {
                origin,
                wallet_default: false,
                tag_from: Some(from),
            });
        // `or_else` is lazy: the wallet lookup only runs when no tag decided.
        tagged
            .or_else(|| {
                let origin = self.wallet_origins.get(wallet?)?.origin;
                Some(CoinOrigin {
                    origin,
                    wallet_default: true,
                    tag_from: None,
                })
            })
            .unwrap_or(CoinOrigin {
                origin: Origin::Unknown,
                wallet_default: false,
                tag_from: None,
            })
    }

    /// Just the origin of [`HistoryIndex::coin_origin`].
    pub fn origin(&self, txid: &str, vout: u32, wallet: Option<&str>) -> Origin {
        self.coin_origin(txid, vout, wallet).origin
    }

    /// Is your coin `txid:vout` one spent in a deposit to a KYC source (D67 §2)?
    #[cfg(test)]
    pub fn is_deposit_input(&self, txid: &str, vout: u32) -> bool {
        self.deposit_inputs.contains(&outpoint_ref(txid, vout))
    }

    /// The KYC sources that directly know your coin `txid:vout` (spent or not), and how each
    /// knows it (D67 §2). `wallet` = its owning wallet's id (`None` = owner unknown). The
    /// whole-history index carries the names from labels and deposits
    /// ([`history::coins_index_with_sides`]); a hand-built or one-transaction index falls back
    /// to its origins, deposit facts and wallet defaults (named when the default names a
    /// source), where a label-derived source is unnamed.
    pub fn coin_sources(
        &self,
        txid: &str,
        vout: u32,
        wallet: Option<&str>,
    ) -> Vec<sources::KnownSource> {
        let key = outpoint_ref(txid, vout);
        if let Some(list) = self.direct_sources.get(&key) {
            return list.clone();
        }
        let mut out = Vec::new();
        if let Some(&(origin, _)) = self.origins.get(&key) {
            if origin == Origin::Kyc {
                out.push(sources::KnownSource {
                    source: None,
                    how: sources::Knows::PaidYou,
                });
            }
        } else if let Some(default) = wallet.and_then(|w| self.wallet_origins.get(w))
            && default.origin == Origin::Kyc
        {
            out.push(sources::KnownSource {
                source: default.source.clone(),
                how: sources::Knows::WalletDefault,
            });
        }
        if self.deposit_inputs.contains(&key) {
            out.push(sources::KnownSource {
                source: None,
                how: sources::Knows::Deposit,
            });
        }
        out
    }

    /// How many coins `address` received; `None` = not counted (not one of yours).
    pub fn receives(&self, address: &str) -> Option<u32> {
        self.receives.get(address).copied()
    }

    /// The script kind of wallet `id`, if it stands out.
    pub fn wallet_script(&self, id: &str) -> Option<WalletScript> {
        self.wallet_scripts.get(id).copied()
    }
}

/// The user's privacy settings (Settings → Privacy).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Settings {
    /// An incoming coin from someone else below this is possible dust.
    pub dust_threshold_sats: u64,
}

/// A heuristic: a plain function from the view, the index and the settings to its findings.
/// (The elided lifetimes make it `for<'a, 'b, …> fn(&'a TxView<'b>, …)`: it works for a view of
/// any lifetime.)
pub type Heuristic = fn(&TxView<'_>, &HistoryIndex, &Settings) -> Vec<Finding>;

/// One transaction of your history as the per-coin analysis sees it (D40): its id and its view,
/// both **borrowed** from rows loaded once ([`history::views`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryTx<'a> {
    /// The transaction id.
    pub txid: &'a str,
    /// It is in the mempool (one of the engine's pending txs), not stored.
    pub pending: bool,
    /// The height of the block that confirmed it; `None` while pending (or unknown). Orders the
    /// groups by their oldest coin ([`groups::build`]).
    pub height: Option<u32>,
    /// Its block's time (unix seconds); `None` while pending (or unknown). Dates a coin's
    /// history ([`provenance`]).
    pub time: Option<u64>,
    /// Its fee in sats; `None` when unknown.
    pub fee: Option<u64>,
    /// Its virtual size in vB; `None` when unknown.
    pub vsize: Option<u64>,
    /// Its inputs and outputs.
    pub view: TxView<'a>,
}

/// Every heuristic [`analyze`] runs, in the order their findings appear within one level.
pub const HEURISTICS: &[Heuristic] = &[
    heuristics::address_reuse,
    heuristics::consolidation,
    heuristics::merged_coins,
    heuristics::kyc_merge,
    heuristics::sources_together,
    heuristics::non_kyc_deposit,
    heuristics::change_identifiable,
    heuristics::dust,
    heuristics::exchange_payout,
    heuristics::coinjoin,
    heuristics::script_fingerprint,
    fingerprint::wallet_fingerprint,
];

/// Run every heuristic over `tx` and return the findings, most serious first (a stable sort:
/// within a level, in [`HEURISTICS`] order). **Replacement rule:** a
/// [`FindingKind::Consolidation`] supersedes [`FindingKind::MergedCoins`] — it says the same,
/// and more. (A coinjoin's shape suppresses merged coins and change for that tx inside those
/// heuristics.)
pub fn analyze(tx: &TxView<'_>, index: &HistoryIndex, settings: &Settings) -> Vec<Finding> {
    let mut findings: Vec<Finding> = HEURISTICS
        .iter()
        .flat_map(|heuristic| heuristic(tx, index, settings))
        .collect();
    if findings
        .iter()
        .any(|f| matches!(f.kind, FindingKind::Consolidation { .. }))
    {
        findings.retain(|f| !matches!(f.kind, FindingKind::MergedCoins { .. }));
    }
    findings.sort_by_key(|f| Reverse(f.level));
    findings
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Everything the Privacy tab shows (and the Coins tab reads), from **one** computation over
/// the history: each unspent coin's notes, the groups an observer could link, the advice, your
/// wallets' fingerprints and — with a Lightning node — what the node shows. Serialized as
/// `{"sources": […], "spent_sources": […], "coins": […], "groups": […], "advice": […],
/// "wallets": […], "lightning": {…}, "next_spend": {"checking": …, "unchecked": …}}`
/// (`GET /api/privacy`; `sources` is the report's distinct KYC sources linked to at least one
/// unspent coin — a name or `null` for *Source not named*, with the times of their tagged
/// withdrawals and deposits — indexed by each coin's `sources` (D67 §3–4); `spent_sources` is
/// the same for sources linked only to spent coins; `lightning` absent without a node;
/// `next_spend` is D53's summary — the setting on, and how many of your payments can't be
/// decided yet).
/// `close_in_time_truncated: true` is
/// present only when the close-in-time sweep reached a bound; its absence means it completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Report {
    /// The report's distinct KYC sources linked to at least one unspent coin, named ones sorted
    /// then *Source not named* (`null`), indexed by each coin's `sources` (D67 §3–4).
    pub sources: Vec<sources::SourceInfo>,
    /// The KYC sources linked only to spent coins, named ones sorted then *Source not named*
    /// (D67 §4).
    pub spent_sources: Vec<sources::SourceInfo>,
    /// Every unspent coin's privacy ([`coins::CoinPrivacy`]).
    pub coins: Vec<coins::CoinPrivacy>,
    /// The groups of those coins, named ones first ([`groups::Group`]).
    pub groups: Vec<groups::Group>,
    /// Whether close-in-time analysis stopped at a bound; omitted from JSON when false.
    #[serde(skip_serializing_if = "is_false")]
    pub close_in_time_truncated: bool,
    /// What you can do, most serious first ([`advice::Advice`]).
    pub advice: Vec<advice::Advice>,
    /// Each wallet's fingerprint across its spends (D43, [`fingerprint::WalletProfile`]).
    pub wallets: Vec<fingerprint::WalletProfile>,
    /// Your Lightning node (D50, [`lightning::report`]); absent when none is configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lightning: Option<lightning::LightningReport>,
    /// The next-spend checks (D53): the setting, and the payments not checked yet.
    pub next_spend: next_spend::Summary,
}

/// The [`Report`] of `txs` without a Lightning node (tests).
#[cfg(test)]
pub fn report(txs: &[HistoryTx<'_>], index: &HistoryIndex, settings: &Settings) -> Report {
    let wallets = fingerprint::profiles(txs);
    report_with(
        txs,
        index,
        settings,
        &crate::lightning::channels::ChannelIndex::default(),
        None,
        wallets,
    )
}

/// The [`Report`] of `txs`: the graph and the unspent set are built **once** and lent to the
/// parts. `index` must cover the whole history ([`history::coins_index`]). `channels` = your
/// node's channel txs (their notes join the coins' own, D50); `node` = what the node shows,
/// `None` without one (no `lightning` part). `wallets` = [`fingerprint::profiles`] of the same
/// `txs`, computed once by the caller: its change habits went to the index
/// ([`history::full_index_with_sides`]) and the profiles themselves move into the report — the
/// aggregation runs once per report, not once for the habits and again for the wallets shown.
pub fn report_with(
    txs: &[HistoryTx<'_>],
    index: &HistoryIndex,
    settings: &Settings,
    channels: &crate::lightning::channels::ChannelIndex,
    node: Option<&lightning::NodeFacts>,
    wallets: Vec<fingerprint::WalletProfile>,
) -> Report {
    let graph = graph::build(txs, index, settings);
    let unspent = coins::unspent(txs);
    let (mut coins, report_sources) = coins::analyze_with(txs, &graph, &unspent, index, settings);
    // One entry per unspent coin, in `unspent`'s order: zip pairs each with its tx. `iter_mut`
    // lends each coin mutably, one at a time — the notes are added in place.
    for (coin, &(t, _)) in coins.iter_mut().zip(&unspent) {
        lightning::add_notes(coin, &txs[t], channels);
    }
    let group_analysis = groups::build(txs, &graph, &unspent, index);
    // The held sources' names in index order: each coin's `sources` indexes them (D67 §3–4).
    let source_names: Vec<Option<String>> = report_sources
        .held
        .iter()
        .map(|info| info.source.clone())
        .collect();
    let mut advice = advice::advice(
        group_analysis.groups(),
        &coins,
        &source_names,
        group_analysis.close_in_time(),
    );
    advice.extend(fingerprint::advice(&wallets));
    // Stable, as in `advice::advice`: the wallets' advice after the coins' within a level.
    advice.sort_by_key(|a| Reverse(a.level));
    let lightning = node.map(|facts| lightning::report(facts, &coins));
    let (groups, close_in_time_truncated) = group_analysis.emit();
    Report {
        sources: report_sources.held,
        spent_sources: report_sources.spent_only,
        coins,
        groups,
        close_in_time_truncated,
        advice,
        wallets,
        lightning,
        next_spend: index.next_spends.summary(),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod coin_tests;

#[cfg(test)]
mod report_tests;

#[cfg(test)]
mod provenance_tests;

#[cfg(test)]
mod fingerprint_tests;

#[cfg(test)]
mod lightning_tests;

#[cfg(test)]
mod next_spend_tests;
