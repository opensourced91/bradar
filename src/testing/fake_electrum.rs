//! A fake Electrum server for tests and local dev — **never part of the release binary**.
//!
//! It is compiled only under `cfg(test)` (see `main.rs`) and into the dev example
//! `examples/fake_electrum.rs` (via `#[path]`). It binds `127.0.0.1` only and serves only public
//! test data: transactions built here paying addresses of the BIP84 test-vector xpub.
//!
//! One listener plays both hops the app takes to reach a node:
//! 1. the **Tor SOCKS5 proxy** — no-auth, `CONNECT` with `ATYP = DOMAINNAME` (an IP target is
//!    refused, so a test proves the app never resolves the onion name itself), success reply;
//! 2. the **Electrum server** behind it — newline-delimited JSON-RPC, answering pipelined batches
//!    request by request, in order. Like ElectrumX since 1.19 (protocol 1.6), every connection
//!    must start with `server.version`: the fake refuses any other first message with
//!    `use server.version to identify client` and closes the connection, and refuses a second
//!    `server.version` with `server.version already sent` (protocol 1.4).
//!    [`FakeElectrum::refuse_version`] makes `server.version` itself answer with an error and
//!    close the connection.
//!
//! The data comes from a [`FakeChain`]: a list of REAL `bitcoin::Transaction`s with heights
//! (0 = mempool). Everything the server answers is derived from it — `get_history`,
//! `get_balance` and `listunspent` per scripthash, the raw tx hex (its txid is the real hash),
//! and valid 80-byte block headers with the timestamps of [`block_time`].
//!
//! **A live node.** The chain can change while clients are connected — [`FakeElectrum::pay`]
//! (a mempool tx), [`FakeElectrum::mine`] (a block confirming the mempool; [`FakeElectrum::mine_split`]
//! pushes the header first and the changed statuses later),
//! [`FakeElectrum::move_tx`] / [`FakeElectrum::reorg_last_block`] (a reorg re-mining txs at
//! another height), [`FakeElectrum::remove_tx`] / [`FakeElectrum::orphan_last_block`] (a reorg —
//! or a mempool eviction — dropping txs and every descendant), [`FakeElectrum::replace`] (RBF:
//! a mempool tx replaced by a higher-fee one), [`FakeElectrum::send_coin`] (a mempool tx spending
//! one of our coins to any address: chains of unconfirmed txs) — and every subscribed client is then pushed
//! `blockchain.headers.subscribe` / `blockchain.scripthash.subscribe` notifications, with
//! statuses computed by the protocol's rule (its own implementation, independent of the app's).
//! [`FakeElectrum::drop_clients`] cuts every connection; [`FakeElectrum::drop_after`] and
//! [`FakeElectrum::drop_on`] cut one right after answering, or before answering, the next requests
//! of a method; hostile modes lie about a status or chatter notifications. Mempool heights follow
//! the protocol: 0, or -1 for a tx spending an unconfirmed output.
//!
//! **Round trips** ([`FakeElectrum::round_trips`]) count how often the client had to *wait for
//! us*: the server answers each request as soon as it has read it; when it is about to answer
//! the last request it has received and no further data is waiting on the socket, it marks
//! itself idle — the client now waits on that reply — and the next request that arrives starts
//! a new round trip. A pipelined chunk of 100
//! requests written at once is therefore one round trip, while 100 sequential calls are 100.
//! (The SOCKS5 handshake is not counted.)

use crate::wallet::derivation::{descriptor_address, scripthash};
use bitcoin::absolute::LockTime;
use bitcoin::consensus::encode::serialize_hex;
use bitcoin::hashes::Hash;
use bitcoin::hex::DisplayHex;
use bitcoin::secp256k1::Secp256k1;
use bitcoin::transaction::Version;
use bitcoin::{
    Address, Amount, BlockHash, CompactTarget, Network, OutPoint, ScriptBuf, Sequence, Transaction,
    TxIn, TxMerkleNode, TxOut, Txid, WPubkeyHash, Witness,
};
use miniscript::{Descriptor, DescriptorPublicKey};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream};
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

/// A syntactically valid **v3 onion** name (56 base32 characters + `.onion`) for configs that
/// talk to the fake: the app accepts only v3 onions (D29); the fake's proxy accepts any name.
pub const FAKE_ONION: &str = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion";

/// The BIP84 test-vector account xpub (public test data, never a real wallet).
pub const TEST_XPUB: &str = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";

/// A segwit (`wpkh`) wallet over [`TEST_XPUB`], receive + change.
pub fn segwit_descriptor() -> String {
    format!("wpkh({TEST_XPUB}/<0;1>/*)")
}

/// A taproot (`tr`) wallet over the same xpub — different addresses, so a second wallet.
pub fn taproot_descriptor() -> String {
    format!("tr({TEST_XPUB}/<0;1>/*)")
}

/// The address at `index` on `chain` (0 = receive, 1 = change) of `descriptor`.
pub fn address(descriptor: &str, chain: usize, index: u32) -> Address {
    let parsed = Descriptor::<DescriptorPublicKey>::from_str(descriptor).expect("test descriptor");
    let single = parsed
        .into_single_descriptors()
        .expect("multipath")
        .remove(chain);
    descriptor_address(&single, &Secp256k1::new(), index).expect("derive")
}

/// An address of nobody we track (a payee, or the funder of our coins).
pub fn foreign_address(tag: u8) -> Address {
    let script = ScriptBuf::new_p2wpkh(&WPubkeyHash::from_byte_array([tag; 20]));
    Address::from_script(&script, Network::Bitcoin).expect("p2wpkh")
}

/// Unix timestamp of the fake block at `height`: one block every 600 s from a fixed origin.
pub fn block_time(height: u32) -> u32 {
    1_600_000_000u32.saturating_add(height.saturating_mul(600))
}

/// Every fee in the fake chain: each funding tx and each spend pays exactly this.
pub const FEE: u64 = 1_000;

/// One input of [`FakeElectrum::send_from`].
pub enum Source {
    /// The first unspent coin paying this address.
    Coin(Address),
    /// A fresh confirmed coin of someone else, of this many sats.
    Foreign(u64),
}

/// Who one output of [`FakeElectrum::send_from`] pays.
pub enum Payee {
    /// This address.
    To(Address),
    /// A new address of nobody we track.
    Foreign,
}

/// The scripted chain the fake serves: real transactions, each with its height (0 = mempool),
/// plus optional hostile behaviour.
#[derive(Clone)]
pub struct FakeChain {
    txs: Vec<(Transaction, u32)>,
    tip: u32,
    coinbases: u32,
    substitute: HashMap<String, Txid>,
    withheld: HashSet<String>,
    trickle: Option<Duration>,
}

impl FakeChain {
    /// An empty chain whose tip is at `tip`.
    pub fn new(tip: u32) -> Self {
        FakeChain {
            txs: Vec::new(),
            tip,
            coinbases: 0,
            substitute: HashMap::new(),
            withheld: HashSet::new(),
            trickle: None,
        }
    }

    /// Pay `sats` to `to` in a new tx at `height` (0 = mempool); returns our output's outpoint.
    ///
    /// The tx spends a fresh foreign coinbase (`sats + FEE` to a foreign address) that is served
    /// by `transaction.get` but appears in none of our histories — so a sync must fetch it as a
    /// missing parent to compute the fee.
    pub fn fund(&mut self, to: &Address, sats: u64, height: u32) -> OutPoint {
        self.coinbases += 1;
        let coinbase = Transaction {
            version: Version::TWO,
            lock_time: LockTime::ZERO,
            input: vec![TxIn {
                previous_output: OutPoint::null(),
                script_sig: ScriptBuf::from_bytes(self.coinbases.to_le_bytes().to_vec()),
                sequence: Sequence::MAX,
                witness: Witness::new(),
            }],
            output: vec![TxOut {
                value: Amount::from_sat(sats + FEE),
                script_pubkey: foreign_address(0xf0).script_pubkey(),
            }],
        };
        let parent = OutPoint::new(coinbase.compute_txid(), 0);
        self.txs.push((coinbase, height.max(1)));
        let txid = self.spend(&[parent], &[(to, sats)], height);
        OutPoint::new(txid, 0)
    }

    /// A tx at `height` spending `inputs` into `outputs` (in order); returns its txid. A mempool
    /// tx (height 0) signals replace-by-fee (BIP125), as wallets do by default today.
    pub fn spend(&mut self, inputs: &[OutPoint], outputs: &[(&Address, u64)], height: u32) -> Txid {
        let sequence = if height == 0 {
            Sequence::ENABLE_RBF_NO_LOCKTIME
        } else {
            Sequence::MAX
        };
        let tx = Transaction {
            version: Version::TWO,
            lock_time: LockTime::ZERO,
            input: inputs
                .iter()
                .map(|prev| TxIn {
                    previous_output: *prev,
                    script_sig: ScriptBuf::new(),
                    sequence,
                    witness: Witness::new(),
                })
                .collect(),
            output: outputs
                .iter()
                .map(|(to, sats)| TxOut {
                    value: Amount::from_sat(*sats),
                    script_pubkey: to.script_pubkey(),
                })
                .collect(),
        };
        let txid = tx.compute_txid();
        self.txs.push((tx, height));
        txid
    }

    /// Serve an arbitrary hand-built `tx` at `height` (e.g. one with real-sized witnesses, which
    /// [`FakeChain::spend`] leaves empty); returns its txid.
    pub fn add(&mut self, tx: Transaction, height: u32) -> Txid {
        let txid = tx.compute_txid();
        self.txs.push((tx, height));
        txid
    }

    /// The scripted tx with this txid (tests compare stored facts, e.g. its vsize, against it).
    pub fn transaction(&self, txid: Txid) -> Option<&Transaction> {
        self.txs
            .iter()
            .find_map(|(tx, _)| (tx.compute_txid() == txid).then_some(tx))
    }

    /// The first scripted output paying `to`, as an outpoint (tests compare served UTXOs and
    /// stored transactions against it).
    pub fn outpoint_paying(&self, to: &Address) -> Option<OutPoint> {
        let script = to.script_pubkey();
        self.txs.iter().find_map(|(tx, _)| {
            let vout = tx.output.iter().position(|o| o.script_pubkey == script)?;
            Some(OutPoint::new(tx.compute_txid(), u32::try_from(vout).ok()?))
        })
    }

    /// Hostile: answer `transaction.get(asked)` with the hex of the different tx `served`.
    pub fn substitute(&mut self, asked: Txid, served: Txid) {
        self.substitute.insert(asked.to_string(), served);
    }

    /// Unhelpful: answer `transaction.get(txid)` with an error reply (it stays in histories).
    pub fn withhold(&mut self, txid: Txid) {
        self.withheld.insert(txid.to_string());
    }

    /// Hostile: send every reply one byte at a time, `delay` apart.
    pub fn trickle(&mut self, delay: Duration) {
        self.trickle = Some(delay);
    }
}

/// The demo scenario shared by the tests and `examples/fake_electrum.rs`. Tip 140.
///
/// Segwit wallet ([`segwit_descriptor`]):
/// - receive 0: +50 000 at height 100, spent at 130 → 30 000 to a payee + 19 000 to change 0;
/// - receive 1: +20 000 at 110 · receive 3: +7 000 at 120 (index 2 is a gap) ·
///   receive 4: +3 000 **in the mempool**.
///
/// Taproot wallet ([`taproot_descriptor`]): receive 2: +1 500 at 105.
pub fn demo_chain() -> FakeChain {
    let segwit = segwit_descriptor();
    let mut chain = FakeChain::new(140);
    let coin = chain.fund(&address(&segwit, 0, 0), 50_000, 100);
    chain.fund(&address(&taproot_descriptor(), 0, 2), 1_500, 105);
    chain.fund(&address(&segwit, 0, 1), 20_000, 110);
    chain.fund(&address(&segwit, 0, 3), 7_000, 120);
    chain.spend(
        &[coin],
        &[
            (&foreign_address(0xaa), 30_000),
            (&address(&segwit, 1, 0), 50_000 - 30_000 - FEE),
        ],
        130,
    );
    chain.fund(&address(&segwit, 0, 4), 3_000, 0);
    chain
}

/// One unspent output as `listunspent` reports it.
struct Utxo {
    txid: String,
    vout: u32,
    value: u64,
    height: u32,
}

/// Everything the server answers, precomputed from a [`FakeChain`] (rebuilt on every change).
struct Index {
    tip: u32,
    tx_hex: HashMap<String, String>,
    history: HashMap<String, Vec<(String, i64)>>,
    unspent: HashMap<String, Vec<Utxo>>,
    balance: HashMap<String, (u64, i64)>,
    substitute: HashMap<String, String>,
    withheld: HashSet<String>,
    trickle: Option<Duration>,
}

/// The Electrum scripthash of an output script (`None` for a non-standard script).
fn script_hash(script: &bitcoin::Script) -> Option<String> {
    Address::from_script(script, Network::Bitcoin)
        .ok()
        .map(|a| scripthash(&a))
}

/// The protocol's status of a history — the fake's own implementation, deliberately separate
/// from the app's (`provider::status_of`): sha256 over `tx_hash:height:` per item, lowercase hex.
pub fn fake_status(history: &[(String, i64)]) -> Option<String> {
    if history.is_empty() {
        return None;
    }
    let text: String = history.iter().map(|(t, h)| format!("{t}:{h}:")).collect();
    Some(
        bitcoin::hashes::sha256::Hash::hash(text.as_bytes())
            .to_byte_array()
            .to_lower_hex_string(),
    )
}

impl Index {
    fn build(chain: &FakeChain) -> Index {
        // Every output that pays a standard script: outpoint → (scripthash, value, height).
        let mut outputs: HashMap<OutPoint, (String, u64, u32)> = HashMap::new();
        let mut tx_hex = HashMap::new();
        let mut touches: HashMap<String, HashSet<(String, u32)>> = HashMap::new();
        for (tx, height) in &chain.txs {
            let txid = tx.compute_txid();
            tx_hex.insert(txid.to_string(), serialize_hex(tx));
            for (vout, out) in tx.output.iter().enumerate() {
                if let Some(sh) = script_hash(&out.script_pubkey) {
                    let outpoint = OutPoint::new(txid, u32::try_from(vout).expect("vout"));
                    outputs.insert(outpoint, (sh.clone(), out.value.to_sat(), *height));
                    touches
                        .entry(sh)
                        .or_default()
                        .insert((txid.to_string(), *height));
                }
            }
        }
        // Spends: an input touches the scripthash of the output it spends.
        let mut spent_at: HashMap<OutPoint, u32> = HashMap::new();
        for (tx, height) in &chain.txs {
            for input in &tx.input {
                if let Some((sh, _, _)) = outputs.get(&input.previous_output) {
                    spent_at.insert(input.previous_output, *height);
                    let entry = (tx.compute_txid().to_string(), *height);
                    touches.entry(sh.clone()).or_default().insert(entry);
                }
            }
        }
        // The protocol's mempool height: -1 when the tx spends an unconfirmed output, else 0.
        let unconfirmed: HashSet<Txid> = chain
            .txs
            .iter()
            .filter(|(_, h)| *h == 0)
            .map(|(tx, _)| tx.compute_txid())
            .collect();
        let spends_unconfirmed: HashSet<String> = chain
            .txs
            .iter()
            .filter(|(tx, _)| {
                tx.input
                    .iter()
                    .any(|i| unconfirmed.contains(&i.previous_output.txid))
            })
            .map(|(tx, _)| tx.compute_txid().to_string())
            .collect();
        let shown_height = |txid: &str, height: u32| -> i64 {
            if height > 0 {
                i64::from(height)
            } else if spends_unconfirmed.contains(txid) {
                -1
            } else {
                0
            }
        };
        // Electrum's buckets: `confirmed` = confirmed credits − confirmed spends; `unconfirmed` =
        // the mempool's net effect. listunspent = outputs nothing (not even the mempool) spends.
        let mut balance: HashMap<String, (i64, i64)> = HashMap::new();
        let mut unspent: HashMap<String, Vec<Utxo>> = HashMap::new();
        for (outpoint, (sh, value, height)) in &outputs {
            let v = i64::try_from(*value).expect("value");
            let b = balance.entry(sh.clone()).or_default();
            if *height > 0 {
                b.0 += v
            } else {
                b.1 += v
            }
            match spent_at.get(outpoint) {
                Some(&h) if h > 0 => b.0 -= v,
                Some(_) => b.1 -= v,
                None => unspent.entry(sh.clone()).or_default().push(Utxo {
                    txid: outpoint.txid.to_string(),
                    vout: outpoint.vout,
                    value: *value,
                    height: *height,
                }),
            }
        }
        for list in unspent.values_mut() {
            list.sort_by_key(|u| (u.height == 0, u.height, u.txid.clone(), u.vout));
        }
        let history = touches
            .into_iter()
            .map(|(sh, set)| {
                let mut list: Vec<(String, i64)> = set
                    .into_iter()
                    .map(|(txid, h)| {
                        let shown = shown_height(&txid, h);
                        (txid, shown)
                    })
                    .collect();
                // Confirmed in block order, then the mempool (by txid: any fixed order will do,
                // since a status hashes the history in the order it is served).
                list.sort_by_key(|(txid, h)| (*h <= 0, (*h).max(0), txid.clone()));
                (sh, list)
            })
            .collect();
        let substitute = chain
            .substitute
            .iter()
            .map(|(asked, served)| (asked.clone(), tx_hex[&served.to_string()].clone()))
            .collect();
        Index {
            tip: chain.tip,
            tx_hex,
            history,
            unspent,
            balance: balance
                .into_iter()
                .map(|(sh, (c, u))| (sh, (u64::try_from(c).expect("confirmed"), u)))
                .collect(),
            substitute,
            withheld: chain.withheld.clone(),
            trickle: chain.trickle,
        }
    }

    /// The status a client is told for `sh` (the true one, unless the node lies about it).
    fn status(&self, sh: &str, lie: &HashSet<String>) -> Option<String> {
        let list = self.history.get(sh).map_or(&[][..], |l| l);
        let mut status = fake_status(list);
        if lie.contains(sh) {
            // Hostile: announce a status no history hashes to.
            status = fake_status(&[("f".repeat(64), 1)]);
        }
        status
    }

    /// The JSON-RPC `result` for one request, or an error message.
    fn answer(&self, method: &str, params: &Value) -> Result<Value, String> {
        let first = |what: &str| params.get(0).ok_or(format!("{method}: missing {what}"));
        let scripthash = || {
            first("scripthash")?
                .as_str()
                .ok_or(format!("{method}: scripthash must be a string"))
        };
        match method {
            "server.ping" => Ok(Value::Null),
            "blockchain.headers.subscribe" => {
                Ok(json!({ "height": self.tip, "hex": header_hex(self.tip) }))
            }
            "blockchain.block.header" => {
                let height = first("height")?
                    .as_u64()
                    .and_then(|h| u32::try_from(h).ok())
                    .filter(|h| *h <= self.tip)
                    .ok_or("block.header: no block at that height")?;
                Ok(json!(header_hex(height)))
            }
            "blockchain.scripthash.get_history" => {
                let list = self.history.get(scripthash()?).map_or(&[][..], |l| l);
                Ok(json!(
                    list.iter()
                        .map(|(txid, h)| json!({ "tx_hash": txid, "height": h }))
                        .collect::<Vec<_>>()
                ))
            }
            "blockchain.scripthash.get_balance" => {
                let (c, u) = self.balance.get(scripthash()?).copied().unwrap_or((0, 0));
                Ok(json!({ "confirmed": c, "unconfirmed": u }))
            }
            "blockchain.scripthash.listunspent" => {
                let list = self.unspent.get(scripthash()?).map_or(&[][..], |l| l);
                Ok(json!(
                    list.iter()
                        .map(|u| json!({
                            "tx_hash": u.txid, "tx_pos": u.vout,
                            "value": u.value, "height": u.height,
                        }))
                        .collect::<Vec<_>>()
                ))
            }
            "blockchain.transaction.get" => {
                let txid = first("txid")?.as_str().ok_or("transaction.get: bad txid")?;
                if self.withheld.contains(txid) {
                    return Err(format!("transaction.get: not serving {txid}"));
                }
                self.substitute
                    .get(txid)
                    .or_else(|| self.tx_hex.get(txid))
                    .map(|hex| json!(hex))
                    .ok_or(format!("transaction.get: unknown tx {txid}"))
            }
            other => Err(format!("unknown method {other}")),
        }
    }
}

/// A valid 80-byte header (hex) for the fake block at `height`, stamped [`block_time`].
fn header_hex(height: u32) -> String {
    serialize_hex(&bitcoin::block::Header {
        version: bitcoin::block::Version::ONE,
        prev_blockhash: BlockHash::all_zeros(),
        merkle_root: TxMerkleNode::all_zeros(),
        time: block_time(height),
        bits: CompactTarget::from_consensus(0x1d00_ffff),
        nonce: height,
    })
}

/// Counters shared by every connection of one fake.
#[derive(Default)]
struct Stats {
    round_trips: AtomicUsize,
    requests: AtomicUsize,
    targets: Mutex<Vec<String>>,
    /// Requests per `(method, first param)` — e.g. how often one address's history was asked.
    calls: Mutex<HashMap<(String, String), usize>>,
}

/// One connected client: where to write, and what it subscribed to (with the status / tip it
/// was last told, so a change is pushed exactly once).
struct Client {
    writer: Mutex<TcpStream>,
    scripthashes: Mutex<HashMap<String, Option<String>>>,
    headers: Mutex<Option<u32>>,
}

/// The mutable chain, its precomputed answers, and the hostile switches — under one lock, so
/// an answer and the subscription it registers always see the same chain.
struct Node {
    chain: FakeChain,
    index: Index,
    lie: HashSet<String>,
    chatter: usize,
    /// When set, `server.version` answers this error message instead of the version.
    version_error: Option<String>,
    /// Loss: cut the connection right after answering the next `n` requests of a method.
    drop_after: HashMap<String, usize>,
    /// Loss: cut the connection on the next `n` requests of a method, before answering.
    drop_on: HashMap<String, usize>,
    /// The mempool moves on when a client first asks for one of these txs.
    race_on_get: Option<(Txid, RaceOnGet)>,
}

/// What happens to a listed mempool tx when a client first asks for it.
#[derive(Clone, Copy)]
enum RaceOnGet {
    /// It is evicted from the mempool.
    Evict,
    /// It is replaced by a higher-fee tx (the old and its descendants leave the mempool).
    Replace,
}

/// Test support: hold the answer to one request of `method` until `release` is sent.
struct Hold {
    method: String,
    release: Receiver<()>,
}

/// State shared by the listener, every connection and the control handle.
struct Shared {
    node: Mutex<Node>,
    clients: Mutex<Vec<Arc<Client>>>,
    stats: Stats,
    /// SOCKS targets on these ports are piped to another local server (dev: the fake LND).
    forwards: Mutex<HashMap<u16, SocketAddr>>,
    /// Test support: the next matching reply waits for its release (see hold_next).
    hold: Mutex<Option<Hold>>,
}

/// Lock, ignoring poison (a test thread that panicked must not wedge the fake for the others).
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A running fake: SOCKS5 proxy + Electrum server on one loopback port, plus the control
/// handle tests (and the example's stdin) use to change the chain. Its threads live until the
/// process exits (tests) or the example is stopped (Ctrl-C).
pub struct FakeElectrum {
    addr: SocketAddr,
    shared: Arc<Shared>,
}

impl FakeElectrum {
    /// Serve `chain` on an OS-chosen loopback port.
    pub fn start(chain: FakeChain) -> io::Result<Self> {
        Self::start_on(chain, 0)
    }

    /// Serve `chain` on `127.0.0.1:port` (0 = any free port).
    pub fn start_on(chain: FakeChain, port: u16) -> io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", port))?;
        let addr = listener.local_addr()?;
        let shared = Arc::new(Shared {
            node: Mutex::new(Node {
                index: Index::build(&chain),
                chain,
                lie: HashSet::new(),
                chatter: 0,
                version_error: None,
                drop_after: HashMap::new(),
                drop_on: HashMap::new(),
                race_on_get: None,
            }),
            clients: Mutex::new(Vec::new()),
            stats: Stats::default(),
            forwards: Mutex::new(HashMap::new()),
            hold: Mutex::new(None),
        });
        let accepting = Arc::clone(&shared);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let shared = Arc::clone(&accepting);
                // A failed connection (client went away, bad handshake) just ends its thread.
                std::thread::spawn(move || {
                    let _ = serve(stream, &shared);
                });
            }
        });
        Ok(FakeElectrum { addr, shared })
    }

    /// Pipe every SOCKS `CONNECT` to `port` (any name) to `to` instead of serving Electrum — so
    /// one `tor_proxy` reaches a second fake, like the fake LND of the dev example (D45).
    #[allow(dead_code)] // the dev example's `forward` command
    pub fn forward(&self, port: u16, to: SocketAddr) {
        lock(&self.shared.forwards).insert(port, to);
    }

    /// What to put in the config's `tor_proxy`: `127.0.0.1:<port>`.
    pub fn proxy(&self) -> String {
        self.addr.to_string()
    }

    /// Round trips so far, over all connections (see the module docs for the definition).
    pub fn round_trips(&self) -> usize {
        self.shared.stats.round_trips.load(Ordering::SeqCst)
    }

    /// JSON-RPC requests answered so far, over all connections.
    pub fn requests(&self) -> usize {
        self.shared.stats.requests.load(Ordering::SeqCst)
    }

    /// Requests of `method` so far, over all connections.
    pub fn requests_of(&self, method: &str) -> usize {
        lock(&self.shared.stats.calls)
            .iter()
            .filter(|((m, _), _)| m == method)
            .map(|(_, n)| n)
            .sum()
    }

    /// Requests of `method` whose first parameter was `param` (e.g. one scripthash).
    pub fn requests_for(&self, method: &str, param: &str) -> usize {
        lock(&self.shared.stats.calls)
            .get(&(method.to_string(), param.to_string()))
            .copied()
            .unwrap_or(0)
    }

    /// Every `host:port` a client asked the proxy to CONNECT to, in order.
    pub fn targets(&self) -> Vec<String> {
        lock(&self.shared.stats.targets).clone()
    }

    /// Connected Electrum clients right now (past the SOCKS5 handshake, not yet hung up).
    pub fn clients(&self) -> usize {
        lock(&self.shared.clients).len()
    }

    /// Current tip height.
    pub fn tip(&self) -> u32 {
        lock(&self.shared.node).chain.tip
    }

    /// Change the chain, then push what changed to every subscriber.
    fn change<T>(&self, edit: impl FnOnce(&mut FakeChain) -> T) -> T {
        let (out, pushes) = {
            let mut node = lock(&self.shared.node);
            let out = edit(&mut node.chain);
            node.index = Index::build(&node.chain);
            (out, pending_pushes(&self.shared, &node))
        };
        deliver(pushes);
        out
    }

    /// Pay `sats` to `to` in a new **mempool** tx (its parent is a fresh foreign coinbase).
    pub fn pay(&self, to: &Address, sats: u64) -> Txid {
        self.change(|chain| chain.fund(to, sats, 0).txid)
    }

    /// Mine a block: the tip moves up one and every mempool tx confirms in it. Returns the tip.
    pub fn mine(&self) -> u32 {
        self.change(|chain| {
            chain.tip += 1;
            let tip = chain.tip;
            for (_, height) in chain.txs.iter_mut().filter(|(_, h)| *h == 0) {
                *height = tip;
            }
            tip
        })
    }

    /// Mine a block like [`FakeElectrum::mine`], but push the header at once and every changed
    /// status `gap` later on a helper thread (ElectrumX sends the header, then computes and sends
    /// the statuses, within 30 s). Returns the new tip at once.
    pub fn mine_split(&self, gap: Duration) -> u32 {
        let (tip, pushes) = {
            let mut node = lock(&self.shared.node);
            node.chain.tip += 1;
            let tip = node.chain.tip;
            for (_, height) in node.chain.txs.iter_mut().filter(|(_, h)| *h == 0) {
                *height = tip;
            }
            node.index = Index::build(&node.chain);
            (tip, pending_pushes(&self.shared, &node))
        };
        let (headers, statuses): (Vec<_>, Vec<_>) = pushes
            .into_iter()
            .partition(|(_, line)| line.contains("headers.subscribe"));
        deliver(headers);
        if !statuses.is_empty() {
            std::thread::spawn(move || {
                std::thread::sleep(gap);
                deliver(statuses);
            });
        }
        tip
    }

    /// Spend the first coin paying `from` that nothing spends yet, in a new **mempool** tx: its
    /// whole value minus [`FEE`] goes to a foreign payee. `None` if `from` has no such coin.
    pub fn spend_coin(&self, from: &Address) -> Option<Txid> {
        self.send_coin(from, &foreign_address(0xbb))
    }

    /// [`FakeElectrum::pay`] `n` times at once (one change, one round of notifications): `n`
    /// mempool txs paying `sats` each to `to`.
    pub fn pay_many(&self, to: &Address, sats: u64, n: usize) -> Vec<Txid> {
        self.change(|chain| (0..n).map(|_| chain.fund(to, sats, 0).txid).collect())
    }

    /// Replace-by-fee: the mempool tx `txid` is replaced by one spending the same coins whose
    /// first output pays [`FEE`] less (a higher fee) — a new txid. The old tx and every tx
    /// descending from it leave the mempool. `None` if `txid` isn't in the mempool or its first
    /// output can't pay more.
    pub fn replace(&self, txid: Txid) -> Option<Txid> {
        self.change(|chain| replace_mempool_tx(chain, txid))
    }

    /// Spend the first coin paying `from` that nothing spends yet, in a new **mempool** tx: its
    /// whole value minus [`FEE`] goes to `to`. `None` if `from` has no such coin.
    pub fn send_coin(&self, from: &Address, to: &Address) -> Option<Txid> {
        self.change(|chain| {
            let script = from.script_pubkey();
            let spent: HashSet<OutPoint> = chain
                .txs
                .iter()
                .flat_map(|(tx, _)| tx.input.iter().map(|i| i.previous_output))
                .collect();
            let (coin, value) = chain.txs.iter().find_map(|(tx, _)| {
                let txid = tx.compute_txid();
                tx.output.iter().enumerate().find_map(|(vout, out)| {
                    let outpoint = OutPoint::new(txid, u32::try_from(vout).ok()?);
                    (out.script_pubkey == script && !spent.contains(&outpoint))
                        .then_some((outpoint, out.value.to_sat()))
                })
            })?;
            Some(chain.spend(&[coin], &[(to, value.checked_sub(FEE)?)], 0))
        })
    }

    /// A new **mempool** tx built from parts (the privacy scenarios: merged coins, coinjoins):
    /// each input is the first unspent coin paying an address that this tx doesn't already
    /// spend ([`Source::Coin`]), or a fresh confirmed coin of someone else
    /// ([`Source::Foreign`]); each output pays an address ([`Payee::To`]) or a new foreign
    /// payee ([`Payee::Foreign`], distinct per output). Whatever the outputs leave is the fee.
    /// `None` if a coin is missing or the outputs exceed the inputs.
    pub fn send_from(&self, inputs: &[Source], outputs: &[(Payee, u64)]) -> Option<Txid> {
        self.change(|chain| {
            let spent: HashSet<OutPoint> = chain
                .txs
                .iter()
                .flat_map(|(tx, _)| tx.input.iter().map(|i| i.previous_output))
                .collect();
            let mut coins: Vec<(OutPoint, u64)> = Vec::new();
            for (n, source) in inputs.iter().enumerate() {
                let coin = match source {
                    Source::Coin(from) => {
                        let script = from.script_pubkey();
                        chain.txs.iter().find_map(|(tx, _)| {
                            let txid = tx.compute_txid();
                            tx.output.iter().enumerate().find_map(|(vout, out)| {
                                let outpoint = OutPoint::new(txid, u32::try_from(vout).ok()?);
                                (out.script_pubkey == script
                                    && !spent.contains(&outpoint)
                                    && !coins.iter().any(|(c, _)| *c == outpoint))
                                .then_some((outpoint, out.value.to_sat()))
                            })
                        })?
                    }
                    Source::Foreign(sats) => {
                        let tag = 0x30u8.wrapping_add(u8::try_from(n % 64).ok()?);
                        let tip = chain.tip;
                        (chain.fund(&foreign_address(tag), *sats, tip), *sats)
                    }
                };
                coins.push(coin);
            }
            let total_in: u64 = coins.iter().map(|(_, v)| v).sum();
            let total_out: u64 = outputs.iter().map(|(_, v)| v).sum();
            if total_out > total_in {
                return None;
            }
            let payees: Vec<Address> = outputs
                .iter()
                .enumerate()
                .map(|(n, (payee, _))| match payee {
                    Payee::To(to) => to.clone(),
                    Payee::Foreign => {
                        foreign_address(0x80u8.wrapping_add(u8::try_from(n % 64).unwrap_or(0)))
                    }
                })
                .collect();
            let outs: Vec<(&Address, u64)> = payees
                .iter()
                .zip(outputs)
                .map(|(to, (_, sats))| (to, *sats))
                .collect();
            let prevs: Vec<OutPoint> = coins.iter().map(|(c, _)| *c).collect();
            Some(chain.spend(&prevs, &outs, 0))
        })
    }

    /// Reorg: `txid` is now confirmed at `height` (0 = back in the mempool).
    pub fn move_tx(&self, txid: Txid, height: u32) {
        self.change(|chain| {
            for (tx, h) in chain.txs.iter_mut() {
                if tx.compute_txid() == txid {
                    *h = height;
                }
            }
        });
    }

    /// Reorg: `txid` and every tx descending from it vanish from the chain and the mempool.
    pub fn remove_tx(&self, txid: Txid) {
        self.change(|chain| remove_with_descendants(chain, &[txid]));
    }

    /// Reorg: the last block is replaced by one at the next height holding the same txs (they
    /// "move" one block later; the tip moves up one). Returns how many txs moved.
    pub fn reorg_last_block(&self) -> usize {
        self.change(|chain| {
            let old = chain.tip;
            chain.tip += 1;
            let mut moved = 0;
            for (_, h) in chain.txs.iter_mut().filter(|(_, h)| *h == old) {
                *h = old + 1;
                moved += 1;
            }
            moved
        })
    }

    /// Reorg: the txs of the last block (and their descendants) vanish; the replacing block at
    /// the same height holds none of ours. Returns how many txs went.
    pub fn orphan_last_block(&self) -> usize {
        self.change(|chain| {
            let gone: Vec<Txid> = chain
                .txs
                .iter()
                .filter(|(_, h)| *h == chain.tip)
                .map(|(tx, _)| tx.compute_txid())
                .collect();
            let before = chain.txs.len();
            remove_with_descendants(chain, &gone);
            before - chain.txs.len()
        })
    }

    /// Hostile: announce a status for `sh` (in subscribe replies and notifications) that its
    /// history never hashes to.
    pub fn lie_about(&self, sh: &str) {
        let pushes = {
            let mut node = lock(&self.shared.node);
            node.lie.insert(sh.to_string());
            pending_pushes(&self.shared, &node)
        };
        deliver(pushes);
    }

    /// Hostile: answer `server.version` with an error reply carrying `message`, then close the
    /// connection (as ElectrumX does).
    pub fn refuse_version(&self, message: &str) {
        lock(&self.shared.node).version_error = Some(message.to_string());
    }

    /// Hostile: before each of the next `n` `scripthash.subscribe` replies, push a (harmless,
    /// current-status) notification for that scripthash — a chatty node, to overflow a queue.
    pub fn chatter(&self, n: usize) {
        lock(&self.shared.node).chatter = n;
    }

    /// Push one raw `blockchain.scripthash.subscribe` notification (any status) to every client.
    pub fn notify(&self, sh: &str, status: Option<&str>) {
        let line = scripthash_notification(sh, &status.map(str::to_string));
        let clients: Vec<_> = lock(&self.shared.clients).iter().cloned().collect();
        deliver(clients.into_iter().map(|c| (c, line.clone())).collect());
    }

    /// Hostile: push `n` notifications for `sh`, each with a different bogus status, in ONE
    /// write to every client — a flood arriving all at once.
    pub fn flood(&self, sh: &str, n: u32) {
        let burst: String = (0..n)
            .map(|i| scripthash_notification(sh, &Some(format!("{i:064x}"))))
            .collect();
        let clients: Vec<_> = lock(&self.shared.clients).iter().cloned().collect();
        deliver(clients.into_iter().map(|c| (c, burst.clone())).collect());
    }

    /// Test support: hold the answer to the next `method` request until the returned sender is
    /// sent on or dropped, so a test can wait for the client to be in a known state without a
    /// sleep. The connection waits with no lock held. One-shot.
    #[allow(dead_code)]
    pub fn hold_next(&self, method: &str) -> Sender<()> {
        let (release, release_rx) = mpsc::channel();
        *lock(&self.shared.hold) = Some(Hold {
            method: method.to_string(),
            release: release_rx,
        });
        release
    }

    /// The race of a real mempool: pay `to`, and evict that tx when it is first asked for,
    /// after its address's history listed it.
    pub fn pay_then_evict_on_get(&self, to: &Address, sats: u64) -> Txid {
        self.pay_then_race_on_get(to, sats, RaceOnGet::Evict)
    }

    /// The same race with replace-by-fee: pay `to`, and replace that tx with a higher-fee one
    /// when it is first asked for.
    pub fn pay_then_replace_on_get(&self, to: &Address, sats: u64) -> Txid {
        self.pay_then_race_on_get(to, sats, RaceOnGet::Replace)
    }

    fn pay_then_race_on_get(&self, to: &Address, sats: u64, race: RaceOnGet) -> Txid {
        let (txid, pushes) = {
            let mut node = lock(&self.shared.node);
            let txid = node.chain.fund(to, sats, 0).txid;
            node.race_on_get = Some((txid, race));
            node.index = Index::build(&node.chain);
            (txid, pending_pushes(&self.shared, &node))
        };
        deliver(pushes);
        txid
    }

    /// Cut every client connection (as a node restart or a Tor circuit loss would).
    pub fn drop_clients(&self) {
        for client in lock(&self.shared.clients).drain(..) {
            let _ = lock(&client.writer).shutdown(Shutdown::Both);
        }
    }

    /// Loss: cut the connection right after answering the next `n` requests of `method` (e.g.
    /// `blockchain.headers.subscribe`: the node gives its tip and then the link drops).
    pub fn drop_after(&self, method: &str, n: usize) {
        lock(&self.shared.node)
            .drop_after
            .insert(method.to_string(), n);
    }

    /// Loss: cut the connection when the next `n` requests of `method` arrive, before answering
    /// (a drop while a reply is in flight).
    pub fn drop_on(&self, method: &str, n: usize) {
        lock(&self.shared.node)
            .drop_on
            .insert(method.to_string(), n);
    }
}

/// Every notification a subscriber is owed after a change: a new tip, a changed status.
fn pending_pushes(shared: &Shared, node: &Node) -> Vec<(Arc<Client>, String)> {
    let mut out = Vec::new();
    for client in lock(&shared.clients).iter() {
        {
            let mut told = lock(&client.headers);
            if let Some(tip) = *told
                && tip != node.index.tip
            {
                *told = Some(node.index.tip);
                out.push((Arc::clone(client), header_notification(node.index.tip)));
            }
        }
        for (sh, told) in lock(&client.scripthashes).iter_mut() {
            let now = node.index.status(sh, &node.lie);
            if *told != now {
                told.clone_from(&now);
                out.push((Arc::clone(client), scripthash_notification(sh, &now)));
            }
        }
    }
    out
}

/// Replace mempool tx `txid` by one spending the same coins whose first output pays [`FEE`]
/// less (a higher fee) — a new txid; the old tx and its descendants leave the mempool.
fn replace_mempool_tx(chain: &mut FakeChain, txid: Txid) -> Option<Txid> {
    let mut new = {
        let (old, _) = chain
            .txs
            .iter()
            .find(|(tx, h)| *h == 0 && tx.compute_txid() == txid)?;
        old.clone()
    };
    let first = new.output.first_mut()?;
    first.value = first.value.checked_sub(Amount::from_sat(FEE))?;
    remove_with_descendants(chain, &[txid]);
    Some(chain.add(new, 0))
}

/// Remove `roots` and, transitively, every tx spending one of their outputs.
fn remove_with_descendants(chain: &mut FakeChain, roots: &[Txid]) {
    let mut gone: HashSet<Txid> = roots.iter().copied().collect();
    loop {
        let before = gone.len();
        for (tx, _) in &chain.txs {
            if tx
                .input
                .iter()
                .any(|i| gone.contains(&i.previous_output.txid))
            {
                gone.insert(tx.compute_txid());
            }
        }
        if gone.len() == before {
            break;
        }
    }
    chain
        .txs
        .retain(|(tx, _)| !gone.contains(&tx.compute_txid()));
}

/// A `blockchain.headers.subscribe` notification line for the tip at `height`.
fn header_notification(height: u32) -> String {
    let line = json!({
        "jsonrpc": "2.0",
        "method": "blockchain.headers.subscribe",
        "params": [{ "height": height, "hex": header_hex(height) }],
    });
    format!("{line}\n")
}

/// A `blockchain.scripthash.subscribe` notification line.
fn scripthash_notification(sh: &str, status: &Option<String>) -> String {
    let line = json!({
        "jsonrpc": "2.0",
        "method": "blockchain.scripthash.subscribe",
        "params": [sh, status],
    });
    format!("{line}\n")
}

/// Write each line to its client (outside the node lock); a dead client is simply skipped.
fn deliver(pushes: Vec<(Arc<Client>, String)>) {
    for (client, line) in pushes {
        let _ = lock(&client.writer).write_all(line.as_bytes());
    }
}

/// Removes a client from the shared list when its connection ends, however it ends.
struct Registered<'a> {
    shared: &'a Shared,
    client: Arc<Client>,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        lock(&self.shared.clients).retain(|c| !Arc::ptr_eq(c, &self.client));
    }
}

/// One connection: the SOCKS5 server side, then JSON-RPC until the client hangs up.
fn serve(stream: TcpStream, shared: &Shared) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut handshake_writer = stream.try_clone()?;
    let port = socks5_accept(&mut reader, &mut handshake_writer, &shared.stats)?;
    let forward = lock(&shared.forwards).get(&port).copied();
    if let Some(to) = forward {
        return pipe(reader, stream, to);
    }
    let client = Arc::new(Client {
        writer: Mutex::new(stream),
        scripthashes: Mutex::new(HashMap::new()),
        headers: Mutex::new(None),
    });
    lock(&shared.clients).push(Arc::clone(&client));
    let _registered = Registered {
        shared,
        client: Arc::clone(&client),
    };
    let stats = &shared.stats;

    let mut identified = false;
    let mut idle = true; // the first request starts the first round trip
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(()); // client closed
        }
        if idle {
            stats.round_trips.fetch_add(1, Ordering::SeqCst);
            idle = false;
        }
        let request: Value = serde_json::from_str(&line)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request["method"].as_str().unwrap_or_default().to_string();
        let first = request["params"][0]
            .as_str()
            .map(str::to_string)
            .unwrap_or_else(|| request["params"][0].to_string());
        *lock(&stats.calls)
            .entry((method.clone(), first))
            .or_default() += 1;

        // The mempool moves on between the history that listed a tx and the request for it.
        if method == "blockchain.transaction.get" {
            let mut node = lock(&shared.node);
            if let Some((txid, race)) = node.race_on_get
                && request["params"][0].as_str() == Some(txid.to_string().as_str())
            {
                node.race_on_get = None;
                match race {
                    RaceOnGet::Evict => {
                        remove_with_descendants(&mut node.chain, &[txid]);
                    }
                    RaceOnGet::Replace => {
                        replace_mempool_tx(&mut node.chain, txid);
                    }
                }
                node.index = Index::build(&node.chain);
                let pushes = pending_pushes(shared, &node);
                drop(node);
                deliver(pushes);
            }
        }

        // Protocol 1.6 (ElectrumX 1.19 and later): the first message must be `server.version`;
        // protocol 1.4: only the first `server.version` on a connection is accepted.
        let refused = if !identified {
            if method != "server.version" {
                Some(("use server.version to identify client", true))
            } else {
                identified = true;
                None
            }
        } else if method == "server.version" {
            Some(("server.version already sent", false))
        } else {
            None
        };
        // Answer (and register a subscription) under the node lock: one consistent chain.
        let (answer, chatter, trickle, close) = match refused {
            Some((message, close)) => (Err(message.to_string()), None, None, close),
            None => {
                let mut node = lock(&shared.node);
                let drop_now = match node.drop_on.get_mut(&method) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        true
                    }
                    _ => false,
                };
                if drop_now {
                    // Hang up without answering: the request is lost with the link.
                    drop(node);
                    let _ = lock(&client.writer).shutdown(Shutdown::Both);
                    return Ok(());
                }
                let answer = respond(&node, &client, &method, &request["params"]);
                let chatter = if method == "blockchain.scripthash.subscribe" && node.chatter > 0 {
                    node.chatter -= 1;
                    Some(answer.clone())
                } else {
                    None
                };
                // A refused `server.version` is an error reply and a disconnect (ElectrumX); a
                // `drop_after` request is answered, then the link is cut.
                let version_close = method == "server.version" && node.version_error.is_some();
                let drop_close = match node.drop_after.get_mut(&method) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        true
                    }
                    _ => false,
                };
                (
                    answer,
                    chatter,
                    node.index.trickle,
                    version_close || drop_close,
                )
            }
        };
        let reply = match answer {
            Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
            Err(message) => {
                json!({ "jsonrpc": "2.0", "id": id, "error": { "code": 1, "message": message } })
            }
        };
        stats.requests.fetch_add(1, Ordering::SeqCst);
        // Decided BEFORE replying, so it can't race the client: if this was the last request
        // received and nothing more is waiting, the client is now waiting on us — whatever it
        // sends next (it can only depend on this reply) starts a new round trip.
        if reader.buffer().is_empty() && !data_waiting(reader.get_ref()) {
            idle = true;
        }
        let mut bytes = Vec::new();
        if let Some(Ok(status)) = chatter {
            let sh = request["params"][0].as_str().unwrap_or_default();
            let status = status.as_str().map(str::to_string);
            bytes.extend(scripthash_notification(sh, &status).into_bytes());
        }
        bytes.extend(serde_json::to_vec(&reply)?);
        bytes.push(b'\n');
        let hold = {
            let mut slot = lock(&shared.hold);
            if slot.as_ref().is_some_and(|h| h.method == method) {
                slot.take()
            } else {
                None
            }
        };
        if let Some(hold) = hold {
            let _ = hold.release.recv();
        }
        let mut writer = lock(&client.writer);
        match trickle {
            None => writer.write_all(&bytes)?,
            Some(delay) => {
                for b in bytes {
                    writer.write_all(&[b])?; // errors once the client gives up and closes
                    std::thread::sleep(delay);
                }
            }
        }
        if close {
            return writer.shutdown(Shutdown::Both);
        }
    }
}

/// The answer to one request; a subscription is registered on `client` with the status (or
/// tip) it is told now, so later changes are pushed exactly once.
fn respond(node: &Node, client: &Client, method: &str, params: &Value) -> Result<Value, String> {
    match method {
        "server.version" => match &node.version_error {
            Some(message) => Err(message.clone()),
            None => Ok(json!(["FakeElectrum 0.1", "1.4"])),
        },
        "blockchain.scripthash.subscribe" => {
            let sh = params
                .get(0)
                .and_then(Value::as_str)
                .ok_or("scripthash.subscribe: missing scripthash")?;
            let status = node.index.status(sh, &node.lie);
            lock(&client.scripthashes).insert(sh.to_string(), status.clone());
            Ok(json!(status))
        }
        "blockchain.headers.subscribe" => {
            *lock(&client.headers) = Some(node.index.tip);
            node.index.answer(method, params)
        }
        _ => node.index.answer(method, params),
    }
}

/// Is a byte already waiting on the socket? A non-blocking `peek` (consumes nothing).
fn data_waiting(stream: &TcpStream) -> bool {
    if stream.set_nonblocking(true).is_err() {
        return false;
    }
    let waiting = matches!(stream.peek(&mut [0u8; 1]), Ok(n) if n > 0);
    let _ = stream.set_nonblocking(false);
    waiting
}

/// Pipe a client connection to `to`, both ways, until either side closes. `reader` may already
/// hold bytes the client sent after the handshake: they go first.
fn pipe(mut reader: BufReader<TcpStream>, client: TcpStream, to: SocketAddr) -> io::Result<()> {
    let upstream = TcpStream::connect(to)?;
    let mut up_writer = upstream.try_clone()?;
    let buffered = reader.buffer().to_vec();
    up_writer.write_all(&buffered)?;
    let mut up_reader = upstream;
    let mut client_writer = client;
    let back = std::thread::spawn(move || {
        let _ = io::copy(&mut up_reader, &mut client_writer);
        let _ = client_writer.shutdown(Shutdown::Both);
    });
    let _ = io::copy(reader.get_mut(), &mut up_writer);
    let _ = up_writer.shutdown(Shutdown::Both);
    let _ = back.join();
    Ok(())
}

/// The SOCKS5 server side (RFC 1928): accept "no auth", then one `CONNECT` by DOMAINNAME,
/// answered with success — and return the target port. Anything else is refused and the
/// connection closed.
fn socks5_accept(
    reader: &mut impl Read,
    writer: &mut impl Write,
    stats: &Stats,
) -> io::Result<u16> {
    let refuse = |what: &str| io::Error::new(io::ErrorKind::InvalidData, what.to_string());
    let mut head = [0u8; 2];
    reader.read_exact(&mut head)?;
    let mut methods = vec![0u8; usize::from(head[1])];
    reader.read_exact(&mut methods)?;
    if head[0] != 5 || !methods.contains(&0) {
        writer.write_all(&[5, 0xff])?;
        return Err(refuse("socks5: no acceptable method"));
    }
    writer.write_all(&[5, 0])?;

    let mut req = [0u8; 4];
    reader.read_exact(&mut req)?;
    if req[..3] != [5, 1, 0] || req[3] != 3 {
        writer.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0])?; // address type not supported
        return Err(refuse("socks5: only CONNECT by domain name"));
    }
    let mut len = [0u8; 1];
    reader.read_exact(&mut len)?;
    let mut name = vec![0u8; usize::from(len[0])];
    reader.read_exact(&mut name)?;
    let mut port = [0u8; 2];
    reader.read_exact(&mut port)?;
    let port = u16::from_be_bytes(port);
    let target = format!("{}:{port}", String::from_utf8_lossy(&name));
    lock(&stats.targets).push(target);
    writer.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
    Ok(port)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rpc(stream: &mut TcpStream, reader: &mut BufReader<TcpStream>, req: Value) -> Value {
        stream
            .write_all(format!("{req}\n").as_bytes())
            .expect("write");
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        serde_json::from_str(&line).expect("json")
    }

    /// A raw client: SOCKS5 handshake by name, then a line reader.
    fn raw_client(fake: &FakeElectrum) -> (TcpStream, BufReader<TcpStream>) {
        let mut s = TcpStream::connect(fake.addr).expect("connect");
        crate::chain::socks5::handshake(&mut s, FAKE_ONION, 50001).expect("socks5");
        let r = BufReader::new(s.try_clone().expect("clone"));
        (s, r)
    }

    /// A raw client whose first message is `server.version` (protocol 1.6).
    fn identified_client(fake: &FakeElectrum) -> (TcpStream, BufReader<TcpStream>) {
        let (mut s, mut r) = raw_client(fake);
        let reply = rpc(
            &mut s,
            &mut r,
            json!({"id": 0, "method": "server.version", "params": ["", "1.4"]}),
        );
        assert_eq!(reply["result"], json!(["FakeElectrum 0.1", "1.4"]));
        (s, r)
    }

    // Protocol 1.6 (ElectrumX 1.19 and later): any first message but `server.version` is refused
    // with the server's error, and the connection is closed.
    #[test]
    fn refuses_a_first_message_that_is_not_server_version() {
        let fake = FakeElectrum::start(demo_chain()).unwrap();
        let (mut s, mut r) = raw_client(&fake);
        let reply = rpc(
            &mut s,
            &mut r,
            json!({"id": 1, "method": "blockchain.headers.subscribe", "params": []}),
        );
        assert_eq!(
            reply["error"]["message"],
            "use server.version to identify client"
        );
        let mut rest = String::new();
        assert_eq!(
            r.read_line(&mut rest).unwrap(),
            0,
            "the refused connection was not closed"
        );
        // Once `server.version` comes first, the same request is answered — and a second
        // `server.version` is refused without closing the connection.
        let (mut s, mut r) = identified_client(&fake);
        let second = rpc(
            &mut s,
            &mut r,
            json!({"id": 1, "method": "server.version", "params": ["", "1.4"]}),
        );
        assert_eq!(second["error"]["message"], "server.version already sent");
        let reply = rpc(
            &mut s,
            &mut r,
            json!({"id": 2, "method": "blockchain.headers.subscribe", "params": []}),
        );
        assert_eq!(reply["result"]["height"], 140);
    }

    // `refuse_version`: an error reply to `server.version`, then the connection closes.
    #[test]
    fn refuse_version_answers_with_an_error_and_closes() {
        let fake = FakeElectrum::start(demo_chain()).unwrap();
        fake.refuse_version("unsupported protocol version: 1.4");
        let (mut s, mut r) = raw_client(&fake);
        let reply = rpc(
            &mut s,
            &mut r,
            json!({"id": 1, "method": "server.version", "params": ["", "1.4"]}),
        );
        assert_eq!(
            reply["error"]["message"],
            "unsupported protocol version: 1.4"
        );
        r.get_ref()
            .set_read_timeout(Some(Duration::from_millis(500)))
            .unwrap();
        let mut rest = String::new();
        assert_eq!(
            r.read_line(&mut rest).unwrap(),
            0,
            "the refused connection was not closed"
        );
    }

    // The served data is real Bitcoin data: tx hex hashes to its txid; headers parse with the
    // promised timestamps; balances/unspent follow from the transactions.
    #[test]
    fn serves_consistent_real_data() {
        let fake = FakeElectrum::start(demo_chain()).unwrap();
        let (mut s, mut r) = identified_client(&fake);
        let change0 = scripthash(&address(&segwit_descriptor(), 1, 0));
        let history = rpc(
            &mut s,
            &mut r,
            json!({"id": 1, "method": "blockchain.scripthash.get_history", "params": [change0]}),
        );
        let txid = history["result"][0]["tx_hash"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(history["result"][0]["height"], 130);
        let hex = rpc(
            &mut s,
            &mut r,
            json!({"id": 2, "method": "blockchain.transaction.get", "params": [txid]}),
        );
        let tx: Transaction =
            bitcoin::consensus::encode::deserialize_hex(hex["result"].as_str().unwrap()).unwrap();
        assert_eq!(tx.compute_txid().to_string(), txid);
        let header = rpc(
            &mut s,
            &mut r,
            json!({"id": 3, "method": "blockchain.block.header", "params": [130]}),
        );
        let header: bitcoin::block::Header =
            bitcoin::consensus::encode::deserialize_hex(header["result"].as_str().unwrap())
                .unwrap();
        assert_eq!(header.time, block_time(130));
        let balance = rpc(
            &mut s,
            &mut r,
            json!({"id": 4, "method": "blockchain.scripthash.get_balance", "params": [change0]}),
        );
        assert_eq!(
            balance["result"],
            json!({"confirmed": 19_000, "unconfirmed": 0})
        );
        let unknown = rpc(
            &mut s,
            &mut r,
            json!({"id": 5, "method": "nope", "params": []}),
        );
        assert!(unknown["error"]["message"].is_string());
        assert_eq!(fake.targets(), vec![format!("{FAKE_ONION}:50001")]);
    }

    // Sequential calls cost one round trip each; a pipelined burst costs one.
    #[test]
    fn counts_round_trips_not_requests() {
        let fake = FakeElectrum::start(demo_chain()).unwrap();
        let (mut s, mut r) = identified_client(&fake);
        assert_eq!((fake.round_trips(), fake.requests()), (1, 1));
        for id in 1..4 {
            rpc(
                &mut s,
                &mut r,
                json!({"id": id, "method": "server.ping", "params": []}),
            );
        }
        assert_eq!((fake.round_trips(), fake.requests()), (4, 4));
        let burst: String = (10..60)
            .map(|id| {
                format!(
                    "{}\n",
                    json!({"id": id, "method": "server.ping", "params": []})
                )
            })
            .collect();
        s.write_all(burst.as_bytes()).unwrap();
        for _ in 0..50 {
            let mut line = String::new();
            r.read_line(&mut line).unwrap();
        }
        assert_eq!((fake.round_trips(), fake.requests()), (5, 54));
    }

    // The proxy side refuses an IP target: the app must send the onion NAME (DNS stays in Tor).
    #[test]
    fn socks5_refuses_an_ip_target() {
        let fake = FakeElectrum::start(FakeChain::new(1)).unwrap();
        let mut s = TcpStream::connect(fake.addr).unwrap();
        s.write_all(&[5, 1, 0]).unwrap();
        let mut choice = [0u8; 2];
        s.read_exact(&mut choice).unwrap();
        assert_eq!(choice, [5, 0]);
        s.write_all(&[5, 1, 0, 1, 127, 0, 0, 1, 0, 80]).unwrap(); // ATYP = IPv4
        let mut reply = [0u8; 2];
        s.read_exact(&mut reply).unwrap();
        assert_eq!(reply, [5, 8]); // address type not supported
    }

    /// Read lines until one with `"id": id` arrives; returns it and every line before it.
    fn until_reply(reader: &mut BufReader<TcpStream>, id: u64) -> (Value, Vec<Value>) {
        let mut before = Vec::new();
        loop {
            let mut line = String::new();
            reader.read_line(&mut line).expect("read");
            let v: Value = serde_json::from_str(&line).expect("json");
            if v["id"] == json!(id) {
                return (v, before);
            }
            before.push(v);
        }
    }

    /// The next line (a pushed notification).
    fn next_line(reader: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("read");
        serde_json::from_str(&line).expect("json")
    }

    // The live node: subscriptions answer protocol statuses (hash of exactly the served
    // history), and every change — a mempool payment (height 0, its child -1), a block, a
    // reorg moving or dropping txs — is pushed once to the subscriber.
    #[test]
    fn a_live_node_pushes_protocol_correct_changes() {
        let fake = FakeElectrum::start(FakeChain::new(10)).unwrap();
        let (mut s, mut r) = identified_client(&fake);
        let to = address(&segwit_descriptor(), 0, 0);
        let sh = scripthash(&to);
        let sub = json!({"id": 1, "method": "blockchain.scripthash.subscribe", "params": [sh]});
        assert_eq!(rpc(&mut s, &mut r, sub)["result"], Value::Null); // no history yet
        let tip = json!({"id": 2, "method": "blockchain.headers.subscribe", "params": []});
        assert_eq!(rpc(&mut s, &mut r, tip)["result"]["height"], 10);
        assert_eq!(fake.clients(), 1);

        let paid = fake.pay(&to, 5_000);
        let pushed = next_line(&mut r);
        assert_eq!(pushed["method"], "blockchain.scripthash.subscribe");
        let history = vec![(paid.to_string(), 0i64)];
        assert_eq!(pushed["params"], json!([sh, fake_status(&history)]));
        // sha256("<txid>:0:") — the protocol string, checked independently of `fake_status`.
        let text = format!("{paid}:0:");
        let expected = bitcoin::hashes::sha256::Hash::hash(text.as_bytes())
            .to_byte_array()
            .to_lower_hex_string();
        assert_eq!(pushed["params"][1], json!(expected));

        // A child spending the unconfirmed coin shows height -1 (an unconfirmed input).
        let child = fake.change(|c| c.spend(&[OutPoint::new(paid, 0)], &[(&to, 4_000)], 0));
        let pushed = next_line(&mut r);
        let get = json!({"id": 3, "method": "blockchain.scripthash.get_history", "params": [sh]});
        let (reply, _) = {
            s.write_all(format!("{get}\n").as_bytes()).unwrap();
            until_reply(&mut r, 3)
        };
        let served: Vec<(String, i64)> = reply["result"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| {
                (
                    i["tx_hash"].as_str().unwrap().to_string(),
                    i["height"].as_i64().unwrap(),
                )
            })
            .collect();
        assert!(served.contains(&(child.to_string(), -1)), "{served:?}");
        assert_eq!(pushed["params"][1], json!(fake_status(&served)));

        assert_eq!(fake.mine(), 11);
        let (a, b) = (next_line(&mut r), next_line(&mut r));
        let methods = [a["method"].clone(), b["method"].clone()];
        assert!(methods.contains(&json!("blockchain.headers.subscribe")));
        assert_eq!(fake.tip(), 11);

        assert_eq!(fake.reorg_last_block(), 2); // both txs re-mined at 12
        assert_eq!(fake.tip(), 12);
        let _ = (next_line(&mut r), next_line(&mut r)); // the new tip, the new status
        assert_eq!(fake.orphan_last_block(), 2); // both gone (the child with its parent)
        let pushed = next_line(&mut r);
        assert_eq!(pushed["params"], json!([sh, null])); // the history is empty again
        fake.drop_clients();
        assert_eq!(fake.clients(), 0);
    }
}
