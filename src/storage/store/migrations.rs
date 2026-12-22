//! The history store's schema: every migration, in order. Applied by [`super::open`]; read the
//! rules on [`MIGRATIONS`] before adding one.

/// Ordered schema migrations: entry `i` upgrades the DB from version `i` to `i+1`.
/// To evolve the schema, **append** a new entry here — never edit an existing one (old DBs
/// have already applied it). Additive changes (CREATE TABLE / ADD COLUMN / indexes) are safe.
/// An existing DB below [`BASELINE_VERSION`](super::BASELINE_VERSION) never reaches these steps (D38); a new DB runs all.
pub(super) const MIGRATIONS: &[&str] = &[
    // ---- v1: the initial transaction graph ----
    r#"
    CREATE TABLE txs (
        txid       TEXT PRIMARY KEY,
        height     INTEGER,      -- NULL / 0 = unconfirmed
        block_time INTEGER,      -- unix seconds (for the time axis)
        fee        INTEGER       -- sats; NULL when not derivable (unknown input values)
    );
    CREATE TABLE outputs (
        txid       TEXT NOT NULL,
        vout       INTEGER NOT NULL,
        value      INTEGER NOT NULL,   -- sats
        address    TEXT,
        wallet     INTEGER,            -- set when the address is one of ours; else NULL
        chain      INTEGER,            -- 0 receive / 1 change (when ours)
        addr_index INTEGER,            -- derivation index (when ours)
        PRIMARY KEY (txid, vout)
    );
    CREATE TABLE inputs (
        txid      TEXT NOT NULL,       -- the spending tx
        vin       INTEGER NOT NULL,
        prev_txid TEXT NOT NULL,       -- the output being spent
        prev_vout INTEGER NOT NULL,
        PRIMARY KEY (txid, vin)
    );
    CREATE INDEX idx_inputs_prev  ON inputs(prev_txid, prev_vout); -- "who spent this output?"
    CREATE INDEX idx_outputs_owned ON outputs(wallet);            -- our outputs
    "#,
    // ---- v2: persist each input's spent value+address (privacy-ready; also feeds fees) ----
    // The parent-output fetch needed to compute a fee is the SAME fetch a future coin-privacy
    // view needs, so we store its result here once instead of re-fetching later.
    r#"
    ALTER TABLE inputs ADD COLUMN value   INTEGER;  -- sats of the output this input spends
    ALTER TABLE inputs ADD COLUMN address TEXT;     -- that output's address (NULL if unparseable/coinbase)
    "#,
    // ---- v3: wallet identity by descriptor id; ownership derived via `addresses` (D21) ----
    // The v1 `outputs.wallet/chain/addr_index` stamps (a wallet's *position*) are no longer read;
    // new rows leave them NULL.
    r#"
    CREATE TABLE addresses (
        address    TEXT PRIMARY KEY,
        wallet_id  TEXT NOT NULL,      -- Wallet::id: canonical descriptor checksum
        chain      INTEGER NOT NULL,   -- 0 receive / 1 change
        addr_index INTEGER NOT NULL    -- derivation index on that chain
    );
    CREATE INDEX idx_addresses_wallet ON addresses(wallet_id, chain, addr_index);
    CREATE INDEX idx_outputs_address  ON outputs(address);       -- the ownership JOIN
    CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL); -- one-time flags
    "#,
    // ---- v4: drop the legacy positional stamps — nothing reads them since v3 (D21) ----
    // Needs SQLite >= 3.35 for DROP COLUMN (the bundled SQLCipher is newer; a test pins it). A
    // column can't be dropped while an index uses it, so the v1 index on `wallet` goes first.
    r#"
    DROP INDEX IF EXISTS idx_outputs_owned;
    ALTER TABLE outputs DROP COLUMN wallet;
    ALTER TABLE outputs DROP COLUMN chain;
    ALTER TABLE outputs DROP COLUMN addr_index;
    "#,
    // ---- v5: the transaction list's order (D25) ----
    // `/api/transactions` pages newest first by (height, txid); walking this index backwards
    // from the cursor makes a page cost O(page), not O(history).
    r#"
    CREATE INDEX idx_txs_height_txid ON txs(height, txid);
    "#,
    // ---- v6: each tx's virtual size, for its fee rate (D26) ----
    // Every tx gets it when it is stored.
    r#"
    ALTER TABLE txs ADD COLUMN vsize INTEGER;  -- virtual bytes (vB); NULL = not filled in yet
    "#,
    // ---- v7: each address's Electrum status, for the live engine (D27) ----
    // The status of the history the store last mirrored; NULL = never processed (or cleared by
    // a rescan) → processed at the next catch-up. Set only together with the store changes it
    // stands for. The index serves "which stored txs spend from this address?".
    r#"
    ALTER TABLE addresses ADD COLUMN status TEXT;  -- sha256 hex; NULL = not processed yet
    CREATE INDEX idx_inputs_address ON inputs(address);
    "#,
    // ---- v8: your labels (D34) ----
    // The first data here that the node can't give back: a label exists only on this device.
    // One row per BIP329 (type, ref); `ref` is canonical (`crate::labels::normalize_ref`).
    // `label` NULL = a record that only carries `spendable` (an imported output). `wallet_id`
    // names the owning wallet of an `addr` label when known — for an address not used yet,
    // which `addresses` doesn't list — so forgetting that wallet removes it too.
    r#"
    CREATE TABLE labels (
        type      TEXT NOT NULL,   -- tx | addr | output | input | xpub (BIP329)
        ref       TEXT NOT NULL,
        label     TEXT,            -- sanitized, at most 255 characters
        origin    TEXT,            -- BIP329 origin, as imported
        spendable INTEGER,         -- outputs only: 0/1, as imported; NULL = not given
        wallet_id TEXT,            -- addr: the owning wallet, when known
        PRIMARY KEY (type, ref)
    );
    "#,
    // ---- v9: what the raw transaction says about the wallet that built it (D43) ----
    // Read from the decoded tx when it is stored. NULL = a row stored before v9: unknown, so
    // no fingerprint is shown for it until a rescan from scratch stores the tx again.
    r#"
    ALTER TABLE txs    ADD COLUMN version  INTEGER;  -- nVersion (signed 32-bit)
    ALTER TABLE txs    ADD COLUMN locktime INTEGER;  -- nLockTime (u32)
    ALTER TABLE inputs ADD COLUMN sequence INTEGER;  -- nSequence (u32)
    ALTER TABLE inputs ADD COLUMN low_r    INTEGER;  -- 1/0: every ECDSA signature low-R or not; NULL = unknown or none
    "#,
    // ---- v10: your Lightning node's payments and invoices (D46) ----
    // Copies of what your LND lists (ListPayments, ListInvoices), so the Lightning tab pages
    // them without asking the node each time. Keyed by the node's identity pubkey (GetInfo) and
    // LND's own index (payment_index / add_index): only one node's rows are ever here
    // (`crate::lightning::store`). Never stored: preimages, payment requests, routes (beyond the
    // destination of the payment's succeeded attempt).
    r#"
    CREATE TABLE ln_payments (
        node_pubkey  TEXT    NOT NULL,   -- the node that made the payment (66 hex)
        idx          INTEGER NOT NULL,   -- LND's payment_index
        payment_hash TEXT    NOT NULL,   -- 64 hex
        amount_msat  INTEGER NOT NULL,   -- what the payee got, fees excluded
        fee_msat     INTEGER NOT NULL,
        status       TEXT    NOT NULL,   -- in_flight | succeeded | failed
        created      INTEGER NOT NULL,   -- unix seconds
        settled      INTEGER,            -- unix seconds the payment succeeded; NULL otherwise
        destination  TEXT,               -- last hop of the succeeded attempt; NULL otherwise
        PRIMARY KEY (node_pubkey, idx)
    );
    CREATE INDEX idx_ln_payments_time   ON ln_payments(node_pubkey, created, idx);
    CREATE INDEX idx_ln_payments_hash   ON ln_payments(node_pubkey, payment_hash);
    CREATE INDEX idx_ln_payments_status ON ln_payments(node_pubkey, status, idx);
    CREATE TABLE ln_invoices (
        node_pubkey  TEXT    NOT NULL,
        idx          INTEGER NOT NULL,   -- LND's add_index
        payment_hash TEXT    NOT NULL,   -- 64 hex
        amount_msat  INTEGER NOT NULL,   -- settled: what was paid; otherwise: what it asks
        status       TEXT    NOT NULL,   -- open | settled | canceled
        created      INTEGER NOT NULL,
        settled      INTEGER,            -- unix seconds; NULL unless settled
        expires      INTEGER NOT NULL,   -- created + expiry
        memo         TEXT,               -- at most 1,024 bytes; NULL for keysend / AMP
        keysend      INTEGER NOT NULL,   -- 1: a keysend or AMP payment (no invoice text)
        PRIMARY KEY (node_pubkey, idx)
    );
    CREATE INDEX idx_ln_invoices_time   ON ln_invoices(node_pubkey, settled, idx);
    CREATE INDEX idx_ln_invoices_hash   ON ln_invoices(node_pubkey, payment_hash);
    CREATE INDEX idx_ln_invoices_status ON ln_invoices(node_pubkey, status, idx);
    "#,
    // ---- v11: the Payments list's memo lookup (D47) ----
    // "The memo of the first invoice with this payment's hash" (`lightning::store`) wants the invoices
    // of one hash in `idx` order; with only (node_pubkey, payment_hash) SQLite walked the
    // primary key (node_pubkey, idx) instead — every invoice, for every payment row. This index
    // serves it directly, and its first two columns serve every "is there an invoice with this
    // hash" lookup that used the old index, which goes.
    r#"
    CREATE INDEX idx_ln_invoices_hash_idx ON ln_invoices(node_pubkey, payment_hash, idx);
    DROP INDEX idx_ln_invoices_hash;
    "#,
    // ---- v12: your channels' on-chain transactions (D48) ----
    // Which txs opened, closed or swept a channel of your node — from the channel lists the
    // poll already reads (ListChannels, PendingChannels, ClosedChannels), so Activity and a
    // coin's history can say "Channel open" / "Channel close". Keyed by the node like the
    // payments, purged with them (`crate::lightning::store`). Looked up by txid.
    r#"
    CREATE TABLE ln_channel_txs (
        node_pubkey   TEXT    NOT NULL,   -- the node (66 hex)
        txid          TEXT    NOT NULL,   -- 64 hex
        role          TEXT    NOT NULL,   -- open | close | sweep
        channel_point TEXT    NOT NULL,   -- the funding outpoint, txid:vout
        peer_pubkey   TEXT    NOT NULL,   -- 66 hex
        capacity      INTEGER NOT NULL,   -- sats
        PRIMARY KEY (node_pubkey, txid, role, channel_point)
    );
    CREATE INDEX idx_ln_channel_txs_txid ON ln_channel_txs(txid);
    "#,
    // ---- v13: what your Lightning node shows an observer (D50) ----
    // Whether a channel is announced (public) and Taproot can only be read while it is open
    // (ListChannels / PendingChannels): kept on its rows so a closed channel's coins still know.
    // NULL = not known (closed before this was recorded) — never read as private. An invoice's
    // route hints name your private channels to whoever is shown it: counted; NULL = an invoice
    // stored before v13, filled in by a rescan from scratch (which refetches the history, D46).
    r#"
    ALTER TABLE ln_channel_txs ADD COLUMN public      INTEGER;  -- 1 announced, 0 private; NULL = unknown
    ALTER TABLE ln_channel_txs ADD COLUMN taproot     INTEGER;  -- 1 Taproot, 0 classic; NULL = unknown
    ALTER TABLE ln_invoices    ADD COLUMN route_hints INTEGER;  -- how many; NULL = stored before v13
    "#,
    // ---- v14: how the payments you made were spent next (D53) ----
    // One row per output of a spend of yours that paid someone else, keyed by that outpoint
    // (`txid` = your spend): what your own Electrum server said of it — not spent yet, spent (and
    // only the spender's four settings, never the tx or its other addresses), an address too busy
    // to tell, or an error. Purged with the spend it belongs to (every purge, a reorg), cleared
    // by a rescan from scratch (`crate::privacy::next_spend`).
    r#"
    CREATE TABLE next_spends (
        txid           TEXT    NOT NULL,   -- your spend (64 hex)
        vout           INTEGER NOT NULL,   -- the payment output
        state          TEXT    NOT NULL,   -- unspent | spent | unknown_busy | error
        spender_txid   TEXT,               -- spent: the tx spending it; NULL otherwise
        version        INTEGER,            -- spent: the spender's nVersion
        rbf            INTEGER,            -- spent: 1 an input signals RBF, 0 none
        locktime_kind  TEXT,               -- spent: zero | height | time
        segwit         INTEGER,            -- spent: 1 it carries a witness, 0 none
        spender_height INTEGER,            -- spent: its block; NULL while in the mempool
        checked_height INTEGER NOT NULL,   -- the tip when it was last asked
        PRIMARY KEY (txid, vout)
    );
    "#,
    // ---- v15: channel facts spread by (node, channel point), not correlated per-row probes ----
    // The aggregate in `lightning::channels::store` groups a node's rows by channel point and
    // joins the rows that can learn a fact back to them. This index serves both sides; history
    // stays whole, including channels whose facts remain unknown.
    r#"
    CREATE INDEX idx_ln_channel_txs_node_point ON ln_channel_txs(node_pubkey, channel_point);
    "#,
    // ---- v16: Core Lightning payments (D62 Choice 5) and deleted invoices (Choice 6) ----
    // One `ln_payments` head per CLN payment, grouped by `(payment_hash, groupid)`, plus its
    // live parts in `ln_payment_parts` while the group is open. LND rows stay in `ln_payments`
    // with `groupid` NULL, `compacted` 0 and `sealed_upto` NULL. `groupid` is stored as decimal
    // text so CLN's full unsigned 64-bit id is exact. The head lookup's index gains `groupid`
    // so two hashes that reuse a small group id never merge. A deleted CLN invoice is a stored
    // history status (`deleted_unknown`), not a schema constraint.
    r#"
    ALTER TABLE ln_payments ADD COLUMN groupid     TEXT;    -- CLN's group id (decimal); NULL = LND row
    ALTER TABLE ln_payments ADD COLUMN compacted   INTEGER NOT NULL DEFAULT 0; -- CLN: 1 once final and compacted
    ALTER TABLE ln_payments ADD COLUMN sealed_upto INTEGER; -- CLN failed group's ln_cln_payments_seen at the seal
    DROP INDEX idx_ln_payments_hash;
    CREATE INDEX idx_ln_payments_hash ON ln_payments(node_pubkey, payment_hash, groupid);
    CREATE TABLE ln_payment_parts (
        node_pubkey  TEXT    NOT NULL,
        payment_hash TEXT    NOT NULL,
        groupid      TEXT    NOT NULL,  -- decimal text, exact for CLN's u64
        idx          INTEGER NOT NULL,  -- created_index
        amount_msat  INTEGER NOT NULL,
        fee_msat     INTEGER NOT NULL,
        status       TEXT    NOT NULL,  -- in_flight | succeeded | failed
        created      INTEGER NOT NULL,
        settled      INTEGER,
        destination  TEXT,
        PRIMARY KEY (node_pubkey, payment_hash, groupid, idx)
    );
    "#,
];
