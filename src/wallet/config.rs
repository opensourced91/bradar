//! The configuration data model: which wallets to watch and how to reach your node.
//!
//! A [`Config`] is entered in the dashboard (setup page or the Settings tab), then
//! serialized to TOML and encrypted into the vault by [`crate::storage::vault`] (D15). It never exists as
//! a plaintext file on disk.
//!
//! **What always holds:**
//! - Only a config that passed [`Config::validate`] is stored (setup and config save); unlock
//!   re-checks the mainnet-key and connection rules of a stored one
//!   ([`Config::check_connection`], D29, D38), so the live engine never gets a config that breaks
//!   them.
//! - A field added later has a `#[serde(default)]`, so a vault written before it still loads; an
//!   optional one is also left out when `None`, so such a config is written as before.
//! - A chain gets its number in one place, [`chains_of`] (D49); a wallet's id is its canonical
//!   descriptor's checksum ([`wallet_id`], D21).

use crate::labels::{MAX_SOURCE_NAME_CHARS, Origin, source_name};
use crate::wallet::derivation::descriptor_address;
use bitcoin::NetworkKind;
use bitcoin::hex::FromHex;
use bitcoin::secp256k1::Secp256k1;
use miniscript::{Descriptor, DescriptorPublicKey, ForEachKey};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::error::Error;
use std::str::FromStr;
use zeroize::Zeroizing;

/// Default BIP44 **gap limit**: stop scanning a derivation chain after this many consecutive
/// *unused* addresses. The effective value is [`Config::gap_limit`] (editable in the UI); this
/// const is its default, used when a vault saved before that field existed is decrypted.
pub const GAP_LIMIT: u32 = 20;

/// Largest gap limit the UI accepts. Far above any real wallet's needs (the BIP44 default is 20),
/// yet small enough that a typo can't turn a scan into a near-endless walk.
pub const MAX_GAP_LIMIT: u32 = 1_000;

/// How many addresses per chain [`Config::validate`] derives to catch two wallets that cover the
/// same coins (e.g. the same xpub pasted twice with different paths). Real overlaps show up at
/// index 0; 20 is a cheap, generous margin.
const OVERLAP_CHECK_DEPTH: u32 = 20;

/// Most wallets one config may hold (D44): far above a personal setup, and it bounds the work
/// [`Config::validate`] does (every pair of wallets is checked for overlap) — setup runs it
/// before any passphrase check.
pub const MAX_WALLETS: usize = 50;

/// Longest descriptor [`Config::validate`] accepts, in bytes (D44): 4,096 — about 8× the longest
/// multisig test vector the app reproduces (about 500 characters in its multipath form: a `tr` with a `multi_a` leaf), so a
/// 20-key multisig with origins still fits. 50 such wallets stay under the 256 KiB body limit
/// of setup and config save.
pub const MAX_DESCRIPTOR_LEN: usize = 4_096;

fn default_gap_limit() -> u32 {
    GAP_LIMIT
}

/// Default idle auto-lock (D28): lock after this many minutes without human activity. Used for
/// vaults saved before the setting existed.
pub const AUTO_LOCK_MINUTES: u32 = 15;

/// Longest idle auto-lock the UI accepts: 12 hours. There is deliberately no "never" (D28).
pub const MAX_AUTO_LOCK_MINUTES: u32 = 720;

fn default_auto_lock_minutes() -> u32 {
    AUTO_LOCK_MINUTES
}

/// Default dust threshold (D37): an incoming coin below this many sats, from someone else, is
/// flagged as possible dust in a transaction's privacy findings. Used when a stored config
/// lacks the field (D38: new fields get a serde default).
pub const DUST_THRESHOLD_SATS: u64 = 1_000;

/// Largest dust threshold the UI accepts: 100,000 sats (0.001 BTC). Above that, ordinary small
/// payments would be called dust; 1 is the floor.
pub const MAX_DUST_THRESHOLD_SATS: u64 = 100_000;

fn default_dust_threshold_sats() -> u64 {
    DUST_THRESHOLD_SATS
}

/// A setting that is on unless turned off (serde's default for a missing `bool` is `false`).
fn default_true() -> bool {
    true
}

/// Characters in a v3 onion address's label (before `.onion`): 56 base32 characters encoding
/// the service's ed25519 key, a checksum and a version byte (D29).
const ONION_V3_LEN: usize = 56;

/// `host` lowercased if it is a **v3 onion address** (D29): exactly 56 base32 characters
/// (`a`–`z`, `2`–`7`) then `.onion`, in any case.
fn v3_onion(host: &str) -> Option<String> {
    let lower = host.to_ascii_lowercase();
    let is_v3 = lower.strip_suffix(".onion").is_some_and(|label| {
        label.len() == ONION_V3_LEN
            && label
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'2'..=b'7'))
    });
    is_v3.then_some(lower)
}

/// Is `host` a v3 onion address (D29's rule)? Also how a Lightning node's announced addresses
/// are told apart (D50).
pub fn is_v3_onion(host: &str) -> bool {
    v3_onion(host).is_some()
}

/// What a host that isn't a v3 onion is told, for `what` ("Electrum host", …).
fn not_an_onion(what: &str) -> String {
    format!(
        "{what} must be a v3 onion address: 56 letters and digits 2–7, then .onion (no IP \
         address, no clearnet name, no old 16-character address, no port in the host — the port \
         has its own field)"
    )
}

/// The Electrum host as a **v3 onion address**, lowercased — or why it isn't one (D29).
///
/// Everything but a v3 onion is refused: an IP or a clearnet name (Tor would reach it through
/// an *exit node*, which sees and can alter the plain-text Electrum traffic), a 16-character v2
/// address (retired by Tor in 2021), a port inside the host (the port has its own field).
pub fn normalize_onion(host: &str) -> Result<String, String> {
    v3_onion(host).ok_or_else(|| not_an_onion("Electrum host"))
}

/// The Lightning node's host as a v3 onion address, lowercased (D45: the same rule as the
/// Electrum host, D29) — or why it isn't one.
pub fn normalize_lightning_onion(host: &str) -> Result<String, String> {
    v3_onion(host).ok_or_else(|| not_an_onion("Lightning node host"))
}

/// Is `proxy` a Tor SOCKS5 proxy on **this machine** (D29): `127.0.0.1:<port>`,
/// `localhost:<port>` or `[::1]:<port>`, port 1–65535? A proxy elsewhere would see which onion
/// we connect to and carry our traffic unencrypted to it over the local network.
pub fn check_tor_proxy(proxy: &str) -> Result<(), String> {
    let port = ["127.0.0.1:", "localhost:", "[::1]:"]
        .iter()
        .find_map(|host| proxy.strip_prefix(host));
    let valid = port.is_some_and(|p| {
        (1..=5).contains(&p.len())
            && p.bytes().all(|b| b.is_ascii_digit())
            && p.parse::<u16>().is_ok_and(|n| n >= 1)
    });
    if valid {
        Ok(())
    } else {
        Err(
            "Tor proxy must be on this machine: 127.0.0.1:<port>, localhost:<port> or \
             [::1]:<port> (port 1–65535), e.g. 127.0.0.1:9050"
                .into(),
        )
    }
}

/// A wallet's stable identity (D21): the 8-character BIP-380 checksum of its **canonical**
/// descriptor. Parsing and re-printing normalizes the spelling — `h` vs `'` hardened markers,
/// an optional pasted `#checksum`, hex case — so the same wallet always gets the same id, while
/// any real change to the descriptor gives a new one. Names and list order play no part.
pub fn wallet_id(descriptor: &str) -> Result<String, Box<dyn Error>> {
    let parsed = Descriptor::<DescriptorPublicKey>::from_str(descriptor)?;
    id_of(&parsed)
}

/// [`wallet_id`] of an already-parsed descriptor. miniscript's `Display` prints the canonical
/// form *with* its checksum (`…#abcd1234`); the id is the part after `#`.
fn id_of(descriptor: &Descriptor<DescriptorPublicKey>) -> Result<String, Box<dyn Error>> {
    let canonical = descriptor.to_string();
    let (_, checksum) = canonical
        .rsplit_once('#')
        .ok_or("descriptor printed without a checksum")?;
    Ok(checksum.to_string())
}

/// What kind of wallet a descriptor describes, for the UI: a short label ("Native SegWit",
/// "Multisig 2-of-3 · SegWit", …) and whether it is a multisig — which the Receive and Settings
/// views use to ask the user to verify addresses on their coordinator or signing devices.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct WalletKind {
    /// The label shown next to the wallet's name.
    pub label: String,
    /// `multi`/`sortedmulti`/`multi_a`: addresses must be checked on another device too.
    pub multisig: bool,
}

/// The [`WalletKind`] of a parsed descriptor, read from its **structure** (the miniscript tree),
/// never from its spelling: `wpkh` = Native SegWit, `tr` without scripts = Taproot, `sh(wpkh)` =
/// Nested SegWit, `pkh` = Legacy; `multi`/`sortedmulti` under `wsh`, `sh(wsh)` or `sh`, and a
/// lone `multi_a` leaf under `tr`, = "Multisig M-of-N · *script type*"; any other script =
/// "Script · *script type*".
pub fn wallet_kind(descriptor: &Descriptor<DescriptorPublicKey>) -> WalletKind {
    use miniscript::Terminal;
    use miniscript::descriptor::{ShInner, WshInner};

    /// `(k, n)` when a `wsh`'s inner script is a plain multisig.
    fn wsh_multi(inner: &WshInner<DescriptorPublicKey>) -> Option<(usize, usize)> {
        match inner {
            WshInner::SortedMulti(m) => Some((m.k(), m.n())),
            WshInner::Ms(ms) => match ms.as_inner() {
                Terminal::Multi(t) => Some((t.k(), t.n())),
                _ => None,
            },
        }
    }
    let kind = |multi: Option<(usize, usize)>, script: &str| match multi {
        Some((k, n)) => WalletKind {
            label: format!("Multisig {k}-of-{n} · {script}"),
            multisig: true,
        },
        None => WalletKind {
            label: format!("Script · {script}"),
            multisig: false,
        },
    };
    let single = |label: &str| WalletKind {
        label: label.into(),
        multisig: false,
    };
    match descriptor {
        Descriptor::Wpkh(_) => single("Native SegWit"),
        Descriptor::Pkh(_) => single("Legacy"),
        Descriptor::Bare(_) => single("Script · Bare"),
        Descriptor::Wsh(wsh) => kind(wsh_multi(wsh.as_inner()), "SegWit"),
        Descriptor::Sh(sh) => match sh.as_inner() {
            ShInner::Wpkh(_) => single("Nested SegWit"),
            ShInner::Wsh(wsh) => kind(wsh_multi(wsh.as_inner()), "Nested SegWit"),
            ShInner::SortedMulti(m) => kind(Some((m.k(), m.n())), "Legacy"),
            ShInner::Ms(ms) => match ms.as_inner() {
                Terminal::Multi(t) => kind(Some((t.k(), t.n())), "Legacy"),
                _ => kind(None, "Legacy"),
            },
        },
        Descriptor::Tr(tr) => {
            let Some(tree) = tr.tap_tree() else {
                return single("Taproot");
            };
            let leaves: Vec<_> = tree.leaves().collect();
            let multi = match leaves.as_slice() {
                [leaf] => match leaf.miniscript().as_inner() {
                    Terminal::MultiA(t) => Some((t.k(), t.n())),
                    _ => None,
                },
                _ => None,
            };
            kind(multi, "Taproot")
        }
    }
}

/// Whose wallet this is (D49). Absent from the config = your own wallet; `node` = your Lightning
/// node's on-chain wallet (set by the import, D48): Receive never hands out its addresses, since
/// the node only sees payments to addresses it derived itself.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WalletSource {
    /// The wallet belongs to your Lightning node.
    Node,
}

/// Which chain a **single-path** descriptor is (D49): `wpkh(key/1/*)` derives one chain, and
/// nothing in the descriptor says whether it is a receive or a change chain. Absent = receive.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ChainRole {
    /// Addresses handed out to be paid (chain 0).
    Receive,
    /// Change addresses (chain 1): the change rule ([`crate::wallet::classify::is_change`]) applies.
    Change,
}

impl ChainRole {
    /// The chain number the store and the change rule use: 0 receive, 1 change.
    pub fn number(self) -> u32 {
        match self {
            ChainRole::Receive => crate::wallet::receive::RECEIVE_CHAIN,
            ChainRole::Change => crate::wallet::classify::CHANGE_CHAIN,
        }
    }
}

/// One chain of a wallet (D49): its number (0 receive, 1 change) and its single-path descriptor.
pub type Chain = (u32, Descriptor<DescriptorPublicKey>);

/// The chains of a parsed descriptor as `(chain number, single-path descriptor)` pairs (D49) —
/// **the one place a chain gets its number**. A multipath `<0;1>` descriptor: its paths in
/// order, 0 receive, 1 change. A single-path one: its only chain, numbered by `role` (absent =
/// receive). A `role` on a multipath descriptor is an error: its chains already say which is
/// which.
pub fn chains_of(
    descriptor: &Descriptor<DescriptorPublicKey>,
    role: Option<ChainRole>,
) -> Result<Vec<Chain>, Box<dyn Error>> {
    // `clone()`: `into_single_descriptors` consumes its descriptor, and we only borrowed it.
    let singles = descriptor.clone().into_single_descriptors()?;
    if let [_] = singles.as_slice() {
        let chain = role.unwrap_or(ChainRole::Receive).number();
        return Ok(singles.into_iter().map(|s| (chain, s)).collect());
    }
    if role.is_some() {
        return Err(MARKED_MULTIPATH.into());
    }
    singles
        .into_iter()
        .enumerate()
        .map(|(i, s)| Ok((u32::try_from(i)?, s)))
        .collect()
}

/// Why a `chain` marker on a multipath descriptor is refused.
const MARKED_MULTIPATH: &str = "a receive/change marker only goes on a descriptor with one chain \
     (like …/1/*); a <0;1> descriptor already has both";

/// One tracked wallet: a human-given name plus its output descriptor.
#[derive(Serialize, Deserialize, Clone)]
pub struct Wallet {
    /// Display label shown on the dashboard (e.g. "Savings"). Free text, not used for derivation.
    pub name: String,
    /// Output descriptor exactly as the wallet exports it, e.g.
    /// `wpkh([fingerprint/84h/0h/0h]xpub.../<0;1>/*)`. Public keys only — watch-only.
    pub descriptor: String,
    /// The **default origin** of this wallet's coins (D40, Settings → Wallets): what a coin of
    /// it gets when none of its labels carries an origin tag. `None` = no default (unknown).
    /// Stored in the vault only — not a BIP329 label (BIP329 has no record for a whole
    /// wallet), so a labels export doesn't carry it. Absent from a vault saved before it existed
    /// (`#[serde(default)]` reads that as `None`, D38) and left out when `None`, so a config
    /// without a default is written exactly as before. Never [`Origin::Unknown`] once validated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<Origin>,
    /// The KYC **source name** of a KYC default origin (D67 §1, §6, Settings → Wallets):
    /// 1 to [`MAX_SOURCE_NAME_CHARS`] ASCII letters, digits, `-` or `_`, stored lower-cased.
    /// Only with [`Wallet::origin`] = [`Origin::Kyc`]; a name with any other origin is dropped
    /// by [`Config::validate`]. Optional like `origin` (D38): absent reads as *Source not
    /// named* and is left out when `None`, so a config without one is written exactly as
    /// before. Not part of the wallet's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_source: Option<String>,
    /// Whose wallet it is (D49): `None` = your own, [`WalletSource::Node`] = your Lightning
    /// node's. Optional like `origin` (D38): a vault saved before it existed reads as `None`,
    /// and `None` is left out, so such a config is written exactly as before. Not part of the
    /// wallet id: marking a wallet re-keys nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<WalletSource>,
    /// Which chain a single-path descriptor is (D49): `None` = receive. Refused on a multipath
    /// descriptor ([`Config::validate`]). Read through [`Wallet::chains`], never directly.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chain: Option<ChainRole>,
}

impl Wallet {
    /// A wallet of your own with no default origin and no markers — the shape most test
    /// wallets have.
    #[cfg(test)]
    pub fn new(name: impl Into<String>, descriptor: impl Into<String>) -> Self {
        Wallet {
            name: name.into(),
            descriptor: descriptor.into(),
            origin: None,
            origin_source: None,
            source: None,
            chain: None,
        }
    }

    /// This wallet's valid KYC source name (D67 §1, §6), lower-cased: `Some` only when the
    /// default origin is [`Origin::Kyc`] and the stored name passes [`source_name`]. An invalid
    /// stored name reads as *Source not named* (D38: it never locks the user out).
    pub fn origin_source_name(&self) -> Option<String> {
        if self.origin != Some(Origin::Kyc) {
            return None;
        }
        source_name(self.origin_source.as_deref()?)
    }

    /// This wallet's stable id — see [`wallet_id`].
    pub fn id(&self) -> Result<String, Box<dyn Error>> {
        wallet_id(&self.descriptor)
    }

    /// The parsed descriptor.
    pub fn parsed(&self) -> Result<Descriptor<DescriptorPublicKey>, Box<dyn Error>> {
        Ok(Descriptor::<DescriptorPublicKey>::from_str(
            &self.descriptor,
        )?)
    }

    /// This wallet's [`WalletKind`] — see [`wallet_kind`].
    pub fn kind(&self) -> Result<WalletKind, Box<dyn Error>> {
        Ok(wallet_kind(&self.parsed()?))
    }

    /// This wallet's chains as `(chain number, single-path descriptor)` pairs — see
    /// [`chains_of`]. Every walk over a configured wallet's chains goes through here (the live
    /// engine, Receive, the label checks, the import), so a chain has one number everywhere.
    pub fn chains(&self) -> Result<Vec<Chain>, Box<dyn Error>> {
        chains_of(&self.parsed()?, self.chain)
    }

    /// Does this wallet belong to your Lightning node (D49)?
    pub fn is_node(&self) -> bool {
        self.source == Some(WalletSource::Node)
    }

    /// The chain Receive hands addresses out from (chain 0), if the wallet has one — `None` for
    /// a single-path change wallet.
    pub fn receive_chain(&self) -> Result<Option<Descriptor<DescriptorPublicKey>>, Box<dyn Error>> {
        Ok(self
            .chains()?
            .into_iter()
            .find(|(chain, _)| *chain == crate::wallet::receive::RECEIVE_CHAIN)
            .map(|(_, single)| single))
    }

    /// The wallet's first address (index 0 of its first chain) and that chain's number — what
    /// Settings shows so the user can compare it with their wallet or coordinator.
    pub fn first_address(&self) -> Result<(u32, String), Box<dyn Error>> {
        let (chain, single) = self
            .chains()?
            .into_iter()
            .next()
            .ok_or("descriptor has no derivation path")?;
        Ok((
            chain,
            descriptor_address(&single, &Secp256k1::new(), 0)?.to_string(),
        ))
    }
}

/// Your Lightning node (D45, D62, Settings → Node): an LND node (a macaroon) or a Core Lightning
/// node (a rune) — one node of either kind at a time, with **exactly one** credential valid for
/// the configured [`NodeKind`](crate::lightning::NodeKind) — reached over Tor through the same
/// proxy as the Electrum server. Stored in the vault only; **the credential and the certificate
/// never go back to the page** (`GET /api/config` says only its kind, how many calls the
/// credential allows and whether a certificate is pinned).
#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct LightningConfig {
    /// Which node implementation this is (D62); defaults to LND and is left out when LND, so
    /// older vaults round-trip unchanged.
    #[serde(
        default,
        skip_serializing_if = "crate::lightning::NodeKind::is_default"
    )]
    pub kind: crate::lightning::NodeKind,
    /// The node's REST interface as a v3 onion, lowercase ([`normalize_lightning_onion`]).
    pub onion: String,
    /// Its REST port (LND's default is 8080).
    pub port: u16,
    /// The LND credential, hex — checked by the LND credential seam to allow only the app's
    /// eight calls (D62: a node kind's own check). Empty for a Core Lightning node (D62: one
    /// credential, the selected kind's) and left out then. Scrubbed from memory when dropped.
    #[serde(default = "empty_macaroon", skip_serializing_if = "macaroon_is_empty")]
    pub macaroon: Zeroizing<String>,
    /// The Core Lightning rune (URL-safe base64) — checked to allow only the app's seven reads
    /// ([`crate::lightning::rune::check`]). `None` for an LND node and left out then. Scrubbed
    /// from memory when dropped, never logged and never sent back to the page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rune: Option<Zeroizing<String>>,
    /// The node's TLS certificate (DER, hex) when pinned; `None` = any certificate, for the
    /// onion only ([`crate::lightning::tls`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cert: Option<String>,
}

/// The default for a stored config without a macaroon (a Core Lightning node's).
fn empty_macaroon() -> Zeroizing<String> {
    Zeroizing::new(String::new())
}

/// An empty macaroon is a Core Lightning node's; it is left out of the vault.
fn macaroon_is_empty(macaroon: &Zeroizing<String>) -> bool {
    macaroon.is_empty()
}

impl LightningConfig {
    /// What the stored credential allows (`None` if it doesn't pass its kind's check — it always
    /// does once validated).
    pub fn allowed(&self) -> Option<crate::lightning::Allowed> {
        let kind = self.kind;
        kind.allowed(self)
    }

    /// Check and normalize (D45, D62): the host a v3 onion (lowercased here), a port, the
    /// credential by the kind's own check (its refusal text, with what to do, is the error), and
    /// the certificate one rustls reads.
    fn validate(&mut self) -> Result<(), Box<dyn Error>> {
        self.onion = normalize_lightning_onion(&self.onion)?;
        if self.port == 0 {
            return Err("the Lightning node's port must be between 1 and 65535".into());
        }
        let kind = self.kind;
        kind.validate_credential(self)?;
        if let Some(cert) = &self.cert {
            let der = Vec::<u8>::from_hex(cert).map_err(|_| "the stored certificate isn't hex")?;
            crate::lightning::tls::check_cert(&der)?;
        }
        Ok(())
    }
}

/// Everything the tool needs to run. Entered in the dashboard and stored in the
/// encrypted vault (D15); serialized to/from TOML by `vault.rs`.
#[derive(Serialize, Deserialize, Clone)]
pub struct Config {
    /// The wallets to track, in display order. The history DB knows a wallet by its
    /// [`Wallet::id`], never by its position, so reordering or renaming is harmless (D21).
    pub wallets: Vec<Wallet>,
    /// Local Tor SOCKS5 proxy as `host:port` (the tor daemon defaults to `127.0.0.1:9050`);
    /// loopback only ([`check_tor_proxy`], D29).
    pub tor_proxy: String,
    /// The Electrum server's (e.g. Fulcrum's) Tor hidden-service address: a v3 `….onion`,
    /// stored lowercase ([`normalize_onion`], D29).
    pub electrum_onion: String,
    /// The Electrum server's port on that onion address, in `1..=65535`.
    pub electrum_port: u16,
    /// How many consecutive unused addresses end a chain walk — in the live engine's catch-up
    /// and gap-window extension, and for the Receive view's address cap. Defaults to
    /// [`GAP_LIMIT`] when absent from a stored config.
    #[serde(default = "default_gap_limit")]
    pub gap_limit: u32,
    /// Lock the app after this many minutes without human activity (D28), in
    /// `1..=`[`MAX_AUTO_LOCK_MINUTES`]. Defaults to [`AUTO_LOCK_MINUTES`] when absent.
    #[serde(default = "default_auto_lock_minutes")]
    pub auto_lock_minutes: u32,
    /// Privacy findings (D37): an incoming coin from someone else below this many sats is
    /// possible dust. In `1..=`[`MAX_DUST_THRESHOLD_SATS`]; defaults to
    /// [`DUST_THRESHOLD_SATS`] when absent from a stored config.
    #[serde(default = "default_dust_threshold_sats")]
    pub dust_threshold_sats: u64,
    /// Privacy (D53): ask your own Electrum server how the payments you made were spent next
    /// (`crate::privacy::next_spend`) — on by default, and when absent from a stored config.
    #[serde(default = "default_true")]
    pub check_next_spends: bool,
    /// Your Lightning node, if connected (D45). Absent from a vault saved before it existed
    /// (D38) and left out when `None`, so a config without one is written exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lightning: Option<LightningConfig>,
}

/// Check every extended key in a parsed descriptor. Raw public keys carry no network marker and
/// stay accepted. The first non-mainnet extended key is returned in a user-facing message.
fn check_mainnet_keys(descriptor: &Descriptor<DescriptorPublicKey>) -> Result<(), String> {
    let mut non_mainnet = None;
    descriptor.for_each_key(|key| {
        let extended = match key {
            DescriptorPublicKey::XPub(key) => &key.xkey,
            DescriptorPublicKey::MultiXPub(key) => &key.xkey,
            DescriptorPublicKey::Single(_) => return true,
        };
        if extended.network == NetworkKind::Main {
            true
        } else {
            non_mainnet = Some(extended);
            false
        }
    });
    if let Some(key) = non_mainnet {
        Err(format!(
            "This app watches mainnet only: the key {key} is a testnet key"
        ))
    } else {
        Ok(())
    }
}

impl Config {
    /// Check a config entered in the browser before it is encrypted into the vault: at least one
    /// wallet, every descriptor a parseable *public* descriptor with a `*` wildcard (a fixed
    /// single address can't be gap-limit scanned), every extended key in every descriptor a
    /// mainnet key (raw public keys carry no network marker and stay accepted), no two wallets
    /// with the same [`Wallet::id`], no two wallets sharing an address in the first
    /// [`OVERLAP_CHECK_DEPTH`] of any chain (D21: every address must belong to exactly one
    /// wallet), the Electrum host a v3 onion ([`normalize_onion`] — **normalized to lowercase
    /// here**, hence `&mut self`) and port in `1..=65535`, and the Tor proxy on loopback
    /// ([`check_tor_proxy`]) (D29),
    /// `gap_limit` in `1..=`[`MAX_GAP_LIMIT`] and `auto_lock_minutes` in
    /// `1..=`[`MAX_AUTO_LOCK_MINUTES`] and `dust_threshold_sats` in
    /// `1..=`[`MAX_DUST_THRESHOLD_SATS`], a Lightning node's settings if any (D45,
    /// `LightningConfig::validate`); a wallet's default origin of
    /// [`Origin::Unknown`] is stored as no default (`None`), a KYC default's source name
    /// (D67 §1, §6) must pass [`source_name`] (stored lower-cased) and is dropped when the
    /// origin isn't KYC. The error text is shown to the
    /// user as-is. Runs at setup and config save; unlock checks the stored-config rules alone
    /// ([`Config::check_connection`]).
    pub fn validate(&mut self) -> Result<(), Box<dyn Error>> {
        if self.wallets.is_empty() {
            return Err("add at least one wallet".into());
        }
        if self.wallets.len() > MAX_WALLETS {
            return Err(format!("at most {MAX_WALLETS} wallets").into());
        }
        if let Some(i) = self
            .wallets
            .iter()
            .position(|w| w.descriptor.len() > MAX_DESCRIPTOR_LEN)
        {
            return Err(format!(
                "wallet {}: the descriptor is longer than {MAX_DESCRIPTOR_LEN} characters",
                i + 1
            )
            .into());
        }
        for wallet in &mut self.wallets {
            if wallet.origin == Some(Origin::Unknown) {
                wallet.origin = None; // "unknown" is no default: one spelling for it
            }
            if wallet.origin != Some(Origin::Kyc) {
                wallet.origin_source = None; // a name belongs only to a KYC default (D67 §1)
            }
        }
        for (i, wallet) in self.wallets.iter_mut().enumerate() {
            if let Some(raw) = wallet.origin_source.take() {
                let Some(name) = source_name(&raw) else {
                    return Err(format!(
                        "wallet {} ('{}'): a source name has 1 to {MAX_SOURCE_NAME_CHARS} \
                         letters, digits, - or _",
                        i + 1,
                        wallet.name
                    )
                    .into());
                };
                wallet.origin_source = Some(name);
            }
        }
        let mut parsed = Vec::with_capacity(self.wallets.len());
        for (i, wallet) in self.wallets.iter().enumerate() {
            let n = i + 1;
            let descriptor = Descriptor::<DescriptorPublicKey>::from_str(&wallet.descriptor)
                .map_err(|e| format!("wallet {n}: not a valid public descriptor ({e})"))?;
            if !descriptor.has_wildcard() {
                return Err(format!(
                    "wallet {n}: the descriptor needs a wildcard path like …/<0;1>/* \
                     (a fixed address can't be scanned)"
                )
                .into());
            }
            check_mainnet_keys(&descriptor).map_err(|e| format!("wallet {n}: {e}"))?;
            chains_of(&descriptor, wallet.chain).map_err(|e| format!("wallet {n}: {e}"))?;
            parsed.push(descriptor);
        }
        self.check_distinct(&parsed)?;
        self.electrum_onion = normalize_onion(&self.electrum_onion)?;
        if self.electrum_port == 0 {
            return Err("the Electrum server's port must be between 1 and 65535".into());
        }
        check_tor_proxy(&self.tor_proxy)?;
        if !(1..=MAX_GAP_LIMIT).contains(&self.gap_limit) {
            return Err(format!("gap limit must be between 1 and {MAX_GAP_LIMIT}").into());
        }
        if !(1..=MAX_AUTO_LOCK_MINUTES).contains(&self.auto_lock_minutes) {
            return Err(
                format!("auto-lock must be between 1 and {MAX_AUTO_LOCK_MINUTES} minutes").into(),
            );
        }
        if !(1..=MAX_DUST_THRESHOLD_SATS).contains(&self.dust_threshold_sats) {
            return Err("dust threshold must be between 1 and 100,000 sats".into());
        }
        if let Some(lightning) = &mut self.lightning {
            lightning.validate()?;
        }
        Ok(())
    }

    /// The non-mutating rules of [`Config::validate`] needed at a trust boundary: every extended
    /// key in every stored descriptor is mainnet, the Electrum host (and the Lightning node's,
    /// D45) a v3 onion, the Electrum port in `1..=65535`, and the Tor proxy on this machine — the
    /// same error texts. Unlock runs it
    /// on the stored config (D38), and the live worker checks it again before connecting, so the
    /// engine only ever gets a config that passed these rules.
    pub fn check_connection(&self) -> Result<(), Box<dyn Error>> {
        for (i, wallet) in self.wallets.iter().enumerate() {
            let n = i + 1;
            let descriptor = Descriptor::<DescriptorPublicKey>::from_str(&wallet.descriptor)
                .map_err(|e| format!("wallet {n}: not a valid public descriptor ({e})"))?;
            check_mainnet_keys(&descriptor).map_err(|e| format!("wallet {n}: {e}"))?;
        }
        normalize_onion(&self.electrum_onion)?;
        if self.electrum_port == 0 {
            return Err("the Electrum server's port must be between 1 and 65535".into());
        }
        check_tor_proxy(&self.tor_proxy)?;
        if let Some(lightning) = &self.lightning {
            normalize_lightning_onion(&lightning.onion)?;
        }
        Ok(())
    }

    /// Every wallet's [`Wallet::id`], in config order.
    pub fn wallet_ids(&self) -> Result<Vec<String>, Box<dyn Error>> {
        self.wallets.iter().map(Wallet::id).collect()
    }

    /// "wallet 2 ('Savings')" — how validation errors name a wallet.
    fn label(&self, i: usize) -> String {
        format!("wallet {} ('{}')", i + 1, self.wallets[i].name)
    }

    /// Reject duplicate ids and address overlaps between wallets. `parsed[i]` is wallet `i`.
    fn check_distinct(
        &self,
        parsed: &[Descriptor<DescriptorPublicKey>],
    ) -> Result<(), Box<dyn Error>> {
        let mut ids: HashMap<String, usize> = HashMap::new();
        for (i, descriptor) in parsed.iter().enumerate() {
            if let Some(first) = ids.insert(id_of(descriptor)?, i) {
                return Err(format!(
                    "{} and {} are the same wallet (same descriptor) — remove one",
                    self.label(first),
                    self.label(i)
                )
                .into());
            }
        }
        let secp = Secp256k1::new();
        let mut seen: HashMap<String, usize> = HashMap::new();
        for (i, descriptor) in parsed.iter().enumerate() {
            for chain in descriptor.clone().into_single_descriptors()? {
                for index in 0..OVERLAP_CHECK_DEPTH {
                    let address = descriptor_address(&chain, &secp, index)?.to_string();
                    match seen.insert(address, i) {
                        Some(other) if other != i => {
                            return Err(format!(
                                "{} and {} share addresses (the same keys under two \
                                 descriptors) — keep only one of them",
                                self.label(other),
                                self.label(i)
                            )
                            .into());
                        }
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
impl Config {
    /// The config tests start from: these wallets, the fake Electrum onion on port 50001 behind
    /// a local Tor proxy, and every other setting at the default a fresh setup gets (no
    /// Lightning node). A test that needs a different value says so with struct update syntax:
    /// `Config { gap_limit: 5, ..Config::for_tests(wallets) }`.
    pub(crate) fn for_tests(wallets: Vec<Wallet>) -> Config {
        Config {
            wallets,
            tor_proxy: "127.0.0.1:9050".into(),
            electrum_onion: crate::testing::fake_electrum::FAKE_ONION.into(),
            electrum_port: 50001,
            gap_limit: GAP_LIMIT,
            auto_lock_minutes: AUTO_LOCK_MINUTES,
            dust_threshold_sats: DUST_THRESHOLD_SATS,
            check_next_spends: default_true(),
            lightning: None,
        }
    }
}

#[cfg(test)]
mod tests;
