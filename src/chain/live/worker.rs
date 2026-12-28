//! The worker's loop (D27): `run` and its reconnects, a session, following the node's
//! notifications, the commands, the write gate and the sleeps.

use super::*;

impl Worker {
    /// Change the shared state (and publish it if it changed).
    pub(super) fn update(&self, change: impl FnOnce(&mut LiveState)) {
        update_state(&self.state, change);
    }

    /// Copy the connection's last-contact time into the state — silently (no version bump).
    pub(super) fn note_contact(&self, client: &ElectrumClient) {
        if let Some(t) = client.last_contact() {
            locked(&self.state).last_contact = Some(t);
        }
    }

    /// Answer every waiting rescan, and accept new ones again. The single-flight flag
    /// (`rescanning`) is cleared *before* the replies are sent, so a caller woken by its reply
    /// can start the next rescan at once. That next rescan is queued as a new request behind
    /// the drained ones, and its own `Engine::rescan` sets the flag again, so a second request
    /// while one is unanswered is still refused.
    pub(super) fn reply_rescans(&mut self, outcome: Result<(), String>) {
        self.rescanning.store(false, Ordering::SeqCst);
        for reply in self.rescans.drain(..) {
            let _ = reply.send(outcome.clone());
        }
        #[cfg(test)]
        if let Some(hook) = &self.timing.rescan_reply_hook
            && hook.armed.swap(false, Ordering::SeqCst)
        {
            let _ = hook.reached.send(());
            if let Ok(release) = hook.release.lock() {
                let _ = release.recv_timeout(Duration::from_secs(10));
            }
        }
    }

    /// Take in one command: Stop ends everything; a Rescan is queued.
    fn handle(&mut self, command: Command) -> Result<(), Box<dyn Error>> {
        match command {
            Command::Stop => {
                self.stop.store(true, Ordering::SeqCst);
                Err(Stopped.into())
            }
            Command::Rescan { reply } => {
                self.rescans.push(reply);
                self.rescan_requested = true;
                Ok(())
            }
        }
    }

    /// Check the inbox without waiting. `Err(Stopped)` once a Stop came (or the handle is gone).
    pub(super) fn poll(&mut self) -> Result<(), Box<dyn Error>> {
        loop {
            match self.commands.try_recv() {
                Ok(command) => self.handle(command)?,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.stop.store(true, Ordering::SeqCst);
                    break;
                }
            }
        }
        self.may_write()
    }

    /// The write gate: `Err(Stopped)` once stopping. Checked under the DB lock before a write.
    pub(super) fn may_write(&self) -> Result<(), Box<dyn Error>> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(Stopped.into());
        }
        Ok(())
    }

    /// Run `f` on the DB, through the write gate.
    pub(super) fn write<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, Box<dyn Error>>,
    ) -> Result<T, Box<dyn Error>> {
        let mut conn = locked(&self.db);
        self.may_write()?;
        f(&mut conn)
    }

    /// Wait `wait`, checking commands at least every `timing.poll`. Ends early on a Rescan when
    /// `interrupt_on_rescan` (an Offline backoff); `Err(Stopped)` on a Stop.
    pub(super) fn sleep(
        &mut self,
        wait: Duration,
        interrupt_on_rescan: bool,
    ) -> Result<(), Box<dyn Error>> {
        let until = Instant::now() + wait;
        loop {
            self.poll()?;
            if interrupt_on_rescan && self.rescan_requested {
                return Ok(());
            }
            let Some(left) = until
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            else {
                return Ok(());
            };
            match self.commands.recv_timeout(left.min(self.timing.poll)) {
                Ok(command) => self.handle(command)?,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(Stopped.into()),
            }
        }
    }

    /// Wait until a Rescan is asked (`Ok`) or the engine is stopped (`Err(Stopped)`).
    fn wait_for_rescan(&mut self) -> Result<(), Box<dyn Error>> {
        while !self.rescan_requested {
            self.sleep(Duration::from_secs(3_600), true)?;
        }
        Ok(())
    }

    /// Sessions forever: each ends in an error → Offline → wait → reconnect (or, at the address
    /// ceiling, a wait for a Rescan). Returns on Stop.
    ///
    /// # Panics
    /// If the config breaks the mainnet-key or connection rules (D29) — impossible by
    /// construction, since setup, config save and unlock all refuse such a config (D38). Checked
    /// anyway, before anything is sent: the panic becomes `Failed` ([`supervise`]) and the node is
    /// never contacted.
    pub(super) fn run(&mut self) {
        if let Err(e) = self.config.check_connection() {
            panic!("not connecting — the config breaks the stored-config rules: {e}");
        }
        let mut backoff = Backoff::new(&self.timing);
        loop {
            let Err(error) = self.session(&mut backoff);
            if is_stop(error.as_ref()) {
                return;
            }
            let message = truncate_remote_error(&error.to_string());
            // The rescan asked for has been answered (with this error), so it is no longer
            // pending: left set, `sleep` would return at once and the next connect follow
            // straight away — a tight reconnect loop for as long as the node is unreachable.
            // Nothing is lost: its statuses were never cleared, and a new Rescan runs anew.
            self.reply_rescans(Err(message.clone()));
            self.rescan_requested = false;
            if let Some(too_many) = error.downcast_ref::<TooManyAddresses>() {
                // Retrying would walk to the same ceiling: wait for a Rescan (a config save
                // starts a new engine). No Offline, no countdown.
                eprintln!("live: stopped — more addresses to watch than the app supports");
                let limit = too_many.limit;
                self.update(|s| {
                    s.set_phase(Phase::TooManyAddresses {
                        limit,
                        error: message,
                    });
                    s.set_pending(Pending::default());
                    s.set_pending_txs(Vec::new());
                });
                if self.wait_for_rescan().is_err() {
                    return;
                }
                continue;
            }
            let wait = backoff.next();
            // Counts only: the error text (which may name a txid) goes to the signed-in page.
            eprintln!("live: offline — retrying in {} s", wait.as_secs());
            self.update(|s| {
                s.set_phase(Phase::Offline {
                    retry_at: Instant::now() + wait,
                    retry_unix: unix_now()
                        .saturating_add(wait.as_secs() + u64::from(wait.subsec_nanos() > 0)),
                    error: message,
                });
                s.set_pending(Pending::default());
                s.set_pending_txs(Vec::new());
            });
            if self.sleep(wait, true).is_err() {
                return;
            }
        }
    }

    /// One connection: connect, identify it with `server.version`, then [`Worker::follow`] it.
    /// Only ever returns an error; the connection's last-contact time is kept whatever ends it.
    fn session(&mut self, backoff: &mut Backoff) -> Result<Infallible, Box<dyn Error>> {
        self.update(|s| s.set_phase(Phase::Connecting));
        let config = Arc::clone(&self.config);
        let mut client = ElectrumClient::connect(
            &config.tor_proxy,
            &config.electrum_onion,
            config.electrum_port,
        )?
        .with_call_deadline(self.timing.call_deadline)
        .with_queue_cap(self.timing.queue_cap)
        .with_stop(Arc::clone(&self.stop));
        let outcome = self
            .poll()
            .and_then(|()| client.identify())
            .and_then(|()| self.follow(&mut client, backoff));
        self.note_contact(&client);
        outcome
    }

    /// Catch up, follow notifications; a re-check or a rescan runs another catch-up on the
    /// same connection. Only ever returns an error.
    fn follow(
        &mut self,
        client: &mut ElectrumClient,
        backoff: &mut Backoff,
    ) -> Result<Infallible, Box<dyn Error>> {
        // The session's first catch-up and a rescan go unthrottled: they are bounded by the
        // walk itself. Re-checks after an overflow are rate-limited like the live loop.
        let mut limited = false;
        let mut rescan = false;
        loop {
            self.poll()?;
            if std::mem::take(&mut self.rescan_requested) {
                eprintln!("live: rescan from scratch");
                self.write(|conn| store::clear_statuses(conn))?;
                limited = false;
                rescan = true;
                self.refetch = true;
                // The history is being fetched again from scratch: no block is completely
                // checked until this rescan's catch-up ends well (or another check does).
                self.update(|s| s.set_checked_tip(None));
            }
            self.update(|s| s.set_phase(Phase::CatchingUp));
            let mut watch = self.catch_up(client, limited)?;
            if self.rescan_requested {
                continue; // a rescan was asked during this catch-up: run it before replying
            }
            if std::mem::take(&mut self.refetch) {
                // Every address was processed: the rescan's work is done, here and on disk.
                self.write(|conn| store::finish_rescan(conn))?;
            }
            backoff.reset();
            if std::mem::take(&mut rescan) {
                // The page reloads everything after a rescan, changed or not.
                self.update(LiveState::bump_store);
            }
            self.reply_rescans(Ok(()));
            let tip = watch.tip;
            self.update(|s| {
                s.set_checked_tip(Some(tip));
                s.set_phase(Phase::Live { tip });
            });
            self.live_loop(client, &mut watch)?;
            limited = true;
        }
    }

    /// Follow notifications until a re-check or a rescan is due (`Ok`), or an error.
    fn live_loop(
        &mut self,
        client: &mut ElectrumClient,
        watch: &mut Watch,
    ) -> Result<(), Box<dyn Error>> {
        let mut quiet_since = Instant::now();
        // A new block's header may arrive before its changed statuses (ElectrumX sends the
        // header, then computes and sends them, within 30 s). Remember the tip; only a quiet
        // moment after `block_settle` names it checked, so a drop before or while those changes
        // are stored keeps the previous block. Any error, overflow or rescan leaves the loop and
        // drops it.
        let mut settled: Option<(u32, Instant)> = None;
        // A catch-up may have changed the store: the next-spend queue is worked out again.
        self.next_spends.assessed = None;
        self.next_spends.queue.clear();
        loop {
            self.poll()?;
            if self.rescan_requested {
                return Ok(());
            }
            if client.take_overflow() {
                self.note_recheck()?;
                eprintln!("live: notification queue overflowed; re-checking every address");
                return Ok(());
            }
            let Some(first) = client.wait_notification(self.timing.poll)? else {
                // No notification arrived during this wait: once the block's settle time has
                // passed since its header, this quiet moment means its late statuses are not
                // still on their way, so name it as the checked block.
                if let Some((tip, seen)) = settled
                    && seen.elapsed() >= self.timing.block_settle
                {
                    settled = None;
                    self.update(|s| s.set_checked_tip(Some(tip)));
                }
                if quiet_since.elapsed() >= self.timing.ping_after {
                    client.ping()?;
                    self.note_contact(client);
                    quiet_since = Instant::now();
                }
                // A quiet moment: at most one next-spend check (D53).
                self.next_spend_step(client, watch.tip)?;
                continue;
            };
            // Coalesce: gather what else arrives in the next moment, last status per address.
            let mut batch = Batch::default();
            batch.absorb(first);
            let until = Instant::now() + self.timing.coalesce;
            while let Some(left) = until
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
            {
                self.poll()?;
                if let Some(n) = client.wait_notification(left.min(self.timing.poll))? {
                    batch.absorb(n);
                }
            }
            quiet_since = Instant::now();
            self.note_contact(client);
            if let Some(tip) = batch.tip {
                watch.tip = tip;
                self.update(|s| s.set_tip(tip));
                settled = Some((tip, Instant::now()));
            }
            let targets: Vec<Target> = batch
                .statuses
                .into_iter()
                .filter(|(sh, _)| watch.by_scripthash.contains_key(sh))
                .collect();
            let changed = !targets.is_empty();
            if changed {
                let processed = self.refresh(client, watch, targets, true, false)?;
                if processed > 0 {
                    eprintln!("live: {processed} address(es) changed");
                }
            }
            if changed {
                let mut budget = self.timing.pending_budget.fresh();
                self.update_pending(client, watch, &mut budget)?;
            }
        }
    }
}
