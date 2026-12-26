//! The Electrum client — the **only** code that talks to your node.
//!
//! [`ElectrumClient`] speaks newline-delimited JSON-RPC (the Electrum protocol) over a single
//! Tor SOCKS5 connection (see [`crate::chain::socks5`]) to your own server's onion address. A hostile or
//! stalled peer can neither exhaust memory nor hang the app: every reply line is size-capped,
//! each operation also has an aggregate byte/item budget charged before parsing or retaining its
//! replies, every call has an overall deadline on top of per-read/write socket timeouts, unrelated
//! lines are skipped only up to a cap, and the connect + SOCKS handshake are time-bounded too.
//! Results are consumed by value and decoded one chunk at a time. Every per-address or per-tx
//! method is batched ([`ElectrumClient::subscribe_scripthashes`],
//! [`ElectrumClient::histories`], [`ElectrumClient::get_balances`],
//! [`ElectrumClient::list_unspents`], [`ElectrumClient::transactions_hex`],
//! [`ElectrumClient::block_times`]): requests are pipelined in chunks of 100 per round-trip,
//! because on Tor latency — not bandwidth — dominates.
//!
//! **Version identification (protocol 1.6).** Every connection starts with
//! `server.version("", "1.4")`, before any other request and never pipelined: ElectrumX 1.19
//! and later refuses a client whose first message is anything else. The empty client name leaves
//! no app name or version in the server's log, protocol 1.4 keeps the `blockchain.scripthash.*`
//! methods this client uses (1.7 replaces them), and the server's version text is not checked.
//!
//! **Notification routing (D24c, D27).** Once we subscribe (the live engine, `crate::chain::live`), the
//! node pushes *notifications* on the same connection, interleaved with replies. Every incoming
//! line is classified ([`classify`]): a reply (has an `id`) goes to the call waiting for it; a
//! known notification (a `method`, no `id`) is queued — in a **bounded** queue
//! ([`NOTIFICATION_QUEUE`]); a full queue never drops silently but raises a flag
//! ([`ElectrumClient::take_overflow`]) the engine answers with a full re-check; anything else
//! counts toward the per-call skip cap. [`ElectrumClient::wait_notification`] is the idle wait
//! of the live loop, with its own short timeout — independent of the per-call deadline, which
//! still bounds every request.

use crate::chain::socks5::{self, DeadlineStream};
use crate::wallet::derivation::scripthash;
use bitcoin::Address;
use bitcoin::hashes::{Hash, sha256};
use bitcoin::hex::DisplayHex;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::error::Error;
use std::io::{self, BufRead, BufReader, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Hard ceiling on a single JSON-RPC reply. A hostile or confused node could otherwise send an
/// unterminated or gigantic line and OOM us; `read_line` has no limit of its own. 16 MiB is far
/// above any legitimate reply (the biggest is a standard-limit tx's hex, ~2 MB) yet bounded.
const MAX_RESPONSE_BYTES: u64 = 16 * 1024 * 1024;

/// The most remote diagnostic text retained or sent to the page: 4 KiB from the source, plus an
/// ellipsis when it was cut. Ordinary Electrum errors are a short line; this bounds odd replies.
pub(crate) const MAX_REMOTE_ERROR_BYTES: usize = 4 * 1024;

/// Bound remote error text on a UTF-8 character boundary before it is retained or published.
pub(crate) fn truncate_remote_error(text: &str) -> String {
    if text.len() <= MAX_REMOTE_ERROR_BYTES {
        return text.to_string();
    }
    let mut end = MAX_REMOTE_ERROR_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut bounded = String::with_capacity(end + '…'.len_utf8());
    bounded.push_str(&text[..end]);
    bounded.push('…');
    bounded
}

/// A stalled Tor read would otherwise hang sync forever; a stalled write, nearly as long. Cap how
/// long one read/write may block — on timeout the I/O errors and propagates, so sync aborts and
/// keeps whatever is already stored (D18). Secondary guard: [`CALL_DEADLINE`] bounds the total.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);

/// Overall wall-clock budget for one call or one batch chunk, however the bytes arrive. Per-read
/// timeouts alone can't stop a peer trickling 1 byte every 59 s; this deadline can.
pub const CALL_DEADLINE: Duration = Duration::from_secs(120);

/// TCP connect to the local Tor proxy. It's on this machine, so this only fails slow if the
/// proxy address is wrong (e.g. a firewalled host).
const PROXY_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Budget for the whole SOCKS5 handshake, which includes Tor building a circuit to the onion
/// service. 120 s matches Tor's own default `SocksTimeout`.
const HANDSHAKE_DEADLINE: Duration = Duration::from_secs(120);

/// Lines that are neither a reply we wait for nor a known notification are skipped — but a peer
/// that only ever sends such lines would keep us reading forever. Past this many, give up.
const MAX_SKIPPED_LINES: u32 = 1_000;

/// Most notifications buffered while calls are in flight. A real wallet sees a handful per
/// block; a node flooding us can't grow memory past this — the overflow flag is raised instead
/// and the engine re-checks every address (nothing is lost, only re-asked).
pub const NOTIFICATION_QUEUE: usize = 10_000;

/// Batches are sent in chunks of at most this many requests. Writing a huge batch before reading
/// any reply can deadlock (both sides' socket buffers fill while each waits for the other), and a
/// smaller chunk keeps each one well inside [`CALL_DEADLINE`].
pub(crate) const BATCH_CHUNK: usize = 100;

/// Aggregate reply bytes one ordinary batch may retain. The large-history measurement's L tier uses
/// small transactions and needs only a fraction of this; 256 MiB still leaves room for 100,000 much
/// larger honest replies.
const BATCH_REPLY_BYTES: usize = 256 * 1024 * 1024;

/// Aggregate top-level entries (or replies, when a result is not an array) in one ordinary batch.
/// Derived from the byte ceiling and the smallest honest history entry (~90 bytes):
/// 256 MiB / 90 ≈ 2.99 M, rounded up so the byte budget fires first on honest-shaped replies.
const BATCH_REPLY_ITEMS: usize = 3_000_000;

/// Aggregate reply bytes in one catch-up round, including histories, transactions and parents. The
/// large-history measurement's largest L round fits with margin. B-Radar keeps 256 MiB even though
/// `MAX_NEW_TXS` admits larger rounds: 100,000 new transactions with two foreign parents each, at
/// about 1 KiB of hex apiece, charge about 300,000 KiB (293 MiB) before histories and block times.
/// Such a round fails loudly and stays failed: an intentional choice of bounded memory over
/// avoiding that lockout (D59).
const CATCH_UP_REPLY_BYTES: usize = 256 * 1024 * 1024;

/// Aggregate top-level entries/replies in one catch-up round. Derived like the batch ceiling:
/// 256 MiB / ~90 bytes per smallest history entry ≈ 2.99 M, rounded up. Thus honest-shaped
/// replies hit the byte ceiling first, and even 100,000 new txs plus their history entries, one
/// parent and one block time each (400,000 items) cannot be refused by the item ceiling.
const CATCH_UP_REPLY_ITEMS: usize = 3_000_000;

/// Aggregate reply bytes in one pending refresh, including listunspent, pending txs and parents.
/// The existing 100,000-output seed and 8 MiB pending-transaction caps fit with ample headroom.
const PENDING_REPLY_BYTES: usize = 64 * 1024 * 1024;

/// Aggregate top-level entries/replies in one pending refresh. Derived from the byte ceiling and
/// the smallest honest history entry: 64 MiB / ~90 bytes ≈ 745,655, rounded up to 750,000 so
/// honest-shaped histories and listunspent replies reach the byte budget before this item budget.
const PENDING_REPLY_ITEMS: usize = 750_000;

/// Byte and top-level item accounting for one Electrum operation. The byte charge happens before
/// JSON parsing; the item charge happens before the parsed reply enters the result map. An array
/// charges its number of entries (one for an empty array), so many listunspent/history entries
/// cannot hide behind the reply count. Calling [`ReplyBudget::fresh`] on a template starts a new
/// operation with the same limits and zero usage.
#[derive(Clone, Debug)]
pub struct ReplyBudget {
    operation: &'static str,
    max_bytes: usize,
    max_items: usize,
    bytes: usize,
    items: usize,
}

impl ReplyBudget {
    /// Limits for one standalone batch or verified history fetch.
    pub fn batch() -> Self {
        Self::new("batch", BATCH_REPLY_BYTES, BATCH_REPLY_ITEMS)
    }

    /// Limits shared by every reply in one 100-address catch-up round.
    pub fn catch_up() -> Self {
        Self::new("catch-up round", CATCH_UP_REPLY_BYTES, CATCH_UP_REPLY_ITEMS)
    }

    /// Limits shared by the overlay, pending transactions and their parents in one refresh.
    pub fn pending() -> Self {
        Self::new("pending refresh", PENDING_REPLY_BYTES, PENDING_REPLY_ITEMS)
    }

    /// An independent budget, also used by tests to make the first excess reply small and cheap.
    pub fn new(operation: &'static str, max_bytes: usize, max_items: usize) -> Self {
        Self {
            operation,
            max_bytes,
            max_items,
            bytes: 0,
            items: 0,
        }
    }

    /// The same operation and limits, with no replies charged yet.
    pub fn fresh(&self) -> Self {
        Self::new(self.operation, self.max_bytes, self.max_items)
    }

    /// Charge a raw reply line before asking serde_json to allocate its parsed value.
    fn charge_bytes(&mut self, bytes: usize) -> Result<(), Box<dyn Error>> {
        let next = self
            .bytes
            .checked_add(bytes)
            .ok_or("electrum: reply byte accounting overflowed")?;
        if next > self.max_bytes {
            return Err(format!(
                "electrum: {} exceeded its reply byte budget of {} bytes",
                self.operation, self.max_bytes
            )
            .into());
        }
        self.bytes = next;
        Ok(())
    }

    /// Charge top-level result entries before the value is retained in the reply map.
    fn charge_items(&mut self, items: usize) -> Result<(), Box<dyn Error>> {
        let next = self
            .items
            .checked_add(items)
            .ok_or("electrum: reply item accounting overflowed")?;
        if next > self.max_items {
            return Err(format!(
                "electrum: {} exceeded its reply item budget of {} entries",
                self.operation, self.max_items
            )
            .into());
        }
        self.items = next;
        Ok(())
    }
}

/// How many addresses the live engine's gap walk (D24, D27) probes per window: one
/// [`BATCH_CHUNK`], so each window costs exactly one round-trip. The walk's result doesn't depend
/// on it (see [`crate::chain::gap_walk`]); a window only probes a few addresses past the gap's end.
pub const WALK_WINDOW: u32 = 100;

/// An address's transaction history: (txid, block height) pairs, in the node's (protocol)
/// order. Height > 0 = confirmed in that block; 0 = in the mempool with confirmed inputs;
/// -1 = in the mempool spending another unconfirmed tx.
pub type AddrHistory = Vec<(String, i64)>;

/// A message the node pushed on its own (JSON-RPC with a `method` and no `id`) because we
/// subscribed to something.
#[derive(Debug, Clone, PartialEq)]
pub enum Notification {
    /// A new chain tip (`blockchain.headers.subscribe`).
    Header {
        /// Its height.
        height: u32,
    },
    /// An address's status changed (`blockchain.scripthash.subscribe`).
    ScriptHash {
        /// The address's Electrum scripthash.
        scripthash: String,
        /// Its new status ([`status_of`] its history); `None` = no history at all.
        status: Option<String>,
    },
}

/// What one incoming line is.
#[derive(Debug, PartialEq)]
enum Line {
    /// A reply to request `id`: its `result`, or the node's error text.
    Reply {
        id: u64,
        result: Result<Value, String>,
    },
    /// A well-formed notification of a method we know.
    Notice(Notification),
    /// Anything else: counts toward the skip cap.
    Unrelated,
}

/// Classify one parsed line: a reply (it has a numeric `id`), a notification (a known `method`
/// with well-formed `params`, no `id`), or unrelated. Pure; untrusted input never panics here.
fn classify(mut line: Value) -> Line {
    if let Some(id) = line.get("id").and_then(Value::as_u64) {
        let result = match line.get("error").filter(|e| !e.is_null()) {
            Some(err) => Err(truncate_remote_error(&err.to_string())),
            // Reading a string key's id succeeded, so `line` is an object and this write is safe.
            None => Ok(line["result"].take()),
        };
        return Line::Reply { id, result };
    }
    let params = &line["params"];
    let notice = match line.get("method").and_then(Value::as_str) {
        Some("blockchain.headers.subscribe") => params[0]["height"]
            .as_u64()
            .and_then(|h| u32::try_from(h).ok())
            .map(|height| Notification::Header { height }),
        // Exactly `[scripthash, status]`: a missing status must not read as "no history".
        Some("blockchain.scripthash.subscribe") => match params.as_array().map(Vec::as_slice) {
            Some([sh, status]) => match (sh.as_str().filter(|s| is_hex32(s)), parse_status(status))
            {
                (Some(sh), Ok(status)) => Some(Notification::ScriptHash {
                    scripthash: sh.to_string(),
                    status,
                }),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    };
    notice.map_or(Line::Unrelated, Line::Notice)
}

/// Is `s` 32 bytes as 64 lowercase hex — the shape of a scripthash and of a status, as of a txid?
fn is_hex32(s: &str) -> bool {
    crate::util::is_txid(s)
}

/// Pure helper: a status from the node — `null` (no history) or 64 lowercase hex.
fn parse_status(v: &Value) -> Result<Option<String>, Box<dyn Error>> {
    match v {
        Value::Null => Ok(None),
        Value::String(s) if is_hex32(s) => Ok(Some(s.clone())),
        _ => Err("subscribe: malformed status".into()),
    }
}

/// An address's **status**, computed the way the Electrum protocol defines it ("Status" in the
/// protocol basics): the history items, in the order the protocol lists them — confirmed ones
/// in blockchain order, then mempool ones — are each written as `tx_hash:height:` (the txid in
/// hex; the height in decimal: the block height, or `0` for a mempool tx with confirmed
/// inputs, `-1` for one with an unconfirmed input) and concatenated; the status is the SHA-256
/// of that string, as lowercase hex. An empty history has no status: `None` (the node's
/// `null`). We hash the history **exactly as the node listed it**, so a node whose
/// `get_history` doesn't match the status it announced is caught (D27).
pub fn status_of(history: &[(String, i64)]) -> Option<String> {
    if history.is_empty() {
        return None;
    }
    let mut text = String::new();
    for (txid, height) in history {
        text.push_str(txid);
        text.push(':');
        text.push_str(&height.to_string());
        text.push(':');
    }
    Some(
        sha256::Hash::hash(text.as_bytes())
            .to_byte_array()
            .to_lower_hex_string(),
    )
}

/// A balance in satoshis. Electrum reports two buckets.
#[derive(Debug, PartialEq)]
pub struct Balance {
    /// Sats in confirmed transactions.
    pub confirmed: u64,
    /// Net sats from mempool transactions; negative when an unconfirmed tx spends from here.
    pub unconfirmed: i64,
}

/// One unspent output of an address, as `listunspent` reports it.
#[derive(Debug, PartialEq)]
pub struct Unspent {
    /// Id of the transaction that created it (checked: 64 lowercase hex).
    pub txid: String,
    /// Its output index in that transaction.
    pub vout: u32,
    /// Value in sats.
    pub value: u64,
    /// Block height; 0 = still unconfirmed (in the mempool).
    pub height: u32,
}

/// The live engine was stopped (Lock, a config save, a new session): what every call of a
/// client given that engine's stop flag ([`ElectrumClient::with_stop`]) returns once it is set
/// — so a long batch ends within one reply instead of running on after the Lock (D44).
#[derive(Debug)]
pub struct Stopped;

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the live engine was stopped")
    }
}

impl Error for Stopped {}

/// The server answered one request with a JSON-RPC **error** (an unknown tx, a history it
/// refuses to send, …) — the connection itself is fine. Callers that can carry on without that
/// one answer tell it apart with `downcast_ref` (the next-spend checks, D53, record it and move
/// on); everyone else treats it like any failed call. The text is the server's, capped at
/// [`MAX_REMOTE_ERROR_BYTES`] on a UTF-8 boundary, shown only to the signed-in user, never logged.
#[derive(Debug)]
pub struct ServerError(pub String);

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "electrum error: {}", self.0)
    }
}

impl Error for ServerError {}

/// A connection to one Electrum server through the Tor SOCKS5 proxy. Blocking by design: callers
/// on the async runtime use `tokio::task::spawn_blocking` (D64).
pub struct ElectrumClient {
    reader: BufReader<DeadlineStream>, // owns the single Tor connection
    next_id: u64,                      // JSON-RPC request id, bumped each call
    call_deadline: Duration,           // per call / per batch chunk; a field so tests can shrink it
    queue: VecDeque<Notification>,     // notifications read while waiting for replies
    queue_cap: usize,                  // bound of `queue` (NOTIFICATION_QUEUE unless shrunk)
    overflowed: bool,                  // a notification didn't fit: re-check everything
    last_contact: Option<u64>,         // unix time of the last well-formed line from the node
    stop: Option<Arc<AtomicBool>>,     // the engine's stop flag, checked between replies
}

impl ElectrumClient {
    /// Open a Tor connection to `onion:port` via the SOCKS5 `proxy`, then identify this client
    /// with `server.version("", "1.4")` — the connection's first message. Both the TCP connect
    /// to the proxy and the whole handshake (incl. Tor's circuit build) are time-bounded.
    /// Fails if Tor isn't running, the proxy address is wrong, the hidden service is unreachable,
    /// or the server refuses `server.version`.
    // An *associated function* (no `self`) — like a constructor / classmethod.
    // `Self` is shorthand for the type we're impl-ing (ElectrumClient).
    pub fn connect(
        proxy: &str,
        onion: &str,
        port: u16,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let tcp = socks5::connect_proxy(proxy, PROXY_CONNECT_TIMEOUT)?;
        let mut stream = DeadlineStream::new(
            tcp,
            Instant::now() + HANDSHAKE_DEADLINE,
            READ_TIMEOUT,
            WRITE_TIMEOUT,
            "electrum",
        );
        socks5::handshake(&mut stream, onion, port)
            .map_err(|e| format!("tor: could not reach the Electrum onion service: {e}"))?;
        let mut client = Self::from_stream(stream, CALL_DEADLINE);
        client.identify()?;
        Ok(client)
    }

    /// Name this connection to the server (`server.version`), the first message on every
    /// connection: ElectrumX 1.19 and later (protocol 1.6) refuses anything else. The client name
    /// stays empty so the server's log learns no app name or version; protocol 1.4 keeps the
    /// `blockchain.scripthash.*` methods this client uses (1.7 replaces them). The server's
    /// version text is not checked. Not pipelined: this reply is awaited before anything else.
    fn identify(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        self.call("server.version", json!(["", "1.4"]))?;
        Ok(())
    }

    /// Set the per-call deadline (normally [`CALL_DEADLINE`] = 120 s). The live engine passes
    /// its configured value; tests shrink it to prove a trickling server is cut off quickly.
    pub fn with_call_deadline(mut self, deadline: Duration) -> Self {
        self.call_deadline = deadline;
        self
    }

    /// Set the notification queue's bound (normally [`NOTIFICATION_QUEUE`]); tests shrink it to
    /// provoke an overflow.
    pub fn with_queue_cap(mut self, cap: usize) -> Self {
        self.queue_cap = cap;
        self
    }

    /// Wrap an already-established stream (the tunnel to the node, or a test fake).
    fn from_stream(stream: DeadlineStream, call_deadline: Duration) -> Self {
        Self {
            reader: BufReader::new(stream),
            next_id: 0,
            call_deadline,
            queue: VecDeque::new(),
            queue_cap: NOTIFICATION_QUEUE,
            overflowed: false,
            last_contact: None,
            stop: None,
        }
    }

    /// Share the engine's stop flag (D44): once it is set, every call ends with [`Stopped`] at
    /// the next reply it would read or the next chunk it would send.
    pub fn with_stop(mut self, stop: Arc<AtomicBool>) -> Self {
        self.stop = Some(stop);
        self
    }

    /// `Err(Stopped)` once the engine's stop flag is set. `Relaxed` is enough: the flag carries
    /// no other data with it, and seeing it one reply late is harmless.
    fn check_stop(&self) -> Result<(), Box<dyn Error>> {
        match &self.stop {
            Some(stop) if stop.load(Ordering::Relaxed) => Err(Stopped.into()),
            _ => Ok(()),
        }
    }

    /// When the node last sent us a well-formed message (a reply or a notification), as unix
    /// seconds; `None` before the first one. The status pill's "last contact" (D30).
    pub fn last_contact(&self) -> Option<u64> {
        self.last_contact
    }

    /// Start the clock for one call / batch chunk.
    fn arm_deadline(&mut self) {
        self.reader
            .get_mut()
            .set_deadline(Instant::now() + self.call_deadline);
    }

    // A *method* — takes `&mut self` because it changes the client's state.
    // Sends one request and returns the JSON "result" value: a pipelined chunk of one.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn std::error::Error>> {
        let mut budget = ReplyBudget::batch();
        self.call_chunk(&[(method, params)], &mut budget)?
            .pop()
            .ok_or_else(|| "electrum: reply missing".into())
    }

    /// Read ONE line (size-capped, under the armed deadline) and classify it. EOF is an error.
    /// A batch charges its raw bytes before parsing, so the byte budget precedes Value allocation.
    fn read_classified(
        &mut self,
        budget: Option<&mut ReplyBudget>,
    ) -> Result<Line, Box<dyn Error>> {
        let mut response = String::new();
        if !read_capped_line(&mut self.reader, &mut response, MAX_RESPONSE_BYTES)? {
            return Err("electrum: connection closed".into());
        }
        if let Some(budget) = budget {
            budget.charge_bytes(response.len())?;
        }
        let parsed: Value = serde_json::from_str(&response)?;
        self.last_contact = Some(unix_now());
        Ok(classify(parsed))
    }

    /// Queue a notification — or, when the queue is full, raise the overflow flag instead (the
    /// engine then re-checks every address, so dropping this one loses nothing).
    fn enqueue(&mut self, notification: Notification) {
        if self.queue.len() < self.queue_cap {
            self.queue.push_back(notification);
        } else {
            self.overflowed = true;
        }
    }

    /// Send MANY requests and collect their results — the key to a fast sync.
    ///
    /// On a Tor link, latency (not bandwidth or CPU) dominates: each `call` pays one full
    /// round-trip. Here we *pipeline* — write a chunk of up to [`BATCH_CHUNK`] requests before
    /// reading any reply — so N requests cost ~N/100 round-trips instead of N. Results come back
    /// **in the same order as `reqs`**. `budget` is shared by every chunk: raw bytes are charged
    /// before parsing, and top-level array entries/replies are charged before each reply is kept.
    /// Exceeding either limit fails the whole operation; no partial vector is returned.
    fn call_batch(
        &mut self,
        reqs: &[(&str, Value)],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut out = Vec::new();
        for chunk in reqs.chunks(BATCH_CHUNK) {
            self.check_stop()?;
            out.extend(self.call_chunk(chunk, budget)?);
        }
        Ok(out)
    }

    /// One pipelined round-trip: write every request in `reqs`, then read until each has answered.
    /// Replies can arrive in any order, so we match them by `id`.
    fn call_chunk(
        &mut self,
        reqs: &[(&str, Value)],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        if reqs.is_empty() {
            return Ok(Vec::new());
        }
        self.arm_deadline();
        // Assign a contiguous id block [first_id, next_id) and write all requests up front.
        let first_id = self.next_id;
        let mut payload = String::new();
        for (i, (method, params)) in reqs.iter().enumerate() {
            let id = first_id + i as u64;
            payload.push_str(&serde_json::to_string(
                &json!({ "id": id, "method": method, "params": params }),
            )?);
            payload.push('\n');
        }
        self.next_id = first_id + reqs.len() as u64;
        self.reader.get_mut().write_all(payload.as_bytes())?;

        // Drain lines until every id in our block has answered: replies go into the map,
        // notifications into the queue, anything else counts toward the skip cap. An error
        // reply is kept like any other, so the whole chunk is read before it is reported: the
        // connection stays in step with the server (D53).
        let mut results: HashMap<u64, Result<Value, String>> = HashMap::new();
        let mut skipped = 0u32;
        while results.len() < reqs.len() {
            self.check_stop()?;
            match self.read_classified(Some(&mut *budget))? {
                Line::Reply { id, result } if (first_id..self.next_id).contains(&id) => {
                    let items = match &result {
                        Ok(Value::Array(entries)) => entries.len().max(1),
                        _ => 1,
                    };
                    budget.charge_items(items)?;
                    results.insert(id, result);
                }
                Line::Notice(notification) => self.enqueue(notification),
                Line::Reply { .. } | Line::Unrelated => skip_unrelated(&mut skipped)?,
            }
        }
        // Reassemble in request order (the loop only exits once every id in the block answered);
        // the first error reply, in request order, is the chunk's error.
        (first_id..self.next_id)
            .map(|id| match results.remove(&id) {
                Some(Ok(value)) => Ok(value),
                Some(Err(err)) => Err(ServerError(format!("(id {id}) {err}")).into()),
                None => Err("electrum: reply missing".into()),
            })
            .collect()
    }

    /// Subscribe to new chain tips: returns the current tip (height and its parsed 80-byte
    /// header); from now on the node pushes a [`Notification::Header`] per new tip.
    pub fn subscribe_headers(&mut self) -> Result<(u32, bitcoin::block::Header), Box<dyn Error>> {
        let result = self.call("blockchain.headers.subscribe", json!([]))?;
        let height = u32::try_from(result["height"].as_u64().ok_or("no height")?)?;
        let hex = result["hex"]
            .as_str()
            .ok_or("headers.subscribe: no header")?;
        Ok((height, bitcoin::consensus::encode::deserialize_hex(hex)?))
    }

    /// Subscribe to MANY addresses, pipelined (one round-trip per 100): returns each one's
    /// current status (`None` = no history; a [`status_of`]-shaped hash otherwise), aligned 1:1
    /// with `addresses`. From now on the node pushes a [`Notification::ScriptHash`] whenever
    /// one of them changes. Re-subscribing just returns the current status again.
    pub fn subscribe_scripthashes(
        &mut self,
        addresses: &[Address],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Option<String>>, Box<dyn Error>> {
        self.per_address(
            "blockchain.scripthash.subscribe",
            addresses,
            budget,
            |value| parse_status(&value),
        )
    }

    /// Keep-alive (`server.ping`): proves the link still works after a quiet spell.
    pub fn ping(&mut self) -> Result<(), Box<dyn Error>> {
        self.call("server.ping", json!([]))?;
        Ok(())
    }

    /// The next notification: a queued one at once, else wait up to `timeout` for one to
    /// arrive (`Ok(None)` when none did). The idle wait uses `timeout` — short, so the engine
    /// checks its commands at least once a second — and only once a line has *started* to
    /// arrive does reading it switch to the per-call deadline, so a timeout never cuts a line
    /// in half. Replies nobody waits for and unknown lines count toward the skip cap.
    pub fn wait_notification(
        &mut self,
        timeout: Duration,
    ) -> Result<Option<Notification>, Box<dyn Error>> {
        if let Some(queued) = self.queue.pop_front() {
            return Ok(Some(queued));
        }
        let until = Instant::now() + timeout;
        let mut skipped = 0u32;
        loop {
            self.reader.get_mut().set_deadline(until);
            match self.reader.fill_buf() {
                Ok([]) => return Err("electrum: connection closed".into()),
                Ok(_) => {} // a line has begun: read it whole below
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    return Ok(None);
                }
                Err(e) => return Err(e.into()),
            }
            self.arm_deadline();
            match self.read_classified(None)? {
                Line::Notice(notification) => return Ok(Some(notification)),
                Line::Reply { .. } | Line::Unrelated => skip_unrelated(&mut skipped)?,
            }
        }
    }

    /// Did a notification overflow the queue since the last call? Clears the flag.
    pub fn take_overflow(&mut self) -> bool {
        std::mem::take(&mut self.overflowed)
    }
    /// One request per address, all with the same `method` and the address's scripthash as the
    /// only param — the shape of every per-address Electrum call. Replies are decoded and reduced
    /// one pipelined chunk at a time, so their JSON Values do not coexist with every parsed output.
    fn per_address<T>(
        &mut self,
        method: &str,
        addresses: &[Address],
        budget: &mut ReplyBudget,
        parse: impl FnMut(Value) -> Result<T, Box<dyn Error>>,
    ) -> Result<Vec<T>, Box<dyn Error>> {
        let reqs: Vec<(&str, Value)> = addresses
            .iter()
            .map(|a| (method, json!([scripthash(a)])))
            .collect();
        self.map_replies(&reqs, budget, parse)
    }

    /// Parse one chunk before asking for the next, retaining only the caller's parsed outputs.
    fn map_replies<T>(
        &mut self,
        reqs: &[(&str, Value)],
        budget: &mut ReplyBudget,
        mut parse: impl FnMut(Value) -> Result<T, Box<dyn Error>>,
    ) -> Result<Vec<T>, Box<dyn Error>> {
        let mut out = Vec::with_capacity(reqs.len());
        for chunk in reqs.chunks(BATCH_CHUNK) {
            for value in self.call_batch(chunk, budget)? {
                out.push(parse(value)?);
            }
        }
        Ok(out)
    }

    /// The full history of MANY addresses (`get_history`), pipelined (one round-trip per
    /// 100), each in the node's order. Results align 1:1 with `addresses`.
    pub fn histories(
        &mut self,
        addresses: &[Address],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<AddrHistory>, Box<dyn Error>> {
        self.per_address(
            "blockchain.scripthash.get_history",
            addresses,
            budget,
            parse_history,
        )
    }

    /// Confirmed + unconfirmed balance of MANY addresses, pipelined (one round-trip per 100).
    /// Results align 1:1 with `addresses`.
    pub fn get_balances(
        &mut self,
        addresses: &[Address],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Balance>, Box<dyn Error>> {
        self.per_address(
            "blockchain.scripthash.get_balance",
            addresses,
            budget,
            |value| parse_balance(&value),
        )
    }

    /// Unspent outputs of MANY addresses, pipelined (one round-trip per 100). Results align 1:1
    /// with `addresses`: `out[i]` lists the unspent outputs of `addresses[i]` — confirmed and
    /// mempool ones (height 0), **minus** any output a mempool tx already spends. The live
    /// engine's pending overlay reads both facts from it (D30).
    pub fn list_unspents(
        &mut self,
        addresses: &[Address],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Vec<Unspent>>, Box<dyn Error>> {
        self.per_address(
            "blockchain.scripthash.listunspent",
            addresses,
            budget,
            parse_listunspent,
        )
    }

    /// Raw transaction hex for MANY txids, pipelined (one round-trip per 100). Results align 1:1 with
    /// `txids` (same order), so `out[i]` is the hex of `txids[i]`. Callers that retain parsed
    /// transactions pass one chunk at a time, dropping each chunk's raw hex before the next.
    pub fn transactions_hex(
        &mut self,
        txids: &[String],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        let reqs: Vec<(&str, Value)> = txids
            .iter()
            .map(|t| ("blockchain.transaction.get", json!([t])))
            .collect();
        self.map_replies(&reqs, budget, parse_tx_hex)
    }

    /// Block timestamps (unix seconds) for MANY heights, pipelined (one round-trip per 100), each decoded
    /// from its 80-byte header. Results align 1:1 with `heights`. One attempt only — the
    /// whole-batch retry policy lives in `sync` (D18), not here.
    pub fn block_times(
        &mut self,
        heights: &[u32],
        budget: &mut ReplyBudget,
    ) -> Result<Vec<u32>, Box<dyn Error>> {
        let reqs: Vec<(&str, Value)> = heights
            .iter()
            .map(|h| ("blockchain.block.header", json!([h])))
            .collect();
        self.map_replies(&reqs, budget, |value| parse_block_time(&value))
    }
}

/// Now, as unix seconds (0 if the clock is before 1970).
pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Count one skipped (unrelated) line; error once a call has skipped [`MAX_SKIPPED_LINES`].
fn skip_unrelated(skipped: &mut u32) -> Result<(), Box<dyn Error>> {
    *skipped += 1;
    if *skipped > MAX_SKIPPED_LINES {
        return Err(
            format!("electrum: over {MAX_SKIPPED_LINES} unrelated replies — giving up").into(),
        );
    }
    Ok(())
}

/// Read ONE newline-terminated reply into `buf`, never pulling more than `max_bytes`.
///
/// `read_line` alone would copy an unbounded line straight into memory — a cheap OOM for a hostile
/// node. We wrap the reader in `Take`, which refuses to yield past the cap, so the allocation is
/// bounded no matter what the peer sends. Returns `Ok(false)` on a clean EOF *before any byte*
/// (connection closed, mirroring `read_line`'s `0` return). A read that stops without a trailing
/// `'\n'` means we either hit the cap mid-line or the peer closed mid-reply — neither is a parsable
/// reply, so we error instead of handing back a truncated line as if it were data.
/// `buf` must be fresh per call (the caller owns a per-reply `String`). We take the reader *by
/// value* as `impl BufRead` and callers pass `&mut self.reader`: `&mut R` is itself `BufRead`, so
/// `take` (which consumes its receiver) just moves the borrow, never the underlying stream.
fn read_capped_line(
    reader: impl BufRead,
    buf: &mut String,
    max_bytes: u64,
) -> Result<bool, Box<dyn Error>> {
    let n = reader.take(max_bytes).read_line(buf)?;
    if n == 0 {
        return Ok(false); // clean EOF: connection closed
    }
    if !buf.ends_with('\n') {
        return Err(format!("electrum: response exceeds {max_bytes} bytes").into());
    }
    Ok(true)
}

/// Pure helper: parse one `get_history` result (a JSON array) into (txid, height) pairs.
/// Takes the Value by value so each txid moves into the parsed history without a second String.
fn parse_history(result: Value) -> Result<AddrHistory, Box<dyn Error>> {
    let Value::Array(items) = result else {
        return Err("history: not an array".into());
    };
    let mut out = Vec::with_capacity(items.len());
    for mut item in items {
        // `get_mut` returns None for a non-object; mutable indexing would panic on malformed JSON.
        let txid = match item.get_mut("tx_hash").map(Value::take) {
            Some(Value::String(txid)) if crate::util::is_txid(&txid) => txid,
            Some(Value::String(_)) => return Err("history: tx_hash is not a txid".into()),
            _ => return Err("history: no tx_hash".into()),
        };
        let height = item["height"].as_i64().ok_or("history: no height")?;
        if height < -1 {
            return Err("history: impossible height".into());
        }
        out.push((txid, height));
    }
    Ok(out)
}

/// Pure helper: one `transaction.get` result (a hex string) → the same owned String.
fn parse_tx_hex(result: Value) -> Result<String, Box<dyn Error>> {
    match result {
        Value::String(hex) => Ok(hex),
        _ => Err("transaction.get: not a string".into()),
    }
}

/// Pure helper: one `block.header` result (an 80-byte header hex) → its unix timestamp.
fn parse_block_time(result: &Value) -> Result<u32, Box<dyn Error>> {
    let hex = result.as_str().ok_or("block.header: not a string")?;
    let header: bitcoin::block::Header = bitcoin::consensus::encode::deserialize_hex(hex)?;
    Ok(header.time)
}

/// Pure helper: one `listunspent` result (a JSON array) → its unspent outputs. Everything is
/// server-supplied: a missing field, a negative number, a height or output index past `u32`, or a
/// `tx_hash` that isn't a canonical txid (it reaches the page and the detail URL) is an error,
/// never a wrap.
fn parse_listunspent(result: Value) -> Result<Vec<Unspent>, Box<dyn Error>> {
    let Value::Array(items) = result else {
        return Err("listunspent: not an array".into());
    };
    let mut out = Vec::with_capacity(items.len());
    for mut item in items {
        // `get_mut` returns None for a non-object; mutable indexing would panic on malformed JSON.
        let txid = match item.get_mut("tx_hash").map(Value::take) {
            Some(Value::String(txid)) if crate::util::is_txid(&txid) => txid,
            Some(Value::String(_)) => return Err("utxo: tx_hash is not a txid".into()),
            _ => return Err("utxo: no tx_hash".into()),
        };
        let vout = u32::try_from(item["tx_pos"].as_u64().ok_or("utxo: no tx_pos")?)?;
        let value = item["value"].as_u64().ok_or("utxo: no value")?;
        let height = u32::try_from(item["height"].as_u64().ok_or("utxo: no height")?)?;
        out.push(Unspent {
            txid,
            vout,
            value,
            height,
        });
    }
    Ok(out)
}

/// Pure helper: turn Electrum's balance JSON into a Balance. It belongs to no type —
/// just input -> output — so it's a free function, private to this module.
fn parse_balance(raw_balance: &Value) -> Result<Balance, Box<dyn Error>> {
    let confirmed = raw_balance["confirmed"].as_u64().ok_or("no confirmed")?;
    let unconfirmed = raw_balance["unconfirmed"]
        .as_i64()
        .ok_or("no unconfirmed")?;
    Ok(Balance {
        confirmed,
        unconfirmed,
    })
}

#[cfg(test)]
mod tests;
