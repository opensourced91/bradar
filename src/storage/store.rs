//! Encrypted, versioned history store (SQLCipher via `rusqlite`) — the wallet-relevant
//! transaction graph (D16). The DB is keyed with a random 256-bit **raw** key held in the vault
//! (D23) — SQLCipher runs no KDF and never sees the passphrase. Schema changes are tracked with
//! SQLite's `user_version` and applied by [`MIGRATIONS`] at open.
//!
//! **Which DBs open (D38).** A new DB goes through every migration. An existing one opens only
//! at [`BASELINE_VERSION`] or later (and is migrated up to the latest); one older than that, or
//! newer than this app knows, is refused with a [`SchemaRefusal`] — checked through a read-only
//! connection, so the refused file stays byte-identical.
//!
//! **Ownership is derived, never stamped (D21).** The `addresses` table lists every used address
//! of every configured wallet, keyed by the wallet's stable id (its descriptor checksum). An
//! output is ours iff its `address` is in that table; queries JOIN on it. Invariant: `addresses`
//! only holds wallets present in the current config — removing a wallet *forgets* it
//! ([`forget_wallets`]), with `secure_delete` so the erased rows are overwritten on disk.
//!
//! **The store mirrors the chain (v7, D27).** Each address row carries the Electrum *status* of
//! the history it was last processed against; the live engine (`crate::chain::live`) re-processes an
//! address only when the node announces a different status, and applies what changed —
//! new confirmed txs, changed heights, vanished txs — in ONE SQL transaction together with the
//! new status ([`apply_changes`]).
//!
//! **Not everything here comes from the node any more (v8, D34).** The `labels` table holds
//! your own words — the one thing a rescan can't rebuild. Its queries live in
//! `crate::labels::store`; a reorg or a rescan never touches it, and forgetting a wallet deletes
//! that wallet's labels together with its history, in the same transaction.
//!
//! **What a removal is allowed to purge (D21, D44).** `meta.pending_forget` marks what a config
//! save is removing (wallet ids and/or `lightning`): written before the vault write, cleared
//! after the purge. Unlock purges only unlisted wallets and Lightning rows the mark names
//! ([`pending_forget`]); anything else unlisted is refused unchanged by
//! `crate::storage::access::check_listed`.

use crate::storage::db_key::DbKey;
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::error::Error;
use std::path::Path;
use zeroize::Zeroizing;

/// SQL text, at compile time: `$before`, then an expression that is true when the stored tx
/// whose id is the column `$txid` spends a coin of yours (an input whose coin's address is in
/// `addresses`), then `$after`. Half of the change rule (D25, `crate::wallet::classify::is_change`): the
/// Coins view asks it of a coin's own tx, Activity of the tx that made the coin an input spends
/// — one definition, so the two can't drift (D44). A macro, not a `const`, because `concat!`
/// only joins literals.
macro_rules! with_spends_yours {
    ($before:literal, $txid:literal, $after:literal) => {
        concat!(
            $before,
            "EXISTS (SELECT 1 FROM inputs pi
                       LEFT JOIN outputs pp ON pp.txid = pi.prev_txid AND pp.vout = pi.prev_vout
                       JOIN addresses pa    ON pa.address = COALESCE(pi.address, pp.address)
                      WHERE pi.txid = ",
            $txid,
            ")",
            $after
        )
    };
}
pub(crate) use with_spends_yours;

mod migrations;
use migrations::MIGRATIONS;

/// The oldest schema an existing `history.db` may have to be opened (D38): v8, which this
/// version migrates to v9 (D43), v10 (D46), v11 (D47), v12 (D48), v13 (D50), v14 (D53),
/// v15 (D59) and v16 (D62). Older DBs are refused, not upgraded — see [`SchemaRefusal`].
pub const BASELINE_VERSION: i64 = 8;

/// The schema this version creates and migrates to: one per [`MIGRATIONS`] entry.
fn latest_version() -> i64 {
    // A few dozen entries at most: the cast can't truncate.
    MIGRATIONS.len() as i64
}

/// Why [`open`] refused an existing `history.db` (D38). The file was only read, through a
/// read-only connection: it is left exactly as it was. Callers tell it apart from other errors
/// with `downcast_ref` and show the user what to do.
#[derive(Debug, PartialEq)]
pub enum SchemaRefusal {
    /// Its schema predates [`BASELINE_VERSION`]: this app has no upgrade path for it.
    TooOld {
        /// The DB's `user_version`.
        found: i64,
    },
    /// A newer app wrote it: migrating "down" isn't possible, and writing to it could lose data.
    TooNew {
        /// The DB's `user_version`.
        found: i64,
        /// The newest schema this app knows.
        known: i64,
    },
}

impl std::fmt::Display for SchemaRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchemaRefusal::TooOld { found } => write!(
                f,
                "history.db has schema version {found}; this app opens version \
                 {BASELINE_VERSION} and later"
            ),
            SchemaRefusal::TooNew { found, known } => write!(
                f,
                "history.db has schema version {found}; this app knows up to version {known}"
            ),
        }
    }
}

impl Error for SchemaRefusal {}

/// THE definition of "a tx touches an owned address" — the only one: every purge
/// ([`delete_unowned_txs`]) and the live engine's per-address view ([`txs_touching`]) build on
/// it. The txids touching the `addresses` rows `a` that satisfy `{filter}`: a tx touches an
/// address if one of its outputs pays it, or one of its inputs spends an output paying it —
/// known from `inputs.address` or, for a row where that is NULL, by following
/// `(prev_txid, prev_vout)` to the stored parent output.
const TOUCHED_TXIDS: &str = "
    SELECT o.txid FROM outputs o JOIN addresses a ON a.address = o.address WHERE {filter}
    UNION
    SELECT i.txid FROM inputs i JOIN addresses a ON a.address = i.address WHERE {filter}
    UNION
    SELECT i.txid FROM inputs i
      JOIN outputs p   ON p.txid = i.prev_txid AND p.vout = i.prev_vout
      JOIN addresses a ON a.address = p.address
     WHERE {filter}";

/// [`TOUCHED_TXIDS`] with its filter filled in (a fixed condition on `a`, never user text).
pub(crate) fn touched_txids(filter: &str) -> String {
    TOUCHED_TXIDS.replace("{filter}", filter)
}

/// The outputs, inputs and next-spend results (v14, D53) left without their tx row go with it.
const DELETE_DANGLING_ROWS: &str = "
    DELETE FROM outputs     WHERE txid NOT IN (SELECT txid FROM txs);
    DELETE FROM inputs      WHERE txid NOT IN (SELECT txid FROM txs);
    DELETE FROM next_spends WHERE txid NOT IN (SELECT txid FROM txs);";

/// Open (creating if needed) the encrypted history DB at `path` (in the data directory, D22),
/// unlock it with the vault-held raw `key` (D23), and apply any pending migrations. A wrong key
/// fails here; an existing DB outside the versions this app opens is refused untouched with a
/// [`SchemaRefusal`] ([`check_version`], D38).
pub fn open(path: &Path, key: &DbKey) -> Result<Connection, Box<dyn Error>> {
    if path.exists() {
        check_version(path, key)?;
    }
    let conn = connect(path)?;
    apply_raw_key(&conn, None, key)?;
    finish_open(conn)
}

/// May the existing DB at `path` be opened for writing (D38)? Reads its `user_version` through a
/// **read-only** connection — which also verifies `key` — so nothing is written, created or
/// re-permissioned before the answer is yes. Version 0 is a DB no migration ever committed to
/// (each step commits together with its version bump), so it holds no data and is set up like a
/// new one.
///
/// **A hot journal (D47).** If the app stopped in the middle of a write (killed, a crash, power
/// loss), `history.db-journal` still holds the pages that write had changed, and the DB is only
/// consistent again once SQLite copies them back — its own crash recovery, the *rollback*. A
/// read-only connection isn't allowed to do that, so its first read fails with
/// `SQLITE_READONLY_ROLLBACK`. Only on that error the version is read again through a
/// read-**write** connection without `SQLITE_OPEN_CREATE` (the file exists; nothing new is
/// made): that first read rolls the unfinished write back. No app data is written — the DB
/// returns to its last committed state — and the refusals below still apply to what it holds.
fn check_version(path: &Path, key: &DbKey) -> Result<(), Box<dyn Error>> {
    let found = match read_version(path, key, OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Err(e) if needs_rollback(e.as_ref()) => {
            read_version(path, key, OpenFlags::SQLITE_OPEN_READ_WRITE)?
        }
        other => other?,
    };
    let known = latest_version();
    if found > known {
        return Err(Box::new(SchemaRefusal::TooNew { found, known }));
    }
    if found != 0 && found < BASELINE_VERSION {
        return Err(Box::new(SchemaRefusal::TooOld { found }));
    }
    Ok(())
}

/// The `user_version` of the DB at `path`, through a connection opened with exactly `flags` and
/// keyed with `key`. The connection closes when this returns.
fn read_version(path: &Path, key: &DbKey, flags: OpenFlags) -> Result<i64, Box<dyn Error>> {
    let conn = Connection::open_with_flags(path, flags)?;
    apply_raw_key(&conn, None, key)?;
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Is `e` SQLite saying "a hot journal is here and this read-only connection can't roll it
/// back" (`SQLITE_READONLY_ROLLBACK`, extended code 776)? Any other error is not.
fn needs_rollback(e: &(dyn Error + 'static)) -> bool {
    matches!(
        e.downcast_ref::<rusqlite::Error>(),
        Some(rusqlite::Error::SqliteFailure(f, _))
            if f.extended_code == rusqlite::ffi::SQLITE_READONLY_ROLLBACK
    )
}

/// `Connection::open` + owner-only permissions.
fn connect(path: &Path) -> Result<Connection, Box<dyn Error>> {
    let conn = Connection::open(path)?;
    // Owner-only (0600), same reasoning as the vault: this file is your full transaction
    // graph. It's SQLCipher-encrypted, so this is defense-in-depth — don't leave it
    // group/world-readable for a backup/sync tool to copy.
    // (SQLite may create a transient `-journal` sidecar during writes; the DB file is the
    // durable one we harden here.)
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(conn)
}

/// `PRAGMA [schema.]key = "x'<hex>'"`: the raw-key form, so SQLCipher uses the 256 bits as the
/// AES key directly — no PBKDF2. Must run before any other access. The SQL text carries the key,
/// so it lives in a `Zeroizing` buffer.
fn apply_raw_key(
    conn: &Connection,
    schema: Option<&str>,
    key: &DbKey,
) -> Result<(), Box<dyn Error>> {
    let target = schema.map(|s| format!("{s}.")).unwrap_or_default();
    let sql = Zeroizing::new(format!(
        "PRAGMA {target}key = \"{}\";",
        key.sqlcipher_literal().as_str()
    ));
    conn.execute_batch(&sql)?;
    Ok(())
}

/// SQLite's page cache per connection, in KiB (negative = KiB, positive = pages): 64 MiB (D47).
const CACHE_KIB: i64 = 64 * 1024;

/// Every open, after keying: `secure_delete` on, the page cache, then migrate (whose first read
/// verifies the key).
fn finish_open(conn: Connection) -> Result<Connection, Box<dyn Error>> {
    // Real erasure (D21): deleted rows are overwritten with zeros, not just unlinked. Per
    // connection, so it is set on every open.
    conn.pragma_update(None, "secure_delete", true)?;
    // The page cache (D47). Every page read from the file is decrypted and its HMAC checked
    // (SQLCipher); the OS file cache can't help, it holds ciphertext. With SQLite's default
    // 2 MB a whole-history query (privacy, the chart, the coins) decrypted the same pages again
    // and again: 4-7x slower from ~10k transactions up. 64 MiB holds a large history; memory is
    // taken only as pages are read and freed when the connection closes, at Lock — the same
    // decrypted data the app holds in its own structures while unlocked. Per connection.
    conn.pragma_update(None, "cache_size", -CACHE_KIB)?;
    // The first read below also *verifies* the key — a wrong key can't decrypt, so it errors.
    migrate(&conn)?;
    Ok(conn)
}

/// Apply migrations beyond the DB's current `user_version`, in order. Each one runs in its own
/// SQL transaction together with its version bump, so a crash can't leave a half-applied step
/// that the next start would trip over.
fn migrate(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate() {
        let version = i64::try_from(i + 1)?;
        if current < version {
            let step = conn.unchecked_transaction()?; // `&Connection`: no other tx is open here
            step.execute_batch(sql)?;
            step.pragma_update(None, "user_version", version)?;
            step.commit()?;
        }
    }
    Ok(())
}

/// Test support: have we stored this transaction?
#[cfg(test)]
pub fn tx_exists(conn: &Connection, txid: &str) -> Result<bool, Box<dyn Error>> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM txs WHERE txid = ?1", [txid], |r| {
        r.get(0)
    })?;
    Ok(n > 0)
}

/// One output of a transaction about to be stored.
pub struct OutputRow {
    /// Output index within its tx.
    pub vout: i64,
    /// Value in sats.
    pub value: i64,
    /// Standard address of the output script, if it has one. Whether it is ours is not stored
    /// here: it follows from `addresses` (D21).
    pub address: Option<String>,
}

/// One input of a transaction about to be stored.
pub struct InputRow {
    /// Input index within its tx.
    pub vin: i64,
    /// Txid of the output this input spends.
    pub prev_txid: String,
    /// Index of that output.
    pub prev_vout: i64,
    /// The spent output's (value, address); `None` only for a coinbase input.
    pub spent: Option<SpentOutput>,
    /// Its `nSequence` (D43).
    pub sequence: u32,
    /// Are its ECDSA signatures all low-R? `None` = no ECDSA signature found, or one that
    /// doesn't parse ([`crate::privacy::fingerprint::low_r`], D43).
    pub low_r: Option<bool>,
}

/// A whole transaction — its row plus every output and input — ready to be stored as one unit.
pub struct TxRecord {
    /// The transaction id (hex).
    pub txid: String,
    /// Confirmation height.
    pub height: i64,
    /// Block timestamp, unix seconds.
    pub block_time: u32,
    /// Fee in sats; `None` for a coinbase.
    pub fee: Option<i64>,
    /// Virtual size in vB (`bitcoin::Transaction::vsize`) — the fee rate's denominator (D26).
    pub vsize: i64,
    /// Its `nVersion` (D43).
    pub version: i32,
    /// Its `nLockTime` (D43).
    pub locktime: u32,
    /// Every output, in vout order.
    pub outputs: Vec<OutputRow>,
    /// Every input, in vin order.
    pub inputs: Vec<InputRow>,
}

/// Test support: store ONE transaction with all its outputs and inputs **atomically** (one SQL
/// transaction): if any insert fails, nothing of this tx is kept. Production writes go through
/// [`apply_changes`], which gives a whole round of the live engine the same guarantee.
#[cfg(test)]
pub fn insert_tx_atomic(conn: &mut Connection, rec: &TxRecord) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?; // rolled back on drop unless committed
    insert_record(&sql, rec)?;
    sql.commit()?;
    Ok(())
}

/// Insert one whole record — tx row, outputs, inputs — inside the caller's SQL transaction.
/// **A tx already stored is stored again** with this record's facts (a rescan from scratch
/// re-stores every tx, D43): the tx row and its inputs are rewritten — the same facts, plus
/// whatever an older row lacked (v9's version, locktime, sequence, low-R) — and its outputs,
/// which never change for a txid, are kept.
fn insert_record(sql: &Connection, rec: &TxRecord) -> Result<(), Box<dyn Error>> {
    insert_tx(sql, rec)?;
    for o in &rec.outputs {
        insert_output(sql, &rec.txid, o.vout, o.value, o.address.as_deref())?;
    }
    for i in &rec.inputs {
        insert_input(sql, &rec.txid, i)?;
    }
    Ok(())
}

/// Insert (or rewrite, see [`insert_record`]) a transaction row. `fee` is `None` for a coinbase;
/// `vsize`, `version` and `locktime` are always known for a tx stored now (D26, D43). Private:
/// callers go through `insert_record` (inside `apply_changes`, or the test-only
/// `insert_tx_atomic`).
fn insert_tx(conn: &Connection, rec: &TxRecord) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "INSERT INTO txs (txid, height, block_time, fee, vsize, version, locktime) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT (txid) DO UPDATE SET height = excluded.height, \
           block_time = excluded.block_time, fee = excluded.fee, vsize = excluded.vsize, \
           version = excluded.version, locktime = excluded.locktime",
        params![
            rec.txid,
            rec.height,
            rec.block_time,
            rec.fee,
            rec.vsize,
            rec.version,
            rec.locktime
        ],
    )?;
    Ok(())
}

/// Insert an output. Whether it is ours is not stored: it is derived from `addresses` (D21).
fn insert_output(
    conn: &Connection,
    txid: &str,
    vout: i64,
    value: i64,
    address: Option<&str>,
) -> Result<(), Box<dyn Error>> {
    conn.execute(
        "INSERT OR IGNORE INTO outputs (txid, vout, value, address) VALUES (?1, ?2, ?3, ?4)",
        params![txid, vout, value, address],
    )?;
    Ok(())
}

/// Insert (or rewrite, see [`insert_record`]) an input of `txid`. Its `spent` value/address
/// describe the output it spends — resolved at sync time (D18: never NULL for a real spend;
/// both `None` only for a coinbase input).
fn insert_input(conn: &Connection, txid: &str, i: &InputRow) -> Result<(), Box<dyn Error>> {
    // `as_ref` borrows the tuple inside the `Option` (no clone); `as_deref` then turns the
    // borrowed `Option<String>` into an `Option<&str>`.
    let (value, address) = match i.spent.as_ref() {
        Some((v, a)) => (Some(*v), a.as_deref()),
        None => (None, None),
    };
    conn.execute(
        "INSERT INTO inputs (txid, vin, prev_txid, prev_vout, value, address, sequence, low_r) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) \
         ON CONFLICT (txid, vin) DO UPDATE SET prev_txid = excluded.prev_txid, \
           prev_vout = excluded.prev_vout, value = excluded.value, address = excluded.address, \
           sequence = excluded.sequence, low_r = excluded.low_r",
        params![
            txid,
            i.vin,
            i.prev_txid,
            i.prev_vout,
            value,
            address,
            i.sequence,
            i.low_r
        ],
    )?;
    Ok(())
}

/// Balance of our controlled coins over time, as `(unix_time, cumulative_sats)` points.
/// Credits = our outputs; debits = those outputs when spent. "Ours" = the output's address is
/// in `addresses` (D21). Deltas at one block height are netted into one point, and points
/// follow height: a block's time need only pass the median of the previous eleven, so it can
/// be earlier than its parent's. A point whose time is not later than the one before joins it,
/// keeping the balance from dipping before the receipt that funds a spend.
pub fn balance_over_time(conn: &Connection) -> Result<Vec<(i64, i64)>, Box<dyn Error>> {
    let mut stmt = conn.prepare(
        "SELECT MAX(time), SUM(delta) FROM (
            SELECT t.height AS height, t.block_time AS time, o.value AS delta
              FROM outputs o
              JOIN addresses a ON a.address = o.address
              JOIN txs t       ON t.txid = o.txid
             WHERE t.block_time IS NOT NULL
            UNION ALL
            SELECT st.height AS height, st.block_time AS time, -o.value AS delta
              FROM outputs o
              JOIN addresses a ON a.address = o.address
              JOIN inputs i    ON i.prev_txid = o.txid AND i.prev_vout = o.vout
              JOIN txs   st    ON st.txid = i.txid
             WHERE st.block_time IS NOT NULL
         ) GROUP BY height ORDER BY height",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?;
    let mut running = 0i64;
    let mut out: Vec<(i64, i64)> = Vec::new();
    for row in rows {
        let (time, delta) = row?;
        running += delta;
        match out.last_mut() {
            // A block whose time is earlier or equal joins the previous point, keeping its
            // time: the balance after it still comes later, never back in time.
            Some(last) if time <= last.0 => last.1 = running,
            _ => out.push((time, running)),
        }
    }
    Ok(out)
}

/// What an output is worth to a spender: its value in sats and its address (`None` when the
/// script isn't a standard payable address). The unit resolved per input and persisted on it.
pub type SpentOutput = (i64, Option<String>);

/// Value + address of a stored output, by outpoint (tests read one directly). `None` means
/// we've never stored that output. Production resolves a whole round through [`spent_outputs`].
#[cfg(test)]
pub fn spent_output(
    conn: &Connection,
    txid: &str,
    vout: i64,
) -> Result<Option<SpentOutput>, Box<dyn Error>> {
    let row = conn
        .query_row(
            "SELECT value, address FROM outputs WHERE txid = ?1 AND vout = ?2",
            params![txid, vout],
            |row| Ok((row.get(0)?, row.get(1)?)), // (value, address)
        )
        .optional()?; // no matching row → None; real error → propagates
    Ok(row)
}

/// How many outpoints one [`spent_outputs`] query accepts. 500 keys are 1,000 bound values,
/// well below SQLite's limit, and keep one statement's text small; a catch-up round with more
/// inputs reads them in chunks.
pub const SPENT_OUTPUTS_MAX: usize = 500;

/// The stored outputs among `keys`, each with its (value, address), in one query — the batched
/// form of the tests' single-outpoint lookup. `keys` may hold at most [`SPENT_OUTPUTS_MAX`]
/// outpoints; the caller chunks a longer round. A key with no stored output is simply absent.
pub fn spent_outputs(
    conn: &Connection,
    keys: &[(String, i64)],
) -> Result<std::collections::HashMap<(String, i64), SpentOutput>, Box<dyn Error>> {
    let mut found = std::collections::HashMap::new();
    if keys.is_empty() {
        return Ok(found);
    }
    if keys.len() > SPENT_OUTPUTS_MAX {
        return Err("store: too many outpoints in one lookup".into());
    }
    let values = vec!["(?,?)"; keys.len()].join(",");
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT txid, vout, value, address FROM outputs
          WHERE (txid, vout) IN (VALUES {values})"
    ))?;
    let mut params: Vec<&dyn rusqlite::ToSql> = Vec::with_capacity(keys.len() * 2);
    for (txid, vout) in keys {
        params.push(txid);
        params.push(vout);
    }
    let mut rows = stmt.query(rusqlite::params_from_iter(params))?;
    while let Some(r) = rows.next()? {
        found.insert(
            (r.get(0)?, r.get(1)?),
            (r.get(2)?, r.get::<_, Option<String>>(3)?),
        );
    }
    Ok(found)
}

/// One of our unspent outputs, straight from the stored graph.
pub struct StoredUtxo {
    /// Id of the transaction that created this output (the UTXO's "view transaction" link).
    pub txid: String,
    /// Output index within that transaction.
    pub vout: i64,
    /// Value in sats.
    pub value: i64,
    /// The output's address (`None` if its script isn't a standard address).
    pub address: Option<String>,
    /// Owning wallet's [`crate::wallet::config::Wallet::id`] (from `addresses`). Its display position is
    /// looked up in the current config at render time, never stored.
    pub wallet_id: String,
    /// 0 = receive, 1 = change.
    pub chain: i64,
    /// Derivation index on that chain.
    pub addr_index: i64,
    /// Height of the block that confirmed its tx (for live confirmation counts).
    pub height: i64,
    /// Unix time of that block (the Coins view's age); `None` if the node gave none.
    pub time: Option<i64>,
    /// Its tx spends coins of yours too — half of the change rule (`crate::wallet::classify::is_change`).
    pub made_by_your_spend: bool,
}

/// Our current UTXO set, derived purely from the stored graph: every output paying an owned
/// address (JOIN `addresses`, D21) that no stored input spends. Reflects the store as the live
/// engine last left it — confirmed transactions only (pending coins come from its overlay).
pub fn current_utxos(conn: &Connection) -> Result<Vec<StoredUtxo>, Box<dyn Error>> {
    let mut stmt = conn.prepare(with_spends_yours!(
        "SELECT o.txid, o.vout, o.value, o.address, a.wallet_id, a.chain, a.addr_index,
               COALESCE(t.height, 0), t.block_time, ",
        "o.txid",
        "
        FROM outputs o
        JOIN addresses a ON a.address = o.address
        JOIN txs t       ON t.txid = o.txid
        WHERE NOT EXISTS (SELECT 1 FROM inputs i
                          WHERE i.prev_txid = o.txid AND i.prev_vout = o.vout)"
    ))?;
    let rows = stmt
        .query_map([], |row| {
            Ok(StoredUtxo {
                txid: row.get(0)?,
                vout: row.get(1)?,
                value: row.get(2)?,
                address: row.get(3)?,
                wallet_id: row.get(4)?,
                chain: row.get(5)?,
                addr_index: row.get(6)?,
                height: row.get(7)?,
                time: row.get(8)?,
                made_by_your_spend: row.get(9)?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// Does the stored tx `txid` spend a coin of yours? (`false` for a tx that isn't stored.) Half
/// of the change rule, for a pending tx's input whose coin a stored tx made.
pub fn spends_yours(conn: &Connection, txid: &str) -> Result<bool, Box<dyn Error>> {
    Ok(
        conn.query_row(with_spends_yours!("SELECT ", "?1", ""), [txid], |r| {
            r.get(0)
        })?,
    )
}

/// One used address of a configured wallet: the unit of ownership (D21).
#[derive(Clone, Debug, PartialEq)]
pub struct OwnedAddress {
    /// The address (standard string form).
    pub address: String,
    /// Owning wallet's [`crate::wallet::config::Wallet::id`].
    pub wallet_id: String,
    /// 0 = receive, 1 = change.
    pub chain: u32,
    /// Derivation index on that chain.
    pub index: u32,
}

/// Two wallets claim the same address. Every address must belong to exactly one wallet, else
/// ownership (and forgetting a wallet) would be ambiguous. Carries both wallet ids so the caller
/// can name the wallets.
#[derive(Debug)]
pub struct AddressConflict {
    /// The wallet the address is already recorded under.
    pub existing: String,
    /// The wallet that now claims it too.
    pub claimed: String,
}

impl std::fmt::Display for AddressConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "wallets {} and {} share an address",
            self.existing, self.claimed
        )
    }
}

impl Error for AddressConflict {}

/// Record addresses discovery found used (the live engine's catch-up and gap-window
/// extension, D27), in one SQL transaction. Re-recording an
/// address under the same wallet is a no-op; under a *different* wallet it is an
/// [`AddressConflict`] and nothing is recorded.
pub fn record_addresses(
    conn: &mut Connection,
    owned: &[OwnedAddress],
) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?;
    for a in owned {
        claim_address(&sql, a)?;
    }
    sql.commit()?;
    Ok(())
}

/// Insert one ownership row unless it is already there; refuse a second owner.
fn claim_address(conn: &Connection, a: &OwnedAddress) -> Result<(), Box<dyn Error>> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT wallet_id FROM addresses WHERE address = ?1",
            [&a.address],
            |r| r.get(0),
        )
        .optional()?;
    match existing {
        Some(id) if id == a.wallet_id => Ok(()),
        Some(id) => Err(Box::new(AddressConflict {
            existing: id,
            claimed: a.wallet_id.clone(),
        })),
        None => {
            conn.execute(
                "INSERT INTO addresses (address, wallet_id, chain, addr_index) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![a.address, a.wallet_id, a.chain, a.index],
            )?;
            Ok(())
        }
    }
}

/// The recorded (used) indices of one wallet's `chain`, ascending — the Receive view's "which
/// addresses are taken" (D32), and where the live engine starts the chain's gap window (D24).
/// Served by `idx_addresses_wallet`.
pub fn used_indices(
    conn: &Connection,
    wallet_id: &str,
    chain: u32,
) -> Result<Vec<u32>, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(
        "SELECT addr_index FROM addresses WHERE wallet_id = ?1 AND chain = ?2 \
         ORDER BY addr_index",
    )?;
    let rows = stmt
        .query_map(params![wallet_id, chain], |r| r.get(0))?
        .collect::<Result<Vec<u32>, _>>()?;
    Ok(rows)
}

/// Give every recorded address of each `(wallet id, chain)` in `wallets` that chain (D49), in
/// one SQL transaction; returns how many rows changed. For single-path wallets only — their
/// every address is on their one chain — so a wallet whose chain marker was set (a change
/// wallet recorded as chain 0 before it said so) reads as change from then on. Nothing else
/// is keyed by chain: outputs, inputs and labels name an address, never its chain; statuses
/// stay, so the next catch-up has nothing to fetch again. Served by `idx_addresses_wallet`.
pub fn set_chains(
    conn: &mut Connection,
    wallets: &[(String, u32)],
) -> Result<usize, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let mut changed = 0;
    {
        let mut update =
            sql.prepare("UPDATE addresses SET chain = ?2 WHERE wallet_id = ?1 AND chain <> ?2")?;
        for (wallet_id, chain) in wallets {
            changed += update.execute(params![wallet_id, chain])?;
        }
    }
    sql.commit()?;
    Ok(changed)
}

/// Every wallet id that owns at least one recorded address.
pub fn recorded_wallet_ids(conn: &Connection) -> Result<Vec<String>, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT DISTINCT wallet_id FROM addresses")?;
    let ids = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(ids)
}

/// The `meta` key naming what a config save is removing: wallet ids, and [`FORGET_LIGHTNING`]
/// for the Lightning history, space-separated. Written **before** the vault write and cleared
/// after the purge, so an unlock can tell a removal the user confirmed from a vault older than
/// this history (D21, D44).
const PENDING_FORGET: &str = "pending_forget";

/// Stands for the Lightning history in the pending-removal mark (never a wallet id: those have
/// 8 characters).
pub const FORGET_LIGHTNING: &str = "lightning";

/// What a config save began to remove and may not have finished ([`PENDING_FORGET`]).
pub fn pending_forget(
    conn: &Connection,
) -> Result<std::collections::BTreeSet<String>, Box<dyn Error>> {
    let found: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [PENDING_FORGET],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found
        .iter()
        .flat_map(|v| v.split_whitespace())
        .map(str::to_string)
        .collect())
}

/// Replace the pending-removal mark ([`pending_forget`]); an empty set removes it.
pub fn set_pending_forget(
    conn: &Connection,
    what: &std::collections::BTreeSet<String>,
) -> Result<(), Box<dyn Error>> {
    if what.is_empty() {
        conn.execute("DELETE FROM meta WHERE key = ?1", [PENDING_FORGET])?;
    } else {
        let list = what
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ");
        conn.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
            [PENDING_FORGET, &list],
        )?;
    }
    Ok(())
}

/// What an existing `history.db` holds about ownership, read before any migration (D21, D38):
/// its recorded wallet ids, its pending-removal mark and whether any Lightning history rows are
/// stored. Tables added by later schemas may be missing.
#[derive(Debug, Default, PartialEq)]
pub struct Listing {
    /// Every wallet id that owns at least one recorded address.
    pub wallet_ids: Vec<String>,
    /// The pending-removal mark ([`pending_forget`]).
    pub pending_forget: std::collections::BTreeSet<String>,
    /// Whether any Lightning history row (payment, invoice, channel transaction or open payment
    /// part) is stored.
    pub lightning_rows: bool,
}

/// Read the [`Listing`] of an existing `history.db` at `path` **before** any migration (D21,
/// D38), through a read-only connection keyed with `key`, with the same hot-journal fallback as
/// [`check_version`]. Returns `None` when the file is missing or its schema is outside the
/// schemas this version opens — including a version-0 file (no committed data) — so the normal
/// [`SchemaRefusal`] or fresh setup handles it; nothing is written before the answer is yes.
pub fn listing_at(path: &Path, key: &DbKey) -> Result<Option<Listing>, Box<dyn Error>> {
    if !path.exists() {
        return Ok(None);
    }
    let read = |flags| -> Result<Option<Listing>, Box<dyn Error>> {
        let conn = Connection::open_with_flags(path, flags)?;
        apply_raw_key(&conn, None, key)?;
        let found: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        let known = latest_version();
        if found < BASELINE_VERSION || found > known {
            return Ok(None);
        }
        Ok(Some(listing_in(&conn)?))
    };
    match read(OpenFlags::SQLITE_OPEN_READ_ONLY) {
        Err(e) if needs_rollback(e.as_ref()) => read(OpenFlags::SQLITE_OPEN_READ_WRITE),
        other => other,
    }
}

/// Read a [`Listing`] through an open connection (any schema that has `addresses` and `meta`).
/// Lightning rows are counted by [`crate::lightning::store::has_rows`], which skips the tables
/// later schemas add, so a schema-8 to schema-15 file reads too.
pub fn listing_in(conn: &Connection) -> Result<Listing, Box<dyn Error>> {
    Ok(Listing {
        wallet_ids: recorded_wallet_ids(conn)?,
        pending_forget: pending_forget(conn)?,
        lightning_rows: crate::lightning::store::has_rows(conn)?,
    })
}

/// The garbage-collection step shared by every purge: delete each stored tx that no longer
/// touches an owned address (see [`TOUCHED_TXIDS`]), then the outputs and inputs left
/// without their tx. Runs inside the caller's SQL transaction; returns how many txs went.
fn delete_unowned_txs(sql: &Connection) -> Result<usize, Box<dyn Error>> {
    let unowned = format!(
        "DELETE FROM txs WHERE txid NOT IN ({})",
        touched_txids("1 = 1")
    );
    let deleted = sql.execute(&unowned, [])?;
    sql.execute_batch(DELETE_DANGLING_ROWS)?;
    Ok(deleted)
}

/// What forgetting wallets deletes (or, for [`forget_preview`], would delete).
#[derive(Debug, Default, PartialEq)]
pub struct Forgotten {
    /// Stored transactions deleted.
    pub txs: usize,
    /// Labels deleted (D34).
    pub labels: usize,
}

/// The core of [`forget_wallets`], inside the caller's SQL transaction: the wallets' labels
/// that no remaining wallet ties to ([`crate::labels::store::LabelPurge`] — the parts that
/// need the wallets' address rows run before they go), their `addresses` rows, then every
/// stored tx that no longer touches any remaining owned address ([`delete_unowned_txs`]).
fn forget_in(
    sql: &Connection,
    wallet_ids: &[String],
    keep_xpubs: &std::collections::HashSet<String>,
) -> Result<Forgotten, Box<dyn Error>> {
    let mut purge = crate::labels::store::LabelPurge::default();
    for id in wallet_ids {
        purge.before_addresses_go(sql, id)?;
        sql.execute("DELETE FROM addresses WHERE wallet_id = ?1", [id])?;
    }
    let txs = delete_unowned_txs(sql)?;
    let labels = purge.after_txs_go(sql, keep_xpubs)?;
    Ok(Forgotten { txs, labels })
}

/// Forget wallets (D21): in ONE SQL transaction, delete their labels that no remaining wallet is
/// tied to (D34), their `addresses` rows, then every stored tx that no longer touches any
/// remaining owned address ([`delete_unowned_txs`]), with its outputs and inputs. A tx shared
/// with a remaining wallet is kept, and so is its label. `keep_xpubs` = the extended keys of the
/// wallets that remain: an `xpub` label for any other key goes. Then `VACUUM` (outside the
/// transaction, best effort: a failure is logged) so the freed pages leave the file; with
/// `secure_delete` on, the deleted rows were already overwritten. No-op for an empty list.
pub fn forget_wallets(
    conn: &mut Connection,
    wallet_ids: &[String],
    keep_xpubs: &std::collections::HashSet<String>,
) -> Result<Forgotten, Box<dyn Error>> {
    if wallet_ids.is_empty() {
        return Ok(Forgotten::default());
    }
    let sql = conn.transaction()?;
    let forgotten = forget_in(&sql, wallet_ids, keep_xpubs)?;
    sql.commit()?;
    // Best effort (D44): the purge is committed and `secure_delete` already overwrote the rows;
    // VACUUM only gives the freed pages back (it needs free space about the file's size).
    if let Err(e) = vacuum(conn) {
        eprintln!("history: removed wallets deleted, but the file could not be compacted: {e}");
    }
    Ok(forgotten)
}

// Test seam: makes [`vacuum`] fail on this thread (a full disk is hard to arrange in a test).
#[cfg(test)]
thread_local! {
    pub static FAIL_VACUUM: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `VACUUM` the file (also after the Lightning history is deleted, `crate::lightning::store`).
pub(crate) fn vacuum(conn: &Connection) -> rusqlite::Result<()> {
    #[cfg(test)]
    if FAIL_VACUUM.with(|f| f.get()) {
        return Err(rusqlite::Error::InvalidQuery);
    }
    conn.execute_batch("VACUUM")
}

/// What [`forget_wallets`] would delete, without deleting anything: the same steps in a SQL
/// transaction that is rolled back. For the Settings confirmation ("212 transactions, 9
/// labels").
pub fn forget_preview(
    conn: &mut Connection,
    wallet_ids: &[String],
    keep_xpubs: &std::collections::HashSet<String>,
) -> Result<Forgotten, Box<dyn Error>> {
    let sql = conn.transaction()?;
    let would = forget_in(&sql, wallet_ids, keep_xpubs)?;
    sql.rollback()?;
    Ok(would)
}

// ---------- the live engine's view (v7, D27) ----------

/// Every recorded address with its stored status (`None` = not processed yet).
pub fn address_statuses(
    conn: &Connection,
) -> Result<std::collections::HashMap<String, Option<String>>, Box<dyn Error>> {
    let mut stmt = conn.prepare("SELECT address, status FROM addresses")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// The `meta` key that marks a rescan from scratch whose "store every tx again" half hasn't
/// finished (D44): written with [`clear_statuses`], removed by [`finish_rescan`].
const RESCAN_REFETCH: &str = "rescan_refetch";

/// Forget every stored status (the "rescan from scratch"): the next catch-up then processes
/// every address again. The stored txs stay; processing corrects whatever differs; the
/// next-spend results (D53) go, to be asked again within their budget. In the same
/// transaction, mark the rescan as pending ([`rescan_pending`]), so an engine started after a
/// Lock or a restart that interrupted it still stores every tx again (D44).
pub fn clear_statuses(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let sql = conn.unchecked_transaction()?;
    sql.execute("UPDATE addresses SET status = NULL", [])?;
    // What your server said of your payments' next spends is asked again too (D53).
    sql.execute("DELETE FROM next_spends", [])?;
    sql.execute(
        "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, '1')",
        [RESCAN_REFETCH],
    )?;
    sql.commit()?;
    Ok(())
}

/// Is a rescan from scratch still pending — begun ([`clear_statuses`]) but its catch-up never
/// completed? Read when an engine starts.
pub fn rescan_pending(conn: &Connection) -> Result<bool, Box<dyn Error>> {
    let found: Option<String> = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [RESCAN_REFETCH],
            |r| r.get(0),
        )
        .optional()?;
    Ok(found.is_some())
}

/// Delete the next-spend results (D53) whose spend is no longer stored — what every purge does
/// ([`DELETE_DANGLING_ROWS`]), run at unlock too ([`crate::storage::ownership::reconcile`]) so a row
/// written just as its spend vanished never stays. Returns how many went.
pub fn purge_next_spends(conn: &Connection) -> Result<usize, Box<dyn Error>> {
    Ok(conn.execute(
        "DELETE FROM next_spends WHERE txid NOT IN (SELECT txid FROM txs)",
        [],
    )?)
}

/// The rescan's catch-up completed: every address was processed and every tx stored again.
pub fn finish_rescan(conn: &Connection) -> Result<(), Box<dyn Error>> {
    conn.execute("DELETE FROM meta WHERE key = ?1", [RESCAN_REFETCH])?;
    Ok(())
}

/// The stored txs touching `address` ([`TOUCHED_TXIDS`]), with their heights (NULL reads 0).
pub fn txs_touching(
    conn: &Connection,
    address: &str,
) -> Result<std::collections::HashMap<String, i64>, Box<dyn Error>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT txid, COALESCE(height, 0) FROM txs WHERE txid IN ({})",
        touched_txids("a.address = ?1")
    ))?;
    let rows = stmt
        .query_map([address], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Which of `txids` are stored, with their heights (NULL reads 0). Queried in slices well
/// below SQLite's bound-parameter limit.
pub fn stored_heights(
    conn: &Connection,
    txids: &[String],
) -> Result<std::collections::HashMap<String, i64>, Box<dyn Error>> {
    let mut found = std::collections::HashMap::new();
    for slice in txids.chunks(500) {
        let placeholders = vec!["?"; slice.len()].join(",");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT txid, COALESCE(height, 0) FROM txs WHERE txid IN ({placeholders})"
        ))?;
        let rows = stmt.query_map(rusqlite::params_from_iter(slice), |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (txid, height) = row?;
            found.insert(txid, height);
        }
    }
    Ok(found)
}

/// Everything one round of the live engine changes in the store — applied all at once.
#[derive(Default)]
pub struct Changes {
    /// Newly confirmed txs, complete (D18).
    pub inserts: Vec<TxRecord>,
    /// Stored txs now confirmed at another height (a reorg): (txid, height, block time).
    pub moves: Vec<(String, i64, u32)>,
    /// Stored txs no longer confirmed (reorged out, or back in the mempool): deleted with
    /// their outputs and inputs.
    pub deletes: Vec<String>,
    /// The status each processed address's history now has. `Some` is saved on its row;
    /// `None` (the history is empty — every tx it had vanished) removes the row: the address is
    /// unused again, and `addresses` only lists used ones.
    pub statuses: Vec<(String, Option<String>)>,
}

impl Changes {
    /// Does this change the stored transactions (not just statuses)?
    pub fn touches_txs(&self) -> bool {
        !(self.inserts.is_empty() && self.moves.is_empty() && self.deletes.is_empty())
    }
}

/// Apply `changes` in ONE SQL transaction: all of it or nothing — so a status is never saved
/// without the store changes it stands for, and an interrupted round leaves the old statuses
/// (the next catch-up redoes it).
pub fn apply_changes(conn: &mut Connection, changes: &Changes) -> Result<(), Box<dyn Error>> {
    let sql = conn.transaction()?;
    for rec in &changes.inserts {
        insert_record(&sql, rec)?;
    }
    for (txid, height, block_time) in &changes.moves {
        sql.execute(
            "UPDATE txs SET height = ?1, block_time = ?2 WHERE txid = ?3",
            params![height, block_time, txid],
        )?;
    }
    for txid in &changes.deletes {
        sql.execute("DELETE FROM txs WHERE txid = ?1", [txid])?;
        sql.execute("DELETE FROM outputs WHERE txid = ?1", [txid])?;
        sql.execute("DELETE FROM inputs WHERE txid = ?1", [txid])?;
        sql.execute("DELETE FROM next_spends WHERE txid = ?1", [txid])?;
    }
    for (address, status) in &changes.statuses {
        match status {
            Some(status) => sql.execute(
                "UPDATE addresses SET status = ?1 WHERE address = ?2",
                params![status, address],
            )?,
            None => sql.execute("DELETE FROM addresses WHERE address = ?1", [address])?,
        };
    }
    sql.commit()?;
    Ok(())
}

/// Test support: a keyed DB at `path` built only up to schema `version` (no later migrations) —
/// what an older app version left — so the refusal (D38) and the migration mechanism can be
/// tested on real old schemas.
#[cfg(test)]
pub(crate) fn create_at_version(path: &Path, key: &DbKey, version: usize) -> Connection {
    let conn = Connection::open(path).unwrap();
    apply_raw_key(&conn, None, key).unwrap();
    for sql in &MIGRATIONS[..version] {
        conn.execute_batch(sql).unwrap();
    }
    conn.pragma_update(None, "user_version", i64::try_from(version).unwrap())
        .unwrap();
    conn
}

/// Test support: what a crash in the middle of a write leaves behind (D47). On `conn` (the open
/// DB at `db`) it starts a write that changes far more pages than a tiny cache holds, so SQLite
/// writes changed pages into the DB file itself and their originals into `history.db-journal`;
/// while that write is still open it copies the DB and its journal into `dest_dir` — no lock
/// travels with a copy, so there the journal is *hot* — then rolls the write back. The
/// unfinished write is 2,000 `meta` rows keyed `uncommitted-…`. Returns the copy's path.
#[cfg(test)]
pub(crate) fn hot_journal_copy(
    conn: &Connection,
    db: &Path,
    dest_dir: &Path,
) -> std::path::PathBuf {
    conn.pragma_update(None, "cache_size", 8).unwrap(); // 8 pages: the write must spill
    let write = conn.unchecked_transaction().unwrap();
    let filler = "x".repeat(1_000);
    for i in 0..2_000 {
        write
            .execute(
                "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                params![format!("uncommitted-{i}"), filler],
            )
            .unwrap();
    }
    let copy = dest_dir.join(db.file_name().unwrap());
    std::fs::copy(db, &copy).unwrap();
    std::fs::copy(journal_of(db), journal_of(&copy)).unwrap();
    write.rollback().unwrap();
    copy
}

/// Test support: the rollback journal's path next to the DB at `db`.
#[cfg(test)]
pub(crate) fn journal_of(db: &Path) -> std::path::PathBuf {
    let mut name = db.as_os_str().to_owned();
    name.push("-journal");
    std::path::PathBuf::from(name)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod fixture_tests;
