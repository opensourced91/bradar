//! [`Lnd`]: the [`LightningNode`] the app really talks to — LND's REST interface, over Tor.
//!
//! ```text
//! transport.rs: SOCKS5 by name → TLS (tls.rs) → hyper http1, one connection per fetch
//!       ▼
//! GET <one of eight paths>, header Grpc-Metadata-macaroon: <hex>
//!       ▼
//! the bounded body → serde_json → the app's types
//! ```
//!
//! - **GET only, eight paths.** The only requests this file can build are `GET` of an
//!   [`Endpoint`] — an enum, so a path outside the list can't be written by mistake; the two
//!   paged ones (payments, invoices) take only numbers and a direction. `ListAccounts` (D48) is
//!   asked only when you press *Watch the node's on-chain wallet*, never by the poll loop.
//! - **One connection, reused within a fetch.** Over Tor every new stream costs seconds; the
//!   GETs of one fetch share one keep-alive connection (`transport.rs`).
//! - **Bounded everywhere.** The proxy connect, each whole request
//!   ([`super::transport::REQUEST_TIMEOUT`]) and each body's size
//!   ([`super::transport::MAX_RESPONSE_BYTES`]) are the shared transport's. No HTTP is parsed
//!   by hand: hyper does it.
//! - **Mainnet only.** `GetInfo` must report `chains[0].network = "mainnet"`; a missing, empty or
//!   other value is an error, so the poll loop stops before another call or any stored history.
//! - **Every value checked** ([`super::history`]'s rules): a payment or invoice with a value out
//!   of range makes its whole page unreadable — nothing of it is stored. Preimages and payment
//!   requests are not even read out of the JSON.

use super::accounts::{self, NodeAccount};
use super::history::{
    self, HistoryMode, Invoice, InvoiceStatus, MAX_EXPIRY, PageRequest, Payment, PaymentStatus,
};
use super::kind::{AccountsError, Allowed, Call};
use super::macaroon;
use super::tls;
use super::transport::{MAX_NODE_MESSAGE, Transport};
use super::{
    AddressCounts, Channel, ChannelBalance, ClosedChannel, LightningNode, NodeError, NodeInfo,
    PendingChannel, PendingChannels,
};
use crate::wallet::config::LightningConfig;
use base64::Engine;
use bitcoin::hex::FromHex;
use hyper::Method;
use hyper::body::Bytes;
use hyper::http::{HeaderValue, StatusCode};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer};
#[cfg(test)]
use std::sync::Arc;
#[cfg(test)]
use std::time::Duration;
use zeroize::Zeroizing;

/// The header LND's REST interface reads the macaroon from.
pub const MACAROON_HEADER: &str = "grpc-metadata-macaroon";

/// Check and normalize the LND macaroon stored in `ln` (D45, D62): an LND node has a macaroon,
/// not a rune; a non-empty hex of at most [`macaroon::MAX_MACAROON_HEX`] characters that passes
/// the permission check; stores the trimmed lowercase hex back. The refusal text is the user's
/// error.
pub fn normalize_credential(ln: &mut LightningConfig) -> Result<(), String> {
    if ln.rune.as_ref().is_some_and(|r| !r.trim().is_empty()) {
        return Err(
            "an LND node uses a macaroon, not a rune — remove the rune or choose Core Lightning"
                .into(),
        );
    }
    if ln.rune.is_some() {
        ln.rune = None; // an empty rune is no credential: one spelling for it
    }
    let trimmed = ln.macaroon.trim();
    if trimmed.is_empty() {
        return Err(missing_credential_message().into());
    }
    if trimmed.len() > macaroon::MAX_MACAROON_HEX {
        return Err(macaroon::Refusal::TooLarge.to_string());
    }
    let bytes = Zeroizing::new(
        Vec::<u8>::from_hex(trimmed)
            .map_err(|_| "the macaroon must be the file `lncli bakemacaroon` saved, or its hex")?,
    );
    macaroon::check(&bytes).map_err(|r| r.to_string())?;
    ln.macaroon = Zeroizing::new(trimmed.to_ascii_lowercase());
    Ok(())
}

/// What the stored macaroon allows (`None` if it doesn't decode or pass the permission check).
pub fn allowed(ln: &LightningConfig) -> Option<Allowed> {
    let bytes = Zeroizing::new(Vec::<u8>::from_hex(&ln.macaroon).ok()?);
    macaroon::check(&bytes).ok()
}

/// The LND name of `call` (`/lnrpc.Lightning/GetInfo`, …).
pub fn call_name(call: Call) -> &'static str {
    match call {
        Call::Info => macaroon::GET_INFO,
        Call::Channels => macaroon::LIST_CHANNELS,
        Call::PendingChannels => macaroon::PENDING_CHANNELS,
        Call::ClosedChannels => macaroon::CLOSED_CHANNELS,
        Call::Balance => macaroon::CHANNEL_BALANCE,
        Call::Payments => macaroon::LIST_PAYMENTS,
        Call::Invoices => macaroon::LIST_INVOICES,
        Call::Accounts => macaroon::LIST_ACCOUNTS,
    }
}

/// The short word an error uses for `call` (e.g. `ListChannels`).
pub fn call_label(call: Call) -> &'static str {
    let name = call_name(call);
    name.rsplit('/').next().unwrap_or(name)
}

/// What LND calls its credential in messages.
pub fn credential_noun() -> &'static str {
    "macaroon"
}

/// What to do when the node refuses the macaroon: bake a narrower one.
pub fn renew_hint() -> String {
    format!("Bake a new one: {}", macaroon::BAKE_COMMAND)
}

/// The error when an LND node is added without its macaroon.
pub fn missing_credential_message() -> &'static str {
    "add the macaroon (the file or its hex)"
}

/// Build the LND client for a checked config; the concrete type stays in this module.
pub fn connect(ln: &LightningConfig, proxy: &str) -> Result<(impl LightningNode, Allowed), String> {
    Lnd::new(ln, proxy)
}

/// Read the node's on-chain wallet accounts once (D48), for the Settings button only.
pub async fn accounts(
    ln: &LightningConfig,
    proxy: &str,
) -> Result<Vec<NodeAccount>, AccountsError> {
    let (node, _) = Lnd::new(ln, proxy).map_err(AccountsError::Setup)?;
    let accounts = node.accounts().await.map_err(AccountsError::Node)?;
    drop(node); // the connection closes when the read ends
    Ok(accounts)
}

/// The eight things the app reads — and the only requests it can make.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    GetInfo,
    ListChannels,
    PendingChannels,
    ClosedChannels,
    ChannelBalance,
    /// One page of payments, in-flight and failed ones included.
    ListPayments(PageRequest),
    /// One page of invoices.
    ListInvoices(PageRequest),
    /// The on-chain wallet's accounts (`WalletKit.ListAccounts`, D48): asked only on the
    /// Settings button.
    ListAccounts,
}

impl Endpoint {
    /// Every endpoint, a paged one at its first page (tests: the list is the macaroon's).
    #[cfg(test)]
    pub const ALL: [Endpoint; 8] = {
        const FIRST: PageRequest = PageRequest {
            offset: 0,
            max: history::PAGE_MAX,
            reversed: true,
        };
        [
            Endpoint::GetInfo,
            Endpoint::ListChannels,
            Endpoint::PendingChannels,
            Endpoint::ClosedChannels,
            Endpoint::ChannelBalance,
            Endpoint::ListPayments(FIRST),
            Endpoint::ListInvoices(FIRST),
            Endpoint::ListAccounts,
        ]
    };

    /// Its REST path and query (always fetched with `GET`). The paged ones: LND's documented
    /// `index_offset` (exclusive), the page size, and `reversed` to page backwards.
    /// `ListAccounts` is a `walletrpc` call: LND's REST maps it to `GET /v2/wallet/accounts`
    /// (`walletkit.yaml`); without a `name` or `address_type` filter it lists every account.
    pub fn path(self) -> String {
        let reversed = |p: PageRequest| if p.reversed { "&reversed=true" } else { "" };
        match self {
            Endpoint::GetInfo => "/v1/getinfo".into(),
            Endpoint::ListChannels => "/v1/channels?peer_alias_lookup=true".into(),
            Endpoint::PendingChannels => "/v1/channels/pending".into(),
            Endpoint::ClosedChannels => "/v1/channels/closed".into(),
            Endpoint::ChannelBalance => "/v1/balance/channels".into(),
            Endpoint::ListPayments(p) => format!(
                "/v1/payments?include_incomplete=true&index_offset={}&max_payments={}{}",
                p.offset,
                p.max,
                reversed(p)
            ),
            Endpoint::ListInvoices(p) => format!(
                "/v1/invoices?index_offset={}&num_max_invoices={}{}",
                p.offset,
                p.max,
                reversed(p)
            ),
            Endpoint::ListAccounts => "/v2/wallet/accounts".into(),
        }
    }

    /// The gRPC call it is, as a macaroon's `uri:` permission names it.
    #[cfg(test)]
    pub const fn call(self) -> &'static str {
        match self {
            Endpoint::GetInfo => macaroon::GET_INFO,
            Endpoint::ListChannels => macaroon::LIST_CHANNELS,
            Endpoint::PendingChannels => macaroon::PENDING_CHANNELS,
            Endpoint::ClosedChannels => macaroon::CLOSED_CHANNELS,
            Endpoint::ChannelBalance => macaroon::CHANNEL_BALANCE,
            Endpoint::ListPayments(_) => macaroon::LIST_PAYMENTS,
            Endpoint::ListInvoices(_) => macaroon::LIST_INVOICES,
            Endpoint::ListAccounts => macaroon::LIST_ACCOUNTS,
        }
    }
}

/// LND over Tor. Built from a checked config ([`Lnd::new`]); holds the macaroon (scrubbed
/// when dropped) and the shared transport (`super::transport`).
pub struct Lnd {
    transport: Transport,
    macaroon: Zeroizing<String>,
}

impl Lnd {
    /// Check the config's macaroon ([`macaroon::check`]) and certificate and set up TLS. The
    /// error is shown to the user as the "refused" reason.
    pub fn new(ln: &LightningConfig, proxy: &str) -> Result<(Self, Allowed), String> {
        let bytes = Zeroizing::new(
            Vec::<u8>::from_hex(&ln.macaroon).map_err(|_| "the stored macaroon isn't hex")?,
        );
        let allowed = macaroon::check(&bytes).map_err(|r| r.to_string())?;
        let pinned = match &ln.cert {
            Some(hex) => {
                let der =
                    Vec::<u8>::from_hex(hex).map_err(|_| "the stored certificate isn't hex")?;
                tls::check_cert(&der)?;
                Some(der)
            }
            None => None,
        };
        let transport = Transport::new(&ln.onion, ln.port, proxy, pinned, PIN_MISMATCH)?;
        let lnd = Lnd {
            transport,
            macaroon: ln.macaroon.clone(),
        };
        Ok((lnd, allowed))
    }

    /// Tests: a shorter whole-request deadline.
    #[cfg(test)]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.transport = self.transport.with_request_timeout(timeout);
        self
    }

    /// `GET` one endpoint and decode its JSON, within the whole-request deadline.
    async fn get<T: DeserializeOwned>(&self, endpoint: Endpoint) -> Result<T, NodeError> {
        let mut macaroon = HeaderValue::from_str(&self.macaroon)
            .map_err(|_| NodeError::Refused("the stored macaroon can't be sent".into()))?;
        macaroon.set_sensitive(true);
        let (status, body) = self
            .transport
            .send(
                Method::GET,
                &endpoint.path(),
                &[(MACAROON_HEADER, macaroon)],
                Bytes::new(),
            )
            .await?;
        decode(status, &body)
    }
}

/// The error the user reads when the node presents another certificate than the pinned one
/// (LND's wording: the file to look for is `tls.cert`).
pub const PIN_MISMATCH: &str = "the node's TLS certificate isn't the one you entered (LND may \
     have made a new one: enter its current tls.cert in Settings → Node)";

/// LND's error body: `{"code": 2, "message": "permission denied", "details": []}`.
#[derive(Deserialize)]
struct LndError {
    #[serde(default)]
    message: String,
}

/// Decode a 2xx body as `T`; anything else into a [`NodeError`] from LND's message.
fn decode<T: DeserializeOwned>(status: StatusCode, body: &[u8]) -> Result<T, NodeError> {
    if status.is_success() {
        return serde_json::from_slice(body)
            .map_err(|e| NodeError::Invalid(format!("your node's answer couldn't be read ({e})")));
    }
    let message = serde_json::from_slice::<LndError>(body)
        .ok()
        .map(|e| e.message)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("HTTP {status}"));
    let message: String = message.chars().take(MAX_NODE_MESSAGE).collect();
    Err(classify(status, message))
}

/// Which kind of failure LND's message describes.
fn classify(status: StatusCode, message: String) -> NodeError {
    let lower = message.to_lowercase();
    if lower.contains("permission denied") {
        NodeError::Denied(format!("Your node doesn't allow this call ({message})."))
    } else if lower.contains("macaroon")
        || lower.contains("verification failed")
        || lower.contains("root key")
        || lower.contains("signature mismatch")
        || status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN
    {
        NodeError::Refused(message)
    } else {
        NodeError::Invalid(format!("your node answered: {message}"))
    }
}

// ---------- LND's JSON (grpc-gateway: proto field names, 64-bit numbers as strings) ----------

/// A 64-bit amount: LND writes `int64`/`uint64` as JSON strings ("1000000"); a plain number is
/// accepted too. Anything else (negative, fractional, text) fails the decode.
fn sats<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Number {
        Text(String),
        Plain(u64),
    }
    match Number::deserialize(d)? {
        Number::Plain(n) => Ok(n),
        Number::Text(s) => s.parse().map_err(de::Error::custom),
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawInfo {
    alias: String,
    identity_pubkey: String,
    version: String,
    block_height: u32,
    synced_to_chain: bool,
    synced_to_graph: bool,
    num_active_channels: u32,
    num_inactive_channels: u32,
    num_pending_channels: u32,
    chains: Vec<RawChain>,
    /// `pubkey@host:port` per announced address — counted by kind, never kept (D50).
    uris: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChain {
    network: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChannels {
    channels: Vec<RawChannel>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawChannel {
    active: bool,
    remote_pubkey: String,
    channel_point: String,
    #[serde(deserialize_with = "sats")]
    capacity: u64,
    #[serde(deserialize_with = "sats")]
    local_balance: u64,
    #[serde(deserialize_with = "sats")]
    remote_balance: u64,
    private: bool,
    peer_alias: String,
    /// `CommitmentType` (D50): Taproot or classic.
    commitment_type: RawEnum,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPending {
    #[serde(deserialize_with = "sats")]
    total_limbo_balance: u64,
    pending_open_channels: Vec<RawPendingEntry>,
    waiting_close_channels: Vec<RawPendingEntry>,
    pending_force_closing_channels: Vec<RawPendingEntry>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPendingEntry {
    channel: RawPendingChannel,
    #[serde(deserialize_with = "sats")]
    limbo_balance: u64,
    blocks_til_maturity: Option<i32>,
    /// Waiting-close and force-closing channels: the closing transaction (D48).
    closing_txid: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPendingChannel {
    remote_node_pub: String,
    channel_point: String,
    #[serde(deserialize_with = "sats")]
    capacity: u64,
    #[serde(deserialize_with = "sats")]
    local_balance: u64,
    #[serde(deserialize_with = "sats")]
    remote_balance: u64,
    /// Absent in an older LND: `None`, never read as "public" (D50).
    private: Option<bool>,
    commitment_type: RawEnum,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawClosedList {
    channels: Vec<RawClosed>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawClosed {
    remote_pubkey: String,
    channel_point: String,
    #[serde(deserialize_with = "sats")]
    capacity: u64,
    close_height: u32,
    #[serde(deserialize_with = "sats")]
    settled_balance: u64,
    #[serde(deserialize_with = "sats")]
    time_locked_balance: u64,
    close_type: String,
    /// The closing transaction (D48).
    closing_tx_hash: String,
    /// How each of the channel's outputs was resolved; a sweep names its transaction.
    resolutions: Vec<RawResolution>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawResolution {
    sweep_txid: String,
}

/// A txid from the node as the app keeps it: 64 hex, lowercased; anything else is none (the
/// row is shown, only not tagged).
fn txid_of(text: &str) -> Option<String> {
    let lower = text.trim().to_ascii_lowercase();
    crate::util::is_txid(&lower).then_some(lower)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAmount {
    #[serde(deserialize_with = "sats")]
    sat: u64,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawBalance {
    local_balance: RawAmount,
    remote_balance: RawAmount,
    unsettled_local_balance: RawAmount,
    unsettled_remote_balance: RawAmount,
    pending_open_local_balance: RawAmount,
    pending_open_remote_balance: RawAmount,
}

/// An enum value: grpc-gateway writes its name ("SUCCEEDED"); a number is read too.
#[derive(Deserialize, Debug, PartialEq)]
#[serde(untagged)]
enum RawEnum {
    Name(String),
    Number(u64),
}

impl Default for RawEnum {
    fn default() -> Self {
        RawEnum::Name(String::new())
    }
}

impl RawEnum {
    /// Its name, numbers mapped through `names` (the proto's order).
    fn name<'a>(&'a self, names: &[&'a str]) -> &'a str {
        match self {
            RawEnum::Name(n) => n,
            RawEnum::Number(i) => usize::try_from(*i)
                .ok()
                .and_then(|i| names.get(i).copied())
                .unwrap_or(""),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPayments {
    payments: Vec<RawPayment>,
}

/// What is read of LND's `Payment` — not `payment_preimage`, not `payment_request`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawPayment {
    payment_hash: String,
    #[serde(deserialize_with = "sats")]
    value_msat: u64,
    #[serde(deserialize_with = "sats")]
    fee_msat: u64,
    status: RawEnum,
    #[serde(deserialize_with = "sats")]
    creation_time_ns: u64,
    #[serde(deserialize_with = "sats")]
    creation_date: u64,
    htlcs: Vec<RawHtlc>,
    #[serde(deserialize_with = "sats")]
    payment_index: u64,
}

/// One attempt: its status, when it resolved and the last hop of its route.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawHtlc {
    status: RawEnum,
    #[serde(deserialize_with = "sats")]
    resolve_time_ns: u64,
    route: Option<RawRoute>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawRoute {
    hops: Vec<RawHop>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawHop {
    pub_key: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawInvoices {
    invoices: Vec<RawInvoice>,
}

/// What is read of LND's `Invoice` — not `r_preimage`, not `payment_request`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawInvoice {
    memo: String,
    /// The payment hash, as protobuf `bytes`: base64 in LND's JSON.
    r_hash: String,
    #[serde(deserialize_with = "sats")]
    value_msat: u64,
    #[serde(deserialize_with = "sats")]
    amt_paid_msat: u64,
    #[serde(deserialize_with = "sats")]
    creation_date: u64,
    #[serde(deserialize_with = "sats")]
    settle_date: u64,
    #[serde(deserialize_with = "sats")]
    expiry: u64,
    #[serde(deserialize_with = "sats")]
    add_index: u64,
    state: RawEnum,
    is_keysend: bool,
    is_amp: bool,
    /// Only counted (D50): each hint names a private channel to whoever is shown the invoice.
    route_hints: Vec<de::IgnoredAny>,
}

/// `Payment.PaymentStatus`, in the proto's order.
const PAYMENT_STATES: [&str; 5] = ["UNKNOWN", "IN_FLIGHT", "SUCCEEDED", "FAILED", "INITIATED"];
/// `HTLCAttempt.HTLCStatus`.
const HTLC_STATES: [&str; 3] = ["IN_FLIGHT", "SUCCEEDED", "FAILED"];
/// `Invoice.InvoiceState`.
const INVOICE_STATES: [&str; 4] = ["OPEN", "SETTLED", "CANCELED", "ACCEPTED"];
/// `CommitmentType`, in the proto's order.
const COMMITMENT_TYPES: [&str; 7] = [
    "UNKNOWN_COMMITMENT_TYPE",
    "LEGACY",
    "STATIC_REMOTE_KEY",
    "ANCHORS",
    "SCRIPT_ENFORCED_LEASE",
    "SIMPLE_TAPROOT",
    "SIMPLE_TAPROOT_OVERLAY",
];

/// Is a channel of this `CommitmentType` a Taproot channel (D50)? `None` when unknown (absent,
/// `UNKNOWN_COMMITMENT_TYPE`, or a number past the list); any other known type is classic.
fn taproot(commitment: &RawEnum) -> Option<bool> {
    match commitment.name(&COMMITMENT_TYPES) {
        "" | "UNKNOWN_COMMITMENT_TYPE" => None,
        name => Some(name.contains("TAPROOT")),
    }
}

/// Nanoseconds to whole seconds.
fn ns_to_secs(ns: u64) -> u64 {
    ns / 1_000_000_000
}

/// One payment from LND's JSON, every value checked; the error names the first that isn't.
fn payment(raw: RawPayment, now: i64) -> Result<Payment, String> {
    let status = match raw.status.name(&PAYMENT_STATES) {
        "SUCCEEDED" => PaymentStatus::Succeeded,
        "FAILED" => PaymentStatus::Failed,
        _ => PaymentStatus::InFlight, // IN_FLIGHT, INITIATED, and anything newer: re-read
    };
    let created = match raw.creation_time_ns {
        0 => raw.creation_date,
        ns => ns_to_secs(ns),
    };
    let succeeded = (status == PaymentStatus::Succeeded)
        .then(|| {
            raw.htlcs
                .iter()
                .find(|h| h.status.name(&HTLC_STATES) == "SUCCEEDED")
        })
        .flatten();
    let destination = succeeded
        .and_then(|h| h.route.as_ref())
        .and_then(|r| r.hops.last())
        .map(|hop| history::check_pubkey(&hop.pub_key))
        .transpose()?;
    let settled = succeeded
        .map(|h| ns_to_secs(h.resolve_time_ns))
        .filter(|t| *t > 0)
        .map(|t| history::check_time(t, now))
        .transpose()?;
    Ok(Payment {
        index: history::check_index(raw.payment_index)?,
        hash: history::check_hash(&raw.payment_hash)?,
        amount_msat: history::check_msat(raw.value_msat)?,
        fee_msat: history::check_msat(raw.fee_msat)?,
        status,
        created: history::check_time(created, now)?,
        settled,
        destination,
        groupid: None,
    })
}

/// A payment hash from protobuf `bytes`: base64 (standard, or URL-safe) of 32 bytes.
fn hash_from_base64(text: &str) -> Result<String, String> {
    use base64::engine::general_purpose::{STANDARD, URL_SAFE};
    let bytes = STANDARD
        .decode(text)
        .or_else(|_| URL_SAFE.decode(text))
        .map_err(|_| "a payment hash that isn't base64".to_string())?;
    if bytes.len() != 32 {
        return Err("a payment hash that isn't 32 bytes".into());
    }
    Ok(bitcoin::hex::DisplayHex::to_lower_hex_string(&bytes[..]))
}

/// One invoice from LND's JSON, every value checked.
fn invoice(raw: RawInvoice, now: i64) -> Result<Invoice, String> {
    let status = match raw.state.name(&INVOICE_STATES) {
        "SETTLED" => InvoiceStatus::Settled,
        "CANCELED" => InvoiceStatus::Canceled,
        _ => InvoiceStatus::Open, // OPEN, ACCEPTED (a held payment), anything newer
    };
    let created = history::check_time(raw.creation_date, now)?;
    let settled = match (status, raw.settle_date) {
        (InvoiceStatus::Settled, 0) => Some(created), // no settle time given: its creation
        (InvoiceStatus::Settled, t) => Some(history::check_time(t, now)?),
        _ => None,
    };
    let amount = if status == InvoiceStatus::Settled {
        raw.amt_paid_msat
    } else {
        raw.value_msat
    };
    let expiry = i64::try_from(raw.expiry)
        .unwrap_or(i64::MAX)
        .min(MAX_EXPIRY);
    let keysend = raw.is_keysend || raw.is_amp;
    Ok(Invoice {
        index: history::check_index(raw.add_index)?,
        // LND knows no hash for a spontaneous AMP receipt (nor, from 0.22, for a hold invoice
        // whose stored request it can no longer decode) and writes "": kept as "", which no
        // payment's 64-hex hash equals. Rows are keyed by index, so two of them never collide.
        hash: if raw.r_hash.is_empty() {
            String::new()
        } else {
            hash_from_base64(&raw.r_hash)?
        },
        amount_msat: history::check_msat(amount)?,
        status,
        created,
        settled,
        expires: created + expiry,
        memo: (!keysend)
            .then(|| history::clean_memo(&raw.memo))
            .filter(|m| !m.is_empty()),
        keysend,
        route_hints: u32::try_from(raw.route_hints.len()).unwrap_or(u32::MAX),
    })
}

/// Convert a page, all or nothing: the first value out of range makes it unreadable.
fn checked<R, T>(
    raw: Vec<R>,
    what: &str,
    convert: impl Fn(R, i64) -> Result<T, String>,
) -> Result<Vec<T>, NodeError> {
    let now = i64::try_from(crate::chain::provider::unix_now()).unwrap_or(i64::MAX);
    raw.into_iter()
        .map(|r| convert(r, now))
        .collect::<Result<_, _>>()
        .map_err(|e| {
            NodeError::Invalid(format!(
                "your node's {what} list has {e}, so it isn't shown"
            ))
        })
}

fn pending_channel(kind: &'static str, e: RawPendingEntry) -> PendingChannel {
    PendingChannel {
        kind,
        state: None,
        remote_pubkey: e.channel.remote_node_pub,
        channel_point: e.channel.channel_point,
        capacity: e.channel.capacity,
        local: e.channel.local_balance,
        remote: e.channel.remote_balance,
        limbo: e.limbo_balance,
        blocks_til_maturity: (kind == "force_closing")
            .then_some(e.blocks_til_maturity)
            .flatten(),
        closing_txid: txid_of(&e.closing_txid),
        private: e.channel.private,
        taproot: taproot(&e.channel.commitment_type),
        approximate: false,
    }
}

/// A 32-bit count: grpc-gateway writes `uint32` as a JSON number; a string is read too.
fn count<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    u32::try_from(sats(d)?).map_err(de::Error::custom)
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAccounts {
    accounts: Vec<RawAccount>,
}

/// `walletrpc.Account` — public keys and counts only; nothing here can spend.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawAccount {
    name: String,
    address_type: RawEnum,
    extended_public_key: String,
    /// Protobuf `bytes`: base64 in the JSON; empty or `null` for none.
    master_key_fingerprint: Option<String>,
    derivation_path: String,
    #[serde(deserialize_with = "count")]
    external_key_count: u32,
    #[serde(deserialize_with = "count")]
    internal_key_count: u32,
    watch_only: bool,
}

/// Longest path text read (LND writes e.g. `m/84'/0'/0'`).
const MAX_PATH_CHARS: usize = 64;

/// A master key fingerprint from protobuf `bytes`: base64 of 4 bytes, not all zero (LND gives
/// zero for an account whose root it doesn't know). Anything else: none.
fn fingerprint(text: Option<&str>) -> Option<[u8; 4]> {
    use base64::engine::general_purpose::STANDARD;
    let bytes = STANDARD.decode(text?.trim()).ok()?;
    let fp: [u8; 4] = bytes.try_into().ok()?;
    (fp != [0; 4]).then_some(fp)
}

/// The accounts from LND's JSON, every value bounded: at most [`accounts::MAX_ACCOUNTS`], a name
/// cleaned and cut, a key or a path too long refused as unreadable.
fn node_accounts(raw: RawAccounts) -> Result<Vec<NodeAccount>, NodeError> {
    if raw.accounts.len() > accounts::MAX_ACCOUNTS {
        return Err(NodeError::Invalid(format!(
            "your node lists more than {} wallet accounts, so they aren't read",
            accounts::MAX_ACCOUNTS
        )));
    }
    raw.accounts
        .into_iter()
        .map(|a| {
            if a.extended_public_key.len() > 200 || a.derivation_path.len() > MAX_PATH_CHARS {
                return Err(NodeError::Invalid(
                    "your node's wallet accounts couldn't be read".into(),
                ));
            }
            Ok(NodeAccount {
                name: accounts::clean_name(&a.name),
                address_type: a.address_type.name(&accounts::ADDRESS_TYPES).to_string(),
                key: a.extended_public_key.trim().to_string(),
                fingerprint: fingerprint(a.master_key_fingerprint.as_deref()),
                path: a.derivation_path.trim().to_string(),
                external: a.external_key_count,
                internal: a.internal_key_count,
                watch_only: a.watch_only,
            })
        })
        .collect()
}

impl Lnd {
    /// `WalletKit.ListAccounts` (D48): the on-chain wallet's accounts, each value checked. Asked
    /// only when the user presses the Settings button — never by the poll loop.
    pub async fn accounts(&self) -> Result<Vec<NodeAccount>, NodeError> {
        let raw: RawAccounts = self.get(Endpoint::ListAccounts).await?;
        node_accounts(raw)
    }
}

impl LightningNode for Lnd {
    fn history_mode(&self) -> HistoryMode {
        HistoryMode {
            backwards: true,
            absence_is_canceled: true,
            absence_marks_deleted: false,
            grouped_payments: false,
            invoice_page_max: history::PAGE_MAX,
        }
    }

    async fn info(&self) -> Result<NodeInfo, NodeError> {
        let raw: RawInfo = self.get(Endpoint::GetInfo).await?;
        let network = raw
            .chains
            .into_iter()
            .next()
            .map(|c| c.network)
            .unwrap_or_default();
        if network != "mainnet" {
            let reported = if network.is_empty() {
                "your Lightning node didn't report a network".to_string()
            } else {
                format!("your Lightning node reports {network:?}")
            };
            return Err(NodeError::Invalid(format!(
                "This app watches mainnet only: {reported}. Connect a mainnet LND node."
            )));
        }
        Ok(NodeInfo {
            alias: raw.alias,
            pubkey: raw.identity_pubkey,
            version: raw.version,
            block_height: raw.block_height,
            synced_to_chain: raw.synced_to_chain,
            synced_to_graph: Some(raw.synced_to_graph),
            active_channels: raw.num_active_channels,
            inactive_channels: raw.num_inactive_channels,
            pending_channels: raw.num_pending_channels,
            network,
            announced: AddressCounts::of_uris(raw.uris.iter().map(String::as_str)),
        })
    }

    async fn channels(&self) -> Result<Vec<Channel>, NodeError> {
        let raw: RawChannels = self.get(Endpoint::ListChannels).await?;
        Ok(raw
            .channels
            .into_iter()
            .map(|c| Channel {
                remote_pubkey: c.remote_pubkey,
                peer_alias: c.peer_alias,
                channel_point: c.channel_point,
                capacity: c.capacity,
                local: c.local_balance,
                remote: c.remote_balance,
                active: c.active,
                private: c.private,
                taproot: taproot(&c.commitment_type),
            })
            .collect())
    }

    async fn pending_channels(&self) -> Result<PendingChannels, NodeError> {
        let raw: RawPending = self.get(Endpoint::PendingChannels).await?;
        let opening = raw
            .pending_open_channels
            .into_iter()
            .map(|e| pending_channel("opening", e));
        let closing = raw
            .waiting_close_channels
            .into_iter()
            .map(|e| pending_channel("closing", e));
        let forced = raw
            .pending_force_closing_channels
            .into_iter()
            .map(|e| pending_channel("force_closing", e));
        Ok(PendingChannels {
            channels: opening.chain(closing).chain(forced).collect(),
            total_limbo: raw.total_limbo_balance,
        })
    }

    async fn closed_channels(&self) -> Result<Vec<ClosedChannel>, NodeError> {
        let raw: RawClosedList = self.get(Endpoint::ClosedChannels).await?;
        let mut closed: Vec<ClosedChannel> = raw
            .channels
            .into_iter()
            .map(|c| ClosedChannel {
                remote_pubkey: c.remote_pubkey,
                channel_point: c.channel_point,
                capacity: c.capacity,
                settled: c.settled_balance,
                time_locked: c.time_locked_balance,
                close_height: Some(c.close_height),
                close_type: c.close_type,
                closing_txid: txid_of(&c.closing_tx_hash),
                sweeps: {
                    let mut sweeps: Vec<String> = c
                        .resolutions
                        .iter()
                        .filter_map(|r| txid_of(&r.sweep_txid))
                        .collect();
                    sweeps.sort();
                    sweeps.dedup();
                    sweeps
                },
                private: None, // LND's closed-channel list says neither (D50)
            })
            .collect();
        closed.sort_by_key(|c| std::cmp::Reverse(c.close_height)); // newest first
        Ok(closed)
    }

    async fn balance(&self) -> Result<ChannelBalance, NodeError> {
        let raw: RawBalance = self.get(Endpoint::ChannelBalance).await?;
        Ok(ChannelBalance {
            // LND's `local_balance` includes the channel reserve.
            owned: raw.local_balance.sat,
            local: raw.local_balance.sat,
            remote: raw.remote_balance.sat,
            // LND adds incoming HTLCs to its `unsettled_local_balance` and outgoing ones to
            // `unsettled_remote_balance`; the app's fields are named by direction (out, in).
            unsettled_local: raw.unsettled_remote_balance.sat,
            unsettled_remote: raw.unsettled_local_balance.sat,
            pending_open_local: raw.pending_open_local_balance.sat,
            pending_open_remote: raw.pending_open_remote_balance.sat,
        })
    }

    async fn payments(&self, page: PageRequest) -> Result<Vec<Payment>, NodeError> {
        let raw: RawPayments = self.get(Endpoint::ListPayments(page)).await?;
        checked(raw.payments, "payment", payment)
    }

    async fn invoices(&self, page: PageRequest) -> Result<Vec<Invoice>, NodeError> {
        let raw: RawInvoices = self.get(Endpoint::ListInvoices(page)).await?;
        checked(raw.invoices, "invoice", invoice)
    }
}

#[cfg(test)]
mod tests;
