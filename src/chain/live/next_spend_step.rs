//! The next-spend checks (D53) in a quiet moment of the live loop: what to ask, the asking, the
//! budget of re-checks.

use super::*;

impl Worker {
    /// One next-spend check (D53), when the setting is on and the hourly budget allows: work
    /// out what to ask (from the store, at a new tip or after a catch-up, when nothing is left
    /// to ask), ask your server about the first payment output, store the answer. Called only
    /// in a quiet moment of the live loop, so the checks are spread out: at most one history
    /// and one batch of at most [`next_spend::MAX_CANDIDATES`] txs per poll, and at most
    /// [`Timing::max_next_spend_checks`] an hour. The history counts toward the per-minute
    /// bound like any other. A Lock stops it within one reply (the connection's stop flag),
    /// and its write passes the write gate.
    pub(super) fn next_spend_step(
        &mut self,
        client: &mut ElectrumClient,
        tip: u32,
    ) -> Result<(), Box<dyn Error>> {
        if !self.config.check_next_spends {
            return Ok(());
        }
        let now = Instant::now();
        let work = &mut self.next_spends;
        while work
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= HOUR)
        {
            work.recent.pop_front();
        }
        if work.recent.len() >= self.timing.max_next_spend_checks {
            return Ok(());
        }
        if work.queue.is_empty() {
            if work.assessed == Some(tip) {
                return Ok(());
            }
            let asks = self.next_spend_asks(tip)?;
            if !asks.is_empty() {
                eprintln!(
                    "live: {} payment output(s) to check for their next spend",
                    asks.len()
                );
            }
            self.next_spends.queue = asks.into();
            self.next_spends.assessed = Some(tip);
        }
        let Some(ask) = self.next_spends.queue.pop_front() else {
            return Ok(());
        };
        self.next_spends.recent.push_back(now);
        self.count_fetches(1, true)?;
        let (checked, spender) = self.check_next_spend(client, &ask, tip)?;
        self.write(|conn| {
            next_spend::save(conn, &ask.txid, ask.vout, &checked, spender.as_deref())
        })?;
        self.next_spends.done += 1;
        if self.next_spends.queue.is_empty() {
            let done = std::mem::take(&mut self.next_spends.done);
            eprintln!("live: {done} payment output(s) checked for their next spend");
            // The privacy findings may have changed: the page reloads them.
            self.update(LiveState::bump_store);
        }
        Ok(())
    }

    /// What to ask now ([`next_spend::assess`] over the stored history and answers, at `tip`).
    /// The DB lock is held only while the rows are read.
    fn next_spend_asks(&self, tip: u32) -> Result<Vec<Ask>, Box<dyn Error>> {
        let (stored, checked) = {
            let conn = locked(&self.db);
            (
                crate::privacy::history::load(&conn)?,
                next_spend::load(&conn)?,
            )
        };
        let txs = crate::privacy::history::views(&stored, &[]);
        Ok(next_spend::assess_history(&txs, &checked, Some(tip)).asks)
    }

    /// Ask your server how the payment output `ask` was spent: the history of the address it
    /// pays, then at most [`next_spend::MAX_CANDIDATES`] of the txs in it at or after your
    /// spend's block (verified against their txids), looking for the one spending the output.
    /// Keeps only the spender's settings and id. An error reply → [`State::Error`] (asked again
    /// later); any other failure ends the session, like every failed call.
    fn check_next_spend(
        &mut self,
        client: &mut ElectrumClient,
        ask: &Ask,
        tip: u32,
    ) -> Result<(Checked, Option<String>), Box<dyn Error>> {
        let answer = |state| Checked {
            state,
            checked_height: tip,
        };
        let server_error = |e: &(dyn Error + 'static)| e.downcast_ref::<ServerError>().is_some();
        // Our own stored address and txid: they parse. If not, the output is never asked again.
        let (Ok(address), Ok(txid)) = (ask.address.parse::<Address<_>>(), ask.txid.parse::<Txid>())
        else {
            return Ok((answer(State::Busy), None));
        };
        let address = address.assume_checked();
        let mut budget = ReplyBudget::batch();
        let history = match client.histories(std::slice::from_ref(&address), &mut budget) {
            Ok(mut h) => h.pop().unwrap_or_default(),
            Err(e) if server_error(e.as_ref()) => return Ok((answer(State::Error), None)),
            Err(e) => return Err(e),
        };
        if history.len() > next_spend::MAX_HISTORY {
            return Ok((answer(State::Busy), None));
        }
        // Candidates: the txs at or after your spend's block (a mempool one has height ≤ 0).
        let candidates: Vec<&(String, i64)> = history
            .iter()
            .filter(|(t, h)| *t != ask.txid && (*h <= 0 || *h >= i64::from(ask.height)))
            .collect();
        let cut = candidates.len() > next_spend::MAX_CANDIDATES;
        let fetch: Vec<String> = candidates
            .iter()
            .take(next_spend::MAX_CANDIDATES)
            .map(|(t, _)| t.clone())
            .collect();
        if fetch.is_empty() {
            return Ok((answer(State::Unspent), None));
        }
        let txs = match sync::fetch_txs(client, &fetch, &mut budget) {
            Ok(txs) => txs,
            Err(e) if server_error(e.as_ref()) => return Ok((answer(State::Error), None)),
            Err(e) => return Err(e),
        };
        let outpoint = OutPoint {
            txid,
            vout: ask.vout,
        };
        for &(spender, height) in candidates.iter().take(next_spend::MAX_CANDIDATES) {
            let Some(tx) = txs.get(spender) else { continue };
            if tx.input.iter().any(|i| i.previous_output == outpoint) {
                let state = State::Spent {
                    built: next_spend::Built::of_raw(tx),
                    height: u32::try_from(*height).ok().filter(|&h| h > 0),
                };
                return Ok((answer(state), Some(spender.clone())));
            }
        }
        let state = if cut { State::Busy } else { State::Unspent };
        Ok((answer(state), None))
    }

    /// The per-minute bound on overflow re-checks.
    pub(super) fn note_recheck(&mut self) -> Result<(), Box<dyn Error>> {
        let now = Instant::now();
        while self
            .rechecks
            .front()
            .is_some_and(|t| now.duration_since(*t) >= MINUTE)
        {
            self.rechecks.pop_front();
        }
        if self.rechecks.len() >= MAX_RECHECKS_PER_MINUTE {
            return Err(misbehaving(
                "its notifications overflow the queue again and again",
            ));
        }
        self.rechecks.push_back(now);
        Ok(())
    }
}
