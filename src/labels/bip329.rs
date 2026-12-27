//! BIP329 — the wallet-label export format (D34): JSON Lines, UTF-8, one record per line,
//! `{"type": …, "ref": …, "label": …}` plus optional fields. What Sparrow, Nunchuk and other
//! wallets read and write.
//!
//! **Parsing is strict and bounded** ([`parse`]): at most [`MAX_IMPORT_LINES`] lines (the HTTP
//! layer caps the bytes at [`MAX_IMPORT_BYTES`]), valid UTF-8, every non-blank line a JSON
//! object whose `type` and `ref` are strings and whose `label`/`origin` are strings and
//! `spendable` a boolean when present — anything else rejects the whole file, with the line
//! number. Fields other than those five are skipped without building their values, so an
//! unknown field cannot expand a crafted line in memory. Records of a type this app doesn't
//! know, or whose `ref` isn't valid for its type,
//! are **ignored and counted**, as BIP329 asks. Every label goes through
//! [`labels::sanitize`]; cut ones are counted. Lines for the same `(type, ref)` merge field by
//! field in file order: a later value replaces an earlier one, and an omitted or empty field
//! leaves it unchanged (BIP329: importing must not alter omitted `label` or `spendable`).
//!
//! **Writing** ([`to_line`]) serializes with `serde_json`, so every string is escaped by the
//! JSON encoder — nothing is concatenated by hand. The `origin` written for a wallet is its
//! *abbreviated descriptor* ([`abbreviated_origin`]): the script type and key origins, no keys.

use crate::labels::{self, LabelType};
use bitcoin::bip32::DerivationPath;
use miniscript::{Descriptor, DescriptorPublicKey};
use serde::Serialize;
use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use std::collections::HashMap;
use std::fmt;

/// Largest import the server reads, in bytes (plain or `.age`). The whole file is read into
/// memory before it can be checked. In a release build a 310,000-label wallet export (64,070,000
/// bytes) previewed in 2.26 s plain (+118 MiB RSS) and 2.68 s encrypted as a 64,085,814-byte
/// `.age` file (+178 MiB RSS), with a 0.78 s confirm; 64 MiB (67,108,864 bytes) leaves about 5%
/// room over that measured file. The cap stays because the whole file is held in memory, and
/// unknown fields are skipped without being built, so a crafted line does not multiply it.
pub const MAX_IMPORT_BYTES: usize = 64 * 1024 * 1024;

/// Most lines an import may have (blank ones included). The same 310,000-label export is
/// 310,001 lines as parsed (the trailing newline leaves an empty last line); 500,000 lines
/// leaves about 1.6× room over it and bounds parsing the whole file in memory.
pub const MAX_IMPORT_LINES: usize = 500_000;

/// Longest `origin` kept, in bytes: an abbreviated descriptor is short; anything longer is
/// dropped (the label itself is still imported).
const MAX_ORIGIN_LEN: usize = 512;

/// The first line of every age file: how an encrypted import is told from a plain one.
pub const AGE_HEADER: &[u8] = b"age-encryption.org/v1\n";

/// Is `bytes` an age file (by its header)?
pub fn is_age(bytes: &[u8]) -> bool {
    bytes.starts_with(AGE_HEADER)
}

/// One record read from a file: its type, canonical reference and the optional fields we keep.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    /// The record type.
    pub kind: LabelType,
    /// The canonical reference ([`labels::normalize_ref`]).
    pub reference: String,
    /// The sanitized label; `None` = the record has no (non-empty) label: an existing label is
    /// left unchanged.
    pub label: Option<String>,
    /// The `origin` as given (printable ASCII only, else dropped); `None` leaves an existing
    /// origin unchanged.
    pub origin: Option<String>,
    /// `spendable` — kept for `output` records only (BIP329: it only applies to outputs);
    /// `None` leaves an existing value unchanged.
    pub spendable: Option<bool>,
}

/// What [`parse`] found.
#[derive(Debug, Default, PartialEq)]
pub struct Parsed {
    /// The valid records of known types, one per (type, ref), in file order of their first
    /// appearance. Lines for the same item merge field by field: a later label, origin or
    /// spendable replaces the earlier value, while an omitted or empty field leaves it.
    pub records: Vec<Record>,
    /// Records of an unknown type, or with a reference that isn't valid for their type.
    pub ignored: usize,
    /// Labels cut to [`labels::MAX_LABEL_CHARS`].
    pub shortened: usize,
}

/// The file isn't BIP329 JSON Lines; the text says where and why.
#[derive(Debug, PartialEq)]
pub struct ParseError(pub String);

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

/// One of the string-or-null fields (`type`, `ref`, `label`, `origin`): a string, null, or
/// some other JSON value that was skipped without being built (`Bad`).
enum StrField {
    Null,
    Text(String),
    Bad,
}

impl<'de> Deserialize<'de> for StrField {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = StrField;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string or null")
            }
            fn visit_unit<E>(self) -> Result<StrField, E> {
                Ok(StrField::Null)
            }
            fn visit_none<E>(self) -> Result<StrField, E> {
                Ok(StrField::Null)
            }
            fn visit_str<E>(self, v: &str) -> Result<StrField, E> {
                Ok(StrField::Text(v.to_string()))
            }
            fn visit_string<E>(self, v: String) -> Result<StrField, E> {
                Ok(StrField::Text(v))
            }
            fn visit_bool<E>(self, _: bool) -> Result<StrField, E> {
                Ok(StrField::Bad)
            }
            fn visit_i64<E>(self, _: i64) -> Result<StrField, E> {
                Ok(StrField::Bad)
            }
            fn visit_u64<E>(self, _: u64) -> Result<StrField, E> {
                Ok(StrField::Bad)
            }
            fn visit_f64<E>(self, _: f64) -> Result<StrField, E> {
                Ok(StrField::Bad)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<StrField, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(StrField::Bad)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<StrField, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(StrField::Bad)
            }
        }
        d.deserialize_any(V)
    }
}

/// The `spendable` field: a boolean, null, or another JSON value that was skipped (`Bad`).
enum BoolField {
    Null,
    Bool(bool),
    Bad,
}

impl<'de> Deserialize<'de> for BoolField {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = BoolField;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a boolean or null")
            }
            fn visit_unit<E>(self) -> Result<BoolField, E> {
                Ok(BoolField::Null)
            }
            fn visit_none<E>(self) -> Result<BoolField, E> {
                Ok(BoolField::Null)
            }
            fn visit_bool<E>(self, b: bool) -> Result<BoolField, E> {
                Ok(BoolField::Bool(b))
            }
            fn visit_str<E>(self, _: &str) -> Result<BoolField, E> {
                Ok(BoolField::Bad)
            }
            fn visit_string<E>(self, _: String) -> Result<BoolField, E> {
                Ok(BoolField::Bad)
            }
            fn visit_i64<E>(self, _: i64) -> Result<BoolField, E> {
                Ok(BoolField::Bad)
            }
            fn visit_u64<E>(self, _: u64) -> Result<BoolField, E> {
                Ok(BoolField::Bad)
            }
            fn visit_f64<E>(self, _: f64) -> Result<BoolField, E> {
                Ok(BoolField::Bad)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<BoolField, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(BoolField::Bad)
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<BoolField, A::Error> {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                Ok(BoolField::Bad)
            }
        }
        d.deserialize_any(V)
    }
}

/// One parsed BIP329 line: the five fields we keep, plus whether it was a JSON object. Other
/// fields are read as [`IgnoredAny`] and never built in memory.
struct LineFields {
    object: bool,
    kind: StrField,
    reference: StrField,
    label: StrField,
    origin: StrField,
    spendable: BoolField,
}

impl Default for LineFields {
    fn default() -> Self {
        LineFields {
            object: false,
            kind: StrField::Null,
            reference: StrField::Null,
            label: StrField::Null,
            origin: StrField::Null,
            spendable: BoolField::Null,
        }
    }
}

impl<'de> Deserialize<'de> for LineFields {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = LineFields;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<LineFields, A::Error> {
                let mut line = LineFields {
                    object: true,
                    ..LineFields::default()
                };
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "type" => line.kind = map.next_value()?,
                        "ref" => line.reference = map.next_value()?,
                        "label" => line.label = map.next_value()?,
                        "origin" => line.origin = map.next_value()?,
                        "spendable" => line.spendable = map.next_value()?,
                        _ => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(line)
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<LineFields, A::Error> {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                Ok(LineFields::default())
            }
            fn visit_unit<E>(self) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_none<E>(self) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_bool<E>(self, _: bool) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_i64<E>(self, _: i64) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_u64<E>(self, _: u64) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_f64<E>(self, _: f64) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_str<E>(self, _: &str) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
            fn visit_string<E>(self, _: String) -> Result<LineFields, E> {
                Ok(LineFields::default())
            }
        }
        d.deserialize_any(V)
    }
}

/// One string-or-null field validated: `None` for null, the string as given, or the error text.
fn string_field(field: StrField, key: &str) -> Result<Option<String>, String> {
    match field {
        StrField::Null => Ok(None),
        StrField::Text(text) => Ok(Some(text)),
        StrField::Bad => Err(format!("\"{key}\" must be a string")),
    }
}

/// Parse a BIP329 file (rules in the module docs). The bytes are the whole file, already
/// decrypted if it was an age file.
pub fn parse(bytes: &[u8]) -> Result<Parsed, ParseError> {
    let text =
        std::str::from_utf8(bytes).map_err(|_| ParseError("the file is not UTF-8 text".into()))?;
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut parsed = Parsed::default();
    let mut at: HashMap<(LabelType, String), usize> = HashMap::new();
    for (n, line) in text.split('\n').enumerate() {
        let number = n + 1;
        if number > MAX_IMPORT_LINES {
            return Err(ParseError(format!(
                "too many lines: at most {MAX_IMPORT_LINES} are read"
            )));
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.trim().is_empty() {
            continue;
        }
        let bad = |why: &str| ParseError(format!("line {number}: {why}"));
        let fields: LineFields = serde_json::from_str(line).map_err(|_| bad("not valid JSON"))?;
        if !fields.object {
            return Err(bad("not a JSON object"));
        }
        let kind = string_field(fields.kind, "type").map_err(|e| bad(&e))?;
        let reference = string_field(fields.reference, "ref").map_err(|e| bad(&e))?;
        let (Some(kind), Some(reference)) = (kind, reference) else {
            return Err(bad("\"type\" and \"ref\" are required"));
        };
        let label = string_field(fields.label, "label").map_err(|e| bad(&e))?;
        let origin = string_field(fields.origin, "origin").map_err(|e| bad(&e))?;
        let spendable = match fields.spendable {
            BoolField::Null => None,
            BoolField::Bool(b) => Some(b),
            BoolField::Bad => return Err(bad("\"spendable\" must be true or false")),
        };
        let Some(kind) = LabelType::parse(&kind) else {
            parsed.ignored += 1; // BIP329: ignore types you don't know
            continue;
        };
        let Ok(reference) = labels::normalize_ref(kind, &reference) else {
            parsed.ignored += 1;
            continue;
        };
        let label = label.and_then(|s| {
            let clean = labels::sanitize(&s);
            if clean.shortened {
                parsed.shortened += 1;
            }
            (!clean.text.is_empty()).then_some(clean.text)
        });
        let origin =
            origin.filter(|o| o.len() <= MAX_ORIGIN_LEN && o.bytes().all(|b| b.is_ascii_graphic()));
        let record = Record {
            kind,
            reference: reference.clone(),
            label,
            origin,
            spendable: spendable.filter(|_| kind == LabelType::Output),
        };
        match at.get(&(kind, reference.clone())) {
            Some(&i) => {
                let existing = &mut parsed.records[i];
                if record.label.is_some() {
                    existing.label = record.label;
                }
                if record.origin.is_some() {
                    existing.origin = record.origin;
                }
                if record.spendable.is_some() {
                    existing.spendable = record.spendable;
                }
            }
            None => {
                at.insert((kind, reference), parsed.records.len());
                parsed.records.push(record);
            }
        }
    }
    Ok(parsed)
}

/// One exported record: the core fields, then the optional ones BIP329 lists, each written only
/// when known. Field order = the order written.
#[derive(Serialize, Debug, Default)]
pub struct ExportRecord<'a> {
    /// The type.
    #[serde(rename = "type")]
    pub kind: &'a str,
    /// The reference.
    #[serde(rename = "ref")]
    pub reference: &'a str,
    /// The label (absent for a record that only carries `spendable`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<&'a str>,
    /// The originating wallet's abbreviated descriptor.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<&'a str>,
    /// Outputs only: may the wallet spend it?
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spendable: Option<bool>,
    /// Confirmed height — only with at least 6 confirmations (BIP329).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// ISO-8601 UTC time of that block.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time: Option<String>,
    /// `tx`: sats paid to miners.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fee: Option<i64>,
    /// `tx`: signed sats entering the wallet(s); `input`/`output`: the coin's sats.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<i64>,
    /// `addr`/`input`/`output`: the descriptor's own path steps and the address index, below
    /// the `origin`; absent when a key has no wildcard or a multisig's keys take different
    /// steps.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keypath: Option<String>,
    /// `addr`: settled heights (≥ 6 confirmations) with activity on the address; absent when
    /// the tip is unknown (an empty list means "unused for confirmed transactions").
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heights: Option<Vec<u32>>,
}

/// One JSON line (with its `\n`).
pub fn to_line(record: &ExportRecord) -> Result<String, serde_json::Error> {
    let mut line = serde_json::to_string(record)?;
    line.push('\n');
    Ok(line)
}

/// A unix time as ISO-8601 UTC (`2026-10-28T12:34:56Z`) — civil-from-days (H. Hinnant's
/// algorithm), so no date library is needed.
pub fn iso_time(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The `origin` of a key: `[fingerprint/path]` — the master fingerprint and the path from it,
/// as the key's own origin says (or the key's own fingerprint, no path, when it has none).
fn key_origin(key: &DescriptorPublicKey) -> String {
    let path: Option<&DerivationPath> = match key {
        DescriptorPublicKey::Single(k) => k.origin.as_ref().map(|(_, p)| p),
        DescriptorPublicKey::XPub(k) => k.origin.as_ref().map(|(_, p)| p),
        DescriptorPublicKey::MultiXPub(k) => k.origin.as_ref().map(|(_, p)| p),
    };
    match path {
        Some(p) if !p.is_empty() => format!("[{}/{p}]", key.master_fingerprint()),
        _ => format!("[{}]", key.master_fingerprint()),
    }
}

/// A wallet's abbreviated descriptor for BIP329's `origin`: the descriptor with each key
/// replaced by its key origin — no keys, no child path, no checksum. E.g.
/// `wpkh([73c5da0a/84'/0'/0']xpub…/<0;1>/*)#…` → `wpkh([73c5da0a/84'/0'/0'])`.
///
/// **Fails closed** (D44): the export promises no keys, so if any key can't be found where it
/// is expected, or anything key-like is left over, the origin is only the script type
/// ([`script_type_only`], e.g. `wsh(sortedmulti())`) — never a descriptor with a key in it.
pub fn abbreviated_origin(descriptor: &Descriptor<DescriptorPublicKey>) -> String {
    let full = descriptor.to_string();
    let keys: Vec<(String, String)> = descriptor
        .iter_pk()
        .map(|key| (key.to_string(), key_origin(&key)))
        .collect();
    replace_keys(&full, &keys)
}

/// [`abbreviated_origin`]'s core over the printed descriptor `full` and each key's
/// `(printed, origin)`: drop the checksum, replace each key in turn (keys appear in the printed
/// descriptor in the order `iter_pk` yields them, so each search starts past the previous
/// replacement), and fall back to [`script_type_only`] on any miss or leftover key.
fn replace_keys(full: &str, keys: &[(String, String)]) -> String {
    let mut rest = full.split_once('#').map_or(full, |(d, _)| d);
    let mut out = String::with_capacity(rest.len());
    for (printed, origin) in keys {
        let Some(at) = rest.find(printed.as_str()) else {
            return script_type_only(full);
        };
        out.push_str(&rest[..at]);
        out.push_str(origin);
        rest = &rest[at + printed.len()..];
    }
    out.push_str(rest);
    if looks_keyed(&out) {
        return script_type_only(full);
    }
    out
}

/// Does `text` still hold something key-like: an extended key (`xpub`, `tpub`, `ypub`, … all
/// contain `pub`), or a run of 64+ hex digits (a raw or x-only public key)?
fn looks_keyed(text: &str) -> bool {
    let mut hex_run = 0;
    for c in text.chars() {
        hex_run = if c.is_ascii_hexdigit() {
            hex_run + 1
        } else {
            0
        };
        if hex_run >= 64 {
            return true;
        }
    }
    text.contains("pub")
}

/// The leading script-type functions of a printed descriptor, closed and empty: `wsh(…)` →
/// `wsh()`, `sh(wsh(sortedmulti(2,…)))` → `sh(wsh(sortedmulti()))`. Only lowercase letters,
/// digits and `_` before each `(`, so no key can survive it.
fn script_type_only(full: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    let mut rest = full;
    while let Some(open) = rest.find('(') {
        let name = &rest[..open];
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        {
            break;
        }
        out.push_str(name);
        out.push('(');
        depth += 1;
        rest = &rest[open + 1..];
    }
    out.extend(std::iter::repeat_n(')', depth));
    out
}

/// The derivation path steps every key of a single-path descriptor takes below its xkey,
/// before the address index, with a leading `/` (`/1` for `…/1/*`; empty for `…/*`). `None`
/// when a key has no wildcard, its keys take different steps, or a key is not an extended
/// public key.
pub fn child_path(single: &Descriptor<DescriptorPublicKey>) -> Option<String> {
    let mut paths = single.iter_pk().map(|key| match key {
        DescriptorPublicKey::XPub(k) if k.wildcard == miniscript::descriptor::Wildcard::None => {
            None
        }
        DescriptorPublicKey::XPub(k) if k.derivation_path.is_empty() => Some(String::new()),
        DescriptorPublicKey::XPub(k) => Some(format!("/{}", k.derivation_path)),
        _ => None,
    });
    let first = paths.next()??;
    paths.all(|p| p.as_ref() == Some(&first)).then_some(first)
}

/// The extended public keys in a descriptor, in their standard form — what an `xpub` record
/// must name to count as one of yours.
pub fn xpubs(descriptor: &Descriptor<DescriptorPublicKey>) -> Vec<String> {
    descriptor
        .iter_pk()
        .filter_map(|key| match key {
            DescriptorPublicKey::XPub(k) => Some(k.xkey.to_string()),
            DescriptorPublicKey::MultiXPub(k) => Some(k.xkey.to_string()),
            DescriptorPublicKey::Single(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests;
