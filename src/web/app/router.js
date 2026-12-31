  // ---------- routing (#overview, #activity, #activity?source=lightning, #activity?tx=<txid>, #coins?wallet=<id>, …) ----------
  // A coin reference "txid:vout" (pure): 64 lowercase hex, a colon, an output index (a u32,
  // no sign or leading zero) — the server checks the same; anything else is null.
  const COIN_REF = /^([0-9a-f]{64}):(0|[1-9][0-9]{0,9})$/;
  function coinRef(text) {
    const m = COIN_REF.exec(String(text ?? ""));
    return m && Number(m[2]) <= 4294967295 ? `${m[1]}:${m[2]}` : null;
  }
  // #coins/history/<txid>:<vout> or #privacy/history/…: a coin's history, opened from that tab.
  const HISTORY_HASH = /^(coins|privacy)\/history\/(.*)$/;
  const historyHref = (from, ref) => `#${from === "privacy" ? "privacy" : "coins"}/history/${ref}`;
  // A wallet id as the server makes it (D21): the 8-character BIP-380 checksum.
  const WALLET_ID = /^[02-9ac-hj-np-z]{8}$/;
  const coinsHref = id => `#coins?wallet=${id}`;
  // Activity's source filter (D58): "all" is the plain #activity.
  const SOURCES = ["all", "onchain", "lightning"];
  const activityHref = source => source && source !== "all" ? `#activity?source=${source}` : "#activity";
  // The route a hash names (pure). Anything malformed falls back: an unknown tab to Overview,
  // a bad txid or wallet id to none (the wallet's existence is checked where it is used).
  function parseHash(hash) {
    const h = String(hash || "").replace(/^#/, "");
    const hm = HISTORY_HASH.exec(h);
    if (hm) return { tab: hm[1], tx: null, wallet: null, history: true, coin: coinRef(hm[2]), source: null };
    const [tab, query] = h.split("?");
    const t = TABS.includes(tab) ? tab : "overview";
    const m = t === "activity" && query ? /^tx=([0-9a-f]{64})$/.exec(query) : null;
    const src = t === "activity" && query ? /^source=(.*)$/.exec(query) : null;
    const w = t === "coins" && query ? /^wallet=(.*)$/.exec(query) : null;
    // Activity's source: named in the hash, else All (an unknown one too); with ?tx= the
    // filter stays as it is (null).
    const source = t !== "activity" || m ? null : src && SOURCES.includes(src[1]) ? src[1] : "all";
    return { tab: t, tx: m ? m[1] : null, wallet: w && WALLET_ID.test(w[1]) ? w[1] : null, history: false, coin: null, source };
  }
  // The link that marks a view current: its tab in the nav, or the top bar's Receive button or
  // Settings gear.
  const navLink = t => $(t === "receive" || t === "settings" ? `top-${t}` : `tab-${t}`);
  // Show `tab`'s view, or (`history`) the history view with `tab` still marked current.
  function showView(tab, history) {
    if (tab !== "receive" || history) dropQr(); // Receive left: its QR code goes with it
    S.tab = tab;
    S.hist.shown = history;
    for (const t of TABS) {
      $(`view-${t}`).hidden = history || t !== tab;
      const a = navLink(t);
      if (t === tab) a.setAttribute("aria-current", "page");
      else a.removeAttribute("aria-current");
    }
    $("view-history").hidden = !history;
  }
  function showTab(tab, focus) {
    showView(tab, false);
    document.title = `${tab[0].toUpperCase()}${tab.slice(1)} · B-Radar`;
    if (focus) $(`h-${tab}`).focus();
    onTabShown(tab);
  }
  // A hash change is a tab change: focus moves to that tab's heading. The first route doesn't.
  function route(focus) {
    const r = parseHash(location.hash);
    if (r.history) { showHistory(r.tab, r.coin, focus); return; }
    if (r.tab === "coins" && r.wallet !== null) setCoinsWallet(r.wallet);
    if (r.source && r.source !== S.tx.source) { S.tx.source = r.source; S.tx.failed = false; S.stale.tx = true; }
    showTab(r.tab, focus);
    if (r.tab === "coins") syncCoinsHash();
    if (r.tx) showTxFocus(r.tx);
  }
  // Load what a tab needs and isn't fresh; render it if a change marked it while hidden.
  function onTabShown(tab) {
    if (tab === "overview") {
      if (S.stale.history) loadHistory();
      if (S.stale.recent) loadRecent();
      renderIfStale("overview");
    } else if (tab === "activity") {
      if (S.stale.tx) { loadTransactions(); loadFocus(); }
      else renderIfStale("activity");
    } else if (tab === "coins" || tab === "privacy") {
      // Their notes come with /api/privacy. Stale → the load renders the tab once they arrive;
      // only a tab never drawn is drawn now too, so it isn't empty meanwhile.
      if (S.stale.pv) {
        loadPrivacy();
        if (!S.drawn.has(tab)) draw(tab);
      } else renderIfStale(tab);
    } else if (tab === "lightning") {
      renderIfStale("lightning");
      if (!S.ln.view) loadLightning();
    } else if (tab === "receive") {
      // A visit asks afresh before any QR code is fetched for the old answer. Ask again from the
      // index shown; a label editor keeps its text and address while the answer updates the flags.
      S.recv.stale = true;
      renderIfStale("receive");
      loadReceive(shownReceive()?.index);
    } else if (tab === "settings") {
      renderIfStale("settings");
      if (S.stale.cfg) loadConfig();
    }
  }

  // ---------- preferences: unit, hide amounts ----------
  function setUnit(unit) {
    S.unit = unit === "sats" ? "sats" : "btc";
    prefs.write(PREF_UNIT, S.unit);
    renderAll();
  }
  function setHide(hide) {
    S.hide = !!hide;
    prefs.write(PREF_HIDE, S.hide ? "1" : "0");
    renderAll();
  }
  function renderPrefs() {
    $("unit-btc").setAttribute("aria-pressed", String(S.unit === "btc"));
    $("unit-sats").setAttribute("aria-pressed", String(S.unit === "sats"));
    $("hide-toggle").setAttribute("aria-pressed", String(S.hide));
  }
  // ---------- rendering only what is shown ----------
  // Each view's renderer, by the name `shownView` gives.
  const RENDERERS = {
    overview: () => { renderOverview(); if (S.history) renderChart(S.history); },
    activity: () => renderActivity(),
    coins: () => renderCoins(),
    privacy: () => renderPrivacy(),
    lightning: () => renderLightning(),
    receive: () => renderReceive(),
    settings: () => renderPreview(), // the labels import preview shows labels and amounts
    history: () => renderHistory(),
  };
  const shownView = () => S.hist.shown ? "history" : S.tab;
  // The containers each label-editing view draws its editor into, and whether one of them holds
  // the editor in `S.edit`. Used to drop the editor only when its own view removes it and to
  // clear a stale hidden editor when another view opens one.
  const LABEL_VIEW_BOXES = { activity: ["tx-list", "tx-focus"], coins: ["coins-table"] };
  const editorKeysIn = view => (LABEL_VIEW_BOXES[view] || []).flatMap(id => $(id) ? [editorKey($(id).innerHTML)] : []).filter(Boolean);
  const viewHasEditor = view => editorKeysIn(view).length > 0;
  function viewHasCurrentEditor(view) {
    const key = currentEditorKey();
    return !!key && editorKeysIn(view).includes(key);
  }
  // Focus across a redraw (D58): give it back to the element with the same id, with the caret
  // where it was, without scrolling. A focused control without an id is matched by what it is
  // (tag, href, data attributes): its words and its place among equal controls choose among
  // matches, or when its words change and the number of attribute matches is the same, its
  // place among all of them. A control that isn't drawn yet (its row reloads after a save) is
  // awaited until a redraw brings it, unless the user moves the focus meanwhile.
  let awaited = null;
  function focusId(id) {
    const el = document.getElementById(id);
    if (!el || !el.isConnected) return false;
    if (el !== document.activeElement) el.focus({ preventScroll: true });
    return document.activeElement === el;
  }
  // A control the page gives the focus to once a redraw has drawn it (after a save, its row
  // reloads first): focus it at once when it exists, else wait. The user moving the focus gives up
  // the wait.
  function focusSoon(id) {
    if (!id) return;
    const was = document.activeElement;
    if (was && was !== document.body) { awaited = null; return; }
    if (!focusId(id)) awaited = id;
  }
  function cancelFocusWait() { awaited = null; }
  // Has the user not moved the focus while an await was running? True when nothing has it, or
  // when it is still on a control a redraw has just hidden or removed.
  function focusIdle() {
    const a = document.activeElement;
    if (!a || a === document.body || a === document.documentElement) return true;
    return typeof a.closest === "function" && !!a.closest("[hidden]");
  }
  const cssValue = v => String(v).replace(/\\/g, "\\\\").replace(/"/g, '\\"').replace(/\n/g, "\\a ").replace(/\r/g, "\\d ");
  function focusDescriptor(el) {
    if (!el || !el.tagName) return null;
    if (el.id) return { id: el.id };
    const tag = el.tagName.toLowerCase();
    const attrs = [];
    if (el.attributes && typeof el.attributes.length === "number") {
      for (let i = 0; i < el.attributes.length; i++) {
        const a = el.attributes[i];
        if (a && (a.name === "href" || a.name === "title" || a.name.startsWith("data-"))) attrs.push([a.name, a.value]);
      }
    } else if (el.attrs && typeof el.attrs === "object") {
      for (const k of Object.keys(el.attrs)) if (k === "href" || k === "title" || k.startsWith("data-")) attrs.push([k, el.attrs[k]]);
      for (const [k, v] of Object.entries(el.dataset || {})) {
        const n = "data-" + k.replace(/[A-Z]/g, c => "-" + c.toLowerCase());
        if (!attrs.some(x => x[0] === n)) attrs.push([n, v]);
      }
    }
    const selector = tag + attrs.map(([n, v]) => `[${n}="${cssValue(v)}"]`).join("");
    const text = String(el.textContent || "").trim().slice(0, 200);
    let rootId = "", root = document.body;
    if (typeof el.closest === "function") {
      const anc = el.closest("[id]");
      if (anc && anc !== el && anc.id) { rootId = anc.id; root = anc; }
    }
    let index = 0, allIndex = -1, allCount = 0;
    if (root && typeof root.querySelectorAll === "function") {
      const all = Array.from(root.querySelectorAll(selector));
      allCount = all.length;
      const atAll = all.indexOf(el);
      if (atAll >= 0) allIndex = atAll;
      const nodes = all.filter(n => String(n.textContent || "").trim().slice(0, 200) === text);
      const at = nodes.indexOf(el);
      if (at >= 0) index = at;
    }
    return { selector, rootId, index, allIndex, allCount, text };
  }
  function restoreDescriptor(t) {
    const root = t.rootId ? document.getElementById(t.rootId) : document.body;
    if (!root || typeof root.querySelectorAll !== "function") return false;
    let nodes;
    try { nodes = Array.from(root.querySelectorAll(t.selector)); } catch (_) { return false; }
    const same = nodes.filter(n => String(n.textContent || "").trim().slice(0, 200) === t.text);
    let el = same[t.index] || null;
    if (!el && t.selector.includes("[") && t.allIndex >= 0 && nodes.length === t.allCount) el = nodes[t.allIndex] || null;
    if (!el) return false;
    if (el !== document.activeElement) el.focus({ preventScroll: true });
    return document.activeElement === el;
  }
  function keepFocus() {
    const was = document.activeElement;
    const idle = !was || was === document.body;
    if (!idle) awaited = null;
    const target = idle ? (awaited ? { id: awaited } : null) : focusDescriptor(was);
    const from = !idle && was && typeof was.selectionStart === "number" ? was.selectionStart : null;
    const to = !idle && was && typeof was.selectionEnd === "number" ? was.selectionEnd : null;
    return () => {
      if (!target) return;
      if (idle) {
        if (!focusId(target.id)) { awaited = target.id; return; }
        awaited = null;
        return;
      }
      if (was && document.activeElement === was) return; // its container was not redrawn
      if (target.id) {
        if (!focusId(target.id)) return;
        const el = $(target.id);
        if (el && from !== null && el.setSelectionRange) el.setSelectionRange(from, to);
      } else restoreDescriptor(target);
    };
  }
  function draw(view) {
    S.dirty.delete(view);
    S.drawn.add(view);
    const shown = shownView() === view;
    const back = shown ? keepFocus() : () => {};
    const held = viewHasCurrentEditor(view);
    RENDERERS[view]();
    if (!S.hide && held && !viewHasCurrentEditor(view)) S.edit = null;
    back();
  }
  // `views` changed: the one on screen is re-rendered now, the others when they are shown — a
  // live nudge on Overview no longer rebuilds thousands of hidden coin rows.
  function refresh(...views) {
    for (const v of views) {
      if (v === shownView()) draw(v);
      else S.dirty.add(v);
    }
  }
  function renderIfStale(view) {
    if (S.dirty.has(view)) draw(view);
  }
  // Everything that shows an amount (unit or hide changed, new portfolio): the shown view now,
  // every other one when it is shown.
  function renderAll() {
    renderPrefs();
    refresh(...Object.keys(RENDERERS));
  }

  // ---------- data loads ----------
  // Store-first (D17): the portfolio comes from the local encrypted history; while the app is
  // live the server adds confirmations, pending coins and "spending" marks (D30).
  //
  // One request at a time. `share` = this caller asks for the same moment as the request in
  // flight — the first state event at page load asks for "now", like the load the page sent as
  // it opened — so it takes that answer. Any other caller (a later change: a block, a pending
  // tx, a label save) marks the flight and gets one more request after it, so what it sees is
  // never older than its change. Resolves once the data it asked for is shown.
  function oneAtATime(fetchOnce) {
    let flight = null;
    return function load(share = false) {
      if (flight) {
        if (!share) flight.again = true;
        return flight.promise;
      }
      const f = flight = { again: false, promise: null };
      f.promise = fetchOnce().then(() => {
        flight = null;
        return f.again ? load() : undefined;
      });
      return f.promise;
    };
  }
  async function fetchPortfolio() {
    try {
      const r = await api("/api/portfolio/stored");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      S.p = await r.json();
      showError("load-error", "");
      renderWalletFilters();
      if (S.recv.wallet && !S.p.wallets.some(w => w.id === S.recv.wallet)) {
        S.recv = { wallet: null, data: null, error: "", gen: S.recv.gen + 1, editing: false,
                   checked: false, paid: false, pendingCheck: false, stale: true, req: null, recheckAfter: false };
      }
      // The coins' privacy follows the portfolio: fetched again now on Coins or Privacy (whose
      // load then renders them, once), else when one of them is shown.
      S.stale.pv = true;
      const pvShown = !S.hist.shown && (S.tab === "coins" || S.tab === "privacy");
      if (pvShown && S.drawn.has(S.tab)) {
        renderPrefs();
        refresh(...Object.keys(RENDERERS).filter(v => v !== S.tab));
        S.dirty.add(S.tab);
      } else renderAll();
      // Receive opened before the wallets were known (a reload or bookmark on #receive).
      if (shownView() === "receive" && !S.recv.data && !S.recv.error) loadReceive();
      if (pvShown) loadPrivacy();
      if (S.hist.shown && S.hist.ref) loadCoinHistory();
    } catch (e) {
      if (!S.p) showError("load-error", `Couldn't read local history: ${e.message}`);
    }
  }
  const loadPortfolio = oneAtATime(fetchPortfolio);

  async function fetchHistory() {
    S.stale.history = false;
    try {
      const r = await api("/api/history");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      S.history = await r.json();
      showError("chart-error", "");
      if (shownView() === "overview") renderChart(S.history);
      else S.dirty.add("overview");
    } catch (e) {
      S.stale.history = true;
      showError("chart-error", `Couldn't load history: ${e.message}`);
    }
  }
  const loadHistory = oneAtATime(fetchHistory);

  // Overview: the last five transactions (pending first) and the pending callout.
  const RECENT = 5;
  async function fetchRecent() {
    S.stale.recent = false;
    try {
      // The merged feed's first rows (D58): on-chain and Lightning.
      const r = await api(`/api/transactions?limit=${RECENT}`);
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const page = await r.json();
      S.recent = { loaded: true, items: page.items || [], pending: page.pending || [],
                   available: page.pending_available !== false };
      draw("overview");
    } catch (e) {
      S.stale.recent = true;
      $("recent").replaceChildren(Object.assign(document.createElement("p"),
        { className: "msg", textContent: `Couldn't load recent activity: ${e.message}` }));
    }
  }
  const loadRecent = oneAtATime(fetchRecent);

