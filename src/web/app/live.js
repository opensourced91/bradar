  // ---------- live updates (D30): one event stream for the whole app ----------
  // The pill for a state `v` at unix time `now` (pure). `down` = the event stream is broken.
  function pillModel(v, now, down) {
    if (down) return { tone: "off", pulse: true, text: "Reconnecting to the app…" };
    if (!v) return { tone: "busy", pulse: true, text: "Connecting to your node…" };
    const err = v.error ? String(v.error) : "";
    switch (v.phase) {
      case "connecting":
        return { tone: "busy", pulse: true, text: "Connecting to your node…" };
      case "catching_up": {
        const p = v.progress;
        let text = "Catching up…";
        if (p && p.stage === "walking") text = `Catching up · walking ${fmtNum(p.checked)} addresses…`;
        if (p && p.stage === "processing") text = `Catching up · ${fmtNum(p.done)} / ${fmtNum(p.total)} addresses`;
        return { tone: "busy", pulse: true, text };
      }
      case "live":
        return { tone: "live", pulse: false, text: `Live · block ${fmtNum(v.tip)}` };
      case "offline": {
        const left = (v.retry_at ?? now) - now;
        let text = left > 0 ? `Offline — retrying in ${fmtIn(left)}` : "Offline — retrying now";
        const seen = known(v.tip) ? `last seen block ${fmtNum(v.tip)}` : "";
        const ago = known(v.last_contact) ? fmtAgo(now - v.last_contact) : "";
        if (seen) text += ` · ${seen}${ago ? ", " + ago : ""}`;
        else if (ago) text += ` · last contact ${ago}`;
        return { tone: "off", pulse: false, text, title: err };
      }
      case "failed":
        return { tone: "fail", pulse: false, text: "Sync stopped —", restart: true, title: err };
      case "too_many_addresses":
        return { tone: "off", pulse: false, title: err,
                 text: `Sync paused — your wallets need more than ${fmtNum(v.address_limit)} addresses` };
      default:
        return { tone: "busy", pulse: true, text: "Working…" };
    }
  }

  // The total's age under it (pure): while histories are being read the total can still change;
  // offline or stopped, "as of block N · last contact X ago" for the block up to which the store
  // was completely checked (`checked_tip`, never the node's `tip`), else that it comes from the
  // history stored here and hasn't been fully checked with the node yet; "" otherwise.
  function asOfText(v, now) {
    if (v?.phase === "catching_up" && v.progress?.stage === "processing" && v.progress.total) {
      return "still reading your history · this total can still change";
    }
    if (!v || !disconnected(v.phase)) return "";
    if (!known(v.checked_tip)) return "from the history stored here · not fully checked with your node yet";
    const ago = known(v.last_contact) ? ` · last contact ${fmtAgo(now - v.last_contact)}` : "";
    return `as of block ${fmtNum(v.checked_tip)}${ago}`;
  }

  // What a new state means for the page (pure): the portfolio on a store, phase, tip or
  // pending change; stored data (chart, lists) on a store change; the pending rows (D31) when
  // pending_version moves or they become (un)available.
  function planReload(prev, next) {
    if (!prev) return { portfolio: true, store: false, pendingTxs: false };
    const store = prev.store_version !== next.store_version;
    // The server adds the live overlay only while Live: among phase changes, only entering or
    // leaving Live changes the portfolio.
    const portfolio = store || (prev.phase === "live") !== (next.phase === "live") || prev.tip !== next.tip ||
      JSON.stringify(prev.pending) !== JSON.stringify(next.pending);
    const pendingTxs = prev.pending_version !== next.pending_version ||
      (prev.phase === "live") !== (next.phase === "live");
    return { portfolio, store, pendingTxs };
  }

  function renderPill() {
    renderNodeSummaries();
    const m = pillModel(S.live.view, nowSec(), S.live.down);
    const pill = $("pill");
    pill.className = `pill t-${m.tone}${m.pulse ? " pulse" : ""}`;
    pill.title = m.title || "";
    if ($("pill-text").textContent !== m.text) $("pill-text").textContent = m.text;
    $("pill-restart").hidden = !m.restart;
    const asof = asOfText(S.live.view, nowSec());
    $("asof").textContent = asof;
    $("asof").hidden = !asof;
    renderCeiling();
  }

  // Settings → Wallets says why syncing paused at the address ceiling, and what helps.
  function ceilingHtml(limit) {
    return `<b>Syncing is paused: your wallets need more watched addresses than this app supports
      (${fmtNum(limit)}).</b> It watches every used address and, after the last used one of each
      chain, as many unused ones as the gap limit; addresses it has found stay watched. What is
      already stored stays visible. To continue, remove a wallet here first, or lower the gap
      limit in Settings → Node — lowering the limit frees only the unused addresses after the
      last one found.`;
  }
  function renderCeiling() {
    const v = S.live.view;
    const on = !S.live.down && v?.phase === "too_many_addresses";
    $("w-ceiling").hidden = !on;
    if (on) $("w-ceiling").innerHTML = ceilingHtml(v.address_limit);
  }

  function onState(v) {
    const prev = S.live.view;
    const wasDown = S.live.down;
    const plan = S.live.reloadAll ? { portfolio: true, store: true, pendingTxs: true } : planReload(prev, v);
    S.live.reloadAll = false;
    S.live.view = v;
    S.live.down = false;
    if (v.phase !== "live") S.recv.checked = false;
    renderPill();
    // The first state of this page asks for the portfolio the page is already loading.
    if (plan.portfolio) loadPortfolio(!prev);
    // The pending notes say "offline" or "checking" by phase.
    else if (prev && prev.phase !== v.phase) refresh("overview", "activity");
    // Ask Receive again when Live arrives (an unchecked address may be used), and after a live
    // change that may have paid the address shown. After a disconnection it is unchecked again.
    const liveNow = v.phase === "live";
    const wasLive = prev?.phase === "live" && !wasDown;
    if (liveNow && (!wasLive || plan.store || plan.pendingTxs)) recheckReceive(wasLive ? S.recv.checked : false);
    if (plan.store || plan.pendingTxs) {
      if (plan.store) S.stale.history = true;
      S.stale.recent = true;
      if (S.tab === "overview") {
        if (plan.store) loadHistory();
        loadRecent();
      }
      onTxsChanged();
    }
  }

  function connectEvents() {
    // EventSource can't send headers: the stream (only) takes the key in its query.
    const es = new EventSource(`/api/events?k=${encodeURIComponent(pageKey || "")}`);
    S.live.es = es;
    es.addEventListener("open", () => {
      S.live.down = false;
      // Every (re)connection after the first: one full reload with the first state it sends.
      if (++S.live.opened > 1) { S.live.reloadAll = true; loadLightning(); }
    });
    // The Lightning snapshot changed (D45): a nudge only — the data comes from /api/lightning.
    es.addEventListener("lightning", () => loadLightning());
    es.addEventListener("state", e => {
      let v;
      try { v = JSON.parse(e.data); } catch (_) { return; }
      onState(v);
    });
    es.addEventListener("locked", () => { es.close(); goHome(); });
    es.addEventListener("error", () => onStreamError(es));
  }

  // The stream broke. Locked (401)? → the unlock screen. Otherwise the browser retries by
  // itself; if it gave up (the reply wasn't a stream), start a new one.
  async function onStreamError(es) {
    S.live.down = true;
    S.recv.checked = false; // unchecked while the stream is broken
    renderPill();
    if (shownView() === "receive") draw("receive");
    try {
      const r = await api("/api/live");
      if (r.status === 401) { es.close(); goHome(); return; }
    } catch (_) { /* the server is gone: keep retrying */ }
    if (es.readyState === 2 && S.live.es === es) setTimeout(connectEvents, 3000);
  }

  // ---------- idle auto-lock heartbeat (D28) ----------
  // Real input only (keys, pointer, wheel) counts, at most once a minute.
  let lastBeat = 0;
  function heartbeat() {
    const now = Date.now();
    if (now - lastBeat < 60000) return;
    lastBeat = now;
    api("/api/activity", { method: "POST" })
      .then(r => { if (r.status === 401) goHome(); })
      .catch(() => { /* server gone: the next action will say */ });
  }

