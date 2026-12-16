//! Reading the permissions an LND macaroon grants (D45) — before it is ever stored or sent.
//!
//! A macaroon is a bearer token: whoever holds it may make every call it allows. This app reads
//! eight things from your node (D45, D46, D48), so it accepts only a macaroon that allows **at
//! most** those eight calls ([`CALLS`]), each as a `uri:` permission. Anything broader is refused
//! with the reason and the command that bakes the right one ([`BAKE_COMMAND`]): the admin
//! macaroon (it can spend), the generic read-only one (it also reads every on-chain address,
//! transaction and unspent coin of the node's wallet), an entity-level permission such as
//! `offchain:read`, or any call outside the list. A **subset** is accepted (the missing features
//! say so) as long as it allows `GetInfo`, which says whether the node is reachable and in sync
//! — so a macaroon baked for the first five or seven calls keeps working, with what it lacks
//! marked as missing.
//!
//! **No cryptography here.** The macaroon's signature can only be checked by the node that
//! holds the root key; we only *read* the permissions it declares. That is enough for what this
//! check is for: refusing a token that is more powerful than the app needs, so it never sits in
//! the vault. (A forged declaration gains nothing: the node checks the signature.)
//!
//! **The format.** Macaroon binary format v2 (the file `lncli bakemacaroon` saves), as written
//! by `gopkg.in/macaroon.v2`:
//!
//! ```text
//! 0x02 · header section · caveat sections… · EOS · signature field
//! section = field* EOS          field = type:uvarint · length:uvarint · data[length]
//! header  = [location(1)] identifier(2)
//! caveat  = [location(1)] identifier(2) [verification-id(4)]   (vid = third party)
//! signature field = type 6, 32 bytes
//! ```
//!
//! The identifier is LND's (macaroon-bakery's): a version byte `3`, then a protobuf
//! `MacaroonId { bytes nonce = 1; bytes storageId = 2; repeated Op ops = 3; }` with
//! `Op { string entity = 1; repeated string actions = 2; }`. A `uri:` permission is the op
//! `{entity: "uri", actions: ["/lnrpc.Lightning/GetInfo", …]}`.
//!
//! **Untrusted input, so:** every length is checked against what is left before it is used
//! (no slicing that can panic), varints are at most 10 bytes and must fit, counts are capped
//! ([`MAX_CAVEATS`], [`MAX_OPS`], [`MAX_ACTIONS`]), the whole token is at most
//! [`MAX_MACAROON_BYTES`], and anything unexpected — an unknown field, fields out of order,
//! bytes after the signature — is refused, never skipped.

use std::fmt;

/// Largest macaroon accepted, in bytes (binary). A baked eight-call macaroon is about 330 bytes;
/// LND's admin macaroon about 300. 4 KiB leaves room for caveats and refuses anything absurd.
pub const MAX_MACAROON_BYTES: usize = 4_096;

/// Most caveats one macaroon may carry.
pub const MAX_CAVEATS: usize = 64;

/// Most permission groups (`Op`s) in one identifier.
pub const MAX_OPS: usize = 64;

/// Most actions in one `Op`.
pub const MAX_ACTIONS: usize = 64;

/// `GetInfo` — the node's alias, version, block height and sync state.
pub const GET_INFO: &str = "/lnrpc.Lightning/GetInfo";
/// `ListChannels` — your open channels and their balances.
pub const LIST_CHANNELS: &str = "/lnrpc.Lightning/ListChannels";
/// `PendingChannels` — channels being opened or closed.
pub const PENDING_CHANNELS: &str = "/lnrpc.Lightning/PendingChannels";
/// `ClosedChannels` — channels closed in the past.
pub const CLOSED_CHANNELS: &str = "/lnrpc.Lightning/ClosedChannels";
/// `ChannelBalance` — the totals: what you can send and receive.
pub const CHANNEL_BALANCE: &str = "/lnrpc.Lightning/ChannelBalance";
/// `ListPayments` — the payments you sent (D46).
pub const LIST_PAYMENTS: &str = "/lnrpc.Lightning/ListPayments";
/// `ListInvoices` — the invoices you made, and what was paid to them (D46).
pub const LIST_INVOICES: &str = "/lnrpc.Lightning/ListInvoices";
/// `WalletKit.ListAccounts` — the account keys of the node's on-chain wallet, read once when you
/// choose to watch it (D48). Public keys only: it can't spend or derive a private key.
pub const LIST_ACCOUNTS: &str = "/walletrpc.WalletKit/ListAccounts";

/// Every call this app makes, in a fixed order. A macaroon may allow these and nothing else.
pub const CALLS: [&str; 8] = [
    GET_INFO,
    LIST_CHANNELS,
    PENDING_CHANNELS,
    CLOSED_CHANNELS,
    CHANNEL_BALANCE,
    LIST_PAYMENTS,
    LIST_INVOICES,
    LIST_ACCOUNTS,
];

/// The command that bakes exactly the macaroon this app wants — **the one source**: the page
/// (Settings → Node), the user guide's Settings part and the decision record carry copies that
/// a test compares with this constant ([`BAKE_COMMAND_UMBREL`] likewise).
pub const BAKE_COMMAND: &str = "lncli bakemacaroon --save_to bradar.macaroon \
     uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels \
     uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels \
     uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments \
     uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts";

/// The same on Umbrel: inside LND's container, without `--save_to` (lncli then prints the
/// macaroon's hex, to paste in Settings → Node).
pub const BAKE_COMMAND_UMBREL: &str = "docker exec -it lightning_lnd_1 lncli bakemacaroon \
     uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels \
     uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels \
     uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments \
     uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts";

/// The calls a checked macaroon allows: a subset of [`CALLS`] that contains [`GET_INFO`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Allowed {
    /// Bit `i` set = `CALLS[i]` allowed.
    bits: u8,
}

impl Allowed {
    /// Does the macaroon allow `call` (one of [`CALLS`])?
    pub fn allows(self, call: &str) -> bool {
        CALLS
            .iter()
            .position(|c| *c == call)
            .is_some_and(|i| self.bits & (1 << i) != 0)
    }

    /// The allowed calls, in [`CALLS`] order.
    pub fn calls(self) -> Vec<&'static str> {
        CALLS.into_iter().filter(|c| self.allows(c)).collect()
    }

    /// The calls of [`CALLS`] it does not allow.
    pub fn missing(self) -> Vec<&'static str> {
        CALLS.into_iter().filter(|c| !self.allows(c)).collect()
    }

    /// Every call allowed (tests and the fake node).
    #[cfg(test)]
    pub fn all() -> Self {
        Allowed { bits: 0b1111_1111 }
    }
}

/// Why a macaroon is refused. Its `Display` is the text the user reads, ending with what to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Larger than [`MAX_MACAROON_BYTES`].
    TooLarge,
    /// Not a macaroon this app can read (the detail says where it stopped).
    Malformed(String),
    /// It allows more than the eight calls: the first few extra permissions, `entity:action`.
    TooBroad(Vec<String>),
    /// It allows none of the calls, or not `GetInfo`.
    NoGetInfo,
    /// It needs a third party's discharge (a third-party caveat): the node would refuse it.
    ThirdParty,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::TooLarge => write!(
                f,
                "This macaroon is larger than {MAX_MACAROON_BYTES} bytes — not one this app \
                 accepts."
            )?,
            Refusal::Malformed(detail) => write!(
                f,
                "This isn't an LND macaroon this app can read ({detail}). Use the file \
                 `lncli bakemacaroon` saves, or its hex."
            )?,
            Refusal::TooBroad(extra) => write!(
                f,
                "This macaroon allows more than this app reads ({}), so it is refused: a \
                 macaroon is a key to your node, and the app keeps only one that can read \
                 the things it shows and nothing else.",
                extra.join(", ")
            )?,
            Refusal::NoGetInfo => f.write_str(
                "This macaroon doesn't allow GetInfo, which the app needs to tell whether your \
                 node is reachable and in sync.",
            )?,
            Refusal::ThirdParty => f.write_str(
                "This macaroon needs a third party's approval (a third-party caveat), which \
                 this app can't obtain.",
            )?,
        }
        write!(
            f,
            " Bake one for exactly these calls: {BAKE_COMMAND} (on Umbrel: {BAKE_COMMAND_UMBREL})"
        )
    }
}

impl std::error::Error for Refusal {}

/// How many extra permissions a [`Refusal::TooBroad`] names (the admin macaroon has dozens).
const NAMED_EXTRAS: usize = 4;

/// Check a macaroon (binary v2): decode it and accept it only if every permission it grants is
/// one of [`CALLS`] as a `uri:` permission, and `GetInfo` is among them. First-party caveats
/// (an expiry, an IP lock) only restrict, so they are accepted unread.
pub fn check(bytes: &[u8]) -> Result<Allowed, Refusal> {
    if bytes.len() > MAX_MACAROON_BYTES {
        return Err(Refusal::TooLarge);
    }
    let id = identifier(bytes)?;
    let ops = macaroon_id_ops(id)?;
    let mut bits = 0u8;
    let mut extra = Vec::new();
    for op in &ops {
        for action in &op.actions {
            match CALLS.iter().position(|c| op.entity == "uri" && c == action) {
                Some(i) => bits |= 1 << i,
                None => extra.push(format!("{}:{}", op.entity, action)),
            }
        }
        if op.actions.is_empty() {
            extra.push(format!("{}:", op.entity)); // an op without actions: not ours
        }
    }
    if !extra.is_empty() {
        let more = extra.len().saturating_sub(NAMED_EXTRAS);
        extra.truncate(NAMED_EXTRAS);
        if more > 0 {
            extra.push(format!("and {more} more"));
        }
        return Err(Refusal::TooBroad(extra));
    }
    let allowed = Allowed { bits };
    if !allowed.allows(GET_INFO) {
        return Err(Refusal::NoGetInfo);
    }
    Ok(allowed)
}

// ---------- the byte reader: every read is bounds-checked ----------

/// A cursor over untrusted bytes. Every method returns `Err` instead of reading past the end.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

/// A decode error: a short note on where it stopped.
type Decode<T> = Result<T, Refusal>;

fn malformed(what: &str) -> Refusal {
    Refusal::Malformed(what.to_string())
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Reader { data, pos: 0 }
    }

    fn is_empty(&self) -> bool {
        self.pos >= self.data.len()
    }

    fn byte(&mut self) -> Decode<u8> {
        let b = *self
            .data
            .get(self.pos)
            .ok_or_else(|| malformed("cut short"))?;
        self.pos += 1;
        Ok(b)
    }

    /// An unsigned LEB128 varint (as Go's `binary.Uvarint` and protobuf write it): at most 10
    /// bytes, and the value must fit in a `u64`.
    fn uvarint(&mut self) -> Decode<u64> {
        let mut value: u64 = 0;
        for i in 0..10 {
            let b = self.byte()?;
            let low = u64::from(b & 0x7f);
            // The 10th byte may only carry the top bit of a u64.
            if i == 9 && b > 1 {
                return Err(malformed("number too large"));
            }
            value |= low << (7 * i);
            if b & 0x80 == 0 {
                return Ok(value);
            }
        }
        Err(malformed("number too long"))
    }

    /// The next `n` bytes, borrowed from the input (no copy).
    fn take(&mut self, n: u64) -> Decode<&'a [u8]> {
        let n = usize::try_from(n).map_err(|_| malformed("length too large"))?;
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| malformed("length too large"))?;
        let out = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| malformed("a field runs past the end"))?;
        self.pos = end;
        Ok(out)
    }
}

// ---------- macaroon v2 ----------

const FIELD_EOS: u64 = 0;
const FIELD_LOCATION: u64 = 1;
const FIELD_IDENTIFIER: u64 = 2;
const FIELD_VERIFICATION_ID: u64 = 4;
const FIELD_SIGNATURE: u64 = 6;
const SIGNATURE_LEN: usize = 32;

/// One section: its fields up to EOS, as `(type, data)`, types strictly increasing and known.
fn section<'a>(r: &mut Reader<'a>) -> Decode<Vec<(u64, &'a [u8])>> {
    let mut fields = Vec::new();
    let mut last = FIELD_EOS;
    loop {
        let kind = r.uvarint()?;
        if kind == FIELD_EOS {
            return Ok(fields);
        }
        if !matches!(
            kind,
            FIELD_LOCATION | FIELD_IDENTIFIER | FIELD_VERIFICATION_ID
        ) {
            return Err(malformed("unknown field"));
        }
        if kind <= last {
            return Err(malformed("fields out of order"));
        }
        last = kind;
        let len = r.uvarint()?;
        fields.push((kind, r.take(len)?));
    }
}

/// Decode the whole v2 macaroon and return its identifier (borrowed from `bytes`). Refuses a
/// third-party caveat and any bytes after the signature.
fn identifier(bytes: &[u8]) -> Decode<&[u8]> {
    let mut r = Reader::new(bytes);
    match r.byte()? {
        2 => {}
        // A v1 macaroon is base64 text: the hex or the file of a binary one is expected.
        _ => return Err(malformed("not the binary v2 format")),
    }
    let header = section(&mut r)?;
    let id = match header.as_slice() {
        [(FIELD_IDENTIFIER, id)] | [(FIELD_LOCATION, _), (FIELD_IDENTIFIER, id)] => *id,
        _ => return Err(malformed("no identifier")),
    };
    let mut caveats = 0;
    loop {
        let caveat = section(&mut r)?;
        if caveat.is_empty() {
            break; // EOS: end of the caveats
        }
        caveats += 1;
        if caveats > MAX_CAVEATS {
            return Err(malformed("too many caveats"));
        }
        let kinds: Vec<u64> = caveat.iter().map(|(k, _)| *k).collect();
        match kinds.as_slice() {
            [FIELD_IDENTIFIER] | [FIELD_LOCATION, FIELD_IDENTIFIER] => {} // first party
            [FIELD_IDENTIFIER, FIELD_VERIFICATION_ID]
            | [FIELD_LOCATION, FIELD_IDENTIFIER, FIELD_VERIFICATION_ID] => {
                return Err(Refusal::ThirdParty);
            }
            _ => return Err(malformed("a caveat without an identifier")),
        }
    }
    if r.uvarint()? != FIELD_SIGNATURE {
        return Err(malformed("no signature"));
    }
    let len = r.uvarint()?;
    if usize::try_from(len).ok() != Some(SIGNATURE_LEN) {
        return Err(malformed("signature of the wrong length"));
    }
    r.take(len)?;
    if !r.is_empty() {
        return Err(malformed("extra bytes after the signature"));
    }
    Ok(id)
}

// ---------- LND's identifier: version 3 + protobuf MacaroonId ----------

/// The identifier version macaroon-bakery (and so LND) writes.
const ID_VERSION: u8 = 3;

/// Protobuf wire type 2: length-delimited (bytes, string, embedded message).
const WIRE_LEN: u64 = 2;

/// One permission group: an entity and its actions, as the identifier declares them.
#[derive(Debug, PartialEq, Eq)]
struct Op {
    entity: String,
    actions: Vec<String>,
}

/// The next protobuf field of `r`: `(field number, its bytes)`. Only length-delimited fields
/// exist in these messages; any other wire type is refused.
fn proto_field<'a>(r: &mut Reader<'a>) -> Decode<(u64, &'a [u8])> {
    let tag = r.uvarint()?;
    if tag & 7 != WIRE_LEN {
        return Err(malformed("unexpected identifier content"));
    }
    let len = r.uvarint()?;
    Ok((tag >> 3, r.take(len)?))
}

/// UTF-8 text, or refused.
fn text(bytes: &[u8]) -> Decode<String> {
    String::from_utf8(bytes.to_vec()).map_err(|_| malformed("a permission isn't text"))
}

/// The `ops` of LND's `MacaroonId` (nonce and storage id are read past, unused).
fn macaroon_id_ops(id: &[u8]) -> Decode<Vec<Op>> {
    let mut r = Reader::new(id);
    if r.byte()? != ID_VERSION {
        return Err(malformed("not an LND macaroon identifier"));
    }
    let mut ops = Vec::new();
    while !r.is_empty() {
        match proto_field(&mut r)? {
            (1 | 2, _) => {} // nonce, storageId
            (3, op) => {
                if ops.len() == MAX_OPS {
                    return Err(malformed("too many permissions"));
                }
                ops.push(parse_op(op)?);
            }
            _ => return Err(malformed("unexpected identifier content")),
        }
    }
    Ok(ops)
}

/// One `Op { entity = 1; repeated actions = 2; }`.
fn parse_op(bytes: &[u8]) -> Decode<Op> {
    let mut r = Reader::new(bytes);
    let mut op = Op {
        entity: String::new(),
        actions: Vec::new(),
    };
    while !r.is_empty() {
        match proto_field(&mut r)? {
            (1, entity) => op.entity = text(entity)?,
            (2, action) => {
                if op.actions.len() == MAX_ACTIONS {
                    return Err(malformed("too many permissions"));
                }
                op.actions.push(text(action)?);
            }
            _ => return Err(malformed("unexpected identifier content")),
        }
    }
    Ok(op)
}

#[cfg(test)]
mod tests;
