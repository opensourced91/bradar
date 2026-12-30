//! A fake Core Lightning node for tests and local dev — **never part of the release binary**
//! (D62).
//!
//! Compiled only under `cfg(test)` (see `main.rs`) and into the dev example
//! `examples/fake_cln.rs` (via `#[path]`). It binds `127.0.0.1` only, serves only made-up data
//! (no real node, channel, key or invoice), and makes its TLS certificate at start-up with
//! `rcgen`, so no private key is ever committed.
//!
//! Two listeners play the two hops the app takes to reach a node (the same SOCKS5 stub as the
//! LND fake, [`super::fake_lnd::serve_socks`]):
//! 1. a **Tor SOCKS5 proxy** stub — no-auth, `CONNECT` by DOMAINNAME (an IP target is refused,
//!    so a test proves the app never resolves the onion itself); a connect to [`CLN_PORT`] is
//!    piped to the fake node, any other port is answered "host unreachable";
//! 2. the **clnrest** server behind it — TLS (tokio-rustls) + HTTP/1.1 (hyper), answering
//!    **POST `/v1/<method>`** with a JSON body and a `rune` header. It serves only the seven
//!    read methods D62 allows (`getinfo`, `listpeerchannels`, `listclosedchannels`,
//!    `listchainmoves`, `listsendpays`, `listinvoices`, `decode`) and checks the rune the same
//!    way clnrest does: a missing header is 403 (`1501 Not authorized: Missing rune`), a wrong
//!    rune or a method the rune doesn't allow is 401 (`1502 Rune is not valid`), a non-POST
//!    method is 405, and an answer is 201 with the JSON result object directly in the body.
//!
//! **Paging is D62's forward contract, enforced.** `listsendpays`, `listinvoices` and
//! `listchainmoves` require `index=created`, `start` (inclusive, 1-based: `offset + 1`) and
//! `limit` (a maximum); entries are ascending by `created_index`, gaps allowed, no more than
//! `limit` returned. `index=updated`, `reversed`, `start=0`, `limit=0`, a missing `start` or
//! `index`, or any other parameter is refused (`-32602`). This fake never serves a reversed page.
//!
//! **The made-up ledger** ([`Ledger`]) a test can change: open channels with realistic
//! `spendable_msat` below `to_us_msat` (the channel reserve, offered HTLCs and, for the channels
//! this node opened, a commitment fee left out),
//! pending, uncommitted/unsaved opening and closed channels (a saved `listpeerchannels` entry
//! with CLN's `state_changes` history starting once the channel is saved and ending in its
//! state; an `OPENINGD` or unsaved `DUALOPEND_OPEN_*` entry has no funding point, amounts or
//! history yet), payments and invoices of every status (MPP parts grouped by `payment_hash` +
//! `groupid`, BOLT11 and BOLT12 invoices with route hints), and chain moves
//! with funding, close, sweep and `delayed_to_us` transactions plus unrelated wallet moves to
//! ignore. [`Ledger::demo_at`] anchors every date to one unix time, so the standalone example's
//! screenshot run is deterministic (like [`super::fake_lnd::Ledger::demo_at`]). `decode` reads
//! the creation time, expiry, hash tag and hint count from the made-up invoice strings built by
//! [`invoice_json`]; a test can still replace any route's answer with [`FakeCln::set_answer`].

use super::fake_lnd::{FAKE_NODE_ONION, TestCert, serve_socks};
use base64::Engine;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Map, Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::net::TcpListener;

/// The port clnrest "listens on" behind the SOCKS stub (clnrest's common default).
pub const CLN_PORT: u16 = 3010;

/// The fixed demo-ledger anchor of the standalone fake: 2026-11-29 00:00:00 UTC, the same
/// instant as [`super::fake_lnd::DEMO_NOW`], so repeated screenshot runs serve identical dates.
pub const DEMO_NOW: u64 = super::fake_lnd::DEMO_NOW;

/// The seven read methods a well-configured rune allows (D62 §2), in the order the create
/// command lists them.
pub const APP_METHODS: [&str; 7] = [
    "getinfo",
    "listpeerchannels",
    "listclosedchannels",
    "listchainmoves",
    "listsendpays",
    "listinvoices",
    "decode",
];

/// Largest request body accepted: 2 MiB, clnrest's `MAX_BODY_SIZE`.
pub const MAX_BODY_SIZE: usize = 2 * 1024 * 1024;

/// Largest number of route hints / invoice paths a made-up invoice carries through `decode`.
const MAX_FAKE_HINTS: u8 = 64;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A made-up 33-byte public key, hex.
fn pubkey(tag: u8) -> String {
    format!("02{}", hex(&[tag; 32]))
}

/// A made-up 32-byte hash/txid, hex.
fn txid(tag: u8) -> String {
    hex(&[tag; 32])
}

/// A payment hash, as `Payment.payment_hash` writes it (hex).
pub fn hash_hex(tag: u8) -> String {
    hex(&[tag; 32])
}

/// A made-up channel id: the funding txid with the output number folded into its last four
/// bytes (so the same channel has one id in `listpeerchannels`, `listclosedchannels` and
/// `listchainmoves`).
fn channel_id(tag: u8, outnum: u32) -> String {
    let mut bytes = [tag; 32];
    for (i, b) in outnum.to_be_bytes().into_iter().enumerate() {
        bytes[28 + i] ^= b;
    }
    hex(&bytes)
}

/// A made-up outpoint `txid:index` for a chain move's `utxo`.
fn outpoint(tag: u8, index: u32) -> String {
    format!("{}:{index}", txid(tag))
}

// ---------- the seven-method rune ----------

/// A rune with a made-up 32-byte authentication hash, unique id `0` and one method restriction
/// over `methods`, in CLN's encoding (D62 §2): URL-safe base64 of hash + restrictions.
fn bake_rune(methods: &[&str]) -> String {
    let mut restrictions = String::from("=0");
    if !methods.is_empty() {
        restrictions.push('&');
        let alternatives: Vec<String> = methods.iter().map(|m| format!("method={m}")).collect();
        restrictions.push_str(&alternatives.join("|"));
    }
    let mut bytes = vec![0x5a; 32];
    bytes.extend_from_slice(restrictions.as_bytes());
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// The rune a well-configured app sends: exactly the seven read methods, unique id `0`, with a
/// made-up authentication hash (nothing checks the hash locally; only a real node could).
pub fn app_rune() -> String {
    bake_rune(&APP_METHODS)
}

// ---------- the demo node's JSON shapes ----------

/// Seconds since 1970, now.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A unix time as CLN's `state_changes` timestamp, UTC `YYYY-mm-ddTHH:MM:SS.000Z`
/// (civil-from-days, H. Hinnant's algorithm, so no date library is needed).
fn state_change_time(unix: u64) -> String {
    let unix = i64::try_from(unix).unwrap_or(i64::MAX);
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
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    )
}

/// The made-up BOLT11 string [`invoice_json`] builds: carries the hash tag, creation time,
/// expiry and route-hint count for `decode` (never a real invoice).
fn fake_bolt11(hash_tag: u8, created: u64, expiry: u64, hints: u8) -> String {
    format!(
        "lnbc1fake{hash_tag:02x}t{created}e{expiry}h{}",
        hints.min(MAX_FAKE_HINTS)
    )
}

/// The made-up BOLT12 string [`invoice_json`] builds: carries the hash tag, creation time,
/// expiry and invoice-path count for `decode` (never a real invoice).
fn fake_bolt12(hash_tag: u8, created: u64, expiry: u64, paths: u8) -> String {
    format!(
        "lni1fake{hash_tag:02x}t{created}e{expiry}p{}",
        paths.min(MAX_FAKE_HINTS)
    )
}

/// Parse a made-up invoice string into the `decode` answer it encodes: BOLT11 reports
/// `created_at` and `routes`, BOLT12 `invoice_created_at` and `invoice_paths`. Every count is
/// bounded and every numeric field checked; an unrecognised string is `None`.
fn decode_invoice(invoice: &str) -> Option<Value> {
    let small_number = |s: &str| s.len() <= 20 && !s.is_empty();
    let parse_tag = |s: &str| -> Option<u8> {
        if s.len() != 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u8::from_str_radix(s, 16).ok()
    };
    if let Some(rest) = invoice.strip_prefix("lnbc1fake") {
        let (tag, rest) = rest.split_once('t')?;
        let hash_tag = parse_tag(tag)?;
        let (created, rest) = rest.split_once('e')?;
        let (expiry, hints) = rest.split_once('h')?;
        if !small_number(created) || !small_number(expiry) || hints.is_empty() || hints.len() > 2 {
            return None;
        }
        let created: u64 = created.parse().ok()?;
        let expiry: u64 = expiry.parse().ok()?;
        let hints: u8 = hints.parse().ok()?;
        if hints > MAX_FAKE_HINTS {
            return None;
        }
        let routes: Vec<Value> = (0..hints)
            .map(|n| {
                json!([{
                    "pubkey": pubkey(0xb2),
                    "short_channel_id": format!("{}x1x1", 700 + u32::from(n)),
                    "fee_base_msat": 1_000,
                    "fee_proportional_millionths": 1,
                    "cltv_expiry_delta": 40,
                }])
            })
            .collect();
        return Some(json!({
            "type": "bolt11 invoice",
            "valid": true,
            "currency": "bc",
            "created_at": created,
            "expiry": expiry,
            "payee": pubkey(0x12),
            "payment_hash": hash_hex(hash_tag),
            "min_final_cltv_expiry": 80,
            "signature": hex(&[0x55; 64]),
            "routes": routes,
        }));
    }
    if let Some(rest) = invoice.strip_prefix("lni1fake") {
        let (tag, rest) = rest.split_once('t')?;
        let hash_tag = parse_tag(tag)?;
        let (created, rest) = rest.split_once('e')?;
        let (expiry, paths) = rest.split_once('p')?;
        if !small_number(created) || !small_number(expiry) || paths.is_empty() || paths.len() > 2 {
            return None;
        }
        let created: u64 = created.parse().ok()?;
        let _expiry: u64 = expiry.parse().ok()?;
        let paths: u8 = paths.parse().ok()?;
        if paths > MAX_FAKE_HINTS {
            return None;
        }
        let invoice_paths: Vec<Value> = (0..paths)
            .map(|n| {
                json!({
                    "first_path_key": pubkey(0xb2),
                    "payinfo": {
                        "fee_base_msat": 1_000,
                        "fee_proportional_millionths": 1,
                        "cltv_expiry_delta": 40,
                        "htlc_minimum_msat": 0,
                        "htlc_maximum_msat": 1_000_000_000u64,
                        "features": "",
                    },
                    "path": [{
                        "blinded_node_id": pubkey(0xb2),
                        "encrypted_recipient_data": hex(&[n; 8]),
                    }],
                })
            })
            .collect();
        return Some(json!({
            "type": "bolt12 invoice",
            "valid": true,
            "invreq_metadata": hex(&[0x01; 8]),
            "invreq_payer_id": pubkey(0xbb),
            "invoice_created_at": created,
            "invoice_payment_hash": hash_hex(hash_tag),
            "invoice_amount_msat": 0,
            "invoice_features": "",
            "signature": hex(&[0x55; 64]),
            "invoice_paths": invoice_paths,
        }));
    }
    None
}

/// The demo node's `POST /v1/getinfo`: a mainnet node, synced to the chain (no warning fields),
/// with an onion and a clearnet IPv4 announced (documentation range, RFC 5737) — D62's counts.
/// Its key is `0x12`, unlike the fake LND's `0x11`, so the two fakes can be connected one after
/// the other without sharing stored rows.
pub fn info_json() -> Value {
    json!({
        "id": pubkey(0x12),
        "alias": "fake-node",
        "color": "336699",
        "num_peers": 3,
        "num_pending_channels": 1,
        "num_active_channels": 2,
        "num_inactive_channels": 1,
        "version": "v25.09.3",
        "lightning-dir": "/srv/lightning/bitcoin",
        "blockheight": 140,
        "network": "bitcoin",
        "fees_collected_msat": 15_000,
        "address": [
            { "type": "torv3", "address": FAKE_NODE_ONION, "port": 9735 },
            { "type": "ipv4", "address": "203.0.113.7", "port": 9735 },
        ],
        "binding": [
            { "type": "ipv4", "address": "127.0.0.1", "port": 9735 },
        ],
        "our_features": {
            "init": "0a01020304050607",
            "node": "0a01020304050607",
            "channel": "",
            "invoice": "0203040506070809",
        },
    })
}

// ---------- the made-up ledger (CLN's JSON shapes) ----------

/// A `listsendpays` entry. CLN lists **one entry per route attempt / MPP part**:
/// `(payment_hash, groupid)` groups a payment, `partid` names its parts. `status` is CLN's
/// `"pending"`, `"complete"` or `"failed"`; a complete entry carries a made-up preimage and
/// `completed_at`, a failed one `completed_at`. `amount_sent_msat` is `amount_msat + fee_msat`.
#[allow(clippy::too_many_arguments)]
pub fn payment_json(
    index: u64,
    status: &str,
    hash_tag: u8,
    groupid: u64,
    partid: u64,
    amount_msat: u64,
    fee_msat: u64,
    created: u64,
    destination: &str,
) -> Value {
    let mut payment = json!({
        "id": index,
        "created_index": index,
        "payment_hash": hash_hex(hash_tag),
        "groupid": groupid,
        "partid": partid,
        "status": status,
        "amount_msat": amount_msat,
        "amount_sent_msat": amount_msat.saturating_add(fee_msat),
        "destination": destination,
        "created_at": created,
    });
    if (status == "complete" || status == "failed")
        && let Value::Object(map) = &mut payment
    {
        map.insert("completed_at".into(), json!(created.saturating_add(4)));
        if status == "complete" {
            map.insert("payment_preimage".into(), json!(hex(&[0x99; 32])));
        }
    }
    payment
}

/// A `listinvoices` entry. `status` is CLN's `"paid"`, `"unpaid"` or `"expired"`;
/// `amount_msat` is `None` for an any-amount invoice. `created` and `expiry` (seconds) are
/// carried into the made-up invoice string for `decode`; `expires_at` is `created + expiry`.
/// `bolt12` picks a BOLT12 string (with `hints` invoice paths) instead of BOLT11 (with `hints`
/// route hints). A paid entry has `paid_at` and `amount_received_msat`.
#[allow(clippy::too_many_arguments)]
pub fn invoice_json(
    index: u64,
    status: &str,
    amount_msat: Option<u64>,
    description: &str,
    created: u64,
    expiry: u64,
    hash_tag: u8,
    bolt12: bool,
    hints: u8,
) -> Value {
    let invoice_string = if bolt12 {
        fake_bolt12(hash_tag, created, expiry, hints)
    } else {
        fake_bolt11(hash_tag, created, expiry, hints)
    };
    let mut invoice = json!({
        "label": format!("fake-label-{index}"),
        "payment_hash": hash_hex(hash_tag),
        "status": status,
        "description": description,
        "expires_at": created.saturating_add(expiry),
        "created_index": index,
    });
    if let Value::Object(map) = &mut invoice {
        let key = if bolt12 { "bolt12" } else { "bolt11" };
        map.insert(key.into(), Value::String(invoice_string));
        if let Some(amount) = amount_msat {
            map.insert("amount_msat".into(), json!(amount));
        }
        if status == "paid" {
            map.insert("pay_index".into(), json!(index));
            map.insert(
                "amount_received_msat".into(),
                json!(amount_msat.unwrap_or(0)),
            );
            map.insert("paid_at".into(), json!(created.saturating_add(60)));
            map.insert("payment_preimage".into(), json!(hex(&[0x88; 32])));
        }
    }
    invoice
}

/// A `listchainmoves` entry. `primary_tag` names the event (`channel_open`, `channel_close`,
/// `to_wallet`, `htlc_timeout`, `delayed_to_us`, `deposit`, …); `utxo` is the outpoint it
/// concerns and `spending_txid` the transaction that spent it, when there is one.
#[allow(clippy::too_many_arguments)]
pub fn chain_move_json(
    index: u64,
    account_id: &str,
    primary_tag: &str,
    credit_msat: u64,
    debit_msat: u64,
    timestamp: u64,
    utxo: &str,
    spending_txid: Option<&str>,
    output_msat: u64,
    blockheight: u32,
) -> Value {
    let mut movement = json!({
        "created_index": index,
        "account_id": account_id,
        "primary_tag": primary_tag,
        "extra_tags": [],
        "credit_msat": credit_msat,
        "debit_msat": debit_msat,
        "timestamp": timestamp,
        "utxo": utxo,
        "output_msat": output_msat,
        "blockheight": blockheight,
    });
    if let (Some(spending_txid), Value::Object(map)) = (spending_txid, &mut movement) {
        map.insert("spending_txid".into(), json!(spending_txid));
    }
    movement
}

/// One `listpeerchannels` `state_changes` entry in CLN's shape: UTC timestamp and the four
/// state, cause and message fields.
fn state_change(
    timestamp: u64,
    old_state: &str,
    new_state: &str,
    cause: &str,
    message: &str,
) -> Value {
    json!({
        "timestamp": state_change_time(timestamp),
        "old_state": old_state,
        "new_state": new_state,
        "cause": cause,
        "message": message,
    })
}

/// One open or pending channel in `listpeerchannels`' shape.
struct PeerChannel<'a> {
    tag: u8,
    outnum: u32,
    state: &'a str,
    connected: bool,
    private: bool,
    total_msat: u64,
    to_us_msat: u64,
    spendable_msat: Option<u64>,
    receivable_msat: Option<u64>,
    to_self_delay: u32,
    htlcs: Vec<Value>,
    /// Who started the close (`local` or `remote`), present once the channel is closing.
    closer: Option<&'a str>,
    /// Our last commitment transaction, when it differs from the default made-up txid.
    scratch_txid: Option<String>,
    /// CLN's `state_changes` history, oldest first, ending in `state`.
    state_changes: Vec<Value>,
}

impl PeerChannel<'_> {
    fn json(self) -> Value {
        let scratch_txid = self
            .scratch_txid
            .unwrap_or_else(|| txid(self.tag.wrapping_add(0x80)));
        let mut channel = json!({
            "peer_id": pubkey(self.tag),
            "peer_connected": self.connected,
            "state": self.state,
            "opener": "local",
            "features": ["option_static_remotekey", "option_anchors"],
            "channel_id": channel_id(self.tag, self.outnum),
            "funding_txid": txid(self.tag),
            "funding_outnum": self.outnum,
            "total_msat": self.total_msat,
            "to_us_msat": self.to_us_msat,
            "private": self.private,
            "our_to_self_delay": self.to_self_delay,
            "scratch_txid": scratch_txid,
            "htlcs": self.htlcs,
            "state_changes": self.state_changes,
        });
        if let Value::Object(map) = &mut channel {
            if let Some(closer) = self.closer {
                map.insert("closer".into(), json!(closer));
            }
            if let Some(spendable) = self.spendable_msat {
                map.insert("spendable_msat".into(), json!(spendable));
            }
            if let Some(receivable) = self.receivable_msat {
                map.insert("receivable_msat".into(), json!(receivable));
            }
        }
        channel
    }
}

/// One HTLC on a channel: `direction` `"out"` or `"in"`.
fn htlc(direction: &str, id: u64, amount_msat: u64, expiry: u32, hash_tag: u8) -> Value {
    let state = if direction == "out" {
        "SENT_ADD_ACK_REVOCATION"
    } else {
        "RCVD_ADD_ACK_REVOCATION"
    };
    json!({
        "direction": direction,
        "id": id,
        "amount_msat": amount_msat,
        "expiry": expiry,
        "payment_hash": hash_hex(hash_tag),
        "state": state,
    })
}

/// One `listclosedchannels` entry.
#[allow(clippy::too_many_arguments)]
fn closed_channel(
    tag: u8,
    outnum: u32,
    private: bool,
    total_msat: u64,
    final_to_us_msat: u64,
    close_cause: &str,
    closer: Option<&str>,
    last_commitment_txid: &str,
) -> Value {
    let mut closed = json!({
        "peer_id": pubkey(tag),
        "channel_id": channel_id(tag, outnum),
        "short_channel_id": format!("{}x1x1", 800 + u32::from(tag)),
        "opener": "local",
        "private": private,
        "channel_type": {
            "bits": [12, 22],
            "names": ["static_remotekey/even", "anchors/even"],
        },
        "total_local_commitments": 2,
        "total_remote_commitments": 2,
        "total_htlcs_sent": 1,
        "funding_txid": txid(tag),
        "funding_outnum": outnum,
        "funding_withheld": false,
        "leased": false,
        "total_msat": total_msat,
        "final_to_us_msat": final_to_us_msat,
        "min_to_us_msat": final_to_us_msat,
        "max_to_us_msat": total_msat,
        "last_commitment_txid": last_commitment_txid,
        "close_cause": close_cause,
    });
    if let (Some(closer), Value::Object(map)) = (closer, &mut closed) {
        map.insert("closer".into(), json!(closer));
    }
    closed
}

/// The payments and invoices the fake lists, plus its channels and chain moves — a test
/// changes them as it likes (a payment that succeeds, an invoice deleted, a hostile value).
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    /// `listpeerchannels` entries: open and pending channels.
    pub peer_channels: Vec<Value>,
    /// `listclosedchannels` entries.
    pub closed_channels: Vec<Value>,
    /// `listsendpays` entries: one per sendpay attempt / MPP part, as CLN lists them.
    pub payments: Vec<Value>,
    /// `listinvoices` entries.
    pub invoices: Vec<Value>,
    /// `listchainmoves` entries: funding, close, sweep and delayed outputs, plus unrelated
    /// wallet moves.
    pub chain_moves: Vec<Value>,
}

impl Ledger {
    /// The demo node's ledger anchored at the real clock.
    pub fn demo() -> Self {
        Self::demo_at(now_secs())
    }

    /// [`Ledger::demo`] anchored at a caller-supplied unix time: the standalone fake uses
    /// [`DEMO_NOW`] so repeated screenshot runs serve identical dates. Made-up data only.
    pub fn demo_at(now: u64) -> Self {
        let (h, d) = (3_600u64, 86_400u64);
        let opened_at = |at: u64| -> Vec<Value> {
            vec![
                state_change(
                    at.saturating_sub(600),
                    "DUALOPEND_OPEN_COMMITTED",
                    "DUALOPEND_AWAITING_LOCKIN",
                    "user",
                    "Sigs exchanged, waiting for lock-in",
                ),
                state_change(
                    at,
                    "DUALOPEND_AWAITING_LOCKIN",
                    "CHANNELD_NORMAL",
                    "user",
                    "Lockin complete",
                ),
            ]
        };
        let pending_open = now.saturating_sub(d);
        let pending_close = now.saturating_sub(2 * d);
        let open = |tag: u8, private, connected, htlcs, state_changes| PeerChannel {
            tag,
            outnum: 0,
            state: "CHANNELD_NORMAL",
            connected,
            private,
            total_msat: match tag {
                0xa1 => 2_000_000_000,
                0xb2 => 1_000_000_000,
                _ => 500_000_000,
            },
            to_us_msat: match tag {
                0xa1 => 1_250_000_000,
                0xb2 => 150_000_000,
                _ => 480_000_000,
            },
            // Realistic spendable amounts: Core Lightning leaves out the 1% channel reserve, the
            // offered HTLCs (`to_us_msat` still holds an offered HTLC until it is fulfilled) and,
            // as this node opened each channel, a commitment fee (5,200, 3,400 and 2,100 sats).
            spendable_msat: Some(match tag {
                0xa1 => 1_220_800_000,
                0xb2 => 136_600_000,
                _ => 472_900_000,
            }),
            receivable_msat: Some(match tag {
                0xa1 => 730_000_000,
                0xb2 => 830_000_000,
                _ => 0,
            }),
            to_self_delay: 40,
            htlcs,
            closer: None,
            scratch_txid: None,
            state_changes,
        };
        let peer_channels = vec![
            open(
                0xa1,
                false,
                true,
                vec![htlc("out", 1, 4_000_000, 900, 0x51)],
                opened_at(now.saturating_sub(15 * d)),
            )
            .json(),
            open(
                0xb2,
                true,
                true,
                vec![htlc("in", 1, 2_000_000, 901, 0x52)],
                opened_at(now.saturating_sub(14 * d)),
            )
            .json(),
            open(
                0xc3,
                false,
                false,
                Vec::new(),
                opened_at(now.saturating_sub(13 * d)),
            )
            .json(),
            // Pending opening: DUALOPEND_AWAITING_LOCKIN -> opening. Its history starts at
            // DUALOPEND_OPEN_COMMITTED: CLN records a channel's state changes only once it has
            // saved the channel.
            PeerChannel {
                tag: 0xd4,
                outnum: 1,
                state: "DUALOPEND_AWAITING_LOCKIN",
                connected: true,
                private: false,
                total_msat: 750_000_000,
                to_us_msat: 740_000_000,
                spendable_msat: None,
                receivable_msat: None,
                to_self_delay: 40,
                htlcs: Vec::new(),
                closer: None,
                scratch_txid: None,
                state_changes: vec![state_change(
                    pending_open,
                    "DUALOPEND_OPEN_COMMITTED",
                    "DUALOPEND_AWAITING_LOCKIN",
                    "user",
                    "Sigs exchanged, waiting for lock-in",
                )],
            }
            .json(),
            // Cooperative shutdown -> closing.
            PeerChannel {
                tag: 0x91,
                outnum: 0,
                state: "CHANNELD_SHUTTING_DOWN",
                connected: true,
                private: false,
                total_msat: 300_000_000,
                to_us_msat: 120_000_000,
                spendable_msat: None,
                receivable_msat: None,
                to_self_delay: 40,
                htlcs: Vec::new(),
                closer: Some("local"),
                scratch_txid: None,
                state_changes: {
                    let mut changes = opened_at(now.saturating_sub(18 * d));
                    changes.push(state_change(
                        now.saturating_sub(6 * h),
                        "CHANNELD_NORMAL",
                        "CHANNELD_SHUTTING_DOWN",
                        "user",
                        "User or plugin invoked close command",
                    ));
                    changes
                },
            }
            .json(),
            // ONCHAIN -> force_closing; our commitment closed it: closer is local,
            // scratch_txid is the close transaction (e6), and its state history never
            // reached CLOSINGD_SIGEXCHANGE.
            PeerChannel {
                tag: 0xe5,
                outnum: 0,
                state: "ONCHAIN",
                connected: false,
                private: true,
                total_msat: 300_000_000,
                to_us_msat: 120_000_000,
                spendable_msat: None,
                receivable_msat: None,
                to_self_delay: 60,
                htlcs: Vec::new(),
                closer: Some("local"),
                scratch_txid: Some(txid(0xe6)),
                state_changes: vec![
                    state_change(
                        pending_close.saturating_sub(600),
                        "CHANNELD_NORMAL",
                        "AWAITING_UNILATERAL",
                        "local",
                        "Local failure",
                    ),
                    state_change(
                        pending_close,
                        "AWAITING_UNILATERAL",
                        "FUNDING_SPEND_SEEN",
                        "local",
                        "Onchain funding spend",
                    ),
                    state_change(
                        pending_close.saturating_add(60),
                        "FUNDING_SPEND_SEEN",
                        "ONCHAIN",
                        "local",
                        "Onchain init reply",
                    ),
                ],
            }
            .json(),
            // Uncommitted local open (OPENINGD): no funding point or channel id yet, and no
            // state history; the local opener knows its amounts.
            json!({
                "peer_id": pubkey(0x71),
                "peer_connected": true,
                "channel_type": { "bits": [12, 22], "names": ["static_remotekey/even", "anchors/even"] },
                "state": "OPENINGD",
                "owner": "lightning_openingd",
                "opener": "local",
                "to_us_msat": 500_000_000u64,
                "total_msat": 500_000_000u64,
                "features": ["option_static_remotekey"],
            }),
            // Unsaved dual-funded open (DUALOPEND_OPEN_INIT) started by the peer: no funding
            // point and no amounts at all yet, and no state history.
            json!({
                "peer_id": pubkey(0x72),
                "peer_connected": true,
                "channel_type": { "bits": [12, 22], "names": ["static_remotekey/even", "anchors/even"] },
                "state": "DUALOPEND_OPEN_INIT",
                "owner": "lightning_dualopend",
                "opener": "remote",
                "lost_state": false,
                "status": [],
                "features": ["option_static_remotekey"],
            }),
        ];

        let closed_channels = vec![
            // Cooperative close (close_cause user, closer local), close txid a8, close height 120.
            closed_channel(
                0xa7,
                1,
                false,
                500_000_000,
                400_000_000,
                "user",
                Some("local"),
                &txid(0xaa),
            ),
            // Remote force close: our output is already ours and goes straight to the wallet
            // as a deposit of the close transaction's output (f7:1), with no sweep.
            closed_channel(
                0xf6,
                0,
                false,
                1_000_000_000,
                120_000_000,
                "remote",
                Some("remote"),
                &txid(0xf9),
            ),
            // Local force close: the main output is swept once (da), and the HTLC-timeout
            // output takes two transactions (dc then dd); closer local.
            closed_channel(
                0xd8,
                0,
                true,
                300_000_000,
                120_000_000,
                "local",
                Some("local"),
                &txid(0xdb),
            ),
        ];

        let payments = vec![
            payment_json(
                1,
                "complete",
                0x31,
                0,
                0,
                25_000_000,
                3_000,
                now.saturating_sub(6 * d),
                &pubkey(0xa1),
            ),
            payment_json(
                2,
                "failed",
                0x32,
                0,
                0,
                50_000_000,
                0,
                now.saturating_sub(5 * d),
                &pubkey(0xb2),
            ),
            // First MPP part of the group (payment_hash 0x33, groupid 0x77); the second part is
            // at index 6, separated by another payment and created before part 0 completes.
            payment_json(
                3,
                "complete",
                0x33,
                0x77,
                0,
                60_000_000,
                8_000,
                now.saturating_sub(4 * d),
                &pubkey(0x77),
            ),
            // Failed attempt of the group that succeeds at index 7; a different partid keeps
            // (payment_hash, partid, groupid) unique.
            payment_json(
                4,
                "failed",
                0x44,
                0,
                0,
                30_000_000,
                0,
                now.saturating_sub(4 * d).saturating_add(1),
                &pubkey(0x12),
            ),
            // Second MPP part of the group begun at index 3 (a gap at 5); created two seconds
            // later, before part 0 completes at created + 4s.
            payment_json(
                6,
                "complete",
                0x33,
                0x77,
                1,
                60_500_000,
                7_400,
                now.saturating_sub(4 * d).saturating_add(2),
                &pubkey(0x77),
            ),
            // The success of the group whose attempt failed at index 4.
            payment_json(
                7,
                "complete",
                0x44,
                0,
                1,
                30_000_000,
                12_000,
                now.saturating_sub(2 * d),
                &pubkey(0x12),
            ),
            // Pending (a gap at 8).
            payment_json(
                9,
                "pending",
                0x35,
                0x99,
                0,
                8_000_000,
                0,
                now.saturating_sub(1_200),
                &pubkey(0xb2),
            ),
        ];

        let invoices = vec![
            // Expired BOLT11 (oldest).
            invoice_json(
                1,
                "expired",
                Some(5_000_000),
                "Old quote",
                now.saturating_sub(7 * d),
                h,
                0x45,
                false,
                0,
            ),
            // Paid BOLT11 with one route hint.
            invoice_json(
                2,
                "paid",
                Some(100_000_000),
                "Coffee beans — November",
                now.saturating_sub(4 * d),
                d,
                0x41,
                false,
                1,
            ),
            // Paid to yourself (the hash payment 0x44 paid), no hints.
            invoice_json(
                3,
                "paid",
                Some(30_000_000),
                "Move to the savings channel",
                now.saturating_sub(2 * d),
                d,
                0x44,
                false,
                0,
            ),
            // Paid BOLT12 with two invoice paths.
            invoice_json(
                4,
                "paid",
                Some(2_100_000),
                "Podcast donation",
                now.saturating_sub(d),
                d,
                0x42,
                true,
                2,
            ),
            // Unpaid BOLT11 with two route hints and the long expiry (Nov 29, nine years on).
            invoice_json(
                5,
                "unpaid",
                Some(15_000_000),
                "Invoice 43 — design work",
                now.saturating_sub(2 * h),
                3288 * d,
                0x43,
                false,
                2,
            ),
            // Unpaid any-amount invoice (no amount_msat); a gap at index 6, still payable.
            invoice_json(
                7,
                "unpaid",
                None,
                "Any amount",
                now.saturating_sub(h),
                d,
                0x47,
                false,
                0,
            ),
        ];

        let chain_moves = vec![
            chain_move_json(
                1,
                "wallet",
                "deposit",
                5_000_000_000,
                0,
                now.saturating_sub(20 * d),
                &outpoint(0x01, 0),
                None,
                5_000_000_000,
                88,
            ),
            chain_move_json(
                2,
                &channel_id(0xa1, 0),
                "channel_open",
                2_000_000_000,
                0,
                now.saturating_sub(15 * d),
                &outpoint(0xa1, 0),
                None,
                2_000_000_000,
                96,
            ),
            // Remote force close: the close debit on the channel, then a wallet deposit of our
            // output on the close transaction itself (f7:1), at the close height. No
            // delayed_to_us and no sweep.
            chain_move_json(
                3,
                &channel_id(0xf6, 0),
                "channel_close",
                0,
                120_000_000,
                now.saturating_sub(12 * d),
                &outpoint(0xf6, 0),
                Some(&txid(0xf7)),
                1_000_000_000,
                100,
            ),
            chain_move_json(
                4,
                "wallet",
                "deposit",
                120_000_000,
                0,
                now.saturating_sub(12 * d).saturating_add(60),
                &outpoint(0xf7, 1),
                None,
                120_000_000,
                100,
            ),
            // Local force close: the close debits the whole 120,000-sat balance on the channel.
            // The commitment transaction d9 creates our 100,000-sat delayed main output (d9:0)
            // and our 20,000-sat HTLC-timeout output (d9:1). The main output is swept by da; the
            // HTLC-timeout transaction dc creates a time-locked output (dc:0) swept by a third
            // transaction dd. Each spent output's credit is written when it is spent, right
            // before its debit, with the creating transaction's height.
            chain_move_json(
                5,
                &channel_id(0xd8, 0),
                "channel_close",
                0,
                120_000_000,
                now.saturating_sub(10 * d),
                &outpoint(0xd8, 0),
                Some(&txid(0xd9)),
                300_000_000,
                110,
            ),
            chain_move_json(
                6,
                "wallet",
                "deposit",
                100_000_000,
                0,
                now.saturating_sub(9 * d),
                &outpoint(0xda, 0),
                None,
                100_000_000,
                113,
            ),
            chain_move_json(
                7,
                &channel_id(0xd8, 0),
                "delayed_to_us",
                100_000_000,
                0,
                now.saturating_sub(9 * d).saturating_add(1),
                &outpoint(0xd9, 0),
                None,
                100_000_000,
                110,
            ),
            chain_move_json(
                8,
                &channel_id(0xd8, 0),
                "to_wallet",
                0,
                100_000_000,
                now.saturating_sub(9 * d).saturating_add(2),
                &outpoint(0xd9, 0),
                Some(&txid(0xda)),
                100_000_000,
                113,
            ),
            // First stage of the HTLC timeout: dc spends the commitment's HTLC output (d9:1).
            chain_move_json(
                9,
                &channel_id(0xd8, 0),
                "htlc_timeout",
                20_000_000,
                0,
                now.saturating_sub(9 * d).saturating_add(4 * h),
                &outpoint(0xd9, 1),
                None,
                20_000_000,
                110,
            ),
            chain_move_json(
                10,
                &channel_id(0xd8, 0),
                "htlc_timeout",
                0,
                20_000_000,
                now.saturating_sub(9 * d).saturating_add(4 * h + 1),
                &outpoint(0xd9, 1),
                Some(&txid(0xdc)),
                20_000_000,
                115,
            ),
            // Second stage: dc's time-locked output (dc:0) is swept by dd to the wallet.
            chain_move_json(
                11,
                "wallet",
                "deposit",
                20_000_000,
                0,
                now.saturating_sub(9 * d).saturating_add(8 * h),
                &outpoint(0xdd, 0),
                None,
                20_000_000,
                118,
            ),
            chain_move_json(
                12,
                &channel_id(0xd8, 0),
                "htlc_tx",
                20_000_000,
                0,
                now.saturating_sub(9 * d).saturating_add(8 * h + 1),
                &outpoint(0xdc, 0),
                None,
                20_000_000,
                115,
            ),
            chain_move_json(
                13,
                &channel_id(0xd8, 0),
                "to_wallet",
                0,
                20_000_000,
                now.saturating_sub(9 * d).saturating_add(8 * h + 2),
                &outpoint(0xdc, 0),
                Some(&txid(0xdd)),
                20_000_000,
                118,
            ),
            // Cooperative close: our 400,000-sat output of the close transaction goes to the
            // wallet as a deposit (listed just before channel_close, as the release test shows),
            // then the close debit, then the peer's output.
            chain_move_json(
                14,
                "wallet",
                "deposit",
                400_000_000,
                0,
                now.saturating_sub(8 * d).saturating_sub(60),
                &outpoint(0xa8, 0),
                None,
                400_000_000,
                120,
            ),
            chain_move_json(
                15,
                &channel_id(0xa7, 1),
                "channel_close",
                0,
                400_000_000,
                now.saturating_sub(8 * d),
                &outpoint(0xa7, 1),
                Some(&txid(0xa8)),
                500_000_000,
                120,
            ),
            chain_move_json(
                16,
                "external",
                "to_them",
                100_000_000,
                0,
                now.saturating_sub(8 * d).saturating_add(60),
                &outpoint(0xa8, 1),
                None,
                100_000_000,
                120,
            ),
            // Pending force close: the channel_close only. Core Lightning writes delayed_to_us
            // only once the output is spent, so an outstanding one never exists.
            chain_move_json(
                17,
                &channel_id(0xe5, 0),
                "channel_close",
                0,
                120_000_000,
                now.saturating_sub(2 * d),
                &outpoint(0xe5, 0),
                Some(&txid(0xe6)),
                300_000_000,
                130,
            ),
            // A wallet spend of the original 5,000,000-sat deposit, spending all of it
            // (a gap at 18).
            chain_move_json(
                19,
                "wallet",
                "withdrawal",
                0,
                5_000_000_000,
                now.saturating_sub(d),
                &outpoint(0x01, 0),
                Some(&txid(0x02)),
                5_000_000_000,
                136,
            ),
        ];

        Ledger {
            peer_channels,
            closed_channels,
            payments,
            invoices,
            chain_moves,
        }
    }
}

// ---------- the server ----------

/// How the fake behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every call answered.
    Normal,
    /// Presents its certificate but signs the handshake with another key.
    WrongKey,
    /// Every request with a rune (even the right one) is answered "Rune is not valid".
    RefuseRune,
    /// `listpeerchannels` answers 3 MiB.
    Huge,
    /// Accepts the TLS connection, then never answers.
    Silent,
}

/// One request the fake received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub rune: String,
    pub body: String,
}

#[derive(Default)]
struct Log {
    requests: Mutex<Vec<Seen>>,
    /// Wakes the silent-mode test once a request is logged.
    seen: tokio::sync::Notify,
    targets: Mutex<Vec<String>>,
    ledger: Mutex<Ledger>,
    /// Test-only: the 1-based `/v1/decode` request that never answers (0 = none).
    #[cfg(test)]
    hold_decode: std::sync::atomic::AtomicU64,
    /// Test-only: how many `/v1/decode` requests have reached the hold check so far.
    #[cfg(test)]
    decodes: std::sync::atomic::AtomicU64,
    /// Answers given instead of the demo's, by route (`/v1/getinfo`, …).
    answers: Mutex<std::collections::HashMap<String, Value>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn record_request(log: &Log, seen: Seen) {
    lock(&log.requests).push(seen);
    log.seen.notify_one();
}

/// A running fake: its SOCKS stub, its clnrest TLS server, and what it saw.
pub struct FakeCln {
    proxy: SocketAddr,
    server: SocketAddr,
    cert: TestCert,
    rune: String,
    log: Arc<Log>,
}

impl FakeCln {
    /// Start on free loopback ports (inside a tokio runtime) with the seven-method rune.
    pub async fn start(mode: Mode) -> Self {
        Self::start_on(mode, 0, 0).await.expect("fake CLN")
    }

    /// Start accepting a rune for `methods` only (e.g. a subset that leaves out `decode`); a
    /// method outside them is answered "Rune is not valid".
    pub async fn start_with(mode: Mode, methods: &[&str]) -> Self {
        Self::start_full(mode, 0, 0, methods)
            .await
            .expect("fake CLN")
    }

    /// Start with the SOCKS stub on `proxy_port` and the TLS server on `server_port` (0 = any).
    pub async fn start_on(mode: Mode, proxy_port: u16, server_port: u16) -> std::io::Result<Self> {
        Self::start_full(mode, proxy_port, server_port, &APP_METHODS).await
    }

    async fn start_full(
        mode: Mode,
        proxy_port: u16,
        server_port: u16,
        methods: &[&str],
    ) -> std::io::Result<Self> {
        let cert = TestCert::new();
        let acceptor = cert.acceptor(mode == Mode::WrongKey);
        let rune = bake_rune(methods);
        let allowed: Arc<Vec<String>> = Arc::new(methods.iter().map(|m| m.to_string()).collect());
        let log = Arc::new(Log {
            ledger: Mutex::new(Ledger::demo()),
            ..Log::default()
        });
        let server_listener = TcpListener::bind(("127.0.0.1", server_port)).await?;
        let server = server_listener.local_addr()?;
        let (expected, server_log) = (rune.clone(), Arc::clone(&log));
        tokio::spawn(async move {
            while let Ok((tcp, _)) = server_listener.accept().await {
                let (acceptor, expected, log, allowed) = (
                    acceptor.clone(),
                    expected.clone(),
                    Arc::clone(&server_log),
                    Arc::clone(&allowed),
                );
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let service = service_fn(move |req| {
                        answer(
                            mode,
                            req,
                            expected.clone(),
                            Arc::clone(&log),
                            Arc::clone(&allowed),
                        )
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(tls), service)
                        .await;
                });
            }
        });

        let proxy_listener = TcpListener::bind(("127.0.0.1", proxy_port)).await?;
        let proxy = proxy_listener.local_addr()?;
        let proxy_log = Arc::clone(&log);
        tokio::spawn(async move {
            while let Ok((tcp, _)) = proxy_listener.accept().await {
                let log = Arc::clone(&proxy_log);
                tokio::spawn(async move {
                    let _ = serve_socks(tcp, server, CLN_PORT, &log.targets).await;
                });
            }
        });
        Ok(FakeCln {
            proxy,
            server,
            cert,
            rune,
            log,
        })
    }

    /// What to put in the config's `tor_proxy`.
    pub fn proxy(&self) -> String {
        self.proxy.to_string()
    }

    /// The TLS server itself (for a proxy elsewhere that forwards to it: the dev example).
    #[allow(dead_code)]
    pub fn server(&self) -> SocketAddr {
        self.server
    }

    /// The certificate it presents.
    pub fn cert(&self) -> &TestCert {
        &self.cert
    }

    /// The rune it accepts (the seven read methods unless started with [`FakeCln::start_with`]).
    pub fn rune(&self) -> String {
        self.rune.clone()
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> Vec<Seen> {
        lock(&self.log.requests).clone()
    }

    /// Wait until at least `count` requests have been logged (never sleeps: the fake notifies
    /// on each logged request, so the silent-mode test can wait for the request to arrive
    /// before checking that no answer comes).
    #[allow(dead_code)]
    async fn wait_for_requests(&self, count: usize) {
        loop {
            if lock(&self.log.requests).len() >= count {
                return;
            }
            self.log.seen.notified().await;
        }
    }

    /// Every SOCKS target (`name:port`) so far, in order.
    pub fn targets(&self) -> Vec<String> {
        lock(&self.log.targets).clone()
    }

    /// The channels, chain moves, payments and invoices it lists (change them: the next request
    /// reads the change).
    pub fn ledger(&self) -> MutexGuard<'_, Ledger> {
        lock(&self.log.ledger)
    }

    /// What `route` (e.g. `/v1/getinfo`) answers from now on, instead of the demo's.
    #[allow(dead_code)]
    pub fn set_answer(&self, route: &str, body: Value) {
        lock(&self.log.answers).insert(route.to_string(), body);
    }

    /// Test-only: never answer the `nth` `/v1/decode` request (1-based; 0 = none). Earlier
    /// decode requests are answered normally, so a test can hold a history sync exactly after
    /// `nth - 1` decodes without a delay.
    #[cfg(test)]
    pub fn hold_decode(&self, nth: u64) {
        self.log
            .hold_decode
            .store(nth, std::sync::atomic::Ordering::SeqCst);
    }
}

fn json_response(status: StatusCode, body: String) -> Response<String> {
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        "application/json".parse().expect("header"),
    );
    response
}

/// An error in clnrest's shape: `{"code": …, "message": …}`.
fn rpc_error(status: StatusCode, code: i64, message: &str) -> Response<String> {
    json_response(
        status,
        json!({ "code": code, "message": message }).to_string(),
    )
}

/// One forward page asked for under D62's contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Page {
    start: u64,
    limit: u32,
}

/// Parse `index`, `start` and `limit` under D62 §4: only `created`, `start` inclusive and
/// 1-based (`offset + 1`), `limit` a positive maximum; no other parameter (so no `reversed`).
fn page_params(params: &Map<String, Value>) -> Result<Page, String> {
    if let Some(key) = params
        .keys()
        .find(|k| !matches!(k.as_str(), "index" | "start" | "limit"))
    {
        return Err(format!(
            "unexpected parameter `{key}`: paging takes only index=created, start and limit"
        ));
    }
    match params.get("index") {
        Some(Value::String(value)) if value == "created" => {}
        Some(Value::String(value)) => {
            return Err(format!(
                "index `{value}` is outside the created-index forward paging contract"
            ));
        }
        Some(_) => return Err("index must be the string `created`".into()),
        None => return Err("paging requires index=created, start and limit".into()),
    }
    let start = match params.get("start") {
        Some(Value::Number(n)) => n.as_u64().ok_or("start must be an integer")?,
        Some(_) => return Err("start must be an integer".into()),
        None => return Err("paging requires index=created, start and limit".into()),
    };
    if start == 0 {
        return Err("start is inclusive and 1-based: ask offset + 1".into());
    }
    let limit = match params.get("limit") {
        Some(Value::Number(n)) => n.as_u64().ok_or("limit must be an integer")?,
        Some(_) => return Err("limit must be an integer".into()),
        None => return Err("paging requires index=created, start and limit".into()),
    };
    if limit == 0 || limit > u64::from(u32::MAX) {
        return Err("limit must be a positive u32".into());
    }
    Ok(Page {
        start,
        limit: limit as u32,
    })
}

/// A method with no request parameters (`getinfo`, the channel lists).
fn no_params(params: &Map<String, Value>) -> Result<(), String> {
    match params.keys().next() {
        Some(key) => Err(format!("unexpected parameter `{key}`")),
        None => Ok(()),
    }
}

/// `decode` takes one `string`.
fn decode_params(params: &Map<String, Value>) -> Result<String, String> {
    if let Some(key) = params.keys().find(|k| k.as_str() != "string") {
        return Err(format!("unexpected parameter `{key}`"));
    }
    match params.get("string") {
        Some(Value::String(value)) => Ok(value.clone()),
        Some(_) => Err("string must be an invoice string".into()),
        None => Err("decode requires a string".into()),
    }
}

/// The `created_index` of one paged entry (0 for a malformed one, never a panic).
fn entry_index(value: &Value) -> u64 {
    value
        .get("created_index")
        .and_then(Value::as_u64)
        .unwrap_or(0)
}

/// A page of `list`: ascending `created_index`, inclusive `start`, gaps allowed, at most `limit`.
fn page_of(list: &[Value], page: Page) -> Vec<Value> {
    let mut sorted: Vec<&Value> = list.iter().collect();
    sorted.sort_by_key(|value| entry_index(value));
    sorted
        .into_iter()
        .filter(|value| entry_index(value) >= page.start)
        .take(page.limit as usize)
        .cloned()
        .collect()
}

/// Answer one request like clnrest would (D62 §1 and §4).
async fn answer(
    mode: Mode,
    req: Request<Incoming>,
    expected: String,
    log: Arc<Log>,
    allowed: Arc<Vec<String>>,
) -> Result<Response<String>, Infallible> {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let rune = req
        .headers()
        .get("rune")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = match Limited::new(req.into_body(), MAX_BODY_SIZE).collect().await {
        Ok(collected) => collected.to_bytes(),
        Err(_) => {
            record_request(
                &log,
                Seen {
                    method: method.to_string(),
                    path: path.clone(),
                    rune: rune.clone(),
                    body: String::new(),
                },
            );
            let message =
                format!("Request body exceeds the maximum allowed size of {MAX_BODY_SIZE} bytes");
            return Ok(rpc_error(StatusCode::PAYLOAD_TOO_LARGE, -32600, &message));
        }
    };
    let body_text = String::from_utf8_lossy(&body).into_owned();
    record_request(
        &log,
        Seen {
            method: method.to_string(),
            path: path.clone(),
            rune: rune.clone(),
            body: body_text.clone(),
        },
    );
    if mode == Mode::Silent {
        std::future::pending::<()>().await;
    }
    #[cfg(test)]
    {
        use std::sync::atomic::Ordering::SeqCst;
        if path == "/v1/decode"
            && log.decodes.fetch_add(1, SeqCst) + 1 == log.hold_decode.load(SeqCst)
        {
            std::future::pending::<()>().await;
        }
    }

    let Some(rpc_method) = path.strip_prefix("/v1/") else {
        return Ok(rpc_error(StatusCode::NOT_FOUND, -32601, "Path not found"));
    };
    if method != hyper::Method::POST {
        return Ok(rpc_error(
            StatusCode::METHOD_NOT_ALLOWED,
            -32601,
            "Path invalid, http_method must be POST for CLN methods",
        ));
    }
    if rune.is_empty() {
        return Ok(rpc_error(
            StatusCode::FORBIDDEN,
            1501,
            "Not authorized: Missing rune",
        ));
    }
    if mode == Mode::RefuseRune || rune != expected || !allowed.iter().any(|m| m == rpc_method) {
        return Ok(rpc_error(
            StatusCode::UNAUTHORIZED,
            1502,
            "Rune is not valid",
        ));
    }

    let params: Map<String, Value> = if body.is_empty() {
        Map::new()
    } else {
        match serde_json::from_slice::<Value>(&body) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                return Ok(rpc_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    -32602,
                    "params must be a JSON object",
                ));
            }
            Err(e) => {
                return Ok(rpc_error(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    -32700,
                    &format!("Could not parse JSON request: {e}"),
                ));
            }
        }
    };

    let answer: Result<Value, String> = match rpc_method {
        "getinfo" => no_params(&params).map(|()| info_json()),
        "listpeerchannels" => no_params(&params).map(|()| {
            if mode == Mode::Huge {
                Value::String("x".repeat(3 * 1024 * 1024))
            } else {
                let ledger = lock(&log.ledger);
                json!({ "channels": ledger.peer_channels.clone() })
            }
        }),
        "listclosedchannels" => no_params(&params).map(|()| {
            let ledger = lock(&log.ledger);
            json!({ "closedchannels": ledger.closed_channels.clone() })
        }),
        "listchainmoves" => page_params(&params).map(|page| {
            let ledger = lock(&log.ledger);
            json!({ "chainmoves": page_of(&ledger.chain_moves, page) })
        }),
        "listsendpays" => page_params(&params).map(|page| {
            let ledger = lock(&log.ledger);
            json!({ "payments": page_of(&ledger.payments, page) })
        }),
        "listinvoices" => page_params(&params).map(|page| {
            let ledger = lock(&log.ledger);
            json!({ "invoices": page_of(&ledger.invoices, page) })
        }),
        "decode" => decode_params(&params).and_then(|invoice| {
            decode_invoice(&invoice)
                .ok_or_else(|| "could not decode the invoice string".to_string())
        }),
        other => Err(format!("unsupported method `{other}`")),
    };
    let body = match answer {
        Ok(body) => body,
        Err(message) => {
            return Ok(rpc_error(
                StatusCode::INTERNAL_SERVER_ERROR,
                -32602,
                &message,
            ));
        }
    };
    if let Some(answer) = lock(&log.answers).get(&path).cloned() {
        return Ok(json_response(StatusCode::CREATED, answer.to_string()));
    }
    Ok(json_response(StatusCode::CREATED, body.to_string()))
}

// ---------- tests ----------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chain::socks5;
    use crate::lightning::history::MAX_EXPIRY;
    use crate::lightning::tls;
    use crate::testing::fake_electrum::FAKE_ONION;
    use crate::testing::fake_lnd::LND_PORT;
    use http_body_util::Full;
    use hyper::body::Bytes;
    use hyper::header;
    use rustls::pki_types::ServerName;
    use std::collections::{HashMap, HashSet};
    use std::time::Duration;
    use tokio_rustls::TlsConnector;

    struct Answer {
        status: StatusCode,
        content_type: String,
        body: String,
    }

    impl Answer {
        fn json(&self) -> Value {
            serde_json::from_str(&self.body).expect("a JSON answer")
        }
    }

    /// One request through the SOCKS stub and TLS, with the app's own handshake and verifier.
    async fn request(
        fake: &FakeCln,
        method: hyper::Method,
        path: &str,
        rune: Option<&str>,
        body: Option<Value>,
    ) -> Result<Answer, String> {
        let proxy = fake.proxy();
        let tcp = tokio::task::spawn_blocking(move || -> Result<std::net::TcpStream, String> {
            let mut tcp =
                socks5::connect_proxy(&proxy, Duration::from_secs(5)).map_err(|e| e.to_string())?;
            socks5::handshake(&mut tcp, FAKE_ONION, CLN_PORT).map_err(|e| e.to_string())?;
            Ok(tcp)
        })
        .await
        .map_err(|e| e.to_string())??;
        tcp.set_nonblocking(true).map_err(|e| e.to_string())?;
        let tcp = tokio::net::TcpStream::from_std(tcp).map_err(|e| e.to_string())?;
        let config = tls::client_config(FAKE_ONION, Some(fake.cert().der.clone()))?;
        let connector = TlsConnector::from(Arc::new(config));
        let name = ServerName::try_from(FAKE_ONION.to_string()).map_err(|e| e.to_string())?;
        let tls = connector
            .connect(name, tcp)
            .await
            .map_err(|e| e.to_string())?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tls))
            .await
            .map_err(|e| e.to_string())?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let mut builder = hyper::Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, format!("{FAKE_ONION}:{CLN_PORT}"))
            .header(header::ACCEPT, "application/json");
        if let Some(rune) = rune {
            builder = builder.header("rune", rune);
        }
        let payload = body
            .map(|body| Bytes::from(body.to_string()))
            .unwrap_or_default();
        let request = builder
            .body(Full::new(payload))
            .map_err(|e| e.to_string())?;
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| e.to_string())?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = Limited::new(response.into_body(), 4 * 1024 * 1024)
            .collect()
            .await
            .map_err(|e| e.to_string())?
            .to_bytes();
        Ok(Answer {
            status,
            content_type,
            body: String::from_utf8_lossy(&body).into_owned(),
        })
    }

    /// A POST with the fake's rune and a JSON body.
    async fn post(fake: &FakeCln, path: &str, body: Value) -> Answer {
        let rune = fake.rune();
        request(fake, hyper::Method::POST, path, Some(&rune), Some(body))
            .await
            .expect("the fake answers")
    }

    #[tokio::test]
    async fn speaks_clnrest_over_local_tls_behind_the_socks_stub() {
        let fake = FakeCln::start(Mode::Normal).await;
        let answer = post(&fake, "/v1/getinfo", json!({})).await;
        assert_eq!(answer.status, StatusCode::CREATED, "clnrest answers 201");
        assert_eq!(answer.content_type, "application/json");
        assert_eq!(answer.json(), info_json());
        assert_eq!(
            fake.targets(),
            vec![format!("{FAKE_ONION}:{CLN_PORT}")],
            "the onion name alone, on the clnrest port"
        );
        let seen = fake.requests();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].path, "/v1/getinfo");
        assert_eq!(seen[0].rune, fake.rune());
        assert_eq!(seen[0].body, "{}");
        assert_eq!(fake.rune(), app_rune(), "the seven-method rune");
    }

    #[tokio::test]
    async fn the_shared_stub_refuses_other_ports() {
        let fake = FakeCln::start(Mode::Normal).await;
        let proxy = fake.proxy();
        let error = tokio::task::spawn_blocking(move || {
            let mut tcp =
                socks5::connect_proxy(&proxy, Duration::from_secs(5)).map_err(|e| e.to_string())?;
            socks5::handshake(&mut tcp, FAKE_ONION, LND_PORT).map_err(|e| e.to_string())
        })
        .await
        .expect("the blocking task");
        let error = error.expect_err("another port is host unreachable");
        assert!(error.contains("host unreachable"), "{error}");
    }

    #[tokio::test]
    async fn wrong_key_fails_the_tls_handshake() {
        let fake = FakeCln::start(Mode::WrongKey).await;
        let error = request(
            &fake,
            hyper::Method::POST,
            "/v1/getinfo",
            Some(&fake.rune()),
            Some(json!({})),
        )
        .await;
        assert!(error.is_err(), "the handshake must fail");
        assert!(fake.requests().is_empty(), "no request was sent");
    }

    #[tokio::test]
    async fn refuses_a_missing_or_wrong_rune() {
        let fake = FakeCln::start(Mode::Normal).await;
        let missing = request(
            &fake,
            hyper::Method::POST,
            "/v1/getinfo",
            None,
            Some(json!({})),
        )
        .await
        .expect("an answer");
        assert_eq!(missing.status, StatusCode::FORBIDDEN);
        assert_eq!(missing.json()["code"], 1501);
        assert_eq!(missing.json()["message"], "Not authorized: Missing rune");

        let other = bake_rune(&APP_METHODS[..6]);
        assert_ne!(other, fake.rune());
        for wrong in ["not-a-rune", other.as_str(), "%%%%"] {
            let answer = request(
                &fake,
                hyper::Method::POST,
                "/v1/getinfo",
                Some(wrong),
                Some(json!({})),
            )
            .await
            .expect("an answer");
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{wrong}");
            assert_eq!(answer.json()["code"], 1502, "{wrong}");
            assert_eq!(answer.json()["message"], "Rune is not valid", "{wrong}");
        }

        let refusing = FakeCln::start(Mode::RefuseRune).await;
        let answer = post(&refusing, "/v1/getinfo", json!({})).await;
        assert_eq!(answer.status, StatusCode::UNAUTHORIZED);
        assert_eq!(answer.json()["code"], 1502);

        // A subset rune allows only its own methods; the seven-method rune is not it.
        let subset = FakeCln::start_with(Mode::Normal, &APP_METHODS[..1]).await;
        assert_eq!(
            post(&subset, "/v1/getinfo", json!({})).await.status,
            StatusCode::CREATED
        );
        let denied = post(
            &subset,
            "/v1/listinvoices",
            json!({"index": "created", "start": 1, "limit": 1}),
        )
        .await;
        assert_eq!(denied.status, StatusCode::UNAUTHORIZED);
        assert_eq!(denied.json()["code"], 1502);
    }

    #[tokio::test]
    async fn refuses_a_non_read_method_and_non_post() {
        let fake = FakeCln::start(Mode::Normal).await;
        let rune = fake.rune();
        // GET is not clnrest's method, even with the right rune.
        let get = request(&fake, hyper::Method::GET, "/v1/getinfo", Some(&rune), None)
            .await
            .expect("an answer");
        assert_eq!(get.status, StatusCode::METHOD_NOT_ALLOWED);
        assert_eq!(get.json()["code"], -32601);
        assert_eq!(
            get.json()["message"],
            "Path invalid, http_method must be POST for CLN methods"
        );

        // A write method, and reads outside D62's seven, are refused by the rune.
        for (path, body) in [
            (
                "/v1/pay",
                json!({"bolt11": "lnbc1fake", "amount_msat": 1_000}),
            ),
            ("/v1/invoice", json!({"amount_msat": 1_000, "label": "x"})),
            ("/v1/close", json!({"id": pubkey(0xa1)})),
            ("/v1/listpays", json!({})),
            ("/v1/listfunds", json!({})),
        ] {
            let answer = request(&fake, hyper::Method::POST, path, Some(&rune), Some(body))
                .await
                .expect("an answer");
            assert_eq!(answer.status, StatusCode::UNAUTHORIZED, "{path}");
            assert_eq!(answer.json()["code"], 1502, "{path}");
            assert_eq!(answer.json()["message"], "Rune is not valid", "{path}");
        }
        // Missing rune is still told apart from a wrong one on a write method.
        let no_rune = request(&fake, hyper::Method::POST, "/v1/pay", None, Some(json!({})))
            .await
            .expect("an answer");
        assert_eq!(no_rune.status, StatusCode::FORBIDDEN);
        assert_eq!(no_rune.json()["code"], 1501);

        // Only /v1/ paths exist.
        let path = request(
            &fake,
            hyper::Method::POST,
            "/api/getinfo",
            Some(&rune),
            Some(json!({})),
        )
        .await
        .expect("an answer");
        assert_eq!(path.status, StatusCode::NOT_FOUND);
        assert_eq!(path.json()["code"], -32601);
    }

    #[tokio::test]
    async fn refuses_paging_outside_the_contract() {
        let fake = FakeCln::start(Mode::Normal).await;
        for path in ["/v1/listchainmoves", "/v1/listsendpays", "/v1/listinvoices"] {
            for (name, body) in [
                ("no paging", json!({})),
                ("no index", json!({"start": 1, "limit": 2})),
                ("no start", json!({"index": "created", "limit": 2})),
                ("no limit", json!({"index": "created", "start": 1})),
                (
                    "updated index",
                    json!({"index": "updated", "start": 1, "limit": 2}),
                ),
                (
                    "start 0",
                    json!({"index": "created", "start": 0, "limit": 2}),
                ),
                (
                    "limit 0",
                    json!({"index": "created", "start": 1, "limit": 0}),
                ),
                (
                    "reversed",
                    json!({"index": "created", "start": 1, "limit": 2, "reversed": true}),
                ),
                (
                    "negative limit",
                    json!({"index": "created", "start": 1, "limit": -1}),
                ),
                (
                    "string start",
                    json!({"index": "created", "start": "1", "limit": 2}),
                ),
            ] {
                let answer = post(&fake, path, body).await;
                assert_eq!(
                    answer.status,
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "{path} {name}"
                );
                assert_eq!(answer.json()["code"], -32602, "{path} {name}");
            }
        }
        // Other CLN filters are no part of this contract either.
        for (path, body) in [
            (
                "/v1/listsendpays",
                json!({"index": "created", "start": 1, "limit": 2, "status": "failed"}),
            ),
            (
                "/v1/listinvoices",
                json!({"index": "created", "start": 1, "limit": 2, "label": "x"}),
            ),
        ] {
            let answer = post(&fake, path, body).await;
            assert_eq!(answer.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(answer.json()["code"], -32602);
        }
    }

    #[tokio::test]
    async fn pages_forward_inclusively_with_gaps_and_limits() {
        let fake = FakeCln::start(Mode::Normal).await;
        // Invoices: indexes 1, 2, 3, 4, 5, 7 (a gap at 6).
        let first = post(
            &fake,
            "/v1/listinvoices",
            json!({"index": "created", "start": 1, "limit": 2}),
        )
        .await;
        assert_eq!(first.status, StatusCode::CREATED);
        let indexes: Vec<u64> = first.json()["invoices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(entry_index)
            .collect();
        assert_eq!(indexes, vec![1, 2]);
        // Inclusive: start=2 includes index 2 again (D62's sendpay test pins this).
        let second = post(
            &fake,
            "/v1/listinvoices",
            json!({"index": "created", "start": 2, "limit": 2}),
        )
        .await;
        let indexes: Vec<u64> = second.json()["invoices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(entry_index)
            .collect();
        assert_eq!(indexes, vec![2, 3]);
        // Gap: after 5 comes 7; the short page says there is no more.
        let after = post(
            &fake,
            "/v1/listinvoices",
            json!({"index": "created", "start": 5, "limit": 5}),
        )
        .await;
        let indexes: Vec<u64> = after.json()["invoices"]
            .as_array()
            .expect("a list")
            .iter()
            .map(entry_index)
            .collect();
        assert_eq!(indexes, vec![5, 7]);
        let empty = post(
            &fake,
            "/v1/listinvoices",
            json!({"index": "created", "start": 8, "limit": 5}),
        )
        .await;
        assert_eq!(empty.json()["invoices"], json!([]));

        // Payments: indexes 1, 2, 3, 4, 6, 7, 9 (gaps at 5 and 8).
        let page = post(
            &fake,
            "/v1/listsendpays",
            json!({"index": "created", "start": 7, "limit": 2}),
        )
        .await;
        let indexes: Vec<u64> = page.json()["payments"]
            .as_array()
            .expect("a list")
            .iter()
            .map(entry_index)
            .collect();
        assert_eq!(indexes, vec![7, 9]);

        // Chain moves: indexes 1 to 17 and 19 (a gap at 18).
        let page = post(
            &fake,
            "/v1/listchainmoves",
            json!({"index": "created", "start": 16, "limit": 3}),
        )
        .await;
        let indexes: Vec<u64> = page.json()["chainmoves"]
            .as_array()
            .expect("a list")
            .iter()
            .map(entry_index)
            .collect();
        assert_eq!(indexes, vec![16, 17, 19]);
    }

    #[tokio::test]
    async fn serves_a_made_up_ledger_and_every_read() {
        let fake = FakeCln::start(Mode::Normal).await;
        *fake.ledger() = Ledger::demo_at(DEMO_NOW);
        let now = DEMO_NOW;
        let (h, d) = (3_600u64, 86_400u64);

        // Channels: open, saved pending (opening, closing, force closing), uncommitted/unsaved
        // opens and closed.
        let channels = post(&fake, "/v1/listpeerchannels", json!({})).await.json();
        let channels = channels["channels"].as_array().expect("channels").clone();
        let states: HashSet<&str> = channels
            .iter()
            .filter_map(|c| c.get("state").and_then(Value::as_str))
            .collect();
        for state in [
            "CHANNELD_NORMAL",
            "DUALOPEND_AWAITING_LOCKIN",
            "CHANNELD_SHUTTING_DOWN",
            "ONCHAIN",
            "OPENINGD",
            "DUALOPEND_OPEN_INIT",
        ] {
            assert!(states.contains(state), "{state} missing");
        }
        assert_eq!(
            channels.len(),
            8,
            "3 open + 3 saved pending + 2 uncommitted/unsaved"
        );
        let uncommitted = channels
            .iter()
            .find(|c| c["state"] == "OPENINGD")
            .expect("uncommitted open");
        assert!(uncommitted.get("funding_txid").is_none(), "{uncommitted}");
        assert!(uncommitted.get("channel_id").is_none(), "{uncommitted}");
        assert_eq!(uncommitted["to_us_msat"], 500_000_000);
        let unsaved = channels
            .iter()
            .find(|c| c["state"] == "DUALOPEND_OPEN_INIT")
            .expect("unsaved open");
        assert!(unsaved.get("funding_txid").is_none(), "{unsaved}");
        assert!(unsaved.get("total_msat").is_none(), "{unsaved}");
        assert!(unsaved.get("to_us_msat").is_none(), "{unsaved}");
        assert_eq!(
            channels
                .iter()
                .filter(|c| c["state"] == "CHANNELD_NORMAL")
                .count(),
            3
        );
        assert_eq!(
            channels
                .iter()
                .filter(|c| c["state"] == "CHANNELD_NORMAL" && c["peer_connected"] == true)
                .count(),
            2
        );
        let htlcs: Vec<&str> = channels
            .iter()
            .filter_map(|c| c["htlcs"].as_array())
            .flatten()
            .filter_map(|h| h["direction"].as_str())
            .collect();
        assert!(htlcs.contains(&"out") && htlcs.contains(&"in"));

        let closed = post(&fake, "/v1/listclosedchannels", json!({}))
            .await
            .json();
        let closed = closed["closedchannels"].as_array().expect("closed").clone();
        assert_eq!(closed.len(), 3);
        let causes: HashSet<&str> = closed
            .iter()
            .filter_map(|c| c.get("close_cause").and_then(Value::as_str))
            .collect();
        assert_eq!(causes, HashSet::from(["user", "remote", "local"]));
        let channel_ids: HashSet<String> = channels
            .iter()
            .chain(closed.iter())
            .filter_map(|c| c["channel_id"].as_str().map(String::from))
            .collect();
        assert_eq!(channel_ids.len(), 9, "every channel has its own id");

        // Payments: every status, MPP parts and an earlier failed attempt in one group.
        let payments = post(
            &fake,
            "/v1/listsendpays",
            json!({"index": "created", "start": 1, "limit": 100}),
        )
        .await
        .json();
        let payments = payments["payments"].as_array().expect("payments").clone();
        let statuses: HashSet<&str> = payments
            .iter()
            .filter_map(|p| p["status"].as_str())
            .collect();
        assert_eq!(
            statuses,
            HashSet::from(["complete", "failed", "pending"]),
            "every status"
        );
        let mpp: Vec<&Value> = payments
            .iter()
            .filter(|p| p["payment_hash"] == payments[2]["payment_hash"] && p["groupid"] == 0x77)
            .collect();
        assert_eq!(mpp.len(), 2, "two MPP parts");
        assert_ne!(mpp[0]["partid"], mpp[1]["partid"]);
        assert_eq!(payments[0]["created_index"], 1);
        let self_group: Vec<&Value> = payments
            .iter()
            .filter(|p| p["payment_hash"] == payments[3]["payment_hash"] && p["groupid"] == 0)
            .collect();
        assert_eq!(self_group.len(), 2, "a failed attempt and a complete one");
        assert!(self_group.iter().any(|p| p["status"] == "failed"));
        assert!(self_group.iter().any(|p| p["status"] == "complete"));

        // Invoices: every status, BOLT11 and BOLT12, hints and an any-amount invoice.
        let invoices = post(
            &fake,
            "/v1/listinvoices",
            json!({"index": "created", "start": 1, "limit": 100}),
        )
        .await
        .json();
        let invoices = invoices["invoices"].as_array().expect("invoices").clone();
        let statuses: HashSet<&str> = invoices
            .iter()
            .filter_map(|i| i["status"].as_str())
            .collect();
        assert_eq!(statuses, HashSet::from(["paid", "unpaid", "expired"]));
        assert!(invoices.iter().any(|i| i.get("bolt12").is_some()));
        let any_amount = invoices
            .iter()
            .find(|i| i["description"] == "Any amount")
            .expect("any-amount invoice");
        assert!(any_amount.get("amount_msat").is_none());
        let coffee = invoices
            .iter()
            .find(|i| i["description"] == "Coffee beans — November")
            .expect("paid BOLT11");
        let bolt11 = coffee["bolt11"].as_str().expect("BOLT11");
        let decoded = post(&fake, "/v1/decode", json!({"string": bolt11})).await;
        assert_eq!(decoded.status, StatusCode::CREATED);
        let decoded = decoded.json();
        assert_eq!(decoded["type"], "bolt11 invoice");
        assert_eq!(decoded["valid"], true);
        assert_eq!(decoded["created_at"], now - 4 * d);
        assert_eq!(decoded["payment_hash"], coffee["payment_hash"]);
        assert_eq!(decoded["routes"].as_array().expect("routes").len(), 1);
        let podcast = invoices
            .iter()
            .find(|i| i["description"] == "Podcast donation")
            .expect("paid BOLT12");
        let bolt12 = podcast["bolt12"].as_str().expect("BOLT12");
        let decoded = post(&fake, "/v1/decode", json!({"string": bolt12}))
            .await
            .json();
        assert_eq!(decoded["type"], "bolt12 invoice");
        assert_eq!(decoded["valid"], true);
        assert_eq!(decoded["invoice_created_at"], now - d);
        assert_eq!(decoded["invoice_payment_hash"], podcast["payment_hash"]);
        assert_eq!(decoded["invoice_paths"].as_array().expect("paths").len(), 2);
        assert!(decoded.get("routes").is_none());
        let design = invoices
            .iter()
            .find(|i| i["description"] == "Invoice 43 — design work")
            .expect("unpaid BOLT11 with hints");
        let hints = design["bolt11"].as_str().expect("BOLT11");
        let decoded = post(&fake, "/v1/decode", json!({"string": hints}))
            .await
            .json();
        assert_eq!(decoded["created_at"], now - 2 * h);
        assert_eq!(decoded["routes"].as_array().expect("routes").len(), 2);
        let bad = post(&fake, "/v1/decode", json!({"string": "not-an-invoice"})).await;
        assert_eq!(bad.status, StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(bad.json()["code"], -32602);
        let missing = post(&fake, "/v1/decode", json!({})).await;
        assert_eq!(missing.json()["code"], -32602);

        // Chain moves: funding, close, sweeps, delayed output and unrelated moves.
        let moves = post(
            &fake,
            "/v1/listchainmoves",
            json!({"index": "created", "start": 1, "limit": 100}),
        )
        .await
        .json();
        let moves = moves["chainmoves"].as_array().expect("moves").clone();
        let tags: HashSet<&str> = moves
            .iter()
            .filter_map(|m| m["primary_tag"].as_str())
            .collect();
        for tag in [
            "deposit",
            "withdrawal",
            "channel_open",
            "channel_close",
            "to_wallet",
            "htlc_timeout",
            "htlc_tx",
            "delayed_to_us",
            "to_them",
        ] {
            assert!(tags.contains(tag), "{tag} missing");
        }
        let closes: Vec<&Value> = moves
            .iter()
            .filter(|m| m["primary_tag"] == "channel_close")
            .collect();
        assert_eq!(closes.len(), 4, "three closed + one pending force close");
        for close in &closes {
            let account = close["account_id"].as_str().expect("account id");
            assert!(
                channel_ids.contains(account),
                "a close names its channel_id"
            );
            assert!(close["spending_txid"].is_string());
        }
        // Remote force close: our output goes straight to the wallet as a deposit on the
        // close transaction itself; the channel account has no delayed_to_us and no sweep.
        let f6 = channel_id(0xf6, 0);
        let close_f7 = moves
            .iter()
            .find(|m| m["primary_tag"] == "channel_close" && m["spending_txid"] == txid(0xf7))
            .expect("close f7");
        assert_eq!(close_f7["account_id"], f6);
        let close_tx = close_f7["spending_txid"].as_str().expect("txid");
        let remote_deposit = moves
            .iter()
            .find(|m| {
                m["account_id"] == "wallet"
                    && m["primary_tag"] == "deposit"
                    && m["utxo"].as_str().is_some_and(|u| u.starts_with(close_tx))
            })
            .expect("the remote close output's wallet deposit");
        assert_eq!(remote_deposit["blockheight"], close_f7["blockheight"]);
        assert_eq!(remote_deposit["credit_msat"], 120_000_000);
        assert!(
            moves.iter().filter(|m| m["account_id"] == f6).all(|m| {
                m["primary_tag"] != "delayed_to_us" && m["primary_tag"] != "to_wallet"
            })
        );
        let e5 = channel_id(0xe5, 0);
        assert!(
            moves
                .iter()
                .any(|m| m["account_id"].as_str() == Some(e5.as_str())
                    && m["primary_tag"] == "channel_close"),
            "the pending force close's channel_close"
        );
        assert!(
            moves
                .iter()
                .filter(|m| m["account_id"].as_str() == Some(e5.as_str()))
                .all(|m| m["primary_tag"] != "delayed_to_us"),
            "no outstanding delayed_to_us"
        );
        let delayed: Vec<&Value> = moves
            .iter()
            .filter(|m| m["primary_tag"] == "delayed_to_us")
            .collect();
        assert!(!delayed.is_empty(), "a delayed_to_us credit");
        for credit in delayed {
            assert!(
                moves.iter().any(|s| s["account_id"] == credit["account_id"]
                    && s["utxo"] == credit["utxo"]
                    && s.get("spending_txid").is_some()),
                "unspent delayed_to_us: {credit}"
            );
        }
        assert!(moves.iter().all(|m| m["extra_tags"].is_array()));

        // Sweeps: each is a channel-account debit of the spent output, after the credit of
        // the same utxo on that channel (written when spent). A to_wallet sweep's output is a
        // wallet deposit; an htlc_timeout sweep's output is time-locked again and swept by a
        // later to_wallet.
        let sweeps: Vec<&Value> = moves
            .iter()
            .filter(|m| {
                m.get("spending_txid").is_some()
                    && matches!(
                        m["primary_tag"].as_str(),
                        Some("to_wallet" | "htlc_timeout")
                    )
            })
            .collect();
        assert_eq!(sweeps.len(), 3, "two to_wallet sweeps and one htlc_timeout");
        let tags: HashSet<&str> = sweeps
            .iter()
            .filter_map(|m| m["primary_tag"].as_str())
            .collect();
        assert_eq!(tags, HashSet::from(["to_wallet", "htlc_timeout"]));
        for sweep in sweeps {
            let account = sweep["account_id"].as_str().expect("account id");
            assert!(channel_ids.contains(account), "a sweep's channel account");
            assert_eq!(sweep["credit_msat"], 0, "{sweep}");
            assert_eq!(sweep["debit_msat"], sweep["output_msat"], "{sweep}");
            let utxo = sweep["utxo"].as_str().expect("utxo");
            let credit = moves
                .iter()
                .find(|m| {
                    m["account_id"].as_str() == Some(account)
                        && m["utxo"].as_str() == Some(utxo)
                        && m.get("spending_txid").is_none()
                        && m["credit_msat"] == sweep["output_msat"]
                })
                .expect("the spent output's credit on the same channel account");
            assert_eq!(credit["debit_msat"], 0);
            let sweep_txid = sweep["spending_txid"].as_str().expect("spending txid");
            if sweep["primary_tag"] == "to_wallet" {
                let deposit = moves
                    .iter()
                    .find(|m| {
                        m["account_id"] == "wallet"
                            && m["primary_tag"] == "deposit"
                            && m["utxo"]
                                .as_str()
                                .is_some_and(|utxo| utxo.starts_with(sweep_txid))
                    })
                    .expect("the swept output's wallet deposit");
                assert_eq!(deposit["credit_msat"], sweep["output_msat"]);
            }
        }

        // An override replaces the demo's answer.
        fake.set_answer("/v1/getinfo", json!({"alias": "override"}));
        let overridden = post(&fake, "/v1/getinfo", json!({})).await.json();
        assert_eq!(overridden["alias"], "override");
    }

    #[test]
    fn remote_close_has_no_channel_sweep() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw_remote = false;
        for c in l.closed_channels.iter().filter(|c| c["closer"] == "remote") {
            saw_remote = true;
            let moves: Vec<&Value> = l
                .chain_moves
                .iter()
                .filter(|m| m["account_id"] == c["channel_id"])
                .collect();
            let close = moves
                .iter()
                .find(|m| m["primary_tag"] == "channel_close")
                .expect("close");
            assert!(moves.iter().all(|m| m["primary_tag"] != "delayed_to_us"));
            assert!(moves.iter().all(|m| m["primary_tag"] != "to_wallet"));
            let close_tx = close["spending_txid"].as_str().expect("close tx");
            assert!(l.chain_moves.iter().any(|m| {
                m["account_id"] == "wallet"
                    && m["primary_tag"] == "deposit"
                    && m["utxo"].as_str().is_some_and(|u| u.starts_with(close_tx))
            }));
        }
        assert!(saw_remote, "a remote force close");
    }

    #[test]
    fn cooperative_close_pays_the_wallet() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for c in l
            .closed_channels
            .iter()
            .filter(|c| c["close_cause"] == "user")
        {
            saw = true;
            let close = l
                .chain_moves
                .iter()
                .find(|m| m["account_id"] == c["channel_id"] && m["primary_tag"] == "channel_close")
                .expect("close");
            let close_tx = close["spending_txid"].as_str().expect("close tx");
            assert!(
                l.chain_moves.iter().any(|m| {
                    m["account_id"] == "wallet"
                        && m["primary_tag"] == "deposit"
                        && m["utxo"].as_str().is_some_and(|u| u.starts_with(close_tx))
                }),
                "{close}"
            );
        }
        assert!(saw, "a cooperative close");
    }

    #[test]
    fn force_close_pays_back_no_more_than_the_close() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for c in &l.closed_channels {
            let moves: Vec<&Value> = l
                .chain_moves
                .iter()
                .filter(|m| m["account_id"] == c["channel_id"])
                .collect();
            let close = moves
                .iter()
                .find(|m| m["primary_tag"] == "channel_close")
                .expect("close");
            saw = true;
            // `htlc_tx` is left out: it is the same money as `htlc_timeout`, one transaction
            // later.
            let back: u64 = moves
                .iter()
                .filter(|m| {
                    m["primary_tag"] == "delayed_to_us"
                        || (m["primary_tag"] == "htlc_timeout" && m.get("spending_txid").is_none())
                })
                .filter_map(|m| m["credit_msat"].as_u64())
                .sum();
            assert!(
                back <= close["debit_msat"].as_u64().expect("debit"),
                "{back}: {close}"
            );
        }
        assert!(saw, "a closed channel");
    }

    #[test]
    fn htlc_timeout_output_is_swept_by_a_second_transaction() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for m in l
            .chain_moves
            .iter()
            .filter(|m| m["primary_tag"] == "htlc_timeout" && m.get("spending_txid").is_some())
        {
            saw = true;
            let htlc_tx = m["spending_txid"].as_str().expect("txid");
            assert!(
                l.chain_moves
                    .iter()
                    .any(|s| s["account_id"] == m["account_id"]
                        && s["primary_tag"] == "to_wallet"
                        && s["utxo"].as_str().is_some_and(|u| u.starts_with(htlc_tx))),
                "{m}"
            );
        }
        assert!(saw, "an htlc_timeout sweep");
    }

    #[test]
    fn credit_is_written_when_spent() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for (i, debit) in l.chain_moves.iter().enumerate().filter(|(_, m)| {
            m.get("spending_txid").is_some()
                && matches!(
                    m["primary_tag"].as_str(),
                    Some("to_wallet" | "htlc_timeout")
                )
        }) {
            saw = true;
            assert_eq!(l.chain_moves[i - 1]["utxo"], debit["utxo"], "{debit}");
        }
        assert!(saw, "a sweep debit");
    }

    #[test]
    fn delayed_credit_is_always_spent() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for m in l
            .chain_moves
            .iter()
            .filter(|m| m["primary_tag"] == "delayed_to_us")
        {
            saw = true;
            assert!(
                l.chain_moves.iter().any(|s| {
                    s["account_id"] == m["account_id"]
                        && s["utxo"] == m["utxo"]
                        && s.get("spending_txid").is_some()
                }),
                "{m}"
            );
        }
        assert!(saw, "a delayed_to_us credit");
        // The pending force close has not spent its output yet, so it has no delayed_to_us.
        let pending = channel_id(0xe5, 0);
        assert!(
            l.chain_moves
                .iter()
                .filter(|m| m["account_id"].as_str() == Some(pending.as_str()))
                .all(|m| m["primary_tag"] != "delayed_to_us"),
            "a pending force close has no delayed_to_us"
        );
    }

    #[test]
    fn pending_force_close_says_who_closed() {
        let l = Ledger::demo_at(DEMO_NOW);
        let c = l
            .peer_channels
            .iter()
            .find(|c| c["state"] == "ONCHAIN")
            .expect("on chain");
        assert_eq!(c["closer"], "local", "{c}");
        let shutting_down = l
            .peer_channels
            .iter()
            .find(|c| c["state"] == "CHANNELD_SHUTTING_DOWN")
            .expect("shutting down");
        assert_eq!(shutting_down["closer"], "local", "{shutting_down}");
    }

    #[test]
    fn pending_local_close_is_our_commitment() {
        let l = Ledger::demo_at(DEMO_NOW);
        let c = l
            .peer_channels
            .iter()
            .find(|c| c["state"] == "ONCHAIN")
            .expect("on chain");
        let close = l
            .chain_moves
            .iter()
            .find(|m| m["account_id"] == c["channel_id"] && m["primary_tag"] == "channel_close")
            .expect("close");
        assert_eq!(c["scratch_txid"], close["spending_txid"]);
    }

    #[test]
    fn state_change_timestamps_are_cln_utc() {
        assert_eq!(state_change_time(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(state_change_time(DEMO_NOW), "2026-11-29T00:00:00.000Z");
        assert_eq!(state_change_time(951_782_400), "2000-02-29T00:00:00.000Z");
    }

    #[test]
    fn every_peer_channel_has_its_state_history() {
        let l = Ledger::demo_at(DEMO_NOW);
        for c in &l.peer_channels {
            let Some(changes) = c.get("state_changes").and_then(Value::as_array) else {
                // An uncommitted/unsaved opening entry has no funding point or history yet.
                assert!(c.get("funding_txid").is_none(), "{c}");
                continue;
            };
            assert!(!changes.is_empty(), "{c}");
            let mut previous: Option<&str> = None;
            for change in changes {
                let fields: HashSet<&str> = change
                    .as_object()
                    .expect("a state change object")
                    .keys()
                    .map(String::as_str)
                    .collect();
                assert_eq!(
                    fields,
                    HashSet::from(["timestamp", "old_state", "new_state", "cause", "message"]),
                    "{change}"
                );
                for key in ["timestamp", "old_state", "new_state", "cause", "message"] {
                    assert!(change[key].is_string(), "{key}: {change}");
                }
                let timestamp = change["timestamp"].as_str().expect("timestamp");
                assert!(
                    timestamp.len() == 24 && timestamp.ends_with(".000Z"),
                    "{timestamp}"
                );
                if let Some(previous) = previous {
                    assert_eq!(change["old_state"], previous, "{c}");
                }
                previous = change["new_state"].as_str();
            }
            assert_eq!(
                previous,
                c["state"].as_str(),
                "ends in the channel's state: {c}"
            );
        }
        // Dates come from the anchor, so the same demo time gives the same history.
        assert_eq!(
            l.peer_channels[0]["state_changes"][1]["timestamp"],
            "2026-11-14T00:00:00.000Z"
        );
        let shifted = Ledger::demo_at(DEMO_NOW + 60);
        assert_ne!(
            l.peer_channels[0]["state_changes"][1]["timestamp"],
            shifted.peer_channels[0]["state_changes"][1]["timestamp"]
        );
    }

    #[test]
    fn a_history_starts_once_the_channel_is_saved() {
        let ledger = Ledger::demo_at(DEMO_NOW);
        for c in &ledger.peer_channels {
            let Some(changes) = c.get("state_changes").and_then(Value::as_array) else {
                continue; // an uncommitted/unsaved opening entry
            };
            for change in changes {
                let old = change["old_state"].as_str().expect("old_state");
                assert!(
                    !matches!(old, "DUALOPEND_OPEN_INIT" | "DUALOPEND_OPEN_COMMIT_READY"),
                    "{change}"
                );
            }
        }
        let pending = ledger
            .peer_channels
            .iter()
            .find(|c| c["state"] == "DUALOPEND_AWAITING_LOCKIN")
            .expect("pending opening");
        let changes = pending["state_changes"].as_array().expect("state_changes");
        assert_eq!(changes.len(), 1, "{pending}");
        assert_eq!(
            changes[0]["old_state"], "DUALOPEND_OPEN_COMMITTED",
            "{pending}"
        );
        assert_eq!(
            changes[0]["new_state"], "DUALOPEND_AWAITING_LOCKIN",
            "{pending}"
        );
    }

    #[test]
    fn pending_close_is_ours_by_the_rule() {
        let l = Ledger::demo_at(DEMO_NOW);
        let c = l
            .peer_channels
            .iter()
            .find(|c| c["state"] == "ONCHAIN")
            .expect("pending close");
        let close = l
            .chain_moves
            .iter()
            .find(|m| m["primary_tag"] == "channel_close" && m["account_id"] == c["channel_id"])
            .expect("channel_close");
        assert_eq!(close["spending_txid"], c["scratch_txid"]);
        let changes = c["state_changes"]
            .as_array()
            .expect("state_changes is always in the answer");
        assert_eq!(
            changes
                .iter()
                .map(|s| s["new_state"].as_str().expect("new_state"))
                .collect::<Vec<_>>(),
            vec!["AWAITING_UNILATERAL", "FUNDING_SPEND_SEEN", "ONCHAIN"]
        );
        assert!(
            changes
                .iter()
                .all(|s| s["old_state"] != "CLOSINGD_SIGEXCHANGE"
                    && s["new_state"] != "CLOSINGD_SIGEXCHANGE")
        );
        assert!(changes.iter().all(|s| s["cause"] == "local"));
    }

    #[test]
    fn a_known_close_cause_has_its_closer() {
        let mut saw_local = false;
        for c in Ledger::demo_at(DEMO_NOW).closed_channels {
            let side = match c["close_cause"].as_str() {
                Some("local" | "user") => "local",
                Some("remote" | "onchain") => "remote",
                _ => continue,
            };
            if side == "local" {
                saw_local = true;
            }
            assert_eq!(c["closer"], side, "{c}");
        }
        assert!(saw_local, "the demo has a locally closed channel");
    }

    #[test]
    fn a_spend_takes_the_whole_output() {
        let l = Ledger::demo_at(DEMO_NOW);
        let mut saw = false;
        for spend in l
            .chain_moves
            .iter()
            .filter(|m| m["primary_tag"] == "withdrawal")
        {
            saw = true;
            let deposit = l
                .chain_moves
                .iter()
                .find(|m| m["utxo"] == spend["utxo"] && m["primary_tag"] == "deposit")
                .expect("deposit");
            assert_eq!(spend["debit_msat"], deposit["credit_msat"], "{spend}");
        }
        assert!(saw, "a wallet withdrawal");
    }

    #[test]
    fn demo_ledger_is_created_in_order_with_unique_payment_keys() {
        let ledger = Ledger::demo_at(DEMO_NOW);

        // Payments: created_index rises with created_at, part keys are unique, a failed
        // attempt precedes its group's success, and every part predates the first completion.
        let created_at = |p: &Value| p["created_at"].as_u64().expect("created_at");
        let created_index = |p: &Value| p["created_index"].as_u64().expect("created_index");
        let mut keys = HashSet::new();
        let mut groups: HashMap<(String, u64), Vec<&Value>> = HashMap::new();
        for pair in ledger.payments.windows(2) {
            assert!(created_index(&pair[0]) < created_index(&pair[1]));
            assert!(
                created_at(&pair[0]) < created_at(&pair[1]),
                "payment {} is not older than {}",
                created_index(&pair[0]),
                created_index(&pair[1])
            );
        }
        for payment in &ledger.payments {
            let key = (
                payment["payment_hash"].as_str().expect("payment_hash"),
                payment["partid"].as_u64().expect("partid"),
                payment["groupid"].as_u64().expect("groupid"),
            );
            assert!(keys.insert(key), "duplicate payment key {key:?}");
            groups
                .entry((key.0.to_string(), key.2))
                .or_default()
                .push(payment);
        }
        let mut saw_failed_before_success = false;
        for (group, parts) in &groups {
            let first_complete = parts
                .iter()
                .filter(|p| p["status"] == "complete")
                .filter_map(|p| p["completed_at"].as_u64())
                .min();
            if let Some(first_complete) = first_complete {
                for part in parts {
                    assert!(
                        created_at(part) < first_complete,
                        "group {group:?}: a part was created after the group completed"
                    );
                }
            }
            let failed_max = parts
                .iter()
                .filter(|p| p["status"] == "failed")
                .map(|p| created_index(p))
                .max();
            let complete_min = parts
                .iter()
                .filter(|p| p["status"] == "complete")
                .map(|p| created_index(p))
                .min();
            if let (Some(failed), Some(complete)) = (failed_max, complete_min) {
                assert!(failed < complete, "group {group:?}: failed after success");
                saw_failed_before_success = true;
            }
        }
        assert!(saw_failed_before_success, "a failed attempt before success");

        // Invoices: created_index order matches the invoice string's creation time, and no
        // unpaid invoice has already expired at the anchor.
        let mut created = Vec::new();
        for invoice in &ledger.invoices {
            let string = invoice
                .get("bolt11")
                .or_else(|| invoice.get("bolt12"))
                .and_then(Value::as_str)
                .expect("an invoice string");
            let decoded = decode_invoice(string).expect("its decode answer");
            let time = decoded
                .get("created_at")
                .or_else(|| decoded.get("invoice_created_at"))
                .and_then(Value::as_u64)
                .expect("creation time");
            created.push((entry_index(invoice), time));
            if invoice["status"] == "unpaid" {
                let expires_at = invoice["expires_at"].as_u64().expect("expires_at");
                assert!(expires_at > DEMO_NOW, "an unpaid invoice already expired");
            }
        }
        for pair in created.windows(2) {
            assert!(pair[0].0 < pair[1].0);
            assert!(
                pair[0].1 < pair[1].1,
                "invoice {} is not older than {}",
                pair[0].0,
                pair[1].0
            );
        }

        // Chain moves: created_index and timestamp ascend. Heights never go backwards, except
        // that the credit of an output spent later is written when it is spent, right before
        // its debit, with the height of the transaction that created it.
        let spent_credit = |i: usize| {
            let m = &ledger.chain_moves[i];
            m["credit_msat"].as_u64().is_some_and(|credit| credit > 0)
                && m.get("spending_txid").is_none()
                && ledger.chain_moves.iter().any(|debit| {
                    debit["account_id"] == m["account_id"]
                        && debit["utxo"] == m["utxo"]
                        && debit.get("spending_txid").is_some()
                        && debit["debit_msat"] == m["credit_msat"]
                })
        };
        let mut saw_spent_credit = false;
        for (i, pair) in ledger.chain_moves.windows(2).enumerate() {
            let (a, b) = (&pair[0], &pair[1]);
            assert!(a["created_index"].as_u64() < b["created_index"].as_u64());
            assert!(
                a["timestamp"].as_u64() < b["timestamp"].as_u64(),
                "chain move {} is not older than {}",
                a["created_index"],
                b["created_index"]
            );
            if spent_credit(i + 1) {
                saw_spent_credit = true;
            } else {
                assert!(
                    a["blockheight"].as_u64() <= b["blockheight"].as_u64(),
                    "chain move {} has a later height than {}",
                    a["created_index"],
                    b["created_index"]
                );
            }
        }
        assert!(saw_spent_credit, "a spent output's credit at the spend");
    }

    #[test]
    fn fixed_demo_open_invoice_has_not_expired() {
        // The standalone fake serves this anchor; screenshots read the ledger with the real clock.
        let ledger = Ledger::demo_at(DEMO_NOW);
        let invoice = ledger
            .invoices
            .iter()
            .find(|invoice| invoice["description"] == "Invoice 43 — design work")
            .expect("the demo's open invoice");
        assert_eq!(invoice["status"], "unpaid");
        let bolt11 = invoice["bolt11"].as_str().expect("a BOLT11 string");
        let decoded = decode_invoice(bolt11).expect("its decode answer");
        let created = decoded["created_at"].as_u64().expect("created_at");
        assert_eq!(created, DEMO_NOW - 2 * 3_600);
        let expires_at = invoice["expires_at"].as_u64().expect("expires_at");
        assert!(expires_at > now_secs(), "the open invoice expired already");
        let expiry = expires_at - created;
        assert!(expiry <= MAX_EXPIRY as u64, "over the app's expiry cap");
        assert_eq!(
            expiry,
            3288 * 86_400,
            "nine calendar years plus one day: under MAX_EXPIRY and November 29 on the page"
        );
        // Every demo invoice's decode answer carries the same created and expiry as the list.
        for invoice in &ledger.invoices {
            let str = invoice
                .get("bolt11")
                .or_else(|| invoice.get("bolt12"))
                .and_then(Value::as_str)
                .expect("an invoice string");
            let decoded = decode_invoice(str).expect("its decode answer");
            let created = decoded
                .get("created_at")
                .or_else(|| decoded.get("invoice_created_at"))
                .and_then(Value::as_u64)
                .expect("creation time");
            let expires_at = invoice["expires_at"].as_u64().expect("expires_at");
            if let Some(expiry) = decoded["expiry"].as_u64() {
                assert_eq!(
                    expires_at,
                    created.saturating_add(expiry),
                    "BOLT11 expiry matches the list's expires_at"
                );
            } else {
                assert!(expires_at > created, "BOLT12 expiry is a later time");
            }
        }
    }

    #[tokio::test]
    async fn hostile_modes_answer_huge_or_nothing() {
        let huge = FakeCln::start(Mode::Huge).await;
        let answer = post(&huge, "/v1/listpeerchannels", json!({})).await;
        assert_eq!(answer.status, StatusCode::CREATED);
        assert!(answer.body.len() > 3 * 1024 * 1024);

        let silent = FakeCln::start(Mode::Silent).await;
        let rune = silent.rune();
        let request = request(
            &silent,
            hyper::Method::POST,
            "/v1/getinfo",
            Some(&rune),
            Some(json!({})),
        );
        tokio::pin!(request);
        let arrived = tokio::time::timeout(Duration::from_secs(10), silent.wait_for_requests(1));
        tokio::select! {
            _ = &mut request => panic!("a silent node answered"),
            arrived = arrived => arrived.expect("the request arrived under a generous limit"),
        }
        assert_eq!(silent.requests().len(), 1, "the request arrived");
        let timed_out = tokio::time::timeout(Duration::from_millis(200), &mut request).await;
        assert!(timed_out.is_err(), "a silent node never answers");
    }
}
