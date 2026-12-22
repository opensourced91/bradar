//! Labels (D34): your own words on transactions, coins and addresses — the pure part.
//!
//! A label is a short note ("Salary — October") kept **only on this device**, in the encrypted
//! history DB (`labels` table, schema v8). This module holds what needs no database: the label
//! [`LabelType`]s of BIP329, the **sanitizer** every write goes through ([`sanitize`]), the
//! per-type **reference check** ([`normalize_ref`]), and the display rules — **inheritance**
//! ([`LabelIndex`]) and **search** ([`fold`], [`LabelIndex::tx_matches`]).
//!
//! **Inheritance is display-only, never written.** A coin shows its own label, else its
//! address's, else its transaction's ([`LabelIndex::coin_inherited`]); an Activity row shows the
//! transaction's label, else the labels of the addresses of yours that received coins in it
//! ([`LabelIndex::row`]). Nothing derived is ever stored, so removing a label never leaves a
//! stale copy behind.
//!
//! **Sanitized on the way in, escaped on the way out.** A label is user text — or text from an
//! imported file — so it is cleaned before it is stored (no control characters, no line
//! breaks, no bidi overrides that could make a label *look* like something else, at most
//! [`MAX_LABEL_CHARS`]), and the page escapes it wherever it renders.
//!
//! Files: `store` — the `labels` table (reading, writing, importing, exporting); `bip329` —
//! the BIP329 export format.

pub(crate) mod bip329;
pub(crate) mod store;

use crate::util;
use crate::wallet::transactions::OutputView;
use bitcoin::address::NetworkUnchecked;
use bitcoin::bip32::Xpub;
use bitcoin::{Address, Network, NetworkKind};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::str::FromStr;

/// The longest label, in Unicode scalar values (`char`s): BIP329's suggested maximum.
pub const MAX_LABEL_CHARS: usize = 255;

/// The longest search text the server accepts, in `char`s (a search longer than any label can't
/// match anything).
pub const MAX_QUERY_CHARS: usize = MAX_LABEL_CHARS;

/// What a label is attached to — BIP329's record types. The app shows and edits `tx`, `output`
/// (a coin) and `addr`; `input` and `xpub` records are kept from an import and written back at
/// export (round-tripped), never shown. `pubkey` and `spscan` are recognised but never kept: the
/// app can't tell whether such a key is yours.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LabelType {
    /// A transaction; ref = txid.
    Tx,
    /// An address; ref = the address.
    Addr,
    /// A public key; ref = hex.
    Pubkey,
    /// A transaction input; ref = `txid:vin` (the spending tx and the input's index).
    Input,
    /// A transaction output — a coin; ref = `txid:vout`.
    Output,
    /// An extended public key; ref = the xpub.
    Xpub,
    /// A silent-payments scan key expression (BIP392).
    Spscan,
}

impl LabelType {
    /// Every type, in BIP329 order.
    pub const ALL: [LabelType; 7] = [
        LabelType::Tx,
        LabelType::Addr,
        LabelType::Pubkey,
        LabelType::Input,
        LabelType::Output,
        LabelType::Xpub,
        LabelType::Spscan,
    ];

    /// The BIP329 `type` string.
    pub fn as_str(self) -> &'static str {
        match self {
            LabelType::Tx => "tx",
            LabelType::Addr => "addr",
            LabelType::Pubkey => "pubkey",
            LabelType::Input => "input",
            LabelType::Output => "output",
            LabelType::Xpub => "xpub",
            LabelType::Spscan => "spscan",
        }
    }

    /// Parse a BIP329 `type` string exactly (`None` = a type this app doesn't know: ignored).
    pub fn parse(text: &str) -> Option<LabelType> {
        LabelType::ALL.into_iter().find(|t| t.as_str() == text)
    }

    /// Can the page show and edit labels of this type?
    pub fn editable(self) -> bool {
        matches!(self, LabelType::Tx | LabelType::Output | LabelType::Addr)
    }
}

impl fmt::Display for LabelType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A label after [`sanitize`]: the clean text (possibly empty) and whether it was cut to
/// [`MAX_LABEL_CHARS`].
#[derive(Debug, PartialEq)]
pub struct Sanitized {
    /// The text to store. Empty means "no label".
    pub text: String,
    /// It was longer than [`MAX_LABEL_CHARS`] and was shortened.
    pub shortened: bool,
}

/// Characters that are dropped outright: the bidi embeddings, overrides and isolates and the
/// implicit direction marks behind "Trojan Source" tricks (text that *displays* in another
/// order than it is stored), plus invisible characters that only hide differences between two
/// labels (zero-width space, word joiner and invisible operators, byte-order mark, interlinear
/// annotations). Zero-width (non-)joiners stay: real scripts and emoji need them.
fn is_hidden_format(c: char) -> bool {
    matches!(c,
        '\u{202A}'..='\u{202E}' // LRE, RLE, PDF, LRO, RLO
        | '\u{2066}'..='\u{2069}' // LRI, RLI, FSI, PDI
        | '\u{200E}' | '\u{200F}' | '\u{061C}' // LRM, RLM, ALM
        | '\u{200B}' // zero-width space
        | '\u{2060}'..='\u{2064}' // word joiner, invisible operators
        | '\u{FEFF}' // byte-order mark / zero-width no-break space
        | '\u{FFF9}'..='\u{FFFB}' // interlinear annotation
    )
}

/// Line and paragraph breaks and tabs: each run of them becomes ONE space (a label is one line).
fn is_break(c: char) -> bool {
    matches!(
        c,
        '\n' | '\r' | '\t' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

/// Clean a label for storage — the one function every write path calls (the page's editors and
/// every imported record):
/// 1. each run of line breaks / tabs → one space;
/// 2. every other control character (C0, DEL, C1) and every [`is_hidden_format`] character is
///    removed;
/// 3. leading and trailing whitespace is trimmed;
/// 4. the text is cut to [`MAX_LABEL_CHARS`] Unicode scalar values (then trimmed again, so a cut
///    never leaves a trailing space).
///
/// An empty result means "no label" (a save of it removes the label).
pub fn sanitize(raw: &str) -> Sanitized {
    let mut clean = String::with_capacity(raw.len().min(4 * MAX_LABEL_CHARS));
    let mut in_break = false;
    for c in raw.chars() {
        if is_break(c) {
            if !in_break {
                clean.push(' ');
                in_break = true;
            }
            continue;
        }
        in_break = false;
        if c.is_control() || is_hidden_format(c) {
            continue;
        }
        clean.push(c);
    }
    let trimmed = clean.trim();
    let shortened = trimmed.chars().count() > MAX_LABEL_CHARS;
    let text = if shortened {
        trimmed
            .chars()
            .take(MAX_LABEL_CHARS)
            .collect::<String>()
            .trim_end()
            .to_string()
    } else {
        trimmed.to_string()
    };
    Sanitized { text, shortened }
}

/// Why a reference was refused (the text says what, for a 400).
#[derive(Debug, PartialEq)]
pub struct BadRef(pub &'static str);

impl fmt::Display for BadRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

/// `txid:index` with a canonical txid and an index of plain digits fitting a `u32`.
fn normalize_outpoint(raw: &str) -> Result<String, BadRef> {
    let bad = BadRef("expected txid:index");
    let (txid, index) = raw.split_once(':').ok_or(bad)?;
    let txid = txid.to_ascii_lowercase();
    if !util::is_txid(&txid)
        || index.is_empty()
        || index.len() > 10
        || !index.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(BadRef("expected txid:index"));
    }
    let index: u32 = index.parse().map_err(|_| BadRef("index out of range"))?;
    Ok(format!("{txid}:{index}"))
}

/// Check a reference for its type and return its **canonical** form — the key it is stored and
/// looked up under, so the same thing is never labelled twice under two spellings:
/// - `tx`: 64 hex characters, lowercased;
/// - `output` / `input`: `txid:index` (decimal, no sign, no leading `+`; leading zeros dropped);
/// - `addr`: a valid **mainnet** address, in its standard form (bech32 lowercase);
/// - `xpub`: a valid mainnet extended public key;
/// - `pubkey`: 32, 33 or 65 bytes of hex, lowercased;
/// - `spscan`: printable ASCII, at most 512 characters (never kept, see [`LabelType`]).
pub fn normalize_ref(kind: LabelType, raw: &str) -> Result<String, BadRef> {
    match kind {
        LabelType::Tx => {
            let txid = raw.to_ascii_lowercase();
            if util::is_txid(&txid) {
                Ok(txid)
            } else {
                Err(BadRef("expected a txid (64 hex characters)"))
            }
        }
        LabelType::Output | LabelType::Input => normalize_outpoint(raw),
        LabelType::Addr => {
            if raw.len() > 100 {
                return Err(BadRef("not a bitcoin address"));
            }
            let parsed: Address<NetworkUnchecked> =
                Address::from_str(raw).map_err(|_| BadRef("not a bitcoin address"))?;
            let address = parsed
                .require_network(Network::Bitcoin)
                .map_err(|_| BadRef("not a mainnet address"))?;
            Ok(address.to_string())
        }
        LabelType::Xpub => {
            if raw.len() > 120 {
                return Err(BadRef("not an extended public key"));
            }
            let xpub = Xpub::from_str(raw).map_err(|_| BadRef("not an extended public key"))?;
            if xpub.network != NetworkKind::Main {
                return Err(BadRef("not a mainnet extended public key"));
            }
            Ok(xpub.to_string())
        }
        LabelType::Pubkey => {
            let hex = raw.to_ascii_lowercase();
            if matches!(hex.len(), 64 | 66 | 130) && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                Ok(hex)
            } else {
                Err(BadRef("expected a public key in hex"))
            }
        }
        LabelType::Spscan => {
            if !raw.is_empty() && raw.len() <= 512 && raw.bytes().all(|b| b.is_ascii_graphic()) {
                Ok(raw.to_string())
            } else {
                Err(BadRef("expected a key expression"))
            }
        }
    }
}

/// `txid:vout` — the canonical `output` (and `input`) reference.
pub fn outpoint_ref(txid: &str, index: u32) -> String {
    format!("{txid}:{index}")
}

// ---------- display: inheritance ----------

/// Where a coin's shown label comes from.
#[derive(Serialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Source {
    /// The coin's own label (an `output` record).
    Coin,
    /// The label of the address that holds it.
    Address,
    /// The label of the transaction that created it.
    Transaction,
}

/// A coin's label as shown, with where it comes from (the page mutes an inherited one and
/// says "from address" / "from transaction").
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CoinLabel {
    /// The label text (already sanitized when stored; the page escapes it).
    pub text: String,
    /// Its source.
    pub from: Source,
}

/// An Activity row's title: the transaction's label, or — inherited, shown muted — the labels
/// of your addresses that received coins in it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct RowLabel {
    /// The title text.
    pub text: String,
    /// Not the transaction's own label but its receiving addresses'.
    pub inherited: bool,
}

/// Every shown label (`tx`, `addr`, `output` records with a label), in memory for one request:
/// what inheritance and search read. Keyed by canonical reference.
#[derive(Default, Debug)]
pub struct LabelIndex {
    /// txid → label.
    pub tx: HashMap<String, String>,
    /// address → label.
    pub addr: HashMap<String, String>,
    /// `txid:vout` → label.
    pub output: HashMap<String, String>,
}

impl LabelIndex {
    /// Add one stored label (types the page doesn't show are skipped).
    pub fn insert(&mut self, kind: LabelType, reference: String, label: String) {
        let map = match kind {
            LabelType::Tx => &mut self.tx,
            LabelType::Addr => &mut self.addr,
            LabelType::Output => &mut self.output,
            _ => return,
        };
        map.insert(reference, label);
    }

    /// A coin's own label, else its address's — what a transaction's detail shows next to one
    /// of your inputs or outputs (the transaction's own label is already at the top there).
    pub fn coin(&self, txid: &str, vout: u32, address: Option<&str>) -> Option<CoinLabel> {
        if let Some(text) = self.output.get(&outpoint_ref(txid, vout)) {
            return Some(CoinLabel {
                text: text.clone(),
                from: Source::Coin,
            });
        }
        address
            .and_then(|a| self.addr.get(a))
            .map(|text| CoinLabel {
                text: text.clone(),
                from: Source::Address,
            })
    }

    /// A coin's label with full inheritance — own, else address, else creating transaction —
    /// what the Coins view shows.
    pub fn coin_inherited(
        &self,
        txid: &str,
        vout: u32,
        address: Option<&str>,
    ) -> Option<CoinLabel> {
        self.coin(txid, vout, address).or_else(|| {
            self.tx.get(txid).map(|text| CoinLabel {
                text: text.clone(),
                from: Source::Transaction,
            })
        })
    }

    /// An Activity row's title: the tx's label, else the distinct labels of `receiving` (your
    /// addresses paid by this tx that are not change), in order, joined with ", " — inherited.
    /// `None` = no label: the row shows its type as today.
    pub fn row<'a>(
        &self,
        txid: &str,
        receiving: impl IntoIterator<Item = &'a str>,
    ) -> Option<RowLabel> {
        if let Some(text) = self.tx.get(txid) {
            return Some(RowLabel {
                text: text.clone(),
                inherited: false,
            });
        }
        let mut seen: Vec<&str> = Vec::new();
        for address in receiving {
            if let Some(label) = self.addr.get(address)
                && !seen.contains(&label.as_str())
            {
                seen.push(label);
            }
        }
        (!seen.is_empty()).then(|| RowLabel {
            text: seen.join(", "),
            inherited: true,
        })
    }

    /// Does a transaction match the search `folded` ([`fold`]ed)? Its own label, or the label
    /// of one of your outputs in it — the output's own or its address's. `outputs` = the tx's
    /// rows, owners tagged.
    pub fn tx_matches(&self, txid: &str, outputs: &[OutputView], folded: &str) -> bool {
        if self.tx.get(txid).is_some_and(|l| matches(l, folded)) {
            return true;
        }
        outputs.iter().filter(|o| o.owner.is_some()).any(|o| {
            self.coin(txid, o.vout, o.address.as_deref())
                .is_some_and(|l| matches(&l.text, folded))
        })
    }
}

// ---------- origin tags (D40) ----------

/// The tag that marks a coin's origin as **KYC**: bought or withdrawn where you proved who you
/// are (an exchange, a broker), so someone can tie it to your name. A `#kyc:<name>` word names
/// its source too (D67, [`origin_tags`]).
pub const KYC_TAG: &str = "#kyc";

/// The tag that marks a coin's origin as **non-KYC**: obtained without identity checks. It takes
/// no source name.
pub const NON_KYC_TAG: &str = "#nokyc";

/// The longest KYC source name in a `#kyc:<name>` tag, in characters (names are ASCII): 32
/// (D67 §1). A name is 1 to 32 ASCII letters, digits, `-` or `_` — long enough for a source's
/// name, and short enough to keep the tag a small word inside the 255-character label.
pub const MAX_SOURCE_NAME_CHARS: usize = 32;

/// Whose label's tag decided a coin's origin (D40 order: the coin's own, its address's, its
/// transaction's). Serialized `"coin"`, `"address"`, `"transaction"`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginFrom {
    /// The coin's own label.
    Coin,
    /// Its address's label.
    Address,
    /// Its creating transaction's label.
    Transaction,
}

/// Where a coin came from, as your origin tags say (D40) — or, without a tag, its wallet's
/// default origin ([`crate::wallet::config::Wallet::origin`]). Serialized `"kyc"`, `"non_kyc"`,
/// `"unknown"` (in the JSON and in the vault's config).
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    /// Tagged [`KYC_TAG`], plain or with a `#kyc:<name>` source (D67).
    Kyc,
    /// Tagged [`NON_KYC_TAG`].
    NonKyc,
    /// No tag — or both tags at once, which says nothing.
    Unknown,
}

/// What one label's origin tags say (D40, D67): the origin they decide and the valid KYC source
/// names, lower-cased and without duplicates.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct OriginTags {
    /// The origin the tags decide; `None` = neither `#kyc` nor `#nokyc`.
    pub origin: Option<Origin>,
    /// The valid names of its `#kyc:<name>` words, lower-cased, in label order, without
    /// duplicates. Empty for plain tags and invalid names.
    pub sources: Vec<String>,
}

/// Validate a `#kyc:<name>` source name (D67 §1): 1 to [`MAX_SOURCE_NAME_CHARS`] ASCII letters,
/// digits, `-` or `_`, lower-cased. `None` for anything else (an empty or over-long name,
/// another character).
pub fn source_name(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_SOURCE_NAME_CHARS
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    Some(raw.to_ascii_lowercase())
}

/// Parse one label's origin tags (D40, D67) — the one rule. A whole word equal to `#kyc` or
/// `#nokyc`, in any ASCII case, is that tag; a word that starts with `#kyc:` in any ASCII case
/// is a KYC tag whose name counts only if it is valid ([`source_name`]): `#kyc:` alone, an
/// over-long name or another character counts as plain `#kyc`. `#kycx` and `#nokyc:x` are not
/// tags. Both kinds in one label give [`Origin::Unknown`], as before.
pub fn origin_tags(label: &str) -> OriginTags {
    let mut kyc = false;
    let mut non_kyc = false;
    let mut sources: Vec<String> = Vec::new();
    for word in label.split_whitespace() {
        if word.eq_ignore_ascii_case(NON_KYC_TAG) {
            non_kyc = true;
        } else if word.eq_ignore_ascii_case(KYC_TAG) {
            kyc = true;
        } else if let Some(raw) = kyc_name_raw(word) {
            kyc = true;
            if let Some(name) = source_name(raw)
                && !sources.contains(&name)
            {
                sources.push(name);
            }
        }
    }
    let origin = match (kyc, non_kyc) {
        (true, false) => Some(Origin::Kyc),
        (false, true) => Some(Origin::NonKyc),
        (true, true) => Some(Origin::Unknown),
        (false, false) => None,
    };
    OriginTags { origin, sources }
}

/// The raw name after a word's `#kyc:` prefix (any ASCII case); `None` when the word doesn't
/// start with it.
fn kyc_name_raw(word: &str) -> Option<&str> {
    let head = word.as_bytes().get(..5)?;
    if !head.get(..4)?.eq_ignore_ascii_case(b"#kyc") || head.get(4) != Some(&b':') {
        return None;
    }
    word.get(5..)
}

/// The origin tag one label carries (D40, D67) — [`origin_tags`]'s origin: a **whole word**
/// equal to [`KYC_TAG`] or [`NON_KYC_TAG`], or starting with `#kyc:` (a named KYC tag; an
/// invalid name counts as plain `#kyc`), ignoring ASCII upper/lower case — `#KYC` counts,
/// `#kycx` and `x#kyc` don't, and `#nokyc:x` is not a tag. `None` = no tag at all; both kinds =
/// [`Origin::Unknown`] (the label contradicts itself, so it decides nothing — and stops
/// inheritance, see [`LabelIndex::tagged_origin_from`]).
pub fn origin_tag(label: &str) -> Option<Origin> {
    origin_tags(label).origin
}

/// Every valid KYC source name in the shown labels of `ix` (transactions, addresses and
/// coins), lower-cased, sorted and without duplicates — the label editor's suggestions (the
/// route also adds the wallet defaults' names, D67 §1, §6).
pub fn source_names(ix: &LabelIndex) -> Vec<String> {
    let mut names = BTreeSet::new();
    for label in ix
        .tx
        .values()
        .chain(ix.addr.values())
        .chain(ix.output.values())
    {
        names.extend(origin_tags(label).sources);
    }
    names.into_iter().collect()
}

impl LabelIndex {
    /// Just the origin of [`LabelIndex::tagged_origin_from`] (the tests' shorthand).
    #[cfg(test)]
    pub fn tagged_origin(&self, txid: &str, vout: u32, address: Option<&str>) -> Option<Origin> {
        self.tagged_origin_from(txid, vout, address)
            .map(|(origin, _)| origin)
    }

    /// The origin tags a coin's **labels** give it, inherited in the order labels are shown —
    /// the coin's own label, else its address's, else its creating transaction's — where the
    /// **first label that carries a tag** decides ([`origin_tag`]): a label without a tag
    /// doesn't hide its address's or transaction's tag. `None` = no tag anywhere. With the
    /// tags (including their valid source names): whose label decided it (D44: the label editor
    /// shows where a coin's effective origin comes from).
    pub fn tagged_origin_tags_from(
        &self,
        txid: &str,
        vout: u32,
        address: Option<&str>,
    ) -> Option<(OriginTags, OriginFrom)> {
        let own = self.output.get(&outpoint_ref(txid, vout));
        let at_address = address.and_then(|a| self.addr.get(a));
        [
            (own, OriginFrom::Coin),
            (at_address, OriginFrom::Address),
            (self.tx.get(txid), OriginFrom::Transaction),
        ]
        .into_iter()
        .find_map(|(label, from)| {
            let tags = origin_tags(label?);
            tags.origin?;
            Some((tags, from))
        })
    }

    /// The origin a coin's **labels** give it, inherited in the order labels are shown — the
    /// coin's own label, else its address's, else its creating transaction's — where the
    /// **first label that carries a tag** decides ([`origin_tag`]): a label without a tag
    /// doesn't hide its address's or transaction's tag. `None` = no tag anywhere: the wallet's
    /// default origin, if it has one, comes next ([`crate::privacy::HistoryIndex::coin_origin`]).
    /// `Some(`[`Origin::Unknown`]`, _)` = the deciding label carries both tags — it still
    /// decides. With the origin: whose label decided it (D44: the label editor shows where a
    /// coin's effective origin comes from).
    pub fn tagged_origin_from(
        &self,
        txid: &str,
        vout: u32,
        address: Option<&str>,
    ) -> Option<(Origin, OriginFrom)> {
        let (tags, from) = self.tagged_origin_tags_from(txid, vout, address)?;
        Some((tags.origin?, from))
    }
}

/// The addresses of yours a tx paid that are not change: what an Activity row inherits its
/// title from. `change` = the classifier's per-output change flags, in output order.
pub fn receiving<'a>(outputs: &'a [OutputView], change: &[bool]) -> Vec<&'a str> {
    outputs
        .iter()
        .zip(change.iter().copied().chain(std::iter::repeat(false)))
        .filter(|(o, change)| o.owner.is_some() && !change)
        .filter_map(|(o, _)| o.address.as_deref())
        .collect()
}

// ---------- search ----------

/// Case-fold for search: Unicode lowercase, so "SALAIRE" finds "salaire" and "ÉTÉ" finds "été"
/// (accents are kept: "ete" does not find "été").
pub fn fold(text: &str) -> String {
    text.to_lowercase()
}

/// Does `label` contain the already-[`fold`]ed `query`?
pub fn matches(label: &str, folded_query: &str) -> bool {
    fold(label).contains(folded_query)
}

/// Check and fold a search query from the page: trimmed; empty = no search (`Ok(None)`); longer
/// than [`MAX_QUERY_CHARS`] is refused.
pub fn parse_query(raw: Option<&str>) -> Result<Option<String>, BadRef> {
    let Some(raw) = raw else { return Ok(None) };
    let q = raw.trim();
    if q.is_empty() {
        return Ok(None);
    }
    if q.chars().count() > MAX_QUERY_CHARS {
        return Err(BadRef("search text too long"));
    }
    Ok(Some(fold(q)))
}

#[cfg(test)]
mod tests;
