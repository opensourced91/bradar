//! Reading the permissions a Core Lightning rune grants (D62) — before it is ever stored or sent.
//!
//! A rune is a bearer token: whoever holds it may call every RPC it allows. This app reads seven
//! things from a Core Lightning node (D62 §3), so it accepts only a rune whose method restriction
//! allows **at most** those seven reads ([`METHODS`]). Anything broader is refused with the reason
//! and the command that creates the right one ([`CREATE_COMMAND`]): the `readonly` shortcut (it
//! allows almost every `list*` / `get*` method and `summary`), an unrestricted rune, or a
//! restriction with a prefix, contains or not-equal rule instead of an exact method list. A
//! **subset** is accepted (the missing features say so) as long as it allows `getinfo`, which says
//! whether the node is reachable and in sync.
//!
//! **No cryptography here.** Only the node holds the secret that authenticates a rune and can check
//! blacklist state and evaluate the restrictions at call time. We only *read* the permissions the
//! rune declares. That is enough for what this check is for: refusing a credential that is more
//! powerful than the app needs, so it never sits in the vault. (A forged declaration gains
//! nothing: the node checks the rune.)
//!
//! **The format.** A rune is URL-safe base64 of 32 binary bytes of authentication hash followed by
//! the restriction string (the encoding in CLN's `ccan/rune/coding.c`):
//!
//! ```text
//! restrictions = restriction ("&" restriction)*
//! restriction  = alternative ("|" alternative)*
//! alternative  = fieldname condition value
//! fieldname    = chars, up to the first ASCII punctuation other than '_', '-', '.'
//! condition    = one of ! = / ^ $ ~ < > { } #
//! value        = chars, "\" escapes the next char, up to "|", "&" or the end
//! ```
//!
//! A restriction's alternatives are ORed; the restrictions are ANDed. The first restriction may be
//! the unique id `=<n>`: an **empty field name**, the only alternative of that restriction, and
//! the condition `=` — credential metadata that lets the user blacklist the rune, not a method
//! permission. At least one later restriction must have **every** alternative an exact
//! `method=<one of the seven>` condition. Other syntactically valid restrictions (an expiry, a
//! rate, a peer lock, a not-equal or prefix method rule) may remain: being ANDed, they can only
//! narrow permission.
//!
//! **Untrusted input, so:** the encoded text is at most [`MAX_RUNE_BASE64`] characters and its
//! decoded bytes at most [`MAX_RUNE_BYTES`], every length is checked against what is left (no
//! slicing that can panic), and the parser iterates over the text once. No refusal message echoes
//! the rune.

use super::kind::{Allowed, Call, NodeKind};
use crate::wallet::config::LightningConfig;
use base64::Engine;
use base64::alphabet;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use std::fmt;
use zeroize::Zeroizing;

/// Largest rune accepted, in base64 characters. The seven-method rune `createrune` makes is 236
/// characters; 4 KiB leaves room for added expiry, rate or peer restrictions while refusing absurd
/// input before decoding (CLN itself refuses runes over 64 KiB).
pub const MAX_RUNE_BASE64: usize = 4_096;

/// Largest rune accepted, decoded: 32 bytes of authentication hash plus the restriction text.
/// 3,072 bytes is what [`MAX_RUNE_BASE64`] characters can decode to.
pub const MAX_RUNE_BYTES: usize = 3_072;

/// Size of the authentication-hash prefix every rune starts with.
const HASH_BYTES: usize = 32;

/// `getinfo` — the node's alias, pubkey, version, block height and sync state.
pub const GETINFO: &str = "getinfo";
/// `listpeerchannels` — open and pending channels, their balances and HTLCs.
pub const LISTPEERCHANNELS: &str = "listpeerchannels";
/// `listclosedchannels` — channels closed in the past.
pub const LISTCLOSEDCHANNELS: &str = "listclosedchannels";
/// `listchainmoves` — a channel's close transaction and sweeps (D62 §6).
pub const LISTCHAINMOVES: &str = "listchainmoves";
/// `listsendpays` — the payments you sent.
pub const LISTSENDPAYS: &str = "listsendpays";
/// `listinvoices` — the invoices you made, and what was paid to them.
pub const LISTINVOICES: &str = "listinvoices";
/// `decode` — an invoice's creation time and route hints, in memory only.
pub const DECODE: &str = "decode";

/// The seven reads this app makes, in the order the create command lists them. A rune's method
/// allowlist may name these and nothing else.
pub const METHODS: [&str; 7] = [
    GETINFO,
    LISTPEERCHANNELS,
    LISTCLOSEDCHANNELS,
    LISTCHAINMOVES,
    LISTSENDPAYS,
    LISTINVOICES,
    DECODE,
];

/// The command that creates **exactly** the rune this app wants — the same one D62 §2 records.
pub const CREATE_COMMAND: &str = r#"lightning-cli createrune restrictions='[["method=getinfo","method=listpeerchannels","method=listclosedchannels","method=listchainmoves","method=listsendpays","method=listinvoices","method=decode"]]'"#;

/// Why a rune is refused. Its `Display` is the text the user reads, ending with what to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Larger than [`MAX_RUNE_BASE64`] characters or [`MAX_RUNE_BYTES`] decoded bytes.
    TooLarge,
    /// Not a rune this app can read (the detail says where it stopped).
    Malformed(String),
    /// It has no unique id (`=<n>` as the first restriction), so it can't be blacklisted.
    NoUniqueId,
    /// Its unique id isn't a decimal number.
    BadUniqueId,
    /// It has no restriction whose every alternative is an exact `method=<one of the seven>`
    /// condition: an unrestricted rune, the `readonly` shortcut, or a prefix, contains or
    /// not-equal rule.
    NotRestricted,
    /// It allows none of the seven reads or not `getinfo`.
    NoGetInfo,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::TooLarge => write!(
                f,
                "This rune is larger than {MAX_RUNE_BASE64} characters — not one this app accepts."
            )?,
            Refusal::Malformed(detail) => write!(
                f,
                "This isn't a Core Lightning rune this app can read ({detail}). Use the string \
                 `lightning-cli createrune` prints."
            )?,
            Refusal::NoUniqueId => f.write_str(
                "This rune has no unique id (its first restriction must be `=<n>`), so it can't \
                 be blacklisted on your node.",
            )?,
            Refusal::BadUniqueId => f.write_str(
                "This rune's unique id isn't a number, so it can't be blacklisted on your node.",
            )?,
            Refusal::NotRestricted => f.write_str(
                "This rune doesn't limit its methods to a list of the seven reads this app makes, \
                 so it is refused: a rune is a key to your node, and the app keeps only one that \
                 can call the reads it shows and nothing else. An unrestricted rune, the \
                 `readonly` shortcut, a prefix/contains/not-equal method rule and a mixed \
                 alternative all allow more than that.",
            )?,
            Refusal::NoGetInfo => f.write_str(
                "This rune doesn't allow getinfo, which the app needs to tell whether your node \
                 is reachable and in sync.",
            )?,
        }
        write!(f, " Create one for exactly these methods: {CREATE_COMMAND}")
    }
}

impl std::error::Error for Refusal {}

/// Is `restr` a method allowlist: not empty, and every alternative an exact
/// `method=<one of [`METHODS`]>` condition?
fn is_method_allowlist(restr: &Restr) -> bool {
    !restr.0.is_empty()
        && restr.0.iter().all(|alt| {
            alt.field == "method" && alt.cond == '=' && METHODS.contains(&alt.value.as_str())
        })
}

/// Check a rune (URL-safe base64 text): decode it, read its restrictions and accept it only if it
/// has the numeric unique id, at least one method allowlist restriction over [`METHODS`], and
/// allows `getinfo`. Other syntactically valid restrictions are accepted: those on `method` are
/// evaluated against the seven reads and can only narrow them, and those on other fields (an
/// expiry, a rate limit, a peer lock) are not interpreted and, being ANDed, only narrow what the
/// rune can call.
pub fn check(encoded: &str) -> Result<Allowed, Refusal> {
    let granted = granted_methods(encoded)?;
    let allows = |m: &str| granted.contains(&m);
    if !allows(GETINFO) {
        return Err(Refusal::NoGetInfo);
    }
    let mut bits = 0u8;
    let mut grant = |call: Call, yes: bool| {
        if yes {
            bits |= call.bit();
        }
    };
    grant(Call::Info, allows(GETINFO));
    let peer = allows(LISTPEERCHANNELS);
    grant(Call::Channels, peer);
    grant(Call::PendingChannels, peer);
    grant(Call::Balance, peer);
    grant(
        Call::ClosedChannels,
        allows(LISTCLOSEDCHANNELS) && allows(LISTCHAINMOVES),
    );
    grant(Call::Payments, allows(LISTSENDPAYS));
    grant(Call::Invoices, allows(LISTINVOICES) && allows(DECODE));
    // The node's on-chain wallet has no Core Lightning equivalent (D62 §7).
    grant(Call::Accounts, false);
    Ok(Allowed::new(NodeKind::Cln, bits))
}

/// Whether this rune allows `listchainmoves`. The closing channels' transaction and locked-money
/// facts need it; without it the client skips the call and leaves those facts unknown, never
/// sending a request the node would refuse.
pub fn allows_chain_moves(encoded: &str) -> bool {
    granted_methods(encoded).is_ok_and(|granted| granted.contains(&LISTCHAINMOVES))
}

/// The methods of [`METHODS`] a rune with a method allowlist can call: its restriction text is
/// parsed and checked as [`check`] does, with all restrictions ANDed against the seven reads.
fn granted_methods(encoded: &str) -> Result<Vec<&'static str>, Refusal> {
    if encoded.len() > MAX_RUNE_BASE64 {
        return Err(Refusal::TooLarge);
    }
    let bytes = Zeroizing::new(
        URL_SAFE_ANY_PADDING
            .decode(encoded)
            .map_err(|_| malformed("not URL-safe base64"))?,
    );
    if bytes.len() > MAX_RUNE_BYTES {
        return Err(Refusal::TooLarge);
    }
    let Some((_, rest)) = bytes.split_at_checked(HASH_BYTES) else {
        return Err(malformed("shorter than the 32-byte hash"));
    };
    let text = std::str::from_utf8(rest).map_err(|_| malformed("not text"))?;
    if text.contains('\0') {
        return Err(malformed("not text"));
    }
    let restrs = parse_restrs(text)?;
    unique_id(&restrs)?;
    let methods = restrs.get(1..).unwrap_or(&[]);
    if !methods.iter().any(is_method_allowlist) {
        return Err(Refusal::NotRestricted);
    }
    Ok(METHODS
        .into_iter()
        .filter(|m| {
            methods
                .iter()
                .all(|r| r.0.iter().any(|alt| alt_permits(alt, m)))
        })
        .collect())
}

/// Check and normalize the rune stored in `ln` (D62 §2): a Core Lightning node has exactly one
/// credential — its rune, not a macaroon — trimmed and checked by [`check`]. The refusal text is
/// the user's error.
pub fn normalize_credential(ln: &mut LightningConfig) -> Result<(), String> {
    if !ln.macaroon.trim().is_empty() {
        return Err(
            "a Core Lightning node uses a rune, not a macaroon — remove the macaroon or choose LND"
                .into(),
        );
    }
    if !ln.macaroon.is_empty() {
        ln.macaroon = Zeroizing::new(String::new()); // an empty macaroon is no credential
    }
    let trimmed = ln.rune.as_ref().map(|r| r.trim()).unwrap_or("");
    if trimmed.is_empty() {
        return Err(missing_credential_message().into());
    }
    check(trimmed).map_err(|r| r.to_string())?;
    ln.rune = Some(Zeroizing::new(trimmed.to_string()));
    Ok(())
}

/// What the stored rune allows (`None` if it doesn't decode or pass the permission check).
pub fn allowed(ln: &LightningConfig) -> Option<Allowed> {
    let rune = ln.rune.as_ref()?;
    check(rune.trim()).ok()
}

/// The call's name in Core Lightning's own protocol (two methods back closed channels, and two
/// back invoices, per D62 §3).
pub fn call_name(call: Call) -> &'static str {
    match call {
        Call::Info => GETINFO,
        Call::Channels | Call::PendingChannels | Call::Balance => LISTPEERCHANNELS,
        Call::ClosedChannels => "listclosedchannels + listchainmoves",
        Call::Payments => LISTSENDPAYS,
        Call::Invoices => "listinvoices + decode",
        Call::Accounts => "unavailable on Core Lightning",
    }
}

/// The short phrase an error uses for `call`.
pub fn call_label(call: Call) -> &'static str {
    call_name(call)
}

/// What Core Lightning calls its credential in messages.
pub fn credential_noun() -> &'static str {
    "rune"
}

/// What to do when the node refuses the rune: create a new one.
pub fn renew_hint() -> String {
    format!("Create a new one: {CREATE_COMMAND}")
}

/// The error when a Core Lightning node is added without its rune.
pub fn missing_credential_message() -> &'static str {
    "add the rune created by `lightning-cli createrune`"
}

/// Test support: a rune with a made-up 32-byte hash and these restrictions, base64-encoded.
#[cfg(test)]
pub(crate) fn encode_test_rune(restrictions: &str) -> String {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    let mut bytes = vec![0u8; HASH_BYTES];
    bytes.extend_from_slice(restrictions.as_bytes());
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Test support: the rune the create command makes, with a made-up hash and unique id `0`.
#[cfg(test)]
pub(crate) fn seven_method_rune() -> String {
    let list: Vec<String> = METHODS.iter().map(|m| format!("method={m}")).collect();
    encode_test_rune(&format!("=0&{}", list.join("|")))
}

// ---------- the restriction parser: mirrors CLN's ccan/rune/coding.c ----------

/// The URL-safe base64 alphabet, accepting the text with or without `=` padding (CLN's decoder
/// strips trailing padding and refuses `+`, `/` and anything else outside the alphabet).
const URL_SAFE_ANY_PADDING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// The characters CLN accepts as a condition (`rune_condition_is_valid`).
const CONDITIONS: [char; 11] = ['!', '=', '/', '^', '$', '~', '<', '>', '{', '}', '#'];

fn malformed(what: &str) -> Refusal {
    Refusal::Malformed(what.to_string())
}

/// One `fieldname condition value` alternative.
#[derive(Debug, PartialEq, Eq)]
struct Altern {
    field: String,
    cond: char,
    value: String,
}

/// One restriction: its alternatives are ORed.
#[derive(Debug, PartialEq, Eq)]
struct Restr(Vec<Altern>);

/// A byte cursor over the restriction text; every read stays inside it.
struct Parser<'a> {
    text: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn is_empty(&self) -> bool {
        self.pos >= self.text.len()
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.pos..)?.chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += c.len_utf8();
        Some(c)
    }
}

/// A field name runs to the first ASCII punctuation other than `_`, `-` and `.` (CLN's
/// `rune_altern_fieldname_len`).
fn is_field_char(c: char) -> bool {
    !c.is_ascii_punctuation() || matches!(c, '_' | '-' | '.')
}

/// Parse the restriction string exactly as CLN's `from_string` does: `&` separates restrictions,
/// `|` alternatives, `\` escapes the next character in a value, and a `&` at the very end is
/// consumed harmlessly. Empty alternatives, a missing condition or an unknown condition fail.
fn parse_restrs(text: &str) -> Result<Vec<Restr>, Refusal> {
    let mut p = Parser { text, pos: 0 };
    let mut restrs = Vec::new();
    while !p.is_empty() {
        let mut alts = Vec::new();
        loop {
            let start = p.pos;
            while p.peek().is_some_and(is_field_char) {
                p.bump();
            }
            let field = p.text.get(start..p.pos).unwrap_or("").to_string();
            let Some(cond) = p.bump() else {
                return Err(malformed("a restriction without a condition"));
            };
            if !CONDITIONS.contains(&cond) {
                return Err(malformed("an unknown condition"));
            }
            let mut value = String::new();
            let mut more = false;
            while let Some(c) = p.peek() {
                match c {
                    '\\' => {
                        p.bump();
                        let Some(escaped) = p.bump() else {
                            return Err(malformed("a value ends in a backslash"));
                        };
                        value.push(escaped);
                    }
                    '|' => {
                        p.bump();
                        more = true;
                        break;
                    }
                    '&' => {
                        p.bump();
                        break;
                    }
                    _ => {
                        p.bump();
                        value.push(c);
                    }
                }
            }
            alts.push(Altern { field, cond, value });
            if !more {
                break;
            }
        }
        restrs.push(Restr(alts));
    }
    Ok(restrs)
}

/// Find and check the unique id the way CLN's `rune_add_restr` and `param_rune` do: an empty field
/// name is only ever the unique id, it must be the sole alternative of the first restriction, its
/// condition must be `=`, and its value (before any `-version`) a decimal number within CLN's
/// signed 64-bit range.
fn unique_id(restrs: &[Restr]) -> Result<(), Refusal> {
    for (i, restr) in restrs.iter().enumerate() {
        for alt in &restr.0 {
            if alt.field.is_empty() && (i != 0 || restr.0.len() != 1 || alt.cond != '=') {
                return Err(malformed(
                    "the unique id must be the only `=<n>` first restriction",
                ));
            }
        }
    }
    let Some(first) = restrs.first() else {
        return Err(Refusal::NoUniqueId);
    };
    let Some(uid) = first.0.first().filter(|a| a.field.is_empty()) else {
        return Err(Refusal::NoUniqueId);
    };
    let number = uid.value.split('-').next().unwrap_or("");
    let valid = !number.is_empty()
        && number.bytes().all(|b| b.is_ascii_digit())
        && number.parse::<u64>().is_ok_and(|n| n <= i64::MAX as u64);
    if !valid {
        return Err(Refusal::BadUniqueId);
    }
    Ok(())
}

/// Could `alt` pass when the method being called is `method`? Alternatives on other fields (time,
/// rate, id, a parameter) are unknown at validation time, so they may pass; a comment always
/// passes. Only a condition on `method` itself can prove the alternative false, using CLN's
/// comparison rules for a string field (`<` and `>` fail on a non-integer field; `!` fails because
/// `method` is present).
fn alt_permits(alt: &Altern, method: &str) -> bool {
    if alt.cond == '#' {
        return true;
    }
    if alt.field != "method" {
        return true;
    }
    match alt.cond {
        '=' => alt.value == method,
        '/' => alt.value != method,
        '^' => method.starts_with(&alt.value),
        '$' => method.ends_with(&alt.value),
        '~' => method.contains(&alt.value),
        '{' => method < alt.value.as_str(),
        '}' => method > alt.value.as_str(),
        '<' | '>' | '!' => false,
        _ => false,
    }
}

#[cfg(test)]
mod tests;
