//! [`Lnd`]: the [`LightningNode`] the app really talks to — LND's REST interface, over Tor.
//!
//! ```text
//! spawn_blocking: TCP to the Tor proxy → SOCKS5 CONNECT <onion>:<port>   (crate::chain::socks5, by name)
//!       │ std TcpStream → non-blocking → tokio TcpStream
//!       ▼
//! tokio-rustls (tls.rs: pinned certificate, or any for the .onion; signatures checked)
//!       ▼
//! hyper 1, client::conn::http1 — GET <one of eight paths>, header Grpc-Metadata-macaroon: <hex>
//!       ▼
//! the body through http_body_util::Limited (≤ MAX_RESPONSE_BYTES) → serde_json → the app's types
//! ```
//!
//! - **GET only, eight paths.** The only requests this file can build are `GET` of an
//!   [`Endpoint`] — an enum, so a path outside the list can't be written by mistake; the two
//!   paged ones (payments, invoices) take only numbers and a direction. `ListAccounts` (D48) is
//!   asked only when you press *Watch the node's on-chain wallet*, never by the poll loop.
//! - **One connection, reused within a fetch.** Over Tor every new stream costs seconds; the
//!   GETs of one fetch share one keep-alive connection. A connection idle for longer than
//!   [`IDLE_REUSE`] is not reused (the next fetch, a minute later, starts a fresh one).
//! - **Bounded everywhere.** The proxy connect, each whole request ([`REQUEST_TIMEOUT`]) and each
//!   body's size. The same request budget is an absolute deadline inside the blocking SOCKS and
//!   async TLS/HTTP setup, not only a timeout around the async caller. No HTTP is parsed by hand:
//!   hyper does it.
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
use super::{
    AddressCounts, Channel, ChannelBalance, ClosedChannel, LightningNode, NodeError, NodeInfo,
    PendingChannel, PendingChannels,
};
use crate::chain::socks5;
use crate::wallet::config::LightningConfig;
use base64::Engine;
use bitcoin::hex::FromHex;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::client::conn::http1::SendRequest;
use hyper::http::{HeaderValue, Request, StatusCode, header};
use hyper_util::rt::TokioIo;
use rustls::pki_types::ServerName;
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio_rustls::TlsConnector;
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

/// Largest response body accepted: 2 MiB — a personal node's channel lists are far smaller; a
/// page of payments that isn't is asked again with fewer entries ([`history`]).
pub const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

/// Longest one request may take, connect included: over Tor an answer takes 3–9 s, a new
/// circuit can take tens of seconds. Connection setup enforces this as an absolute wall-clock
/// deadline inside its blocking socket operations as well as around the async request.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(90);

/// TCP connect to the local Tor proxy.
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Secondary per-read/write limit for the SOCKS5 handshake (Tor builds the circuit meanwhile).
/// Every operation uses the smaller of this and the time left to the request's absolute deadline.
const SOCKS_IO_TIMEOUT: Duration = Duration::from_secs(60);

/// A connection idle longer than this is not reused.
pub const IDLE_REUSE: Duration = Duration::from_secs(30);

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

/// An open HTTP/1.1 connection: the request half, and the task that drives the socket.
struct Conn {
    sender: SendRequest<Empty<Bytes>>,
    driver: tokio::task::JoinHandle<()>,
    last_used: Instant,
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.driver.abort(); // closes the socket
    }
}

/// LND over Tor. Built from a checked config ([`Lnd::new`]); holds the macaroon (scrubbed
/// when dropped), the TLS setup and at most one open connection.
pub struct Lnd {
    proxy: String,
    onion: String,
    port: u16,
    /// `onion:port`, the `Host` header.
    host: String,
    macaroon: Zeroizing<String>,
    tls: TlsConnector,
    /// The connection being reused (an async mutex: held across awaits while a request runs).
    conn: tokio::sync::Mutex<Option<Conn>>,
    request_timeout: Duration,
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
        let config = tls::client_config(&ln.onion, pinned)?;
        let lnd = Lnd {
            proxy: proxy.to_string(),
            onion: ln.onion.clone(),
            port: ln.port,
            host: format!("{}:{}", ln.onion, ln.port),
            macaroon: ln.macaroon.clone(),
            tls: TlsConnector::from(Arc::new(config)),
            conn: tokio::sync::Mutex::new(None),
            request_timeout: REQUEST_TIMEOUT,
        };
        Ok((lnd, allowed))
    }

    /// Tests: a shorter whole-request deadline.
    #[cfg(test)]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.request_timeout = timeout;
        self
    }

    /// `GET` one endpoint and decode its JSON, within the whole-request deadline.
    async fn get<T: DeserializeOwned>(&self, endpoint: Endpoint) -> Result<T, NodeError> {
        let answer = tokio::time::timeout(self.request_timeout, self.request(endpoint)).await;
        let (status, body) = match answer {
            Ok(answer) => answer?,
            Err(_) => {
                *self.conn.lock().await = None; // a half-finished exchange: never reuse it
                return Err(NodeError::Unreachable(format!(
                    "your Lightning node didn't answer within {} s",
                    self.request_timeout.as_secs()
                )));
            }
        };
        decode(status, &body)
    }

    /// One request on the reused connection (or a new one): the status and the whole body.
    ///
    /// Ownership: the connection is *taken out* of the slot for the request and put back only
    /// once the exchange completed. On any error it simply isn't put back — dropped, which
    /// closes it — so a broken connection is never reused.
    async fn request(&self, endpoint: Endpoint) -> Result<(StatusCode, Bytes), NodeError> {
        let mut slot = self.conn.lock().await;
        let reusable = slot
            .take()
            .filter(|c| c.last_used.elapsed() < IDLE_REUSE && !c.sender.is_closed());
        let mut conn = match reusable {
            Some(conn) => conn,
            None => self.connect().await?,
        };
        let unreachable = |e: hyper::Error| {
            NodeError::Unreachable(format!("lost the connection to your Lightning node: {e}"))
        };
        conn.sender.ready().await.map_err(unreachable)?;
        let mut macaroon = HeaderValue::from_str(&self.macaroon)
            .map_err(|_| NodeError::Refused("the stored macaroon can't be sent".into()))?;
        macaroon.set_sensitive(true);
        let request = Request::get(endpoint.path().as_str())
            .header(header::HOST, &self.host)
            .header(header::ACCEPT, "application/json")
            .header(MACAROON_HEADER, macaroon)
            .body(Empty::<Bytes>::new())
            .map_err(|e| NodeError::Invalid(format!("lightning: request: {e}")))?;
        let response = conn
            .sender
            .send_request(request)
            .await
            .map_err(unreachable)?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map_err(|e| {
                if e.downcast_ref::<http_body_util::LengthLimitError>()
                    .is_some()
                {
                    NodeError::TooLarge(format!(
                        "your node's answer is larger than {} MiB",
                        MAX_RESPONSE_BYTES / (1024 * 1024)
                    ))
                } else {
                    NodeError::Unreachable(format!(
                        "lost the connection to your Lightning node: {e}"
                    ))
                }
            })?
            .to_bytes();
        conn.last_used = Instant::now();
        *slot = Some(conn); // the exchange completed: keep the connection for the next GET
        Ok((status, body))
    }

    /// A new connection: SOCKS5 through Tor (blocking, on the blocking pool), then TLS and the
    /// HTTP/1.1 handshake on the tokio side. One absolute deadline covers the whole setup. The
    /// blocking socket enforces it on every read/write, so it ends even if the caller's async
    /// timeout has already detached from the blocking task.
    async fn connect(&self) -> Result<Conn, NodeError> {
        let deadline = Instant::now() + self.request_timeout;
        let (proxy, onion, port) = (self.proxy.clone(), self.onion.clone(), self.port);
        // `Box<dyn Error>` isn't `Send`: the blocking side hands back text.
        let tunnel = tokio::task::spawn_blocking(move || -> Result<std::net::TcpStream, String> {
            let left = deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| "lightning: connection setup timed out".to_string())?;
            let tcp = socks5::connect_proxy(&proxy, left.min(PROXY_CONNECT_TIMEOUT))
                .map_err(|e| e.to_string())?;
            let mut stream = socks5::DeadlineStream::new(
                tcp,
                deadline,
                SOCKS_IO_TIMEOUT,
                SOCKS_IO_TIMEOUT,
                "lightning",
            );
            socks5::handshake(&mut stream, &onion, port)
                .map_err(|e| format!("tor: could not reach your Lightning node: {e}"))?;
            let tcp = stream.into_inner();
            tcp.set_read_timeout(None)
                .and_then(|()| tcp.set_write_timeout(None))
                .and_then(|()| tcp.set_nonblocking(true))
                .map_err(|e| e.to_string())?;
            Ok(tcp)
        })
        .await
        .map_err(|e| NodeError::Unreachable(format!("lightning: {e}")))?
        .map_err(NodeError::Unreachable)?;
        let io_error = |e: std::io::Error| NodeError::Unreachable(format!("lightning: {e}"));
        let tcp = tokio::net::TcpStream::from_std(tunnel).map_err(io_error)?;
        let name = ServerName::try_from(self.onion.clone()).map_err(|_| {
            NodeError::Unreachable("lightning: the onion isn't a valid name".into())
        })?;
        let deadline = tokio::time::Instant::from_std(deadline);
        let setup_timeout =
            || NodeError::Unreachable("lightning: connection setup timed out".to_string());
        let tls = tokio::time::timeout_at(deadline, self.tls.connect(name, tcp))
            .await
            .map_err(|_| setup_timeout())?
            .map_err(|e| NodeError::Unreachable(tls_error_text(&e)))?;
        let (sender, connection) = tokio::time::timeout_at(
            deadline,
            hyper::client::conn::http1::handshake(TokioIo::new(tls)),
        )
        .await
        .map_err(|_| setup_timeout())?
        .map_err(|e| NodeError::Unreachable(format!("lightning: HTTP: {e}")))?;
        let driver = tokio::spawn(async move {
            let _ = connection.await; // ends when the server closes, or with an abort
        });
        Ok(Conn {
            sender,
            driver,
            last_used: Instant::now(),
        })
    }
}

/// The error the user reads when the node presents another certificate than the pinned one
/// (LND's wording: the file to look for is `tls.cert`).
pub const PIN_MISMATCH: &str = "the node's TLS certificate isn't the one you entered (LND may \
     have made a new one: enter its current tls.cert in Settings → Node)";

/// The text of a failed TLS handshake: LND's words for a certificate that doesn't match
/// the pinned one, rustls' otherwise.
fn tls_error_text(e: &std::io::Error) -> String {
    if tls::is_pin_mismatch(e) {
        PIN_MISMATCH.to_string()
    } else {
        format!("TLS with your Lightning node failed: {e}")
    }
}

/// Longest node error text passed on to the page.
const MAX_NODE_MESSAGE: usize = 200;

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
        hash: hash_from_base64(&raw.r_hash)?,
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
                close_height: c.close_height,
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
            })
            .collect();
        closed.sort_by_key(|c| std::cmp::Reverse(c.close_height)); // newest first
        Ok(closed)
    }

    async fn balance(&self) -> Result<ChannelBalance, NodeError> {
        let raw: RawBalance = self.get(Endpoint::ChannelBalance).await?;
        Ok(ChannelBalance {
            local: raw.local_balance.sat,
            remote: raw.remote_balance.sat,
            unsettled_local: raw.unsettled_local_balance.sat,
            unsettled_remote: raw.unsettled_remote_balance.sat,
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
