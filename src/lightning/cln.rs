//! [`Cln`]: the [`LightningNode`] for a Core Lightning node — its clnrest JSON-RPC interface
//! (D62 §3), over Tor.
//!
//! ```text
//! transport.rs: SOCKS5 by name → TLS → hyper http1, one connection per fetch
//!       ▼
//! POST /v1/<method>, header rune: <rune>, JSON params in the body
//!       ▼
//! the bounded body → serde_json → the app's types
//! ```
//!
//! - **POST only, fixed read paths.** clnrest answers `getinfo`, `listpeerchannels`,
//!   `listclosedchannels`, the forward-paged `listchainmoves`, `listsendpays` and `listinvoices`
//!   and `decode` (the seven reads D62 §2-§4 allow) — an [`Endpoint`] enum, so no URL, method or
//!   RPC name supplied by the node or the page is forwarded (D62 §1). The history pages are
//!   forward-only (`index=created`, `start = offset + 1`, inclusive; never `reversed`): payments
//!   are sendpay attempt / MPP parts grouped by the store (an entry without an exact amount or
//!   fee is skipped, never zero, and the store records the skipped-amount note in `history.db`),
//!   invoices are decoded one by one in memory for creation time and route-hint count only when
//!   their created index is not already remembered (seeded from stored rows; at most
//!   [`MAX_INVOICE_CACHE`] entries, dropping the lowest created index first when full), and the
//!   encoded text is never kept.
//! - **One channel list a round.** `channels`, `pending_channels` and `balance` share one
//!   `listpeerchannels` answer; `info`, the first call of a round, clears it. The lock is never
//!   held across the request, and a mapping error in one feature leaves the raw answer for the
//!   others.
//! - **Only allowed calls.** Whether the rune allows `listchainmoves` is remembered at setup;
//!   the chain-move read is skipped when it doesn't, so a closing channel stays listed without
//!   its closing transaction or locked money, and no request is sent that the node would refuse.
//! - **One connection, reused within a fetch.** Over Tor every new stream costs seconds; the
//!   requests of one fetch share one keep-alive connection ([`super::transport`]).
//! - **Bounded everywhere.** The shared transport bounds the proxy connect, each whole request
//!   ([`super::transport::REQUEST_TIMEOUT`]) and each body
//!   ([`super::transport::MAX_RESPONSE_BYTES`]); chain moves are read forwards from `start =
//!   offset + 1` (inclusive), at most [`CHAIN_MOVE_PAGES`] pages of [`history::PAGE_MAX`] entries
//!   per call, with an in-memory cursor so each later call asks only for newer entries. An
//!   invoice string sent to `decode` is at most [`MAX_INVOICE_TEXT_BYTES`].
//! - **Mainnet only.** `getinfo` must report `network = "bitcoin"`; a missing, empty or other
//!   value is an error, so the poll loop stops before another call or any stored history.
//! - **Every value checked** ([`history`]'s rules): a pubkey is 66 hex, a channel point 64-hex
//!   `txid:vout`, an amount at most 21 M BTC in msat, a txid 64 hex. A bad required value
//!   refuses the whole list; an optional txid that isn't 64 hex is simply unknown (no closing
//!   txid, sweep or locked money), never a guess. Amounts are converted from msat to whole sats
//!   (`/ 1000`).
//! - **The mapping is D62 §3.** Open channels: `CHANNELD_NORMAL` and `CHANNELD_AWAITING_SPLICE`
//!   (a channel still sends and receives while a splice confirms), `active = peer_connected`,
//!   `spendable_msat` / `receivable_msat` as local / remote, and `owned` as `to_us_msat` less
//!   outgoing HTLCs (falling back to `spendable_msat` when `to_us_msat` is missing) — the
//!   channel reserve and, when this node opened the channel, the commitment fee stay in `owned`,
//!   while `local` leaves them out; no peer alias is fetched (empty),
//!   and `taproot` is `None` (clnrest has no Taproot marker). Pending states
//!   map as D62 §3 lists; an opening entry without a funding point yet (`OPENINGD`, an unsaved
//!   `DUALOPEND_OPEN_*`) is skipped in the pending list and adds nothing to the balance until
//!   its point is known, and a state this version doesn't know is a pending channel of kind
//!   `unknown` with its state name (D62 §5), outside the open channels and the balance sums. A
//!   `FUNDING_SPEND_SEEN` or `ONCHAIN` channel whose `state_changes` reached
//!   `CLOSINGD_COMPLETE` is an agreed cooperative close: it maps to `closing` with `limbo` 0
//!   and no maturity when the `channel_close` move is unknown (no move yet, or a rune without
//!   `listchainmoves`) or its spending transaction equals `scratch_txid`; if the move names
//!   another spending transaction, a peer commitment confirmed and it stays `force_closing` with
//!   no locked money. One that stopped at `CLOSINGD_SIGEXCHANGE` and was then forced, or whose
//!   history is missing, stays `force_closing` (D62's amendment). An
//!   opening channel with no amounts also adds nothing to the balance instead of refusing it.
//!   `scratch_txid` is never a
//!   closing txid — a `channel_close` chain move names the actual close transaction when it
//!   exists. Closed channels come from `listclosedchannels` (whose `private` keeps publicity
//!   when a channel was never seen open); one with no `channel_close` move yet is still
//!   listed, with its close height and closing txid unknown. `listchainmoves` gives the close
//!   and sweeps (a `to_wallet`, `htlc_timeout`, `htlc_fulfill` or `penalty` move spending a
//!   close output, and one more step only from an `htlc_timeout` / `htlc_fulfill` move, D62's
//!   amendment). Unknown tags are not guessed and unrelated `wallet` / `external` events are
//!   dropped; unneeded spends are pruned once the stream is caught up, so a link spanning pages
//!   or calls doesn't depend on arrival order. `graph sync` is `None`, never invented as `true`.
//! - **Close cause, not close type (D62's amendment).** `close_cause` says why a channel
//!   closed, so it maps to a Core Lightning-specific value that claims no more than that:
//!   `user` → `CLOSED_BY_YOU`, `remote` → `CLOSED_BY_PEER`, `protocol` →
//!   `CLOSED_AFTER_PROTOCOL_ERROR`, `onchain` → `CLOSED_ONCHAIN`, and `local`, `unknown` or
//!   anything newer → `CLOSED`; `closer` is not used.
//! - **Locked money after our own force close (D62 amendment).** Our side closed the channel
//!   when the `channel_close` move's `spending_txid` equals the channel's `scratch_txid` and its
//!   `state_changes` never reached `CLOSINGD_SIGEXCHANGE` (`closer` is not used). Then the
//!   locked amount is the channel's `to_us_msat` (approximate — fees and pending HTLCs aren't
//!   counted, so [`PendingChannel::approximate`] is set) and the unlock height is the
//!   `channel_close` move's `blockheight` plus `our_to_self_delay`; `blocks_til_maturity` is
//!   what remains from the current `getinfo.blockheight` (0 when the height has passed). Once a
//!   non-HTLC chain move (`to_wallet` or `penalty`) spends our closing transaction, the main
//!   output is swept and no locked money is shown: `limbo` is 0, `blocks_til_maturity` is `None`
//!   and `approximate` is false. An HTLC-only spend or no recorded sweep leaves the rule above in
//!   force; any other case or a missing field shows no locked money (0 and `None`), never a
//!   guess.

use super::history::{
    self, HistoryMode, Invoice, InvoiceStatus, MAX_EXPIRY, PageRequest, Payment, PaymentStatus,
};
use super::kind::Allowed;
use super::rune;
use super::tls;
use super::transport::{MAX_NODE_MESSAGE, Transport};
use super::{
    AddressCounts, Channel, ChannelBalance, ClosedChannel, LightningNode, NodeError, NodeInfo,
    PendingChannel, PendingChannels,
};
use crate::util::locked;
use crate::wallet::config::LightningConfig;
use bitcoin::hex::FromHex;
use hyper::Method;
use hyper::body::Bytes;
use hyper::http::{HeaderValue, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
#[cfg(test)]
use std::time::Duration;
use zeroize::Zeroizing;

/// Pages of chain moves read in one snapshot call while catching up: at most
/// [`CHAIN_MOVE_PAGES`] × [`history::PAGE_MAX`] (500) entries (a move is ~300 bytes of JSON).
/// An ordinary node's list is one short page and is read once; after that each call asks only
/// for newer entries and gets an empty or short page, so the steady volume is two small pages a
/// minute (one for the pending snapshot, one for the closed one) — about 0.5 MiB a day.
pub const CHAIN_MOVE_PAGES: usize = 5;

/// The error the user reads when the node presents another certificate than the pinned one.
pub const PIN_MISMATCH: &str = "the node's TLS certificate isn't the one you entered (Core \
     Lightning may have made a new one: enter its current certificate in Settings → Node)";

/// Longest invoice text sent back to `decode` (in memory only, only for an invoice not already
/// remembered). BOLT11 recommends at most 7,089 characters so it fits a QR code; 64 KiB leaves
/// room for BOLT12's blinded paths while
/// keeping each loopback-to-node request small (the page itself is bounded by
/// `MAX_RESPONSE_BYTES` = 2 MiB first).
pub const MAX_INVOICE_TEXT_BYTES: usize = 65_536;

/// Most invoice metadata entries remembered for one client task (D62): the creation time and
/// route-hint count of invoices already decoded or loaded from `history.db`, keyed by created
/// index. Equal to the stored invoice cap (`history::MAX_ROWS` = 100,000), so every stored
/// invoice fits; the map is at most a few MB (entries plus tree) and is dropped with the task.
/// When full, the lowest created index is dropped first, matching the store's eviction of the
/// oldest invoices, so the newest stored and open invoices stay remembered and each new invoice
/// is decoded once.
pub const MAX_INVOICE_CACHE: usize = 100_000;

/// Bounded invoice metadata cache for one client task: created index → (created unix seconds,
/// route-hint count). When full, inserting a new index drops the lowest one first.
struct InvoiceCache {
    entries: BTreeMap<u64, (i64, u32)>,
    cap: usize,
}

impl InvoiceCache {
    fn new(cap: usize) -> Self {
        InvoiceCache {
            entries: BTreeMap::new(),
            cap,
        }
    }

    fn get(&self, index: u64) -> Option<(i64, u32)> {
        self.entries.get(&index).copied()
    }

    fn seed(&mut self, rows: &[(u64, i64, u32)]) {
        self.entries.clear();
        for &(index, created, route_hints) in rows {
            self.insert(index, created, route_hints);
        }
    }

    fn insert(&mut self, index: u64, created: i64, route_hints: u32) {
        if self.cap == 0 {
            return;
        }
        if let Some(slot) = self.entries.get_mut(&index) {
            *slot = (created, route_hints);
            return;
        }
        if self.entries.len() >= self.cap {
            let Some(&lowest) = self.entries.keys().next() else {
                return;
            };
            if index <= lowest {
                return; // older than every remembered index: the store evicts oldest first too
            }
            self.entries.pop_first();
        }
        self.entries.insert(index, (created, route_hints));
    }
}

/// Build the Core Lightning client for a checked config; the concrete type stays in this module.
pub fn connect(ln: &LightningConfig, proxy: &str) -> Result<(impl LightningNode, Allowed), String> {
    Cln::new(ln, proxy)
}

/// What one read can be asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Endpoint {
    GetInfo,
    ListPeerChannels,
    ListClosedChannels,
    /// One forward page of chain moves, after `offset` (exclusive; clnrest's `start` is
    /// inclusive, so it is sent as `offset + 1`), at most `limit` entries.
    ListChainMoves {
        offset: u64,
        limit: u32,
    },
    /// One forward page of sendpay attempts / MPP parts (`listsendpays`), inclusive start
    /// `offset + 1`.
    ListSendPays {
        offset: u64,
        limit: u32,
    },
    /// One forward page of invoices (`listinvoices`), inclusive start `offset + 1`.
    ListInvoices {
        offset: u64,
        limit: u32,
    },
    /// `decode` an invoice string; [`Cln::decode`] sends the string in the body.
    Decode,
}

impl Endpoint {
    /// Every endpoint, a paged one at its first page (tests: the list is the rune's methods).
    #[cfg(test)]
    pub const ALL: [Endpoint; 7] = [
        Endpoint::GetInfo,
        Endpoint::ListPeerChannels,
        Endpoint::ListClosedChannels,
        Endpoint::ListChainMoves {
            offset: 0,
            limit: history::PAGE_MAX,
        },
        Endpoint::ListSendPays {
            offset: 0,
            limit: history::PAGE_MAX,
        },
        Endpoint::ListInvoices {
            offset: 0,
            limit: history::PAGE_MAX,
        },
        Endpoint::Decode,
    ];

    /// Its clnrest method name (always fetched with `POST`).
    pub fn method(self) -> &'static str {
        match self {
            Endpoint::GetInfo => rune::GETINFO,
            Endpoint::ListPeerChannels => rune::LISTPEERCHANNELS,
            Endpoint::ListClosedChannels => rune::LISTCLOSEDCHANNELS,
            Endpoint::ListChainMoves { .. } => rune::LISTCHAINMOVES,
            Endpoint::ListSendPays { .. } => rune::LISTSENDPAYS,
            Endpoint::ListInvoices { .. } => rune::LISTINVOICES,
            Endpoint::Decode => rune::DECODE,
        }
    }

    /// Its clnrest path, `/v1/<method>`.
    pub fn path(self) -> String {
        format!("/v1/{}", self.method())
    }

    /// The JSON params object sent as the request body (D62 §4: `index=created`, inclusive
    /// `start`, `limit`). `decode` needs its invoice string, which [`Cln::decode`] adds.
    pub fn body(self) -> String {
        let page = |offset: u64, limit: u32| {
            format!(
                r#"{{"index":"created","start":{},"limit":{}}}"#,
                offset.saturating_add(1),
                limit
            )
        };
        match self {
            Endpoint::ListChainMoves { offset, limit }
            | Endpoint::ListSendPays { offset, limit }
            | Endpoint::ListInvoices { offset, limit } => page(offset, limit),
            Endpoint::GetInfo
            | Endpoint::ListPeerChannels
            | Endpoint::ListClosedChannels
            | Endpoint::Decode => "{}".into(),
        }
    }
}

/// Core Lightning over Tor. Built from a checked config ([`Cln::new`]); holds the rune (scrubbed
/// when dropped), whether the rune allows `listchainmoves`, the shared transport, the last
/// `getinfo` block height and the forward chain-move cursor with the close and sweep facts the
/// snapshot uses.
pub struct Cln {
    transport: Transport,
    rune: Zeroizing<String>,
    /// Whether the rune allows `listchainmoves`. Without it the client skips that call, so a
    /// closing channel is listed with no closing transaction or locked money.
    chain_moves_allowed: bool,
    /// The block height from the last `info` answer; `None` before the first one.
    block_height: Mutex<Option<u32>>,
    chain: Mutex<ChainMoves>,
    /// Decoded invoice metadata: created index → (created unix seconds, route-hint count).
    /// Seeded from stored rows (`seed_invoice_metadata`) and filled on first decode; bounded
    /// by [`MAX_INVOICE_CACHE`], dropping the lowest created index first when full. Never holds
    /// the invoice string or preimage.
    decoded_invoices: Mutex<InvoiceCache>,
    /// This round's `listpeerchannels` answer, shared by `channels`, `pending_channels` and
    /// `balance`: one read, one state. [`LightningNode::info`], the first call of a round,
    /// clears it.
    peer_channels: Mutex<Option<Arc<RawPeerChannels>>>,
}

/// One `channel_close` chain move for a channel account: its actual close txid (when valid
/// 64-hex) and the height it confirmed at.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CloseEvent {
    spending_txid: Option<String>,
    blockheight: u32,
}

/// One sweep-tag spending move of a utxo: its transaction, and whether the move is an HTLC
/// transaction (`htlc_timeout` / `htlc_fulfill`) — the only kind whose output is followed one
/// more step (D62's amendment).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Spend {
    txid: String,
    htlc_tx: bool,
}

/// What the client keeps of the chain-move stream between snapshot calls: a bounded forward
/// cursor and only the facts a channel snapshot needs. Unrelated `wallet` / `external` events
/// are dropped without being kept or logged (D62 §6).
#[derive(Default)]
struct ChainMoves {
    /// Highest `created_index` processed; the next page starts at `seen + 1`.
    seen: u64,
    /// account_id (the channel id) → its close event.
    closes: HashMap<String, CloseEvent>,
    /// Spent utxo txid → the sweep-tag moves spending it (`to_wallet`, `htlc_timeout`,
    /// `htlc_fulfill`, `penalty`).
    spends: HashMap<String, Vec<Spend>>,
}

impl Cln {
    /// Check the config's rune ([`rune::check`]) and certificate and set up TLS. The error is
    /// shown to the user as the "refused" reason.
    pub fn new(ln: &LightningConfig, proxy: &str) -> Result<(Self, Allowed), String> {
        if !ln.macaroon.trim().is_empty() {
            return Err(
                "a Core Lightning node uses a rune, not a macaroon — remove the macaroon or \
                 choose LND"
                    .into(),
            );
        }
        let stored = ln
            .rune
            .as_ref()
            .map(|r| r.trim())
            .filter(|r| !r.is_empty())
            .ok_or_else(|| rune::missing_credential_message().to_string())?;
        let allowed = rune::check(stored).map_err(|r| r.to_string())?;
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
        let cln = Cln {
            transport,
            rune: Zeroizing::new(stored.to_string()),
            chain_moves_allowed: rune::allows_chain_moves(stored),
            block_height: Mutex::new(None),
            chain: Mutex::new(ChainMoves::default()),
            decoded_invoices: Mutex::new(InvoiceCache::new(MAX_INVOICE_CACHE)),
            peer_channels: Mutex::new(None),
        };
        Ok((cln, allowed))
    }

    /// Tests: a shorter whole-request deadline.
    #[cfg(test)]
    pub fn with_request_timeout(mut self, timeout: Duration) -> Self {
        self.transport = self.transport.with_request_timeout(timeout);
        self
    }

    /// Tests: a smaller invoice metadata cache cap, to reach eviction with few invoices.
    #[cfg(test)]
    pub fn with_invoice_cache_cap(mut self, cap: usize) -> Self {
        self.decoded_invoices = Mutex::new(InvoiceCache::new(cap));
        self
    }

    /// `listpeerchannels`, read once a round. The mutex is released before the request is
    /// awaited; a new round's [`LightningNode::info`] clears the kept answer.
    async fn peer_channels(&self) -> Result<Arc<RawPeerChannels>, NodeError> {
        let kept = locked(&self.peer_channels).clone();
        if let Some(raw) = kept {
            return Ok(raw);
        }
        let raw: Arc<RawPeerChannels> = Arc::new(self.call(Endpoint::ListPeerChannels).await?);
        *locked(&self.peer_channels) = Some(Arc::clone(&raw));
        Ok(raw)
    }

    /// `POST` one endpoint with its JSON body and decode the answer.
    async fn call<T: DeserializeOwned>(&self, endpoint: Endpoint) -> Result<T, NodeError> {
        self.post(&endpoint.path(), endpoint.body()).await
    }

    /// `POST` one read path with `body` and decode its JSON.
    async fn post<T: DeserializeOwned>(&self, path: &str, body: String) -> Result<T, NodeError> {
        let mut rune = HeaderValue::from_str(&self.rune)
            .map_err(|_| NodeError::Refused("the stored rune can't be sent".into()))?;
        rune.set_sensitive(true);
        let headers = [
            ("rune", rune),
            ("content-type", HeaderValue::from_static("application/json")),
        ];
        let (status, body) = self
            .transport
            .send(Method::POST, path, &headers, Bytes::from(body))
            .await?;
        decode(status, &body)
    }

    /// Decode one invoice string, in memory only (D62 §3): creation time and route hints.
    async fn decode(&self, invoice: &str) -> Result<RawDecodedInvoice, NodeError> {
        let body = serde_json::to_string(&serde_json::json!({ "string": invoice }))
            .map_err(|e| NodeError::Invalid(format!("an invoice couldn't be decoded ({e})")))?;
        self.post(&Endpoint::Decode.path(), body).await
    }

    /// The current block height: the last `info` answer, or a fresh `getinfo` when the caller
    /// hasn't asked for the node yet. In the poll loop `info` runs first, so this adds no
    /// request.
    async fn current_block_height(&self) -> Result<u32, NodeError> {
        if let Some(height) = *locked(&self.block_height) {
            return Ok(height);
        }
        Ok(self.info().await?.block_height)
    }

    /// Read any new chain moves from the cursor (bounded by [`CHAIN_MOVE_PAGES`] pages) and
    /// keep only the close and sweep facts the snapshot uses. Events on an unrelated `wallet` /
    /// `external` account and unknown tags are dropped at once, never stored or logged. Unneeded
    /// spends are pruned only once the stream is caught up, so a link that spans pages or calls
    /// (D62's amendment) never depends on the order they arrive in.
    async fn refresh_chain_moves(&self) -> Result<(), NodeError> {
        let limit = history::PAGE_MAX;
        let mut caught_up = false;
        for _ in 0..CHAIN_MOVE_PAGES {
            let offset = locked(&self.chain).seen;
            let page: RawChainMoves = self
                .call(Endpoint::ListChainMoves { offset, limit })
                .await?;
            let count = page.chainmoves.len();
            if count > limit as usize {
                return Err(bad_chain_moves());
            }
            {
                let mut chain = locked(&self.chain);
                let mut previous = offset;
                for m in page.chainmoves {
                    if m.created_index <= previous {
                        return Err(bad_chain_moves());
                    }
                    previous = m.created_index;
                    if matches!(m.account_id.as_str(), "wallet" | "external") {
                        continue; // unrelated wallet/external event: dropped (D62 §6)
                    }
                    let tag = m.primary_tag.as_str();
                    match tag {
                        "channel_close" => {
                            chain.closes.entry(m.account_id).or_insert(CloseEvent {
                                spending_txid: m.spending_txid.as_deref().and_then(txid_of),
                                blockheight: m.blockheight,
                            });
                        }
                        "to_wallet" | "htlc_timeout" | "htlc_fulfill" | "penalty" => {
                            let htlc_tx = matches!(tag, "htlc_timeout" | "htlc_fulfill");
                            if let (Some(spending), Some((spent, _))) = (
                                m.spending_txid.as_deref().and_then(txid_of),
                                m.utxo.trim().split_once(':'),
                            ) && let Some(spent) = txid_of(spent)
                            {
                                chain.spends.entry(spent).or_default().push(Spend {
                                    txid: spending,
                                    htlc_tx,
                                });
                            }
                        }
                        _ => {} // unknown tag: not guessed, never stored or logged (D62 §6)
                    }
                }
                if previous != offset {
                    chain.seen = previous; // entries are strictly ascending, so previous is new
                }
            }
            if count < limit as usize {
                caught_up = true;
                break; // a short page: the stream is caught up
            }
        }
        if caught_up {
            let mut chain = locked(&self.chain);
            retain_reachable_spends(&mut chain);
        }
        Ok(())
    }
}

/// Keep only what the closed-channel mapping can use: the sweeps spending a known close
/// transaction's outputs, and one step further only from an HTLC transaction (`htlc_timeout` /
/// `htlc_fulfill`, D62's amendment). Everything else (unrelated wallet moves) is dropped.
fn retain_reachable_spends(chain: &mut ChainMoves) {
    let closes: Vec<String> = chain
        .closes
        .values()
        .filter_map(|e| e.spending_txid.clone())
        .collect();
    let mut keep: HashSet<String> = closes.iter().cloned().collect();
    for close in &closes {
        if let Some(direct) = chain.spends.get(close) {
            for spend in direct {
                if spend.htlc_tx {
                    keep.insert(spend.txid.clone());
                }
            }
        }
    }
    chain.spends.retain(|spent, _| keep.contains(spent));
}

/// The error when `listchainmoves` doesn't follow D62 §4's forward paging contract.
fn bad_chain_moves() -> NodeError {
    NodeError::Invalid(
        "your node's chain-move list doesn't page the way this app reads it, so it isn't shown"
            .into(),
    )
}

impl LightningNode for Cln {
    fn history_mode(&self) -> HistoryMode {
        HistoryMode {
            backwards: false,
            absence_is_canceled: false,
            absence_marks_deleted: true,
            grouped_payments: true,
            invoice_page_max: history::CLN_INVOICE_PAGE_MAX,
        }
    }

    async fn info(&self) -> Result<NodeInfo, NodeError> {
        *locked(&self.peer_channels) = None; // a new round
        let raw: RawInfo = self.call(Endpoint::GetInfo).await?;
        if raw.network != "bitcoin" {
            let reported = if raw.network.is_empty() {
                "your Lightning node didn't report a network".to_string()
            } else {
                format!("your Lightning node reports {:?}", raw.network)
            };
            return Err(NodeError::Invalid(format!(
                "This app watches mainnet only: {reported}. Connect a mainnet Core Lightning node."
            )));
        }
        let pubkey = checked("node info", history::check_pubkey(&raw.id))?;
        *locked(&self.block_height) = Some(raw.blockheight);
        Ok(NodeInfo {
            alias: raw.alias,
            pubkey,
            version: raw.version,
            block_height: raw.blockheight,
            // D62 §3: synced only when neither warning is present; no graph-sync equivalent.
            synced_to_chain: raw.warning_bitcoind_sync.is_none()
                && raw.warning_lightningd_sync.is_none(),
            synced_to_graph: None,
            active_channels: raw.num_active_channels,
            inactive_channels: raw.num_inactive_channels,
            pending_channels: raw.num_pending_channels,
            network: "mainnet".into(),
            announced: announced(&raw.address),
        })
    }

    async fn channels(&self) -> Result<Vec<Channel>, NodeError> {
        let raw = self.peer_channels().await?;
        raw.channels
            .iter()
            .filter_map(|c| match channel_kind(&c.state) {
                None => Some(open_channel(c)),
                Some(_) => None,
            })
            .collect()
    }

    async fn pending_channels(&self) -> Result<PendingChannels, NodeError> {
        let raw = self.peer_channels().await?;
        // Opening entries with no funding point yet are skipped until CLN knows the point;
        // an unknown state is a pending channel of kind "unknown" (D62 §5), never a refusal.
        let mut pending: Vec<(&RawPeerChannel, &'static str, bool)> = Vec::new();
        for c in &raw.channels {
            let Some(mut kind) = channel_kind(&c.state) else {
                continue;
            };
            let cooperative_agreed = cooperative_close_agreed(c);
            if cooperative_agreed {
                kind = "closing";
            }
            if kind == "opening" && c.funding_point("channel list")?.is_none() {
                continue; // no funding point yet: not listed and not counted
            }
            pending.push((c, kind, cooperative_agreed));
        }
        if self.chain_moves_allowed
            && pending
                .iter()
                .any(|(_, kind, _)| matches!(*kind, "closing" | "force_closing"))
        {
            self.refresh_chain_moves().await?;
        }
        // What the locked-money rule needs from the chain-move facts (no awaits under the lock).
        let mut items = Vec::with_capacity(pending.len());
        let mut need_height = false;
        for (c, mut kind, mut cooperative_agreed) in pending {
            let (close, swept) = if matches!(kind, "closing" | "force_closing") {
                let chain = locked(&self.chain);
                let close = c
                    .channel_id
                    .as_ref()
                    .and_then(|id| chain.closes.get(id).cloned());
                let swept = close_swept(&chain, close.as_ref());
                (close, swept)
            } else {
                (None, false)
            };
            if cooperative_agreed
                && let Some(spent) = close.as_ref().and_then(|e| e.spending_txid.as_deref())
                && c.scratch_txid.as_deref().and_then(txid_of).as_deref() != Some(spent)
            {
                kind = "force_closing"; // a peer commitment confirmed, not the agreed close
                cooperative_agreed = false;
            }
            let locked_money = if kind == "force_closing" {
                locked_money(c, close.as_ref()).filter(|_| !swept)
            } else {
                None
            };
            need_height |= locked_money.is_some();
            items.push((c, kind, close, locked_money, cooperative_agreed));
        }
        let current = if need_height {
            Some(self.current_block_height().await?)
        } else {
            None
        };
        let mut channels = Vec::with_capacity(items.len());
        let mut total_limbo = 0u64;
        for (c, kind, close, locked_money, cooperative_agreed) in items {
            let what = "channel list";
            let remote_pubkey = checked(what, history::check_pubkey(&c.peer_id))?;
            let channel_point = c.funding_point(what)?.unwrap_or_default();
            let (capacity, local, remote) = match (c.total_msat, c.to_us_msat) {
                (Some(total), Some(to_us)) => {
                    let capacity = msat_to_sats(total, what)?;
                    let total = checked(what, history::check_msat(total))?;
                    let to_us = checked(what, history::check_msat(to_us))?;
                    let their = total.checked_sub(to_us).ok_or_else(|| bad_amount(what))?;
                    (capacity, to_us / 1_000, their / 1_000)
                }
                (None, None) if kind == "unknown" => (0, 0, 0),
                _ => return Err(missing_amount("a pending channel's amount")),
            };
            let closing_txid = close.as_ref().and_then(|e| e.spending_txid.clone());
            let (limbo, blocks_til_maturity, approximate) =
                if kind == "opening" || cooperative_agreed {
                    // Opening, or the agreed close confirmed: our output is already on-chain.
                    (0, None, false)
                } else if kind == "closing" {
                    (local, None, true)
                } else if kind == "force_closing" {
                    match locked_money {
                        Some((amount, unlock_height)) => {
                            let current = current.ok_or_else(|| {
                                NodeError::Invalid(
                                "your Lightning node's block height wasn't read, so the locked \
                                 money isn't shown"
                                    .into(),
                            )
                            })?;
                            let left = unlock_height.saturating_sub(current);
                            let blocks = i32::try_from(left).unwrap_or(i32::MAX);
                            (amount, Some(blocks), true)
                        }
                        None => (0, None, false),
                    }
                } else {
                    (0, None, false)
                };
            total_limbo = total_limbo
                .checked_add(limbo)
                .ok_or_else(|| bad_amount(what))?;
            channels.push(PendingChannel {
                kind,
                state: (kind == "unknown").then(|| c.state.clone()),
                remote_pubkey,
                channel_point,
                capacity,
                local,
                remote,
                limbo,
                blocks_til_maturity,
                closing_txid,
                private: c.private,
                taproot: None,
                approximate,
            });
        }
        Ok(PendingChannels {
            channels,
            total_limbo,
        })
    }

    async fn closed_channels(&self) -> Result<Vec<ClosedChannel>, NodeError> {
        let raw: RawClosedChannels = self.call(Endpoint::ListClosedChannels).await?;
        if raw.closedchannels.is_empty() {
            return Ok(Vec::new());
        }
        self.refresh_chain_moves().await?;
        let chain = locked(&self.chain);
        let mut closed = Vec::with_capacity(raw.closedchannels.len());
        for c in raw.closedchannels {
            let what = "closed-channel list";
            let close = chain.closes.get(&c.channel_id);
            let remote_pubkey = if c.peer_id.trim().is_empty() {
                String::new() // pre-v23.05 closes may not name the peer (D62 §3)
            } else {
                checked(what, history::check_pubkey(&c.peer_id))?
            };
            let channel_point = channel_point(&c.funding_txid, c.funding_outnum, what)?;
            let capacity = msat_to_sats(c.total_msat, what)?;
            let settled = msat_to_sats(c.final_to_us_msat, what)?;
            let sweeps = close
                .and_then(|e| e.spending_txid.as_deref())
                .map(|txid| sweeps_of(&chain, txid))
                .unwrap_or_default();
            closed.push(ClosedChannel {
                remote_pubkey,
                channel_point,
                capacity,
                settled,
                // D62 amendment: Core Lightning writes `delayed_to_us` only once spent, so a
                // closed channel has no outstanding time-locked output; the locked money is
                // the pending force-close's (see `locked_money`).
                time_locked: 0,
                close_height: close.map(|e| e.blockheight),
                close_type: close_type(&c.close_cause).into(),
                closing_txid: close.and_then(|e| e.spending_txid.clone()),
                sweeps,
                private: c.private,
            });
        }
        // Newest first; a close with no recorded chain move has no height and sorts last.
        closed.sort_by_key(|c| std::cmp::Reverse(c.close_height));
        Ok(closed)
    }

    async fn balance(&self) -> Result<ChannelBalance, NodeError> {
        let raw = self.peer_channels().await?;
        let what = "channel list";
        let (mut local, mut remote, mut owned) = (0u64, 0u64, 0u64);
        let (mut unsettled_local, mut unsettled_remote) = (0u64, 0u64);
        let (mut pending_open_local, mut pending_open_remote) = (0u64, 0u64);
        for c in &raw.channels {
            match channel_kind(&c.state) {
                None => {
                    let spendable = c
                        .spendable_msat
                        .ok_or_else(|| missing_amount("an open channel's spendable amount"))?;
                    let receivable = c
                        .receivable_msat
                        .ok_or_else(|| missing_amount("an open channel's receivable amount"))?;
                    add_checked(&mut local, spendable, what)?;
                    add_checked(&mut remote, receivable, what)?;
                    let to_us = match c.to_us_msat {
                        Some(to_us) => Some(checked(what, history::check_msat(to_us))?),
                        None => None,
                    };
                    let mut offered = 0u64;
                    for h in &c.htlcs {
                        match h.direction.as_str() {
                            "out" => {
                                add_checked(&mut unsettled_local, h.amount_msat, what)?;
                                offered = offered.saturating_add(h.amount_msat);
                            }
                            "in" => add_checked(&mut unsettled_remote, h.amount_msat, what)?,
                            _ => {}
                        }
                    }
                    // `to_us_msat` still holds offered HTLCs until they are fulfilled, so they
                    // are not money you hold; without it, `spendable_msat` is the most the node
                    // states, used rather than refusing the balance.
                    let held = match to_us {
                        Some(to_us) => to_us.saturating_sub(offered),
                        None => spendable,
                    };
                    add_checked(&mut owned, held, what)?;
                }
                Some("opening") => {
                    // The same rule as the pending list: an opening entry with no funding point
                    // yet adds nothing; a missing amount also adds nothing instead of refusing.
                    if c.funding_point(what)?.is_some()
                        && let (Some(total), Some(to_us)) = (c.total_msat, c.to_us_msat)
                    {
                        let total = checked(what, history::check_msat(total))?;
                        let to_us = checked(what, history::check_msat(to_us))?;
                        let their = total.checked_sub(to_us).ok_or_else(|| bad_amount(what))?;
                        add_checked(&mut pending_open_local, to_us, what)?;
                        add_checked(&mut pending_open_remote, their, what)?;
                    }
                }
                Some(_) => {}
            }
        }
        let sats = |msat: u64| msat_to_sats(msat, what);
        Ok(ChannelBalance {
            owned: sats(owned)?,
            local: sats(local)?,
            remote: sats(remote)?,
            unsettled_local: sats(unsettled_local)?,
            unsettled_remote: sats(unsettled_remote)?,
            pending_open_local: sats(pending_open_local)?,
            pending_open_remote: sats(pending_open_remote)?,
        })
    }

    async fn payments(&self, page: PageRequest) -> Result<Vec<Payment>, NodeError> {
        Ok(self.list_sendpays(page).await?.0)
    }

    async fn payments_page(&self, page: PageRequest) -> Result<history::PaymentPage, NodeError> {
        let (rows, raw_count, seen) = self.list_sendpays(page).await?;
        Ok(history::PaymentPage {
            rows,
            raw_count,
            seen,
        })
    }

    fn seed_invoice_metadata(&self, rows: &[(u64, i64, u32)]) {
        locked(&self.decoded_invoices).seed(rows);
    }

    fn caches_invoice_metadata(&self) -> bool {
        true
    }

    async fn invoices(&self, page: PageRequest) -> Result<Vec<Invoice>, NodeError> {
        if page.reversed {
            return Err(NodeError::Invalid(
                "your node's invoice list can't be paged backwards on Core Lightning, so it isn't shown"
                    .into(),
            ));
        }
        let raw: RawClnInvoices = self
            .call(Endpoint::ListInvoices {
                offset: page.offset,
                limit: page.max,
            })
            .await?;
        let now = i64::try_from(crate::chain::provider::unix_now()).unwrap_or(i64::MAX);
        let mut invoices = Vec::with_capacity(raw.invoices.len());
        for entry in raw.invoices {
            let index = history::check_index(entry.created_index).map_err(invalid_invoice)?;
            let cached = {
                let cache = locked(&self.decoded_invoices);
                cache.get(index)
            };
            if let Some((created, route_hints)) = cached {
                // Already stored or decoded in this task: no decode request for this entry.
                let invoice =
                    cln_invoice_with(&entry, created, route_hints, now).map_err(invalid_invoice)?;
                invoices.push(invoice);
                continue;
            }
            let (text, bolt12) = match (entry.bolt11.as_deref(), entry.bolt12.as_deref()) {
                (Some(text), _) if !text.is_empty() => (text, false),
                (_, Some(text)) if !text.is_empty() => (text, true),
                _ => return Err(invalid_invoice("an entry with no invoice text".into())),
            };
            if text.len() > MAX_INVOICE_TEXT_BYTES {
                return Err(invalid_invoice(format!(
                    "an invoice string longer than {MAX_INVOICE_TEXT_BYTES} bytes"
                )));
            }
            let decoded = self.decode(text).await?;
            let created_raw = if bolt12 {
                decoded.invoice_created_at
            } else {
                decoded.created_at
            }
            .ok_or_else(|| {
                invalid_invoice("an invoice whose creation time couldn't be decoded".into())
            })?;
            let created = history::check_time(created_raw, now).map_err(invalid_invoice)?;
            let route_hints = if bolt12 {
                decoded.invoice_paths.len()
            } else {
                decoded.routes.len()
            };
            let route_hints = u32::try_from(route_hints).unwrap_or(u32::MAX);
            {
                let mut cache = locked(&self.decoded_invoices);
                cache.insert(index, created, route_hints);
            }
            let invoice =
                cln_invoice_with(&entry, created, route_hints, now).map_err(invalid_invoice)?;
            invoices.push(invoice);
        }
        Ok(invoices)
    }
}

impl Cln {
    /// Read one forward `listsendpays` page, skipping entries without an exact amount or fee
    /// (D62 choice 4: raw `sendonion` entries) while returning the raw page size and highest
    /// raw index so the sync advances past them and knows whether the page was short.
    async fn list_sendpays(
        &self,
        page: PageRequest,
    ) -> Result<(Vec<Payment>, u32, u64), NodeError> {
        if page.reversed {
            return Err(NodeError::Invalid(
                "your node's payment list can't be paged backwards on Core Lightning, so it isn't shown"
                    .into(),
            ));
        }
        let raw: RawSendPays = self
            .call(Endpoint::ListSendPays {
                offset: page.offset,
                limit: page.max,
            })
            .await?;
        let now = i64::try_from(crate::chain::provider::unix_now()).unwrap_or(i64::MAX);
        let raw_count = u32::try_from(raw.payments.len()).unwrap_or(u32::MAX);
        let mut rows = Vec::with_capacity(raw.payments.len());
        let mut seen = 0u64;
        for entry in raw.payments {
            let index = history::check_index(entry.created_index).map_err(payment_list_error)?;
            seen = seen.max(index);
            if let Some(payment) = cln_payment(entry, now).map_err(payment_list_error)? {
                rows.push(payment);
            }
        }
        Ok((rows, raw_count, seen))
    }
}

// ---------- the snapshot helpers ----------

/// The error when a list carries a value outside `history`'s rules.
fn checked<T>(what: &str, value: Result<T, String>) -> Result<T, NodeError> {
    value.map_err(|e| NodeError::Invalid(format!("your node's {what} has {e}, so it isn't shown")))
}

fn bad_amount(what: &str) -> NodeError {
    NodeError::Invalid(format!(
        "your node's {what} has an amount sum out of range, so it isn't shown"
    ))
}

fn missing_amount(what: &str) -> NodeError {
    NodeError::Invalid(format!(
        "your node's channel list is missing {what}, so it isn't shown"
    ))
}

/// One held msat amount checked (`history::check_msat`), added to `sum` with checked arithmetic.
fn add_checked(sum: &mut u64, value: u64, what: &str) -> Result<(), NodeError> {
    let value = checked(what, history::check_msat(value))?;
    *sum = sum.checked_add(value).ok_or_else(|| bad_amount(what))?;
    Ok(())
}

/// A checked msat amount as whole sats.
fn msat_to_sats(msat: u64, what: &str) -> Result<u64, NodeError> {
    Ok(checked(what, history::check_msat(msat))? / 1_000)
}

/// A txid as the app keeps it: 64 hex, lowercased; anything else is none.
fn txid_of(text: &str) -> Option<String> {
    let lower = text.trim().to_ascii_lowercase();
    crate::util::is_txid(&lower).then_some(lower)
}

/// `txid:vout` with the txid checked, `None` when the txid isn't 64 hex.
fn channel_point(txid: &str, outnum: u32, what: &str) -> Result<String, NodeError> {
    let txid = txid_of(txid).ok_or_else(|| {
        NodeError::Invalid(format!(
            "your node's {what} has a channel point whose txid isn't 64 hex, so it isn't shown"
        ))
    })?;
    Ok(format!("{txid}:{outnum}"))
}

/// The pending kind of a `listpeerchannels` state (D62 §3), `None` for an open channel
/// (`CHANNELD_NORMAL`, or `CHANNELD_AWAITING_SPLICE`: a channel still sends and receives while
/// a splice confirms); a state this version doesn't know is `Some("unknown")` (D62 §5),
/// never a refusal.
fn channel_kind(state: &str) -> Option<&'static str> {
    match state {
        "CHANNELD_NORMAL" | "CHANNELD_AWAITING_SPLICE" => None,
        "OPENINGD"
        | "DUALOPEND_OPEN_INIT"
        | "DUALOPEND_OPEN_COMMIT_READY"
        | "DUALOPEND_OPEN_COMMITTED"
        | "CHANNELD_AWAITING_LOCKIN"
        | "DUALOPEND_AWAITING_LOCKIN" => Some("opening"),
        "CHANNELD_SHUTTING_DOWN" | "CLOSINGD_SIGEXCHANGE" | "CLOSINGD_COMPLETE" => Some("closing"),
        "AWAITING_UNILATERAL" | "FUNDING_SPEND_SEEN" | "ONCHAIN" => Some("force_closing"),
        _ => Some("unknown"),
    }
}

/// Did both sides agree on a cooperative close? `state_changes` reached `CLOSINGD_COMPLETE`,
/// which both sides reach only after signing the mutual close, and the funding output is spent
/// (`FUNDING_SPEND_SEEN` or `ONCHAIN`). That alone does not prove the agreed transaction
/// confirmed: a peer commitment can confirm after the agreement (our last signature never
/// reached the peer, the peer was restored from a backup, or the agreed transaction was stuck).
/// The caller keeps `closing` only when no spending transaction is known or it equals
/// `scratch_txid`; a close that stopped at `CLOSINGD_SIGEXCHANGE` and was then forced never
/// shows `CLOSINGD_COMPLETE`, and a missing history keeps the cautious force-closing mapping.
fn cooperative_close_agreed(c: &RawPeerChannel) -> bool {
    matches!(c.state.as_str(), "FUNDING_SPEND_SEEN" | "ONCHAIN")
        && c.state_changes.as_ref().is_some_and(|changes| {
            changes
                .iter()
                .any(|s| s.old_state == "CLOSINGD_COMPLETE" || s.new_state == "CLOSINGD_COMPLETE")
        })
}

/// One open channel (`CHANNELD_NORMAL` or `CHANNELD_AWAITING_SPLICE`) as the app's [`Channel`].
fn open_channel(c: &RawPeerChannel) -> Result<Channel, NodeError> {
    let what = "channel list";
    let remote_pubkey = checked(what, history::check_pubkey(&c.peer_id))?;
    let channel_point = c.funding_point(what)?.ok_or_else(|| {
        NodeError::Invalid(
            "your node's channel list has an open channel with no funding point, so it isn't shown"
                .into(),
        )
    })?;
    let total = c
        .total_msat
        .ok_or_else(|| missing_amount("an open channel's total amount"))?;
    let capacity = msat_to_sats(total, what)?;
    let local = msat_to_sats(
        c.spendable_msat
            .ok_or_else(|| missing_amount("an open channel's spendable amount"))?,
        what,
    )?;
    let remote = msat_to_sats(
        c.receivable_msat
            .ok_or_else(|| missing_amount("an open channel's receivable amount"))?,
        what,
    )?;
    let private = c.private.ok_or_else(|| {
        NodeError::Invalid(
            "your node's channel list is missing whether an open channel is private, so it \
             isn't shown"
                .into(),
        )
    })?;
    Ok(Channel {
        remote_pubkey,
        peer_alias: String::new(),
        channel_point,
        capacity,
        local,
        remote,
        active: c.peer_connected,
        private,
        taproot: None,
    })
}

/// D62's amendment: did our side close this channel? The `channel_close` move's `spending_txid`
/// equals the channel's `scratch_txid`, and `state_changes` never reached
/// `CLOSINGD_SIGEXCHANGE` (`closer` is not used). A missing or malformed field: not ours.
fn our_side_closed(c: &RawPeerChannel, close: &CloseEvent) -> bool {
    let Some(scratch) = c.scratch_txid.as_deref().and_then(txid_of) else {
        return false;
    };
    if close.spending_txid.as_deref() != Some(scratch.as_str()) {
        return false;
    }
    let Some(changes) = &c.state_changes else {
        return false;
    };
    !changes
        .iter()
        .any(|s| s.old_state == "CLOSINGD_SIGEXCHANGE" || s.new_state == "CLOSINGD_SIGEXCHANGE")
}

/// The locked money of a force-closing channel: `(amount_sats, unlock_height)` when our side
/// closed and `to_us_msat` and `our_to_self_delay` are present; `None` otherwise, never a guess.
fn locked_money(c: &RawPeerChannel, close: Option<&CloseEvent>) -> Option<(u64, u32)> {
    let close = close?;
    if !our_side_closed(c, close) {
        return None;
    }
    let delay = c.our_to_self_delay?;
    let unlock = close.blockheight.checked_add(delay)?;
    let amount = history::check_msat(c.to_us_msat?).ok()? / 1_000;
    Some((amount, unlock))
}

/// Has a non-HTLC chain move spent our closing transaction? That move is the main output's
/// sweep, so no locked money is waiting; an HTLC transaction (`htlc_timeout` / `htlc_fulfill`)
/// or no recorded sweep does not prove the main output was swept.
fn close_swept(chain: &ChainMoves, close: Option<&CloseEvent>) -> bool {
    close
        .and_then(|e| e.spending_txid.as_deref())
        .and_then(|txid| chain.spends.get(txid))
        .is_some_and(|spends| spends.iter().any(|s| !s.htlc_tx))
}

/// The sweeps of a close transaction: a `to_wallet`, `htlc_timeout`, `htlc_fulfill` or
/// `penalty` move with a spending txid whose utxo spends an output of `close_txid`, plus one
/// more step only for a transaction spending an `htlc_timeout` / `htlc_fulfill` transaction's
/// output (D62's amendment). A `to_wallet` or `penalty` sweep's output is not followed.
fn sweeps_of(chain: &ChainMoves, close_txid: &str) -> Vec<String> {
    let mut sweeps = Vec::new();
    if let Some(direct) = chain.spends.get(close_txid) {
        for spend in direct {
            sweeps.push(spend.txid.clone());
            if spend.htlc_tx
                && let Some(second) = chain.spends.get(&spend.txid)
            {
                sweeps.extend(second.iter().map(|s| s.txid.clone()));
            }
        }
    }
    sweeps.sort();
    sweeps.dedup();
    sweeps
}

/// The Core Lightning-specific close value for `close_cause` (D62's amendment): the cause is a
/// reason, not a close type, so it never claims a breach, a force close or a cooperative close.
fn close_type(cause: &str) -> &'static str {
    match cause {
        "user" => "CLOSED_BY_YOU",
        "remote" => "CLOSED_BY_PEER",
        "protocol" => "CLOSED_AFTER_PROTOCOL_ERROR",
        "onchain" => "CLOSED_ONCHAIN",
        _ => "CLOSED", // "local", "unknown" and anything newer
    }
}

/// Announced addresses counted by kind, never kept (D62 §3): `torv3` → onion, `ipv4` /
/// `ipv6` → those, `dns`, `torv2` and anything else → other.
fn announced(addresses: &[RawAddress]) -> AddressCounts {
    let mut counts = AddressCounts::default();
    for a in addresses {
        let slot = match a.kind.as_str() {
            "torv3" => &mut counts.onion,
            "ipv4" => &mut counts.ipv4,
            "ipv6" => &mut counts.ipv6,
            _ => &mut counts.other,
        };
        *slot = slot.saturating_add(1);
    }
    counts
}

// ---------- clnrest's error answers ----------

/// clnrest's error body: `{"code": …, "message": "…"}`.
#[derive(Deserialize)]
struct ClnError {
    #[serde(default)]
    message: String,
}

/// Decode a 2xx body as `T`; anything else into a [`NodeError`] from clnrest's message.
fn decode<T: DeserializeOwned>(status: StatusCode, body: &[u8]) -> Result<T, NodeError> {
    if status.is_success() {
        return serde_json::from_slice(body)
            .map_err(|e| NodeError::Invalid(format!("your node's answer couldn't be read ({e})")));
    }
    let message = serde_json::from_slice::<ClnError>(body)
        .ok()
        .map(|e| e.message)
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| format!("HTTP {status}"));
    let message: String = message.chars().take(MAX_NODE_MESSAGE).collect();
    Err(classify(status, message))
}

/// Which kind of failure clnrest's answer describes: an invalid or missing rune is `Refused`;
/// anything else is an unreadable answer.
fn classify(status: StatusCode, message: String) -> NodeError {
    let lower = message.to_lowercase();
    if status == StatusCode::UNAUTHORIZED
        || status == StatusCode::FORBIDDEN
        || lower.contains("rune")
        || lower.contains("not authorized")
    {
        NodeError::Refused(message)
    } else {
        NodeError::Invalid(format!("your node answered: {message}"))
    }
}

// ---------- Core Lightning's JSON (D62 §3 and the pinned schemas) ----------

#[derive(Deserialize)]
struct RawInfo {
    id: String,
    alias: String,
    version: String,
    blockheight: u32,
    #[serde(default)]
    network: String,
    num_pending_channels: u32,
    num_active_channels: u32,
    num_inactive_channels: u32,
    address: Vec<RawAddress>,
    #[serde(default)]
    warning_bitcoind_sync: Option<String>,
    #[serde(default)]
    warning_lightningd_sync: Option<String>,
}

/// One announced address: only its kind is read; the address itself is never kept (D50).
#[derive(Deserialize)]
struct RawAddress {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Deserialize)]
struct RawPeerChannels {
    channels: Vec<RawPeerChannel>,
}

#[derive(Deserialize)]
struct RawPeerChannel {
    peer_id: String,
    peer_connected: bool,
    state: String,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    funding_txid: Option<String>,
    #[serde(default)]
    funding_outnum: Option<u32>,
    #[serde(default)]
    total_msat: Option<u64>,
    #[serde(default)]
    to_us_msat: Option<u64>,
    #[serde(default)]
    private: Option<bool>,
    #[serde(default)]
    spendable_msat: Option<u64>,
    #[serde(default)]
    receivable_msat: Option<u64>,
    #[serde(default)]
    our_to_self_delay: Option<u32>,
    #[serde(default)]
    scratch_txid: Option<String>,
    #[serde(default)]
    htlcs: Vec<RawHtlc>,
    #[serde(default)]
    state_changes: Option<Vec<RawStateChange>>,
}

impl RawPeerChannel {
    /// The funding outpoint (`txid:vout`), `None` when CLN hasn't assigned one yet (an
    /// opening entry before lock-in); a half-present or invalid point is unreadable.
    fn funding_point(&self, what: &str) -> Result<Option<String>, NodeError> {
        match (&self.funding_txid, self.funding_outnum) {
            (None, None) => Ok(None),
            (Some(txid), Some(outnum)) => channel_point(txid, outnum, what).map(Some),
            _ => Err(NodeError::Invalid(format!(
                "your node's {what} has a channel with no complete funding point, so it isn't shown"
            ))),
        }
    }
}

#[derive(Deserialize)]
struct RawHtlc {
    direction: String,
    amount_msat: u64,
}

/// One `state_changes` entry: only its states are read (did the channel reach
/// `CLOSINGD_SIGEXCHANGE`?).
#[derive(Deserialize)]
struct RawStateChange {
    old_state: String,
    new_state: String,
}

#[derive(Deserialize)]
struct RawClosedChannels {
    closedchannels: Vec<RawClosedChannel>,
}

#[derive(Deserialize)]
struct RawClosedChannel {
    #[serde(default)]
    peer_id: String,
    channel_id: String,
    funding_txid: String,
    funding_outnum: u32,
    total_msat: u64,
    final_to_us_msat: u64,
    close_cause: String,
    #[serde(default)]
    private: Option<bool>,
}

#[derive(Deserialize)]
struct RawChainMoves {
    chainmoves: Vec<RawChainMove>,
}

#[derive(Deserialize)]
struct RawChainMove {
    created_index: u64,
    account_id: String,
    primary_tag: String,
    utxo: String,
    #[serde(default)]
    spending_txid: Option<String>,
    blockheight: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSendPays {
    payments: Vec<RawSendPay>,
}

/// What is read of one `listsendpays` entry (D62 §3): never its preimage or route.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawSendPay {
    created_index: u64,
    payment_hash: String,
    groupid: u64,
    status: String,
    amount_msat: Option<u64>,
    amount_sent_msat: Option<u64>,
    created_at: Option<u64>,
    completed_at: Option<u64>,
    destination: Option<String>,
}

fn payment_list_error(e: String) -> NodeError {
    NodeError::Invalid(format!(
        "your node's payment list has {e}, so it isn't shown"
    ))
}

/// One sendpay attempt / MPP part from CLN's JSON, every value checked (D62 §3 and §5). A raw
/// `sendonion` entry without an exact amount or fee returns `Ok(None)`: it is skipped, never
/// stored as zero or a partial amount (D62 choice 4). Any other bad value refuses the page.
fn cln_payment(raw: RawSendPay, now: i64) -> Result<Option<Payment>, String> {
    let status = match raw.status.as_str() {
        "complete" => PaymentStatus::Succeeded,
        "failed" => PaymentStatus::Failed,
        _ => PaymentStatus::InFlight, // pending, and anything newer: re-read
    };
    let (Some(amount), Some(sent)) = (raw.amount_msat, raw.amount_sent_msat) else {
        return Ok(None);
    };
    let amount_msat = history::check_msat(amount)?;
    let sent_msat = history::check_msat(sent)?;
    let fee_msat = sent_msat
        .checked_sub(amount_msat)
        .ok_or_else(|| "a fee below zero".to_string())?;
    let created = history::check_time(raw.created_at.unwrap_or(0), now)?;
    let (settled, destination) = if status == PaymentStatus::Succeeded {
        let settled = raw
            .completed_at
            .filter(|t| *t > 0)
            .map(|t| history::check_time(t, now))
            .transpose()?;
        let destination = match raw
            .destination
            .as_deref()
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            Some(d) => Some(history::check_pubkey(d)?),
            None => None,
        };
        (settled, destination)
    } else {
        (None, None)
    };
    Ok(Some(Payment {
        index: history::check_index(raw.created_index)?,
        hash: history::check_hash(&raw.payment_hash)?,
        amount_msat,
        fee_msat,
        status,
        created,
        settled,
        destination,
        groupid: Some(raw.groupid),
    }))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawClnInvoices {
    invoices: Vec<RawClnInvoice>,
}

/// What is read of one `listinvoices` entry: never `payment_preimage`, and `bolt11` / `bolt12`
/// only long enough to decode creation time and route-hint count in memory (D62 §3).
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawClnInvoice {
    created_index: u64,
    label: String,
    payment_hash: String,
    status: String,
    amount_msat: Option<u64>,
    amount_received_msat: Option<u64>,
    description: String,
    expires_at: Option<u64>,
    paid_at: Option<u64>,
    bolt11: Option<String>,
    bolt12: Option<String>,
}

/// What `decode` tells of an invoice in memory: its creation time and route hints (D62 §3).
#[derive(Deserialize, Default)]
#[serde(default)]
struct RawDecodedInvoice {
    #[serde(default)]
    created_at: Option<u64>,
    #[serde(default)]
    invoice_created_at: Option<u64>,
    #[serde(default)]
    routes: Vec<serde::de::IgnoredAny>,
    #[serde(default)]
    invoice_paths: Vec<serde::de::IgnoredAny>,
}

fn invalid_invoice(e: String) -> NodeError {
    NodeError::Invalid(format!(
        "your node's invoice list has {e}, so it isn't shown"
    ))
}

/// Whether `label` is the label Core Lightning's `keysend` plugin gives the invoice it records
/// for a received keysend: `keysend-<seconds>.<nanoseconds>`, with the nanoseconds always nine
/// digits (`%09lu`). A user invoice whose label merely resembles the form is not keysend.
fn is_keysend_label(label: &str) -> bool {
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    label
        .strip_prefix("keysend-")
        .and_then(|rest| rest.split_once('.'))
        .is_some_and(|(secs, nanos)| digits(secs) && nanos.len() == 9 && digits(nanos))
}

/// One invoice from CLN's JSON with its checked creation time and route-hint count (from
/// `decode` or remembered metadata), every value checked (D62 §3 and §5): paid → settled with
/// `paid_at` and `amount_received_msat`, unpaid → open, expired → canceled, unknown → open. An
/// invoice whose `label` has the `keysend` plugin's form (`keysend-<seconds>.<nanoseconds>`,
/// nine nanosecond digits) is a keysend receipt: `keysend` is true, and its `description`
/// (`keysend`, or `keysend: <text>`) gives the sender's text without the plugin's prefix,
/// cleaned like any memo (`None` when there is none).
fn cln_invoice_with(
    raw: &RawClnInvoice,
    created: i64,
    route_hints: u32,
    now: i64,
) -> Result<Invoice, String> {
    let status = match raw.status.as_str() {
        "paid" => InvoiceStatus::Settled,
        "expired" => InvoiceStatus::Canceled,
        _ => InvoiceStatus::Open, // unpaid and anything newer: re-read
    };
    let created_raw = u64::try_from(created).unwrap_or(0);
    let settled = match status {
        InvoiceStatus::Settled => {
            let paid_at = raw.paid_at.unwrap_or(0);
            Some(if paid_at == 0 {
                created
            } else {
                history::check_time(paid_at, now)?
            })
        }
        _ => None,
    };
    let amount = if status == InvoiceStatus::Settled {
        raw.amount_received_msat.or(raw.amount_msat).unwrap_or(0)
    } else {
        raw.amount_msat.unwrap_or(0)
    };
    let expires_at = raw.expires_at.unwrap_or(created_raw);
    let expiry = i64::try_from(expires_at.saturating_sub(created_raw))
        .unwrap_or(i64::MAX)
        .min(MAX_EXPIRY);
    let keysend = is_keysend_label(&raw.label);
    // The keysend plugin writes `keysend` alone when the sender gave no text and
    // `keysend: <text>` otherwise; any other description under such a label is kept as the text.
    let description = if keysend {
        match raw.description.strip_prefix("keysend: ") {
            Some(text) => text,
            None if raw.description == "keysend" => "",
            None => raw.description.as_str(),
        }
    } else {
        raw.description.as_str()
    };
    let memo = history::clean_memo(description);
    Ok(Invoice {
        index: history::check_index(raw.created_index)?,
        hash: history::check_hash(&raw.payment_hash)?,
        amount_msat: history::check_msat(amount)?,
        status,
        created,
        settled,
        expires: created + expiry,
        memo: (!memo.is_empty()).then_some(memo),
        keysend,
        route_hints,
    })
}

#[cfg(test)]
mod tests;
