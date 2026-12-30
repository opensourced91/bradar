//! A fake LND for tests and local dev — **never part of the release binary** (D45).
//!
//! Compiled only under `cfg(test)` (see `main.rs`) and into the dev example
//! `examples/fake_lnd.rs` (via `#[path]`). It binds `127.0.0.1` only, serves only made-up data
//! (no real node, channel or key), and makes its TLS certificate at start-up with `rcgen`, so no
//! private key is ever committed.
//!
//! Two listeners play the two hops the app takes to reach a node:
//! 1. a **Tor SOCKS5 proxy** stub — no-auth, `CONNECT` by DOMAINNAME (an IP target is refused,
//!    so a test proves the app never resolves the onion itself); a connect to [`LND_PORT`] is
//!    piped to the fake node, any other port is answered "host unreachable";
//! 2. the **LND REST** server behind it — TLS (tokio-rustls) + HTTP/1.1 (hyper), answering the
//!    eight GETs the app makes with JSON in LND's own shape (64-bit numbers as strings, `bytes`
//!    as base64), and LND's error body for a wrong macaroon or a call that isn't allowed. The
//!    on-chain wallet's accounts (`ListAccounts`, D48) carry public test keys only — the BIP84
//!    test vector's account key, spelled as LND spells each account type.
//!    Payments and invoices come from a [`Ledger`] a test can change, paged the way LND
//!    documents it: `index_offset` exclusive, ascending, `reversed=true` for the entries before
//!    the offset (offset 0 = the newest), a page of at most the asked size.
//!
//! The macaroon it expects is baked here with [`bake`] — the same binary format LND writes, with
//! a made-up signature (nothing checks it: only a real node could).

use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The port the fake node "listens on" behind the SOCKS stub (LND's REST default).
pub const LND_PORT: u16 = 8080;

/// 2026-11-29 00:00:00 UTC: the standalone fake's fixed demo-ledger anchor, so repeated
/// screenshot runs serve identical payment and invoice dates.
pub const DEMO_NOW: u64 = 1_795_910_400;

// ---------- test macaroons (the binary v2 format, made-up signature) ----------

/// A caveat to bake: first party when `vid` is `None`.
pub struct Caveat<'a> {
    pub location: Option<&'a str>,
    pub id: &'a str,
    pub vid: Option<&'a [u8]>,
}

impl<'a> Caveat<'a> {
    /// A first-party caveat (e.g. `time-before …`, `ipaddr …`).
    pub fn first(id: &'a str) -> Self {
        Caveat {
            location: None,
            id,
            vid: None,
        }
    }
}

fn uvarint(out: &mut Vec<u8>, mut n: u64) {
    while n >= 0x80 {
        out.push((n as u8) | 0x80);
        n >>= 7;
    }
    out.push(n as u8);
}

fn field(out: &mut Vec<u8>, kind: u64, data: &[u8]) {
    uvarint(out, kind);
    uvarint(out, data.len() as u64);
    out.extend_from_slice(data);
}

/// A protobuf length-delimited field.
fn proto(out: &mut Vec<u8>, number: u64, data: &[u8]) {
    uvarint(out, (number << 3) | 2);
    uvarint(out, data.len() as u64);
    out.extend_from_slice(data);
}

/// A macaroon (binary v2) around a raw identifier, with `caveats`.
fn macaroon_with(id: &[u8], caveats: &[Caveat]) -> Vec<u8> {
    let mut m = vec![2];
    field(&mut m, 1, b"lnd");
    field(&mut m, 2, id);
    m.push(0);
    for c in caveats {
        if let Some(location) = c.location {
            field(&mut m, 1, location.as_bytes());
        }
        field(&mut m, 2, c.id.as_bytes());
        if let Some(vid) = c.vid {
            field(&mut m, 4, vid);
        }
        m.push(0);
    }
    m.push(0);
    field(&mut m, 6, &[0x5a; 32]);
    m
}

/// A macaroon around a raw identifier, no caveats (for malformed-identifier tests).
pub fn macaroon_from_id(id: &[u8]) -> Vec<u8> {
    macaroon_with(id, &[])
}

/// Bake a macaroon the way LND does: identifier = version 3 + protobuf
/// `MacaroonId { nonce, storageId, ops }`, each op `(entity, actions)`.
pub fn bake(ops: &[(&str, Vec<String>)], caveats: &[Caveat]) -> Vec<u8> {
    let mut id = vec![3];
    proto(&mut id, 1, &[0x11; 24]);
    proto(&mut id, 2, b"0");
    for (entity, actions) in ops {
        let mut op = Vec::new();
        proto(&mut op, 1, entity.as_bytes());
        for action in actions {
            proto(&mut op, 2, action.as_bytes());
        }
        proto(&mut id, 3, &op);
    }
    macaroon_with(&id, caveats)
}

/// `uri:` permissions for `calls`, as one op.
pub fn uri_ops(calls: &[&str]) -> Vec<(&'static str, Vec<String>)> {
    vec![("uri", calls.iter().map(|c| c.to_string()).collect())]
}

/// The eight calls the app makes, as `uri:` actions (the app's list, spelled out here again).
pub const APP_CALLS: [&str; 8] = [
    "/lnrpc.Lightning/GetInfo",
    "/lnrpc.Lightning/ListChannels",
    "/lnrpc.Lightning/PendingChannels",
    "/lnrpc.Lightning/ClosedChannels",
    "/lnrpc.Lightning/ChannelBalance",
    "/lnrpc.Lightning/ListPayments",
    "/lnrpc.Lightning/ListInvoices",
    "/walletrpc.WalletKit/ListAccounts",
];

/// The macaroon a well-configured app sends: exactly the eight calls.
pub fn app_macaroon() -> Vec<u8> {
    bake(&uri_ops(&APP_CALLS), &[])
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------- the test certificate ----------

/// A self-signed P-256 certificate made now (like LND's own), with its private key.
pub struct TestCert {
    pub der: Vec<u8>,
    pub pem: String,
    key: Vec<u8>,
}

impl TestCert {
    #[allow(clippy::new_without_default)]
    pub fn new() -> Self {
        let key = rcgen::KeyPair::generate().expect("test key");
        let params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).expect("params");
        let cert = params.self_signed(&key).expect("self-signed");
        TestCert {
            der: cert.der().to_vec(),
            pem: cert.pem(),
            key: key.serialize_der(),
        }
    }

    fn private_key(&self) -> PrivateKeyDer<'static> {
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(self.key.clone()))
    }

    /// A rustls acceptor presenting this certificate (TLS 1.2/1.3, HTTP/1.1 ALPN). With
    /// `wrong_key`, it presents the certificate but signs the handshake with another key — a
    /// certificate whose key the server doesn't hold.
    pub(crate) fn acceptor(&self, wrong_key: bool) -> tokio_rustls::TlsAcceptor {
        let key = if wrong_key {
            TestCert::new().private_key()
        } else {
            self.private_key()
        };
        let signing = rustls::crypto::ring::sign::any_supported_type(&key).expect("signing key");
        let certified =
            rustls::sign::CertifiedKey::new(vec![CertificateDer::from(self.der.clone())], signing);
        let mut config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(rustls::sign::SingleCertAndKey::from(certified)));
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    }
}

// ---------- the demo node (LND's JSON shape) ----------

/// A made-up 33-byte public key, hex.
fn pubkey(tag: u8) -> String {
    format!("02{}", hex(&[tag; 32]))
}

/// A made-up channel point `txid:index`.
fn outpoint(tag: u8, index: u32) -> String {
    format!("{}:{index}", hex(&[tag; 32]))
}

/// The demo node's announced onion (made up: 56 base32 characters).
pub const FAKE_NODE_ONION: &str = "fakelnnodefakelnnodefakelnnodefakelnnodefakelnnodefakeln.onion";

/// The demo node's `GET /v1/getinfo`.
pub fn info_json() -> Value {
    json!({
        "version": "0.18.4-beta commit=v0.18.4-beta",
        "identity_pubkey": pubkey(0x11),
        "alias": "fake-node",
        "num_pending_channels": 2,
        "num_active_channels": 2,
        "num_inactive_channels": 1,
        "num_peers": 3,
        "block_height": 140,
        "block_hash": hex(&[0x22; 32]),
        "synced_to_chain": true,
        "synced_to_graph": true,
        "chains": [{ "chain": "bitcoin", "network": "mainnet" }],
        // D50: an onion and a clearnet IPv4 (documentation range, RFC 5737) — a hybrid node.
        "uris": [
            format!("{}@{FAKE_NODE_ONION}:9735", pubkey(0x11)),
            format!("{}@203.0.113.7:9735", pubkey(0x11)),
        ],
    })
}

/// `GET /v1/channels`.
pub fn channels_json() -> Value {
    let ch =
        |tag: u8, alias: &str, cap: u64, local: u64, remote: u64, active: bool, private: bool| {
            // D50: the private channel is a Taproot one (LND opens those private only).
            let commitment = if private { "SIMPLE_TAPROOT" } else { "ANCHORS" };
            json!({
                "active": active, "remote_pubkey": pubkey(tag), "channel_point": outpoint(tag, 0),
                "chan_id": format!("{}", u64::from(tag) << 40), "capacity": cap.to_string(),
                "local_balance": local.to_string(), "remote_balance": remote.to_string(),
                "commit_fee": "2810", "private": private, "initiator": true, "peer_alias": alias,
                "commitment_type": commitment,
            })
        };
    json!({ "channels": [
        ch(0xa1, "peer-alpha", 2_000_000, 1_250_000, 730_000, true, false),
        ch(0xb2, "peer-bravo", 1_000_000, 150_000, 830_000, true, true),
        ch(0xc3, "peer-charlie", 500_000, 480_000, 0, false, false),
    ]})
}

/// `GET /v1/channels/pending`.
pub fn pending_json() -> Value {
    json!({
        "total_limbo_balance": "120000",
        "pending_open_channels": [{
            "channel": { "remote_node_pub": pubkey(0xd4), "channel_point": outpoint(0xd4, 1),
                         "capacity": "750000", "local_balance": "740000", "remote_balance": "0",
                         "private": false, "commitment_type": "ANCHORS" },
            "commit_fee": "10000",
        }],
        "pending_closing_channels": [],
        "waiting_close_channels": [],
        "pending_force_closing_channels": [{
            "channel": { "remote_node_pub": pubkey(0xe5), "channel_point": outpoint(0xe5, 0),
                         "capacity": "300000", "local_balance": "120000", "remote_balance": "175000" },
            "limbo_balance": "120000", "maturity_height": 182, "blocks_til_maturity": 42,
            "closing_txid": hex(&[0xe6; 32]),
        }],
    })
}

/// `GET /v1/channels/closed`.
pub fn closed_json() -> Value {
    json!({ "channels": [
        { "channel_point": outpoint(0xf6, 0), "remote_pubkey": pubkey(0xf6), "capacity": "1000000",
          "close_height": 95, "settled_balance": "0", "time_locked_balance": "0",
          "close_type": "REMOTE_FORCE_CLOSE", "closing_tx_hash": hex(&[0xf7; 32]),
          "resolutions": [{ "resolution_type": "COMMIT", "outcome": "CLAIMED",
                            "outpoint": { "txid_str": hex(&[0xf7; 32]), "output_index": 1 },
                            "amount_sat": "0", "sweep_txid": hex(&[0xf8; 32]) }] },
        { "channel_point": outpoint(0xa7, 1), "remote_pubkey": pubkey(0xa7), "capacity": "500000",
          "close_height": 120, "settled_balance": "400000", "time_locked_balance": "0",
          "close_type": "COOPERATIVE_CLOSE", "closing_tx_hash": hex(&[0xa8; 32]) },
    ]})
}

/// `GET /v1/balance/channels`. LND adds **incoming** HTLCs to `unsettled_local_balance` and
/// outgoing ones to `unsettled_remote_balance` (`rpcserver.go`, `ChannelBalance`); the
/// parameters are named by the HTLCs' direction so a test sets the amounts it means.
pub fn balance_json(incoming_sat: u64, outgoing_sat: u64) -> Value {
    let amount = |sat: u64| json!({ "sat": sat.to_string(), "msat": (sat * 1000).to_string() });
    json!({
        "balance": "1880000", "pending_open_balance": "740000",
        "local_balance": amount(1_880_000), "remote_balance": amount(1_560_000),
        "unsettled_local_balance": amount(incoming_sat),
        "unsettled_remote_balance": amount(outgoing_sat),
        "pending_open_local_balance": amount(740_000), "pending_open_remote_balance": amount(0),
    })
}

// ---------- the on-chain wallet's accounts (LND's JSON shape, public test keys) ----------

/// The BIP84 test vector's account key (m/84'/0'/0' of the "abandon … about" mnemonic) — public
/// test data, never a real wallet.
pub const TEST_XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
/// The test vector's master key fingerprint, as protobuf `bytes` (base64 of 73c5da0a).
pub const TEST_FINGERPRINT_B64: &str = "c8XaCg==";

/// `TEST_XPUB` with another SLIP-132 version: `ypub` 049d7cb2, `zpub` 04b24746, `tpub` 043587cf…
pub fn test_key(version: [u8; 4]) -> String {
    let mut bytes = bitcoin::base58::decode_check(TEST_XPUB).expect("the test key");
    bytes[..4].copy_from_slice(&version);
    bitcoin::base58::encode_check(&bytes)
}

/// A public child of `TEST_XPUB` (`/index`, derived by the bitcoin crate) with another version —
/// still public test data: the hybrid account's key, so its addresses are new to the demo
/// wallets.
pub fn test_child_key(index: u32, version: [u8; 4]) -> String {
    use bitcoin::bip32::{ChildNumber, Xpub};
    use std::str::FromStr;
    let secp = bitcoin::secp256k1::Secp256k1::verification_only();
    let child = Xpub::from_str(TEST_XPUB)
        .and_then(|x| x.ckd_pub(&secp, ChildNumber::Normal { index }))
        .expect("a public child of the test key");
    let mut bytes = bitcoin::base58::decode_check(&child.to_string()).expect("the child key");
    bytes[..4].copy_from_slice(&version);
    bitcoin::base58::encode_check(&bytes)
}

/// One `walletrpc.Account`.
pub fn account_json(
    name: &str,
    address_type: &str,
    key: &str,
    fingerprint: Option<&str>,
    path: &str,
    external: u32,
    internal: u32,
) -> Value {
    json!({
        "name": name, "address_type": address_type, "extended_public_key": key,
        "master_key_fingerprint": fingerprint, "derivation_path": path,
        "external_key_count": external, "internal_key_count": internal, "watch_only": false,
    })
}

/// `GET /v2/wallet/accounts` of the demo node: LND's three default accounts (the hybrid nested
/// one — over a public child of the test key —, Native SegWit, Taproot) and the imported single
/// keys.
pub fn accounts_json() -> Value {
    let fp = Some(TEST_FINGERPRINT_B64);
    json!({ "accounts": [
        account_json("default", "HYBRID_NESTED_WITNESS_PUBKEY_HASH",
                     &test_child_key(49, [0x04, 0x9d, 0x7c, 0xb2]), None, "m/49'/0'/0'", 2, 1),
        account_json("default", "WITNESS_PUBKEY_HASH", &test_key([0x04, 0xb2, 0x47, 0x46]),
                     fp, "m/84'/0'/0'", 3, 2),
        account_json("default", "TAPROOT_PUBKEY", TEST_XPUB, fp, "m/86'/0'/0'", 0, 0),
        account_json("imported", "WITNESS_PUBKEY_HASH", "", None, "", 0, 0),
    ]})
}

// ---------- payments and invoices (LND's JSON shape) ----------

/// Seconds since 1970, now.
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// A made-up 32-byte payment hash, as bytes.
fn hash_bytes(tag: u8) -> [u8; 32] {
    [tag; 32]
}

/// A payment hash as `Payment.payment_hash` writes it (hex).
pub fn hash_hex(tag: u8) -> String {
    hex(&hash_bytes(tag))
}

/// A payment in `ListPayments`' shape. `status`: "SUCCEEDED", "FAILED", "IN_FLIGHT"…; a
/// succeeded one has one succeeded attempt whose route ends at `destination`.
pub fn payment_json(
    index: u64,
    status: &str,
    msat: u64,
    fee_msat: u64,
    created: u64,
    hash: &str,
    destination: &str,
) -> Value {
    let htlc_status = match status {
        "SUCCEEDED" => "SUCCEEDED",
        "FAILED" => "FAILED",
        _ => "IN_FLIGHT",
    };
    let resolve = if htlc_status == "IN_FLIGHT" {
        0
    } else {
        created + 4
    };
    json!({
        "payment_hash": hash, "value": (msat / 1000).to_string(),
        "creation_date": created.to_string(), "fee": (fee_msat / 1000).to_string(),
        "payment_preimage": "00".repeat(32), "value_sat": (msat / 1000).to_string(),
        "value_msat": msat.to_string(), "payment_request": "lnbc1fakepaymentrequest",
        "status": status, "fee_sat": (fee_msat / 1000).to_string(), "fee_msat": fee_msat.to_string(),
        "creation_time_ns": (created * 1_000_000_000).to_string(),
        "htlcs": [{
            "attempt_id": index.to_string(), "status": htlc_status,
            "route": { "total_time_lock": 900, "total_fees": "0", "total_amt": "0",
                       "hops": [{ "chan_id": "1", "pub_key": pubkey(0xa1) },
                                { "chan_id": "2", "pub_key": destination }],
                       "total_fees_msat": fee_msat.to_string(), "total_amt_msat": msat.to_string() },
            "attempt_time_ns": (created * 1_000_000_000).to_string(),
            "resolve_time_ns": (resolve * 1_000_000_000).to_string(),
            "failure": null, "preimage": "AAAA",
        }],
        "payment_index": index.to_string(), "failure_reason": "FAILURE_REASON_NONE",
    })
}

/// An invoice in `ListInvoices`' shape. `state`: "OPEN", "SETTLED", "CANCELED", "ACCEPTED".
#[allow(clippy::too_many_arguments)]
pub fn invoice_json(
    index: u64,
    state: &str,
    msat: u64,
    memo: &str,
    created: u64,
    expiry: u64,
    hash_tag: u8,
    keysend: bool,
) -> Value {
    invoice_json_hints(
        index, state, msat, memo, created, expiry, hash_tag, keysend, 0,
    )
}

/// [`invoice_json`] with `hints` route hints (D50): each a made-up private channel's hop.
#[allow(clippy::too_many_arguments)]
pub fn invoice_json_hints(
    index: u64,
    state: &str,
    msat: u64,
    memo: &str,
    created: u64,
    expiry: u64,
    hash_tag: u8,
    keysend: bool,
    hints: u8,
) -> Value {
    use base64::Engine;
    let settled = state == "SETTLED";
    let route_hints: Vec<Value> = (0..hints)
        .map(|n| {
            json!({ "hop_hints": [{ "node_id": pubkey(0xb2), "chan_id": format!("{}", (u64::from(n) + 1) << 40),
                    "fee_base_msat": 1000, "fee_proportional_millionths": 1, "cltv_expiry_delta": 40 }] })
        })
        .collect();
    json!({
        "memo": memo, "r_preimage": "AAAA",
        "r_hash": base64::engine::general_purpose::STANDARD.encode(hash_bytes(hash_tag)),
        "value": (msat / 1000).to_string(), "value_msat": if keysend { "0".to_string() } else { msat.to_string() },
        "settled": settled, "creation_date": created.to_string(),
        "settle_date": if settled { (created + 60).to_string() } else { "0".into() },
        "payment_request": if keysend { "" } else { "lnbc1fakeinvoice" },
        "expiry": expiry.to_string(), "cltv_expiry": "80", "private": hints > 0,
        "route_hints": route_hints,
        "add_index": index.to_string(), "settle_index": if settled { index.to_string() } else { "0".into() },
        "amt_paid": (if settled { msat } else { 0 }).to_string(),
        "amt_paid_sat": (if settled { msat / 1000 } else { 0 }).to_string(),
        "amt_paid_msat": (if settled { msat } else { 0 }).to_string(),
        "state": state, "htlcs": [], "features": {}, "is_keysend": keysend,
        "payment_addr": "AAAA", "is_amp": false,
    })
}

/// The payments and invoices the fake lists — a test changes them as it likes (a payment that
/// succeeds, an invoice that is paid, a hostile value).
#[derive(Clone, Debug, Default)]
pub struct Ledger {
    pub payments: Vec<Value>,
    pub invoices: Vec<Value>,
    /// In-flight HTLCs in sats, named by their direction: incoming HTLCs go into LND's
    /// `unsettled_local_balance` and outgoing ones into LND's `unsettled_remote_balance`.
    pub unsettled_incoming_sat: u64,
    pub unsettled_outgoing_sat: u64,
}

impl Ledger {
    /// The demo node's: five payments (one to yourself, one failed, one in flight) and six
    /// invoices (one keysend, one open, one expired, one canceled), at times around now.
    pub fn demo() -> Self {
        Self::demo_at(now_secs())
    }

    /// [`Ledger::demo`] anchored at a caller-supplied unix time: the standalone fake uses a fixed
    /// anchor so repeated screenshot runs serve identical payment and invoice dates. The open
    /// invoice expires 3288 days after creation: nine calendar years and one day at the fixed
    /// screenshot anchor. That stays under [`MAX_EXPIRY`](crate::lightning::history::MAX_EXPIRY),
    /// which the app cuts every expiry to, and lands on Nov 29 — the same month and day as the
    /// committed images, which show no year.
    pub fn demo_at(now: u64) -> Self {
        let (h, d) = (3_600, 86_400);
        Ledger {
            payments: vec![
                payment_json(
                    1,
                    "SUCCEEDED",
                    25_000_000,
                    3_000,
                    now - 6 * d,
                    &hash_hex(0x31),
                    &pubkey(0xa1),
                ),
                payment_json(
                    2,
                    "FAILED",
                    50_000_000,
                    0,
                    now - 5 * d,
                    &hash_hex(0x32),
                    &pubkey(0xb2),
                ),
                payment_json(
                    3,
                    "SUCCEEDED",
                    120_500_250,
                    15_410,
                    now - 3 * d,
                    &hash_hex(0x33),
                    &pubkey(0x77),
                ),
                // To yourself: invoice 4's hash, back to your own node.
                payment_json(
                    4,
                    "SUCCEEDED",
                    30_000_000,
                    12_000,
                    now - 2 * d,
                    &hash_hex(0x44),
                    &pubkey(0x11),
                ),
                payment_json(
                    5,
                    "IN_FLIGHT",
                    8_000_000,
                    0,
                    now - 1_200,
                    &hash_hex(0x35),
                    &pubkey(0xb2),
                ),
            ],
            invoices: vec![
                invoice_json_hints(
                    1,
                    "SETTLED",
                    100_000_000,
                    "Coffee beans — November",
                    now - 4 * d,
                    d,
                    0x41,
                    false,
                    1,
                ),
                invoice_json(2, "SETTLED", 2_100_000, "", now - d, d, 0x42, true),
                invoice_json_hints(
                    3,
                    "OPEN",
                    15_000_000,
                    "Invoice 43 — design work",
                    now - 2 * h,
                    // Nine 365-day years + leap days in 2028 and 2032 + one day: under
                    // MAX_EXPIRY (3650 d), which the app cuts expiries to, and the page's
                    // yearless date reads Nov 29 like the committed images.
                    3288 * d,
                    0x43,
                    false,
                    2,
                ),
                invoice_json(
                    4,
                    "SETTLED",
                    30_000_000,
                    "Move to the savings channel",
                    now - 2 * d - 60,
                    d,
                    0x44,
                    false,
                ),
                invoice_json(
                    5,
                    "CANCELED",
                    5_000_000,
                    "Old quote",
                    now - 7 * d,
                    h,
                    0x45,
                    false,
                ),
                invoice_json(
                    6,
                    "OPEN",
                    1_000_000,
                    "Expired request",
                    now - 3 * d,
                    h,
                    0x46,
                    false,
                ),
            ],
            unsettled_incoming_sat: 0,
            unsettled_outgoing_sat: 0,
        }
    }
}

/// The index of an entry (`payment_index` / `add_index`, a JSON string or number).
fn entry_index(v: &Value, key: &str) -> u64 {
    match &v[key] {
        Value::String(s) => s.parse().unwrap_or(0),
        n => n.as_u64().unwrap_or(0),
    }
}

/// One query parameter of `query` (`a=1&b=2`).
fn param<'a>(query: &'a str, name: &str) -> Option<&'a str> {
    query
        .split('&')
        .filter_map(|kv| kv.split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v)
}

/// A page of `list` as LND pages it: `index_offset` exclusive; forwards the entries after it,
/// `reversed` those before it (offset 0 = from the end) — always in ascending order — at most
/// `max` (LND's default 100 when 0). Returns the page and its first/last index.
fn page_of(list: &[Value], key: &str, query: &str, max_name: &str) -> (Vec<Value>, u64, u64) {
    let offset: u64 = param(query, "index_offset")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let max = match param(query, max_name).and_then(|v| v.parse::<usize>().ok()) {
        Some(0) | None => 100,
        Some(n) => n,
    };
    let reversed = param(query, "reversed") == Some("true");
    let mut sorted: Vec<&Value> = list.iter().collect();
    sorted.sort_by_key(|v| entry_index(v, key));
    let page: Vec<Value> = if reversed {
        let before: Vec<&Value> = sorted
            .into_iter()
            .filter(|v| offset == 0 || entry_index(v, key) < offset)
            .collect();
        before[before.len().saturating_sub(max)..]
            .iter()
            .map(|v| (*v).clone())
            .collect()
    } else {
        sorted
            .into_iter()
            .filter(|v| entry_index(v, key) > offset)
            .take(max)
            .cloned()
            .collect()
    };
    let first = page.first().map_or(0, |v| entry_index(v, key));
    let last = page.last().map_or(0, |v| entry_index(v, key));
    (page, first, last)
}

// ---------- the server ----------

/// How the fake behaves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Every call answered.
    Normal,
    /// Presents its certificate but signs the handshake with another key.
    WrongKey,
    /// `ClosedChannels` answered "permission denied" (a macaroon without it, node side).
    DenyClosed,
    /// Every call answered as for a macaroon whose root key the node doesn't have.
    RefuseMacaroon,
    /// `ListChannels` answers 3 MiB.
    Huge,
    /// Accepts the TLS connection, then never answers.
    Silent,
    /// `ListPayments` answers more than 2 MiB whenever more than 30 payments are asked for.
    HugePayments,
}

/// One request the fake received.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub macaroon: String,
}

#[derive(Default)]
struct Log {
    requests: Mutex<Vec<Seen>>,
    targets: Mutex<Vec<String>>,
    ledger: Mutex<Ledger>,
    /// `ListAccounts`' answer (a test may change it).
    accounts: Mutex<Value>,
    /// Answers given instead of the demo node's, by route (`/v1/channels`, …).
    answers: Mutex<std::collections::HashMap<String, Value>>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A running fake: its SOCKS stub, its TLS server, and what it saw.
pub struct FakeLnd {
    proxy: SocketAddr,
    server: SocketAddr,
    cert: TestCert,
    macaroon: String,
    log: Arc<Log>,
}

impl FakeLnd {
    /// Start on free loopback ports (inside a tokio runtime).
    pub async fn start(mode: Mode) -> Self {
        Self::start_on(mode, 0, 0).await.expect("fake LND")
    }

    /// Start accepting a macaroon for `calls` only (e.g. the first five: a macaroon baked
    /// before payments were read); a call outside them is answered "permission denied".
    pub async fn start_with(mode: Mode, calls: &[&str]) -> Self {
        Self::start_full(mode, 0, 0, calls).await.expect("fake LND")
    }

    /// Start with the SOCKS stub on `proxy_port` and the TLS server on `server_port` (0 = any).
    pub async fn start_on(mode: Mode, proxy_port: u16, server_port: u16) -> std::io::Result<Self> {
        Self::start_full(mode, proxy_port, server_port, &APP_CALLS).await
    }

    async fn start_full(
        mode: Mode,
        proxy_port: u16,
        server_port: u16,
        calls: &[&str],
    ) -> std::io::Result<Self> {
        let cert = TestCert::new();
        let acceptor = cert.acceptor(mode == Mode::WrongKey);

        let macaroon = hex(&bake(&uri_ops(calls), &[]));
        let allowed: Arc<Vec<String>> = Arc::new(calls.iter().map(|c| c.to_string()).collect());
        let log = Arc::new(Log {
            ledger: Mutex::new(Ledger::demo()),
            accounts: Mutex::new(accounts_json()),
            ..Log::default()
        });
        let server_listener = TcpListener::bind(("127.0.0.1", server_port)).await?;
        let server = server_listener.local_addr()?;
        let (expected, server_log) = (macaroon.clone(), Arc::clone(&log));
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
                    let _ = serve_socks(tcp, server, LND_PORT, &log.targets).await;
                });
            }
        });
        Ok(FakeLnd {
            proxy,
            server,
            cert,
            macaroon,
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

    /// The macaroon it accepts, hex.
    pub fn macaroon_hex(&self) -> String {
        self.macaroon.clone()
    }

    /// Every request so far, in order.
    pub fn requests(&self) -> Vec<Seen> {
        lock(&self.log.requests).clone()
    }

    /// Every SOCKS target (`name:port`) so far, in order.
    pub fn targets(&self) -> Vec<String> {
        lock(&self.log.targets).clone()
    }

    /// The payments and invoices it lists (change them: the next page reads the change).
    pub fn ledger(&self) -> std::sync::MutexGuard<'_, Ledger> {
        lock(&self.log.ledger)
    }

    /// What `route` (e.g. `/v1/channels/closed`) answers from now on, instead of the demo's.
    #[allow(dead_code)]
    pub fn set_answer(&self, route: &str, body: Value) {
        lock(&self.log.answers).insert(route.to_string(), body);
    }

    /// What `ListAccounts` answers from now on.
    #[allow(dead_code)]
    pub fn set_accounts(&self, accounts: Value) {
        *lock(&self.log.accounts) = accounts;
    }
}

/// The SOCKS5 server side: no-auth, CONNECT by name only; a target on `port` is piped to
/// `server`, any other port answered "host unreachable". Each `name:port` asked for is recorded
/// in `targets`.
pub(crate) async fn serve_socks(
    mut tcp: TcpStream,
    server: SocketAddr,
    port: u16,
    targets: &Mutex<Vec<String>>,
) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    tcp.read_exact(&mut head).await?;
    let mut methods = vec![0u8; usize::from(head[1])];
    tcp.read_exact(&mut methods).await?;
    if head[0] != 5 || !methods.contains(&0) {
        return tcp.write_all(&[5, 0xff]).await;
    }
    tcp.write_all(&[5, 0]).await?;
    let mut req = [0u8; 4];
    tcp.read_exact(&mut req).await?;
    if req != [5, 1, 0, 3] {
        return tcp.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await; // by name only
    }
    let mut len = [0u8; 1];
    tcp.read_exact(&mut len).await?;
    let mut name = vec![0u8; usize::from(len[0])];
    tcp.read_exact(&mut name).await?;
    let mut port_bytes = [0u8; 2];
    tcp.read_exact(&mut port_bytes).await?;
    let asked = u16::from_be_bytes(port_bytes);
    lock(targets).push(format!("{}:{asked}", String::from_utf8_lossy(&name)));
    if asked != port {
        return tcp.write_all(&[5, 4, 0, 1, 0, 0, 0, 0, 0, 0]).await; // host unreachable
    }
    let mut upstream = TcpStream::connect(server).await?;
    tcp.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut tcp, &mut upstream).await?;
    Ok(())
}

fn json_response(status: StatusCode, body: String) -> Response<String> {
    let mut r = Response::new(body);
    *r.status_mut() = status;
    r.headers_mut().insert(
        hyper::header::CONTENT_TYPE,
        "application/json".parse().expect("header"),
    );
    r
}

fn lnd_error(message: &str) -> Response<String> {
    let body = json!({ "code": 2, "message": message, "details": [] }).to_string();
    json_response(StatusCode::INTERNAL_SERVER_ERROR, body)
}

/// Answer one request like LND's REST proxy would.
async fn answer(
    mode: Mode,
    req: Request<Incoming>,
    expected: String,
    log: Arc<Log>,
    allowed: Arc<Vec<String>>,
) -> Result<Response<String>, Infallible> {
    let path = req
        .uri()
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_default();
    let macaroon = req
        .headers()
        .get("grpc-metadata-macaroon")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    lock(&log.requests).push(Seen {
        method: req.method().to_string(),
        path: path.clone(),
        macaroon: macaroon.clone(),
    });
    if mode == Mode::Silent {
        std::future::pending::<()>().await;
    }
    if mode == Mode::RefuseMacaroon || macaroon != expected {
        return Ok(lnd_error(
            "verification failed: signature mismatch after caveat verification",
        ));
    }
    if req.method() != hyper::Method::GET {
        return Ok(json_response(StatusCode::METHOD_NOT_ALLOWED, "{}".into()));
    }
    let (route, query) = path.split_once('?').unwrap_or((path.as_str(), ""));
    let call = match route {
        "/v1/payments" => "/lnrpc.Lightning/ListPayments",
        "/v1/invoices" => "/lnrpc.Lightning/ListInvoices",
        "/v2/wallet/accounts" => "/walletrpc.WalletKit/ListAccounts",
        _ => "",
    };
    if !call.is_empty() && !allowed.iter().any(|c| c == call) {
        return Ok(lnd_error("permission denied"));
    }
    if let Some(body) = lock(&log.answers).get(route).cloned() {
        return Ok(json_response(StatusCode::OK, body.to_string()));
    }
    let body = match route {
        "/v1/payments"
            if mode == Mode::HugePayments
                && param(query, "max_payments").and_then(|m| m.parse::<u32>().ok()) > Some(30) =>
        {
            return Ok(json_response(
                StatusCode::OK,
                format!("\"{}\"", "x".repeat(3 * 1024 * 1024)),
            ));
        }
        "/v1/payments" => {
            let mut payments = lock(&log.ledger).payments.clone();
            if param(query, "include_incomplete") != Some("true") {
                payments.retain(|p| p["status"] == "SUCCEEDED");
            }
            let (page, first, last) = page_of(&payments, "payment_index", query, "max_payments");
            json!({ "payments": page, "first_index_offset": first.to_string(),
                    "last_index_offset": last.to_string(), "total_num_payments": "0" })
        }
        "/v1/invoices" => {
            let invoices = lock(&log.ledger).invoices.clone();
            let (page, first, last) = page_of(&invoices, "add_index", query, "num_max_invoices");
            json!({ "invoices": page, "first_index_offset": first.to_string(),
                    "last_index_offset": last.to_string() })
        }
        "/v2/wallet/accounts" => lock(&log.accounts).clone(),
        "/v1/getinfo" => info_json(),
        "/v1/channels" if mode == Mode::Huge => {
            return Ok(json_response(
                StatusCode::OK,
                format!("\"{}\"", "x".repeat(3 * 1024 * 1024)),
            ));
        }
        "/v1/channels" => channels_json(),
        "/v1/channels/pending" => pending_json(),
        "/v1/channels/closed" if mode == Mode::DenyClosed => {
            return Ok(lnd_error("permission denied"));
        }
        "/v1/channels/closed" => closed_json(),
        "/v1/balance/channels" => {
            let ledger = lock(&log.ledger);
            balance_json(ledger.unsettled_incoming_sat, ledger.unsettled_outgoing_sat)
        }
        _ => {
            return Ok(json_response(
                StatusCode::NOT_FOUND,
                json!({"code": 5, "message": "Not Found"}).to_string(),
            ));
        }
    };
    Ok(json_response(StatusCode::OK, body.to_string()))
}

// ---------- the same demo node as the app's types (tests only) ----------

#[cfg(test)]
pub use expected::demo_node;

/// What the app should make of the demo node's JSON — written out independently of the
/// parser, so a test compares the two.
#[cfg(test)]
mod expected {
    use super::{hex, outpoint, pubkey};
    use crate::lightning::{
        AddressCounts, Channel, ChannelBalance, ClosedChannel, NodeInfo, PendingChannel,
        PendingChannels,
    };

    pub struct DemoNode {
        pub info: NodeInfo,
        pub channels: Vec<Channel>,
        pub pending: PendingChannels,
        pub closed: Vec<ClosedChannel>,
        pub balance: ChannelBalance,
    }

    pub fn demo_node() -> DemoNode {
        let ch = |tag: u8, alias: &str, capacity, local, remote, active, private: bool| Channel {
            remote_pubkey: pubkey(tag),
            peer_alias: alias.into(),
            channel_point: outpoint(tag, 0),
            capacity,
            local,
            remote,
            active,
            private,
            taproot: Some(private),
        };
        DemoNode {
            info: NodeInfo {
                alias: "fake-node".into(),
                pubkey: pubkey(0x11),
                version: "0.18.4-beta commit=v0.18.4-beta".into(),
                block_height: 140,
                synced_to_chain: true,
                synced_to_graph: Some(true),
                active_channels: 2,
                inactive_channels: 1,
                pending_channels: 2,
                network: "mainnet".into(),
                announced: AddressCounts {
                    onion: 1,
                    ipv4: 1,
                    ..AddressCounts::default()
                },
            },
            channels: vec![
                ch(
                    0xa1,
                    "peer-alpha",
                    2_000_000,
                    1_250_000,
                    730_000,
                    true,
                    false,
                ),
                ch(0xb2, "peer-bravo", 1_000_000, 150_000, 830_000, true, true),
                ch(0xc3, "peer-charlie", 500_000, 480_000, 0, false, false),
            ],
            pending: PendingChannels {
                channels: vec![
                    PendingChannel {
                        kind: "opening",
                        state: None,
                        remote_pubkey: pubkey(0xd4),
                        channel_point: outpoint(0xd4, 1),
                        capacity: 750_000,
                        local: 740_000,
                        remote: 0,
                        limbo: 0,
                        blocks_til_maturity: None,
                        closing_txid: None,
                        private: Some(false),
                        taproot: Some(false),
                        approximate: false,
                    },
                    PendingChannel {
                        kind: "force_closing",
                        state: None,
                        remote_pubkey: pubkey(0xe5),
                        channel_point: outpoint(0xe5, 0),
                        capacity: 300_000,
                        local: 120_000,
                        remote: 175_000,
                        limbo: 120_000,
                        blocks_til_maturity: Some(42),
                        closing_txid: Some(hex(&[0xe6; 32])),
                        private: None,
                        taproot: None,
                        approximate: false,
                    },
                ],
                total_limbo: 120_000,
            },
            closed: vec![
                ClosedChannel {
                    remote_pubkey: pubkey(0xa7),
                    channel_point: outpoint(0xa7, 1),
                    capacity: 500_000,
                    settled: 400_000,
                    time_locked: 0,
                    close_height: Some(120),
                    close_type: "COOPERATIVE_CLOSE".into(),
                    closing_txid: Some(hex(&[0xa8; 32])),
                    sweeps: Vec::new(),
                    private: None,
                },
                ClosedChannel {
                    remote_pubkey: pubkey(0xf6),
                    channel_point: outpoint(0xf6, 0),
                    capacity: 1_000_000,
                    settled: 0,
                    time_locked: 0,
                    close_height: Some(95),
                    close_type: "REMOTE_FORCE_CLOSE".into(),
                    closing_txid: Some(hex(&[0xf7; 32])),
                    sweeps: vec![hex(&[0xf8; 32])],
                    private: None,
                },
            ],
            balance: ChannelBalance {
                owned: 1_880_000,
                local: 1_880_000,
                remote: 1_560_000,
                unsettled_local: 0,
                unsettled_remote: 0,
                pending_open_local: 740_000,
                pending_open_remote: 0,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{DEMO_NOW, Ledger, now_secs};

    #[test]
    fn fixed_demo_open_invoice_has_not_expired() {
        // The standalone fake serves this anchor; screenshots read the ledger with the real clock.
        let ledger = Ledger::demo_at(DEMO_NOW);
        let invoice = ledger
            .invoices
            .iter()
            .find(|invoice| invoice["memo"] == "Invoice 43 — design work")
            .expect("the demo's open invoice");
        let created = invoice["creation_date"]
            .as_str()
            .expect("a string creation date")
            .parse::<u64>()
            .expect("a numeric creation date");
        let expiry = invoice["expiry"]
            .as_str()
            .expect("a string expiry")
            .parse::<u64>()
            .expect("a numeric expiry");
        let expires = created + expiry;
        let real_now = now_secs();
        assert!(
            expires > real_now,
            "the fixed demo's open invoice expires at {expires}, but the real clock is {real_now}"
        );
        let cap = crate::lightning::history::MAX_EXPIRY as u64;
        assert!(
            expiry <= cap,
            "the app cuts an expiry to {cap}s; the fixture's {expiry}s would display an earlier day"
        );
        assert_eq!(
            expiry,
            3288 * 86_400,
            "nine calendar years plus one day: under MAX_EXPIRY and November 29 on the page"
        );
    }
}
