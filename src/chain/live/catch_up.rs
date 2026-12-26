//! The catch-up: the chains walked with the subscribe probe, the changed addresses processed from
//! verified histories, history-fetch pacing, a chain extended.

use super::*;

impl Worker {
    /// The catch-up: tip, then every chain walked with the subscribe probe and its gap window
    /// extended, then processing of the addresses whose status changed, and the pending overlay.
    pub(super) fn catch_up(
        &mut self,
        client: &mut ElectrumClient,
        limited: bool,
    ) -> Result<Watch, Box<dyn Error>> {
        #[cfg(test)]
        if let Some(flag) = &self.timing.panic_once
            && flag.swap(false, Ordering::SeqCst)
        {
            panic!("injected test panic");
        }
        self.update(|s| s.set_progress(Some(Progress::Walking { checked: 0 })));
        let (tip, _header) = client.subscribe_headers()?;
        self.update(|s| s.set_tip(tip));
        let config = Arc::clone(&self.config);
        let mut watch = Watch {
            secp: Secp256k1::new(),
            tip,
            by_scripthash: HashMap::new(),
            chains: Vec::new(),
            mempool: HashMap::new(),
        };
        let mut targets: Vec<Target> = Vec::new();
        let mut used: Vec<Target> = Vec::new();
        let cap = self.timing.max_subscriptions;
        for wallet in &config.wallets {
            let wallet_id = wallet.id()?;
            // D49: the chain numbers come from the wallet (a single-path change wallet is 1).
            for (chain, single) in wallet.chains()? {
                let watched = watch.by_scripthash.len();
                let mut probed: Vec<(u32, Address, Option<String>)> = Vec::new();
                {
                    let (secp, single) = (&watch.secp, &single);
                    let derive = |index: u32| -> Result<(u32, Address), Box<dyn Error>> {
                        Ok((index, descriptor_address(single, secp, index)?))
                    };
                    // The fourth probe of the shared walk (D24b): status + subscription in one.
                    let probe =
                        |window: &[(u32, Address)]| -> Result<Vec<AddressUse<()>>, Box<dyn Error>> {
                            self.poll()?;
                            if watched + probed.len() + window.len() > cap {
                                return Err(too_many_addresses(cap));
                            }
                            let addresses: Vec<Address> =
                                window.iter().map(|(_, a)| a.clone()).collect();
                            let mut budget = ReplyBudget::batch();
                            let statuses =
                                client.subscribe_scripthashes(&addresses, &mut budget)?;
                            let uses = statuses
                                .iter()
                                .map(|s| {
                                    if s.is_some() {
                                        AddressUse::Used(())
                                    } else {
                                        AddressUse::Unused
                                    }
                                })
                                .collect();
                            probed.extend(
                                window
                                    .iter()
                                    .cloned()
                                    .zip(statuses)
                                    .map(|((i, a), s)| (i, a, s)),
                            );
                            let checked = watched + probed.len();
                            self.update(|s| s.set_progress(Some(Progress::Walking { checked })));
                            Ok(uses)
                        };
                    gap_walk::walk(derive, probe, config.gap_limit, WALK_WINDOW)?;
                }
                let next = probed.last().map_or(0, |(i, _, _)| i + 1);
                // The walk stops at the first long gap, but an address already found past it (in
                // this window, or recorded by an earlier session) holds coins we count: the
                // cursor starts at the highest of them, and `extend` fills the window after it.
                let probed_used = probed
                    .iter()
                    .rfind(|(_, _, status)| status.is_some())
                    .map(|(index, _, _)| *index);
                let recorded = store::used_indices(&locked(&self.db), &wallet_id, chain)?
                    .last()
                    .copied();
                for (index, address, status) in probed {
                    let sh = scripthash(&address);
                    if status.is_some() {
                        used.push((sh.clone(), status.clone()));
                    }
                    targets.push((sh.clone(), status));
                    let owned = OwnedAddress {
                        address: address.to_string(),
                        wallet_id: wallet_id.clone(),
                        chain,
                        index,
                    };
                    watch.by_scripthash.insert(sh, Watched { address, owned });
                }
                watch.chains.push(ChainCursor {
                    wallet_id: wallet_id.clone(),
                    chain,
                    descriptor: single,
                    last_used: probed_used.max(recorded),
                    next,
                });
            }
        }
        // Here, not only in `refresh`: their unchanged statuses must reach the pending seed too.
        let further = self.extend(client, &mut watch, true)?;
        used.extend(further.iter().filter(|(_, s)| s.is_some()).cloned());
        targets.extend(further);
        let processed = self.refresh(client, &mut watch, targets, limited, true)?;
        self.seed_pending(client, &mut watch, &used)?;
        self.note_contact(client);
        eprintln!(
            "live: caught up — {} address(es) watched, {processed} processed",
            watch.by_scripthash.len()
        );
        Ok(watch)
    }

    /// Process every target whose status differs from the stored one, then keep the gap
    /// windows full (which may find more used addresses to process). Returns how many
    /// addresses were processed. `catching_up` reports [`Progress::Processing`]. When `limited`,
    /// chunks fit the history-fetch ceiling and surplus targets wait in `todo`; the caller's
    /// targets are deduplicated and bounded by the watched set. A requested rescan abandons the
    /// rest between chunks because its fresh catch-up covers them.
    pub(super) fn refresh(
        &mut self,
        client: &mut ElectrumClient,
        watch: &mut Watch,
        mut targets: Vec<Target>,
        limited: bool,
        catching_up: bool,
    ) -> Result<usize, Box<dyn Error>> {
        let mut processed = 0usize;
        let mut total = 0usize;
        // The stored statuses, read once and kept current as this worker processes chunks:
        // every extension pass used to reload the whole table (D59). Only this worker writes
        // them during a refresh; a rescan clears them, and its fresh catch-up reloads.
        let mut stored = store::address_statuses(&locked(&self.db))?;
        loop {
            let todo: Vec<Target> = targets
                .into_iter()
                .filter(|(sh, status)| {
                    watch
                        .by_scripthash
                        .get(sh)
                        .is_some_and(|w| needs_processing(status, stored.get(&w.owned.address)))
                })
                .collect();
            total += todo.len();
            let progress = |done| Some(Progress::Processing { done, total });
            if catching_up {
                self.update(|s| s.set_progress(progress(processed)));
            }
            let chunk_size = if limited {
                (WALK_WINDOW as usize).min(self.timing.max_fetches_per_minute.max(1))
            } else {
                WALK_WINDOW as usize
            };
            for chunk in todo.chunks(chunk_size) {
                self.poll()?;
                if self.rescan_requested {
                    // A rescan clears every status, so its catch-up covers the deferred rest.
                    return Ok(processed);
                }
                let mut budget = self.timing.round_budget.fresh();
                let mut addresses = Vec::with_capacity(chunk.len());
                let mut owned = Vec::with_capacity(chunk.len());
                for (sh, _) in chunk {
                    let w = watch
                        .by_scripthash
                        .get(sh)
                        .ok_or("live: an unwatched address")?;
                    addresses.push(w.address.clone());
                    owned.push(w.owned.clone());
                }
                let announced = chunk.iter().map(|(_, s)| s.clone()).collect();
                let fetched =
                    self.fetch_verified(client, &addresses, announced, limited, &mut budget)?;
                // Ownership first (an address newly used is recorded under its wallet, D21).
                let newly_used: Vec<OwnedAddress> = owned
                    .iter()
                    .zip(&fetched)
                    .filter(|(_, (_, status))| status.is_some())
                    .map(|(o, _)| o.clone())
                    .collect();
                let config = Arc::clone(&self.config);
                self.write(|conn| store::record_addresses(conn, &newly_used))
                    .map_err(|e| sync::name_conflict(e, &config))?;
                let items: Vec<AddressHistory> = owned
                    .iter()
                    .zip(fetched)
                    .map(|(o, (history, status))| AddressHistory {
                        address: o.address.clone(),
                        history,
                        status,
                    })
                    .collect();
                // The store change and the pending set's matching change land as ONE version,
                // under the DB lock (D31).
                let committed = |confirmed: &HashSet<&str>, changed: bool| {
                    update_state(&self.state, |s| s.commit(confirmed, changed));
                };
                sync::apply_histories(
                    client,
                    &self.db,
                    &items,
                    self.refetch,
                    &mut budget,
                    &|| self.may_write(),
                    &committed,
                )?;
                for item in &items {
                    // Mirror the store: a status is written, or the row is deleted for an
                    // empty history (`apply_histories` writes NULL; the store drops it).
                    match &item.status {
                        Some(status) => {
                            stored.insert(item.address.clone(), Some(status.clone()));
                        }
                        None => {
                            stored.remove(&item.address);
                        }
                    }
                }
                processed += items.len();
                if catching_up {
                    self.update(|s| s.set_progress(progress(processed)));
                }
                self.note_contact(client);
                for ((sh, _), item) in chunk.iter().zip(&items) {
                    watch.note_mempool(sh, &item.history);
                    if item.status.is_some() {
                        watch.mark_used(sh);
                    }
                }
            }
            targets = self.extend(client, watch, false)?;
            if targets.is_empty() {
                break;
            }
        }
        Ok(processed)
    }

    /// Fetch the histories of `addresses` and check each hashes to its announced status. A
    /// mismatch is retried — re-reading the current status, then the history — up to
    /// [`STATUS_RETRIES`] times; still wrong → the node is misbehaving. Returns each history
    /// with the status it was verified against. `limited` applies the per-minute bound. `budget`
    /// includes any status/history retries in the caller's round or pending refresh.
    pub(super) fn fetch_verified(
        &mut self,
        client: &mut ElectrumClient,
        addresses: &[Address],
        mut announced: Vec<Option<String>>,
        limited: bool,
        budget: &mut ReplyBudget,
    ) -> Result<Vec<Verified>, Box<dyn Error>> {
        self.count_fetches(addresses.len(), limited)?;
        let mut histories = client.histories(addresses, budget)?;
        let mut todo: Vec<usize> = (0..addresses.len()).collect();
        for attempt in 0..=STATUS_RETRIES {
            let wrong: Vec<usize> = todo
                .into_iter()
                .filter(|&i| crate::chain::provider::status_of(&histories[i]) != announced[i])
                .collect();
            if wrong.is_empty() {
                break;
            }
            if attempt == STATUS_RETRIES {
                return Err(misbehaving(
                    "an address's history does not match the status it announced",
                ));
            }
            let again: Vec<Address> = wrong.iter().map(|&i| addresses[i].clone()).collect();
            let statuses = client.subscribe_scripthashes(&again, budget)?;
            self.count_fetches(again.len(), limited)?;
            let fresh = client.histories(&again, budget)?;
            for ((&i, status), history) in wrong.iter().zip(statuses).zip(fresh) {
                announced[i] = status;
                histories[i] = history;
            }
            todo = wrong;
        }
        Ok(histories.into_iter().zip(announced).collect())
    }

    /// Pace history fetches to the sliding-window bound (only when `limited`). Surplus targets
    /// stay in the caller's deduplicated, watched-address-bound set while this waits for room; a
    /// Rescan is noticed by `refresh` between chunks, and Stop interrupts the wait.
    pub(super) fn count_fetches(&mut self, n: usize, limited: bool) -> Result<(), Box<dyn Error>> {
        if !limited {
            return Ok(());
        }
        let cap = self.timing.max_fetches_per_minute;
        loop {
            let now = Instant::now();
            while self
                .fetches
                .front()
                .is_some_and(|(t, _)| now.duration_since(*t) >= FETCH_WINDOW)
            {
                self.fetches.pop_front();
            }
            let recent: usize = self.fetches.iter().map(|(_, k)| k).sum();
            if recent + n <= cap {
                self.fetches.push_back((now, n));
                #[cfg(test)]
                if let Some(log) = &self.timing.fetch_log {
                    locked(log).extend(std::iter::repeat_n(now, n));
                }
                return Ok(());
            }
            let Some((oldest, _)) = self.fetches.front() else {
                // `refresh` chunks to the cap, so this is only an invalid test `Timing`.
                return Err("live: a history-fetch round exceeds the per-minute bound".into());
            };
            let wait = FETCH_WINDOW.saturating_sub(now.duration_since(*oldest));
            self.sleep(wait, false)?;
        }
    }

    /// Keep every chain's gap window full: subscribe addresses until `gap_limit` unused ones
    /// follow the last used one. When `walking` (the catch-up's extension before processing),
    /// `Walking { checked }` is published after each window with the count of watched addresses;
    /// inside `refresh` it stays under `Processing`. Returns every address subscribed here with
    /// its status (the used ones may need processing).
    fn extend(
        &mut self,
        client: &mut ElectrumClient,
        watch: &mut Watch,
        walking: bool,
    ) -> Result<Vec<Target>, Box<dyn Error>> {
        let gap = self.config.gap_limit;
        let cap = self.timing.max_subscriptions;
        let mut found = Vec::new();
        for ci in 0..watch.chains.len() {
            loop {
                let cursor = &watch.chains[ci];
                // Exclusive end of the window: last used + gap (+1), or the first `gap`.
                let want = cursor
                    .last_used
                    .map_or(gap, |u| u.saturating_add(gap).saturating_add(1));
                if cursor.next >= want {
                    break;
                }
                let start = cursor.next;
                let step = (want - start).min(WALK_WINDOW);
                let end = advance_index(start, step)?;
                if watch.by_scripthash.len() + step as usize > cap {
                    return Err(too_many_addresses(cap));
                }
                let addresses = (start..end)
                    .map(|i| descriptor_address(&cursor.descriptor, &watch.secp, i))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut budget = ReplyBudget::batch();
                let statuses = client.subscribe_scripthashes(&addresses, &mut budget)?;
                let (wallet_id, chain) = (cursor.wallet_id.clone(), cursor.chain);
                let mut last_used = cursor.last_used;
                for ((index, address), status) in (start..end).zip(addresses).zip(statuses) {
                    let sh = scripthash(&address);
                    if status.is_some() {
                        last_used = Some(last_used.map_or(index, |u| u.max(index)));
                    }
                    found.push((sh.clone(), status));
                    let owned = OwnedAddress {
                        address: address.to_string(),
                        wallet_id: wallet_id.clone(),
                        chain,
                        index,
                    };
                    watch.by_scripthash.insert(sh, Watched { address, owned });
                }
                let checked = watch.by_scripthash.len();
                let cursor = &mut watch.chains[ci];
                cursor.next = end;
                cursor.last_used = last_used;
                if walking {
                    self.update(|s| s.set_progress(Some(Progress::Walking { checked })));
                }
            }
        }
        Ok(found)
    }
}
