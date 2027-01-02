//! The pending overlay and the pending transactions (D31): seeded at catch-up, updated while live.
//! Each seed or update shares one reply budget across its balances, listunspent, histories,
//! pending transactions and all missing parents; an excess fails the refresh as a whole.

use super::*;

impl Worker {
    /// At catch-up: an unchanged status doesn't say whether an address has mempool entries (its
    /// history wasn't fetched). So ask every used address's balance and unspent coins once
    /// (batched); an address showing **mempool activity** — pending sats, a pending coin, a
    /// stored coin it no longer lists (being spent) — or that had mempool entries at the last
    /// update in this session, and not already known from a history fetched in this catch-up,
    /// gets its history fetched (batched, verified against its status): those addresses and no
    /// other (D31). Then compute the overlay and the pending txs.
    pub(super) fn seed_pending(
        &mut self,
        client: &mut ElectrumClient,
        watch: &mut Watch,
        used: &[Target],
    ) -> Result<(), Box<dyn Error>> {
        let used: Vec<(&Target, &Watched)> = used
            .iter()
            .filter_map(|t| watch.by_scripthash.get(&t.0).map(|w| (t, w)))
            .collect();
        let addresses: Vec<Address> = used.iter().map(|(_, w)| w.address.clone()).collect();
        let mut budget = self.timing.pending_budget.fresh();
        let (balances, unspents) = if addresses.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            (
                client.get_balances(&addresses, &mut budget)?,
                client.list_unspents(&addresses, &mut budget)?,
            )
        };
        if balances.len() != used.len() || unspents.len() != used.len() {
            return Err(misbehaving("it answered for the wrong number of addresses"));
        }
        if unspents.iter().map(Vec::len).sum::<usize>() > MAX_SEED_OUTPUTS {
            return Err(misbehaving(&format!(
                "more than {MAX_SEED_OUTPUTS} unspent outputs at your used addresses"
            )));
        }
        // Our stored coins per address: one not listed any more is being spent.
        let mut stored: HashMap<String, Vec<(String, u32)>> = HashMap::new();
        for u in store::current_utxos(&locked(&self.db))? {
            if let Some(address) = u.address {
                stored
                    .entry(address)
                    .or_default()
                    .push((u.txid, u32::try_from(u.vout)?));
            }
        }
        let mut active: Vec<(Address, Option<String>, String)> = Vec::new();
        for (((sh, status), w), (balance, unspent)) in
            used.iter().zip(balances.iter().zip(&unspents))
        {
            if watch.mempool.contains_key(sh) {
                continue; // its history was fetched in this catch-up
            }
            let listed: HashSet<(&str, u32)> =
                unspent.iter().map(|u| (u.txid.as_str(), u.vout)).collect();
            let spending = stored.get(&w.owned.address).is_some_and(|coins| {
                coins
                    .iter()
                    .any(|(txid, vout)| !listed.contains(&(txid.as_str(), *vout)))
            });
            let was_active = self.mempool_seen.contains(sh);
            if was_active
                || balance.unconfirmed != 0
                || unspent.iter().any(|u| u.height == 0)
                || spending
            {
                active.push((w.address.clone(), status.clone(), sh.clone()));
            }
        }
        for chunk in active.chunks(WALK_WINDOW as usize) {
            self.poll()?;
            let addresses: Vec<Address> = chunk.iter().map(|(a, _, _)| a.clone()).collect();
            let announced = chunk.iter().map(|(_, s, _)| s.clone()).collect();
            // A status that moved since the walk was announced to us too: the live loop
            // processes it into the store; here only the mempool entries are taken.
            let fetched = self.fetch_verified(client, &addresses, announced, false, &mut budget)?;
            for ((_, _, sh), (history, _)) in chunk.iter().zip(fetched) {
                watch.note_mempool(sh, &history);
            }
        }
        self.update_pending(client, watch, &mut budget)
    }

    /// The pending overlay, over the addresses with mempool entries only: one batched
    /// `get_balance` (pending sats, summed — checked — per wallet; Electrum's semantics) and one
    /// batched `listunspent` (each mempool coin becomes a pending row; what it lists per address
    /// tells which stored coins a mempool tx spends). At most [`MAX_OVERLAY_OUTPUTS`] outputs.
    /// `budget` covers these replies, the pending transactions and every fetched parent together,
    /// retries included.
    ///
    /// The mempool may drop or replace a listed tx before it is asked for: on the server's own
    /// error ([`ServerError`]) only, the histories of the addresses with mempool entries are
    /// read again and the update redone, up to [`STATUS_RETRIES`] times; then the error returns
    /// as before. The statuses are not subscribed again: the node's notification of the change
    /// still reaches the live loop and stores it (subscribing again would count it as told).
    pub(super) fn update_pending(
        &mut self,
        client: &mut ElectrumClient,
        watch: &mut Watch,
        budget: &mut ReplyBudget,
    ) -> Result<(), Box<dyn Error>> {
        for _ in 0..STATUS_RETRIES {
            match self.try_update_pending(client, watch, budget) {
                Err(e) if e.is::<ServerError>() => {}
                outcome => return outcome,
            }
            let (shs, addresses): (Vec<String>, Vec<Address>) = watch
                .mempool
                .keys()
                .filter_map(|sh| Some((sh.clone(), watch.by_scripthash.get(sh)?.address.clone())))
                .unzip();
            let histories = client.histories(&addresses, budget)?;
            if histories.len() != addresses.len() {
                return Err(misbehaving("it answered for the wrong number of addresses"));
            }
            for (sh, history) in shs.iter().zip(&histories) {
                watch.note_mempool(sh, history);
            }
        }
        self.try_update_pending(client, watch, budget)
    }

    /// One attempt of [`Worker::update_pending`].
    fn try_update_pending(
        &mut self,
        client: &mut ElectrumClient,
        watch: &Watch,
        budget: &mut ReplyBudget,
    ) -> Result<(), Box<dyn Error>> {
        let mut shs: Vec<&String> = watch.mempool.keys().collect();
        shs.sort();
        let watched: Vec<&Watched> = shs
            .iter()
            .filter_map(|sh| watch.by_scripthash.get(*sh))
            .collect();
        let addresses: Vec<Address> = watched.iter().map(|w| w.address.clone()).collect();
        let (balances, unspents) = if addresses.is_empty() {
            (Vec::new(), Vec::new())
        } else {
            (
                client.get_balances(&addresses, budget)?,
                client.list_unspents(&addresses, budget)?,
            )
        };
        if balances.len() != watched.len() || unspents.len() != watched.len() {
            return Err(misbehaving("it answered for the wrong number of addresses"));
        }
        let outputs: usize = unspents.iter().map(Vec::len).sum();
        if outputs > MAX_OVERLAY_OUTPUTS {
            return Err(misbehaving(&format!(
                "more than {MAX_OVERLAY_OUTPUTS} unspent outputs at addresses with pending activity"
            )));
        }
        let mut pending = Pending::default();
        for ((w, balance), unspent) in watched.iter().zip(balances).zip(unspents) {
            if balance.unconfirmed != 0 {
                let sum = pending
                    .amounts
                    .entry(w.owned.wallet_id.clone())
                    .or_insert(0);
                *sum = sum
                    .checked_add(balance.unconfirmed)
                    .ok_or("live: pending amount overflowed")?;
            }
            let mut listed = BTreeSet::new();
            for u in unspent {
                if u.height == 0 {
                    pending.utxos.push(PendingUtxo {
                        wallet_id: w.owned.wallet_id.clone(),
                        chain: w.owned.chain,
                        index: w.owned.index,
                        address: w.owned.address.clone(),
                        txid: u.txid.clone(),
                        vout: u.vout,
                        value: u.value,
                        change: false, // set once its tx is known, below
                    });
                }
                listed.insert((u.txid, u.vout));
            }
            pending.unspent.insert(w.owned.address.clone(), listed);
        }
        pending.amounts.retain(|_, sats| *sats != 0);
        let txs = self.pending_transactions(client, watch, budget)?;
        // Each incoming coin is change by the one rule (D25): its pending tx says.
        for utxo in &mut pending.utxos {
            if let Some(tx) = txs.iter().find(|t| t.txid == utxo.txid) {
                let c =
                    crate::wallet::transactions::classify_rows(&tx.inputs, &tx.outputs, tx.fee)?;
                let vout = usize::try_from(utxo.vout)?;
                utxo.change = c.output_change.get(vout).copied().unwrap_or(false);
            }
        }
        self.mempool_seen = watch.mempool.keys().cloned().collect();
        self.update(|s| {
            s.set_pending(pending);
            s.set_pending_txs(txs);
        });
        Ok(())
    }

    /// The pending transactions (D31): every mempool txid the watched histories list, minus any
    /// already stored (another address's history may lag a moment behind a block: never both).
    /// New ones are fetched in one batch (each verified against its txid); the coins they spend
    /// are resolved by the store pipeline's resolver — the store, then the tracked pending txs
    /// in memory, then one batch of distinct parents — for a tx up to
    /// [`pending_tx::MAX_UNCONFIRMED_DEPTH`] deep in an unconfirmed chain. Past that depth a coin
    /// whose parent is already one of the tracked pending txs still resolves from memory, with
    /// no request; any other unresolved coin stays unknown. Every new pending tx and fetched
    /// parent charges the refresh's `budget`. Every tx is then tagged against the full watched
    /// set. Bounded: [`MAX_PENDING_TXS`], [`MAX_PENDING_BYTES`], [`MAX_PENDING_INPUTS`] →
    /// misbehaving.
    fn pending_transactions(
        &mut self,
        client: &mut ElectrumClient,
        watch: &Watch,
        budget: &mut ReplyBudget,
    ) -> Result<Vec<PendingTx>, Box<dyn Error>> {
        // txid → its mempool height (a consistent node lists one; the lowest wins otherwise).
        let mut heights: BTreeMap<String, i64> = BTreeMap::new();
        for (txid, height) in watch.mempool.values().flatten() {
            let h = heights.entry(txid.clone()).or_insert(*height);
            *h = (*h).min(*height);
        }
        if heights.len() > MAX_PENDING_TXS {
            return Err(misbehaving(&format!(
                "more than {MAX_PENDING_TXS} pending transactions at your addresses"
            )));
        }
        let ids: Vec<String> = heights.keys().cloned().collect();
        let stored = store::stored_heights(&locked(&self.db), &ids)?;
        heights.retain(|txid, _| !stored.contains_key(txid));

        // Forget what left the mempool (mined, evicted, replaced); fetch what is new.
        self.pending_raw
            .retain(|txid, _| heights.contains_key(txid));
        self.first_seen.retain(|txid, _| heights.contains_key(txid));
        let new: Vec<String> = heights
            .keys()
            .filter(|txid| !self.pending_raw.contains_key(*txid))
            .cloned()
            .collect();
        if !new.is_empty() {
            let mut fetched = sync::fetch_txs(client, &new, budget)?;
            let now = unix_now();
            for txid in new {
                let tx = fetched
                    .remove(&txid)
                    .ok_or("pending: a tx missing from the batch")?;
                self.pending_raw.insert(txid.clone(), tx);
                self.first_seen.insert(txid, now);
            }
        }
        let bytes: usize = self.pending_raw.values().map(Transaction::total_size).sum();
        if bytes > MAX_PENDING_BYTES {
            return Err(misbehaving(&format!(
                "pending transactions at your addresses exceed {MAX_PENDING_BYTES} bytes"
            )));
        }

        // Resolve the spent coins still unknown. Up to the depth limit, use the store, the
        // tracked pending txs and one batch of fetched parents. Past it, resolve only coins
        // whose parent is already one of the tracked pending txs — no request, however deep.
        let chains: BTreeMap<String, (&Transaction, i64)> = self
            .pending_raw
            .iter()
            .map(|(txid, tx)| (txid.clone(), (tx, heights[txid])))
            .collect();
        let depths = pending_tx::depths(&chains);
        let shallow = |txid: &String| depths[txid] <= pending_tx::MAX_UNCONFIRMED_DEPTH;
        let todo: Vec<&Transaction> = self
            .pending_raw
            .iter()
            .filter(|(txid, tx)| {
                shallow(txid)
                    && tx.input.iter().any(|i| {
                        !self
                            .spent
                            .contains_key(&sync::outpoint_key(&i.previous_output))
                    })
            })
            .map(|(_, tx)| tx)
            .collect();
        let missing_parent = |prev: &OutPoint| {
            !prev.is_null()
                && !self.spent.contains_key(&sync::outpoint_key(prev))
                && self.pending_raw.contains_key(&prev.txid.to_string())
        };
        let deep: Vec<&Transaction> = self
            .pending_raw
            .iter()
            .filter(|(txid, tx)| {
                !shallow(txid) && tx.input.iter().any(|i| missing_parent(&i.previous_output))
            })
            .map(|(_, tx)| tx)
            .collect();
        if todo
            .iter()
            .chain(&deep)
            .map(|tx| tx.input.len())
            .sum::<usize>()
            > MAX_PENDING_INPUTS
        {
            return Err(misbehaving(&format!(
                "pending transactions at your addresses spend more than {MAX_PENDING_INPUTS} coins"
            )));
        }
        if !todo.is_empty() {
            let found =
                sync::resolve_spent_outputs(client, &self.db, &todo, &self.pending_raw, budget)?;
            self.spent.extend(found);
        }
        for tx in deep {
            for input in &tx.input {
                let prev = input.previous_output;
                if prev.is_null() {
                    continue;
                }
                let key = sync::outpoint_key(&prev);
                if self.spent.contains_key(&key) {
                    continue;
                }
                if let Some(parent) = self.pending_raw.get(&prev.txid.to_string())
                    && let Some(found) = sync::output_of(parent, prev.vout)?
                {
                    self.spent.insert(key, found);
                }
            }
        }
        let spends: HashSet<sync::Outpoint> = self
            .pending_raw
            .values()
            .flat_map(|tx| {
                tx.input
                    .iter()
                    .map(|i| sync::outpoint_key(&i.previous_output))
            })
            .collect();
        self.spent.retain(|outpoint, _| spends.contains(outpoint));

        let owners = watch.owners();
        let owner_of = |address: &str| -> Option<OwnerTag> {
            owners
                .get(address)
                .map(|(wallet, chain, index)| ((*wallet).to_string(), *chain, *index))
        };
        let mut txs = Vec::with_capacity(self.pending_raw.len());
        for (txid, height) in &heights {
            let tx = &self.pending_raw[txid];
            txs.push(pending_tx::assemble(
                tx,
                *height,
                self.first_seen[txid],
                watch.tip,
                &self.spent,
                &owner_of,
            )?);
        }
        pending_tx::mark_coin_parents(&mut txs, |txid| {
            store::spends_yours(&locked(&self.db), txid)
        })?;
        Ok(txs)
    }
}
