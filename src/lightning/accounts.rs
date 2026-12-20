//! Watching your node's on-chain wallet (D48): what the node's `ListAccounts` call says about
//! the wallet's accounts, the key conversion, and the wallets the app proposes to add.
//!
//! ```text
//!   Settings → Wallets → "Watch the node's on-chain wallet" (a button, never the poll loop)
//!     GET /api/lightning/accounts ─► the node's accounts() ─► ListAccounts (GET /v2/wallet/accounts)
//!        ─► [`NodeAccount`]s (every value checked) ─► [`propose`] ─► a [`Proposal`] for the page
//!   the user ticks accounts ─► the normal config save (passphrase, "✓ Saved") ─► ordinary wallets
//! ```
//!
//! **Nothing is added by itself.** [`propose`] only describes: the descriptor each account would
//! become, whether it is already watched, whether the gap limit is too small for what the node
//! derived. The page saves the ticked ones through the normal, passphrase-gated config save.
//!
//! **The key conversion uses the `bitcoin` crate, no hand-written crypto.** LND writes an
//! account key with a SLIP-132-style version (`zpub…` for Native SegWit, `ypub…` for Nested
//! SegWit, `xpub…` for Taproot; `vpub`/`upub`/`tpub` on test networks). [`mainnet_xpub`] reads it
//! with `base58::decode_check` (the checksum is checked there), swaps the four version bytes for
//! `xpub`'s, and parses the 78 bytes as an [`Xpub`] — which checks the key itself. A test-network
//! key is refused: this app watches mainnet only.
//!
//! **LND's address types** (`walletrpc.AddressType`, as documented in `walletkit.proto`):
//!
//! | `address_type` | receive (external, `/0/*`) | change (internal, `/1/*`) | becomes |
//! |---|---|---|---|
//! | `WITNESS_PUBKEY_HASH` | P2WPKH | P2WPKH | `wpkh(key/<0;1>/*)` |
//! | `NESTED_WITNESS_PUBKEY_HASH` | NP2WPKH | NP2WPKH | `sh(wpkh(key/<0;1>/*))` |
//! | `HYBRID_NESTED_WITNESS_PUBKEY_HASH` | NP2WPKH | **P2WPKH** | `sh(wpkh(key/0/*))` + `wpkh(key/1/*)` |
//! | `TAPROOT_PUBKEY` | P2TR | P2TR | `tr(key/<0;1>/*)` |
//!
//! The hybrid account (LND's BIP49 default) can't be one descriptor — its two chains have
//! different script types — so it becomes two single-chain wallets, and only when the node
//! derived an address in it.

use super::history::clean_memo;
use crate::wallet::config::{ChainRole, Config, Wallet, WalletSource, wallet_id};
use crate::wallet::derivation::descriptor_address;
use bitcoin::base58;
use bitcoin::bip32::{ChildNumber, DerivationPath, Xpub};
use bitcoin::secp256k1::Secp256k1;
use miniscript::{Descriptor, DescriptorPublicKey};
use serde::Serialize;
use std::collections::HashMap;
use std::error::Error;
use std::str::FromStr;

/// Most accounts read from one answer (a node has a handful; more is not an answer to trust).
pub const MAX_ACCOUNTS: usize = 64;
/// Longest account name kept, in characters (the node's text: cleaned, then cut).
pub const MAX_NAME_CHARS: usize = 64;
/// Longest key text read (an extended key is 111 characters).
const MAX_KEY_CHARS: usize = 120;

/// `xpub`'s version bytes: what every mainnet key is converted to.
const XPUB: [u8; 4] = [0x04, 0x88, 0xb2, 0x1e];
/// Mainnet public versions: xpub, ypub, zpub, Ypub, Zpub.
const MAINNET: [[u8; 4]; 5] = [
    XPUB,
    [0x04, 0x9d, 0x7c, 0xb2],
    [0x04, 0xb2, 0x47, 0x46],
    [0x02, 0x95, 0xb4, 0x3f],
    [0x02, 0xaa, 0x7e, 0xd3],
];
/// Test-network public versions: tpub, upub, vpub, Upub, Vpub.
const TESTNET: [[u8; 4]; 5] = [
    [0x04, 0x35, 0x87, 0xcf],
    [0x04, 0x4a, 0x52, 0x62],
    [0x04, 0x5f, 0x1c, 0xf6],
    [0x02, 0x42, 0x89, 0xef],
    [0x02, 0x57, 0x54, 0x83],
];

/// The account types LND documents (`walletrpc.AddressType`), in the proto's order.
pub const ADDRESS_TYPES: [&str; 5] = [
    "UNKNOWN",
    "WITNESS_PUBKEY_HASH",
    "NESTED_WITNESS_PUBKEY_HASH",
    "HYBRID_NESTED_WITNESS_PUBKEY_HASH",
    "TAPROOT_PUBKEY",
];

/// One account of the node's wallet, as read from `ListAccounts` (strings bounded, the name
/// cleaned). The key is kept as LND wrote it; [`propose`] converts it.
#[derive(Clone, Debug, PartialEq)]
pub struct NodeAccount {
    /// The account's name (`default` for LND's own accounts).
    pub name: String,
    /// LND's `address_type`, by name (one of [`ADDRESS_TYPES`], or what a newer LND sends).
    pub address_type: String,
    /// The account key (`zpub…`, `ypub…`, `xpub…`); empty for the imported single keys.
    pub key: String,
    /// The master key's fingerprint, when the node gives one (never all zeros).
    pub fingerprint: Option<[u8; 4]>,
    /// e.g. `m/84'/0'/0'`; may be empty.
    pub path: String,
    /// Receive addresses the node derived.
    pub external: u32,
    /// Change addresses the node derived.
    pub internal: u32,
    /// The node holds no private key for it (an imported watch-only account).
    pub watch_only: bool,
}

/// A name from the node, as kept: controls and direction marks out, trimmed, at most
/// [`MAX_NAME_CHARS`] characters. The page escapes it again when it shows it.
pub fn clean_name(text: &str) -> String {
    clean_memo(text).chars().take(MAX_NAME_CHARS).collect()
}

/// Why an account key isn't used.
#[derive(Debug, PartialEq, Eq)]
pub enum KeyRefusal {
    /// A key for a test network: this app watches mainnet only.
    NotMainnet,
    /// Not an extended public key this app reads.
    Unreadable,
}

/// An account key in any SLIP-132 spelling, as a mainnet [`Xpub`] (module docs) — or why not.
pub fn mainnet_xpub(text: &str) -> Result<Xpub, KeyRefusal> {
    if text.chars().count() > MAX_KEY_CHARS {
        return Err(KeyRefusal::Unreadable);
    }
    // The checksum is checked here: a typo or a cut key is refused.
    let mut bytes = base58::decode_check(text).map_err(|_| KeyRefusal::Unreadable)?;
    // `get(..4)` instead of `[..4]`: a short answer is refused, never a panic.
    let version: [u8; 4] = bytes
        .get(..4)
        .and_then(|v| v.try_into().ok())
        .ok_or(KeyRefusal::Unreadable)?;
    if bytes.len() != 78 {
        return Err(KeyRefusal::Unreadable);
    }
    if TESTNET.contains(&version) {
        return Err(KeyRefusal::NotMainnet);
    }
    if !MAINNET.contains(&version) {
        return Err(KeyRefusal::Unreadable);
    }
    bytes[..4].copy_from_slice(&XPUB);
    Xpub::decode(&bytes).map_err(|_| KeyRefusal::Unreadable)
}

/// The key origin `[fingerprint/path]` of an account — only when the node gave a fingerprint
/// and the path matches the key (as many steps as its depth, the last one its child number).
fn origin(account: &NodeAccount, xpub: &Xpub) -> String {
    let Some(fp) = account.fingerprint else {
        return String::new();
    };
    let Ok(path) = DerivationPath::from_str(account.path.trim()) else {
        return String::new();
    };
    let steps: Vec<ChildNumber> = path.into_iter().copied().collect();
    if steps.len() != usize::from(xpub.depth) || steps.last() != Some(&xpub.child_number) {
        return String::new();
    }
    let path = steps
        .iter()
        .map(|c| match c {
            ChildNumber::Normal { index } => index.to_string(),
            ChildNumber::Hardened { index } => format!("{index}h"),
        })
        .collect::<Vec<_>>()
        .join("/");
    let fp: String = fp.iter().map(|b| format!("{b:02x}")).collect();
    format!("[{fp}/{path}]")
}

// ---------- the proposal ----------

/// What `GET /api/lightning/accounts` answers: one entry per account, the gap limit in force and
/// the smallest one that would reach everything the node derived.
#[derive(Serialize, Debug, PartialEq)]
pub struct Proposal {
    pub accounts: Vec<ProposedAccount>,
    /// The config's gap limit now.
    pub gap_limit: u32,
    /// Set when some chain needs a larger gap limit: the smallest that reaches all of them.
    pub gap_needed: Option<u32>,
}

/// One account and what the app would make of it.
#[derive(Serialize, Debug, PartialEq)]
pub struct ProposedAccount {
    /// Its name on the node (cleaned).
    pub name: String,
    /// "Native SegWit", "Nested SegWit", "Nested SegWit + Native SegWit change", "Taproot",
    /// or "Unknown".
    pub kind: String,
    /// LND's `derivation_path` (may be empty).
    pub path: String,
    /// Receive and change addresses the node derived.
    pub receive: u32,
    pub change: u32,
    pub watch_only: bool,
    /// Why nothing is proposed for it (`None` = its wallets are listed).
    pub skipped: Option<String>,
    /// The wallets it would add: one, or two for the hybrid account.
    pub wallets: Vec<ProposedWallet>,
    /// Chains whose derived addresses a walk with the current gap limit may not reach.
    pub gap: Vec<GapWarning>,
}

/// One wallet the app would add.
#[derive(Serialize, Debug, PartialEq)]
pub struct ProposedWallet {
    /// e.g. "Node · Native SegWit" (renamable afterwards).
    pub name: String,
    pub descriptor: String,
    /// Its wallet id ([`wallet_id`]).
    pub id: String,
    /// "both", "receive" or "change": the chains this wallet covers.
    pub chains: &'static str,
    /// The name of a wallet you already watch with the same key and script type: then it isn't
    /// added again.
    pub watched_by: Option<String>,
    /// Always [`WalletSource::Node`] (D49): saved with the wallet, so Receive leaves it out.
    pub source: WalletSource,
    /// [`ChainRole::Change`] for the hybrid account's change wallet (single-path, D49); `None`
    /// otherwise (a `<0;1>` wallet, or a single-path receive wallet).
    pub chain: Option<ChainRole>,
    /// Wallets you already watch for it that don't say yet that they are the node's (imported
    /// before the marker existed, or added by hand): what saving "mark as the node's wallet"
    /// sets on each. Empty when nothing is watched, or everything watched is marked.
    pub mark: Vec<Mark>,
}

/// The markers to set on a wallet you already watch (D49), through the normal config save.
#[derive(Serialize, Debug, PartialEq)]
pub struct Mark {
    /// The existing wallet's id (its descriptor stays as it is: the id doesn't change).
    pub id: String,
    /// Always [`WalletSource::Node`].
    pub source: WalletSource,
    /// [`ChainRole::Change`] when the existing wallet is a single-path wallet of the node's
    /// change chain; `None` otherwise.
    pub chain: Option<ChainRole>,
}

/// "Your node derived N receive addresses; set the gap limit to at least M."
#[derive(Serialize, Debug, PartialEq)]
pub struct GapWarning {
    /// "receive" or "change".
    pub chain: &'static str,
    /// Addresses the node derived on it.
    pub derived: u32,
    /// The smallest gap limit whose walk reaches the last of them.
    pub needed: u32,
}

/// A wallet a chain of an account becomes, before the proposal is put together.
struct Candidate {
    name: String,
    descriptor: String,
    chains: &'static str,
    /// The chain marker it is saved with (D49): `Change` only for a single-path change wallet.
    role: Option<ChainRole>,
    /// `(chain word, derived count)` for each of its chains, in the descriptor's chain order.
    derived: Vec<(&'static str, u32)>,
}

/// The wallets an account becomes (module docs), or why none.
fn candidates(account: &NodeAccount) -> Result<Vec<Candidate>, String> {
    if account.key.is_empty() {
        return Err("Single imported keys, not an account: nothing to watch from here.".into());
    }
    let xpub = mainnet_xpub(&account.key).map_err(|e| match e {
        KeyRefusal::NotMainnet => {
            "Its key is for a test network; this app watches mainnet only.".to_string()
        }
        KeyRefusal::Unreadable => "Its key couldn't be read.".to_string(),
    })?;
    let key = format!("{}{xpub}", origin(account, &xpub));
    let label = |kind: &str| match account.name.as_str() {
        "default" | "" => format!("Node · {kind}"),
        name => format!("Node · {name} · {kind}"),
    };
    let both = |kind: &str, descriptor: String| {
        vec![Candidate {
            name: label(kind),
            descriptor,
            chains: "both",
            role: None,
            derived: vec![("receive", account.external), ("change", account.internal)],
        }]
    };
    Ok(match account.address_type.as_str() {
        "WITNESS_PUBKEY_HASH" => both("Native SegWit", format!("wpkh({key}/<0;1>/*)")),
        "NESTED_WITNESS_PUBKEY_HASH" => both("Nested SegWit", format!("sh(wpkh({key}/<0;1>/*))")),
        "TAPROOT_PUBKEY" => both("Taproot", format!("tr({key}/<0;1>/*)")),
        "HYBRID_NESTED_WITNESS_PUBKEY_HASH" => {
            if account.external == 0 && account.internal == 0 {
                return Err("Your node hasn't used an address of this account.".into());
            }
            vec![
                Candidate {
                    name: label("Nested SegWit · receive"),
                    descriptor: format!("sh(wpkh({key}/0/*))"),
                    chains: "receive",
                    role: None,
                    derived: vec![("receive", account.external)],
                },
                Candidate {
                    name: label("Native SegWit · change"),
                    descriptor: format!("wpkh({key}/1/*)"),
                    chains: "change",
                    role: Some(ChainRole::Change),
                    derived: vec![("change", account.internal)],
                },
            ]
        }
        _ => return Err("Its address type isn't one this app watches.".into()),
    })
}

/// What an account type is called on the page.
fn kind_word(address_type: &str) -> &'static str {
    match address_type {
        "WITNESS_PUBKEY_HASH" => "Native SegWit",
        "NESTED_WITNESS_PUBKEY_HASH" => "Nested SegWit",
        "HYBRID_NESTED_WITNESS_PUBKEY_HASH" => "Nested SegWit + Native SegWit change",
        "TAPROOT_PUBKEY" => "Taproot",
        _ => "Unknown",
    }
}

/// "The highest used index the store knows on this wallet's chain": `(wallet id, chain)` →
/// `Some(index)`, `None` when none is known.
pub type LastUsed<'f> = &'f dyn Fn(&str, u32) -> Result<Option<u32>, Box<dyn Error>>;

/// An existing wallet's chain, found by its first address.
struct Watched<'c> {
    /// The wallet itself: its name, and its markers (D49) to compare with what it should say.
    wallet: &'c Wallet,
    id: String,
    /// The chain's number as the store records it ([`Wallet::chains`]).
    chain: u32,
    /// The wallet has one chain only (a chain marker can be set on it).
    single: bool,
}

/// What an existing wallet that covers the node's `word` chain ("receive" / "change") should
/// be marked with, if it isn't already (D49).
fn mark_for(w: &Watched<'_>, word: &str) -> Option<Mark> {
    let chain = (w.single && word == "change").then_some(ChainRole::Change);
    let has = w.wallet.chain.filter(|c| *c == ChainRole::Change);
    (!w.wallet.is_node() || has != chain).then(|| Mark {
        id: w.id.clone(),
        source: WalletSource::Node,
        chain,
    })
}

/// The proposal for `accounts` against the config in force (module docs). `last_used(id,
/// chain)` = the highest used index the store knows on that wallet's chain, if any — it moves
/// the gap walk's reach.
///
/// **Already watched** = an existing wallet derives the same first address on a chain: the same
/// key and script type, whatever origin either descriptor carries (an origin changes the
/// checksum, not the addresses). Such a wallet that doesn't say it is the node's — or a
/// single-path one of the node's change chain not marked as change — gets a [`Mark`] (D49).
///
/// **The gap warning.** A walk with gap limit `G` finds every used address up to `L + G`, where
/// `L` is the last used index it knows (none: the walk reaches index `G − 1`). If the node
/// derived `N` addresses on a chain, the last of them is index `N − 1`: reaching it needs
/// `G ≥ N − (L + 1)`. A larger number than the config's is a warning.
pub fn propose(
    accounts: &[NodeAccount],
    config: &Config,
    last_used: LastUsed<'_>,
) -> Result<Proposal, Box<dyn Error>> {
    let secp = Secp256k1::new();
    // Every chain of every wallet you watch, by its first address.
    let mut watched: HashMap<String, Watched<'_>> = HashMap::new();
    for wallet in &config.wallets {
        let id = wallet.id()?;
        let chains = wallet.chains()?;
        let single = chains.len() == 1;
        for (chain, descriptor) in &chains {
            let first = descriptor_address(descriptor, &secp, 0)?.to_string();
            watched.insert(
                first,
                Watched {
                    wallet,
                    id: id.clone(),
                    chain: *chain,
                    single,
                },
            );
        }
    }
    let mut out = Vec::with_capacity(accounts.len());
    for account in accounts {
        let mut proposed = ProposedAccount {
            name: account.name.clone(),
            kind: kind_word(&account.address_type).into(),
            path: account.path.clone(),
            receive: account.external,
            change: account.internal,
            watch_only: account.watch_only,
            skipped: None,
            wallets: Vec::new(),
            gap: Vec::new(),
        };
        match candidates(account) {
            Err(why) => proposed.skipped = Some(why),
            Ok(list) => {
                for c in list {
                    let parsed = Descriptor::<DescriptorPublicKey>::from_str(&c.descriptor)?;
                    let mut watched_by = None;
                    let mut mark: Vec<Mark> = Vec::new();
                    for ((word, derived), single) in
                        c.derived.iter().zip(parsed.into_single_descriptors()?)
                    {
                        let first = descriptor_address(&single, &secp, 0)?.to_string();
                        let known = match watched.get(&first) {
                            Some(w) => {
                                watched_by = Some(w.wallet.name.clone());
                                if let Some(m) = mark_for(w, word)
                                    && !mark.iter().any(|x| x.id == m.id)
                                {
                                    mark.push(m);
                                }
                                last_used(&w.id, w.chain)?
                            }
                            None => None,
                        };
                        let reach_from = known.map_or(0, |l| l.saturating_add(1));
                        let needed = derived.saturating_sub(reach_from);
                        if needed > config.gap_limit {
                            proposed.gap.push(GapWarning {
                                chain: word,
                                derived: *derived,
                                needed,
                            });
                        }
                    }
                    proposed.wallets.push(ProposedWallet {
                        id: wallet_id(&c.descriptor)?,
                        name: c.name,
                        descriptor: c.descriptor,
                        chains: c.chains,
                        watched_by,
                        source: WalletSource::Node,
                        chain: c.role,
                        mark,
                    });
                }
            }
        }
        out.push(proposed);
    }
    let gap_needed = out
        .iter()
        .flat_map(|a| a.gap.iter().map(|g| g.needed))
        .max();
    Ok(Proposal {
        accounts: out,
        gap_limit: config.gap_limit,
        gap_needed,
    })
}

#[cfg(test)]
pub mod tests;
