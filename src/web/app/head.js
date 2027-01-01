// B-Radar — the dashboard (D32). Served same-origin as /app.js under the CSP
// `script-src 'self'`: no inline code anywhere — every event is wired here with
// addEventListener, every style lives in /app.css (dynamic geometry uses SVG attributes or
// CSSOM, never a `style` attribute). Every string from the server reaches the page through
// esc() or textContent.
"use strict";
(function () {
  const $ = id => document.getElementById(id);
  const esc = s => String(s ?? "").replace(/[&<>"']/g,
    c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const known = v => v !== null && v !== undefined;
  const TXID = /^[0-9a-f]{64}$/;

  // ---------- preferences (localStorage, optional: the page works without it) ----------
  const PREF_UNIT = "bradar.unit";
  const PREF_HIDE = "bradar.hide_amounts";
  const prefs = {
    read(key) { try { return window.localStorage.getItem(key); } catch (_) { return null; } },
    write(key, value) { try { window.localStorage.setItem(key, value); } catch (_) { /* private mode */ } },
  };

  // ---------- the old storage keys (D60) ----------
  // The three keys moved from `btc_tracker.…` to `bradar.…`. Copy each once, then drop the old
  // one — `hide_amounts` most of all: losing it would show amounts the user hid. A key that is
  // already set under the new name is never overwritten; the old copy goes once the new one
  // holds a value (so a failed write keeps the old key).
  const LEGACY_PREFIX = "btc_tracker.";
  for (const name of ["key", "unit", "hide_amounts"]) {
    const old = LEGACY_PREFIX + name, now = "bradar." + name;
    const value = prefs.read(old);
    if (value === null) continue;
    if (prefs.read(now) === null) prefs.write(now, value);
    if (prefs.read(now) !== null) {
      try { window.localStorage.removeItem(old); } catch (_) { /* gone */ }
    }
  }

  // ---------- the page key (D44) ----------
  // The second credential next to the session cookie: /unlock and /setup hand it to their page,
  // which keeps it here. localStorage belongs to this origin only (scheme, host AND port), so
  // another local web server — which does get the cookie — never sees it; every tab of this
  // origin shares it. It changes with every unlock; a page forgets its own key on Lock and on
  // any 401, leaving a newer key another tab stored after a new unlock in place.
  const KEY_ITEM = "bradar.key";
  const pageKey = prefs.read(KEY_ITEM);
  // Only this page's own key: another tab may have unlocked again and stored a new one.
  const forgetKey = () => {
    try {
      if (window.localStorage.getItem(KEY_ITEM) !== pageKey) return;
      window.localStorage.removeItem(KEY_ITEM);
    } catch (_) { /* gone */ }
  };
  // Every request to the app: the page key in its header (the browser adds the cookie).
  // THE RULE (D51): every request this page makes to a gated route goes through api() — never
  // an <img src>, a link, a form or a bare fetch, which send the cookie but not the header and
  // get a 401. The one exception is the event stream (connectEvents: EventSource can't send
  // headers, so it alone takes the key as ?k=). An image the server makes (the receive QR
  // code) is fetched here and shown from an object URL. tests/page and server/tests/assets.rs
  // check the rule.
  const api = (url, opts = {}) =>
    fetch(url, { ...opts, headers: { ...(opts.headers || {}), "X-BT-Key": pageKey || "" } });

  // ---------- state ----------
  // Every view a hash can name: the five tabs of the nav, then the two the top bar's Receive
  // button and Settings gear open (D58).
  const TABS = ["overview", "activity", "coins", "privacy", "lightning", "receive", "settings"];
  const S = {
    unit: prefs.read(PREF_UNIT) === "sats" ? "sats" : "btc",
    hide: prefs.read(PREF_HIDE) === "1",
    tab: "overview",
    p: null,              // the portfolio (/api/portfolio/stored)
    history: null,        // chart points (/api/history)
    live: { view: null, down: false, opened: 0, reloadAll: false, es: null },
    recent: { loaded: false, error: "", items: [], pending: [], available: true },
    tx: {
      items: [], next: null, loaded: false,
      shown: "",           // the filter string of the rows in `items` (loadTransactions)
      error: "",           // why the last load failed; rows stay when they belong to the same filter
      pending: [], pendingAvailable: true,
      pages: 0,            // pages shown: > 1 → new transactions wait in a banner
      gen: 0,              // bumped by every fresh load; an older response is dropped
      open: new Set(),     // txids of expanded rows
      details: new Map(),  // txid → detail JSON
      focus: null,         // { txid, detail, error } — one transaction opened from a link
      q: "",               // the label search (server-side)
      source: "all",       // D58: "all" · "onchain" · "lightning" (#activity?source=…)
      failed: false,       // show failed Lightning payments too
      waiting: [],         // unpaid invoices (first page, Lightning shown)
      failedCount: 0,      // failed Lightning payments under the type filter
      lnMissing: [],       // the calls the credential lacks to list payments
      refocus: null,       // a filter button to focus again once the list is drawn
      matchCount: null,    // how many transactions match it (first page)
    },
    stale: { history: true, recent: true, tx: true, cfg: true, pv: true },
    // Views whose DOM is out of date: a change re-renders only the view on screen and marks the
    // others here; a marked view renders when it is shown (`refresh`, `onTabShown`).
    dirty: new Set(["overview", "activity", "coins", "privacy", "lightning", "receive", "settings", "history"]),
    drawn: new Set(),     // views rendered at least once
    // Your coins' privacy (/api/privacy), shared by Coins and Privacy: computed by the server
    // on request, fetched only while one of the two tabs is shown.
    privacy: {
      sources: [],         // the report's KYC source names linked to unspent coins (null = Source not named), by index
      sourceInfo: [],      // aligned with `sources`: { source, first, last } — tagged withdrawal/deposit block times (D67 §4)
      spentSources: [],    // sources linked only to spent coins: { source, first, last } (D67 §4)
      coins: null,         // Map "txid:vout" → the coin's notes, level, origin, linked coins, sources
      groups: [],          // the groups an observer could link, named ones first
      advice: [],          // what you can do, most serious first
      wallets: [],         // each wallet's fingerprint across its spends
      closeInTimeTruncated: false, // close-in-time analysis stopped at a bound
      groupOf: new Map(),  // "txid:vout" → its group's index in `groups`
      error: "", gen: 0,
      open: null,          // Privacy tab: the coin whose notes are open ("txid:vout")
      links: new Set(),    // Privacy tab: the link lines whose full list of transactions is open
      reveal: new Set(),   // Privacy tab: coins an advice item's chip asked to show, kept out of folds
    },
    coins: {
      wallet: "", sort: "value", q: "", matches: null, error: "", gen: 0,
      pvFilter: "",        // "" · "caution" · "exposed" · "kyc" · "payout" · "source:<name>" / "source:*"
      group: null,         // { ref, refs: Set } — "Linked with N other coins" was clicked
      open: null,          // the coin whose privacy notes are open ("txid:vout")
      reasons: { ref: null, data: null, error: "", gen: 0 }, // /api/privacy/sources for the open coin
    },
    // A coin's history (/api/privacy/history), opened from Coins or Privacy.
    hist: {
      shown: false,        // the history view is on screen
      from: "coins",       // the tab it was opened from (stays current; the back link goes there)
      ref: null,           // the coin ("txid:vout"); null = the address held no valid reference
      data: null,          // the server's history of it
      error: "", gen: 0,
      open: new Set(),     // the steps (arena indexes) whose details are open
      zoom: null,          // the tree's zoom (0.3…1); null = not set yet: a tree wider than the area opens fitted
    },
    // Receive: the shown address answer, its error, generation (late answers dropped), an open
    // label editor, whether the shown address was checked with a Live node, whether it was found
    // paid while on screen (kept, with a notice), a replacement owed when the editor closes,
    // whether a fresh answer confirms the shown address (for its QR code), the request in flight,
    // and a live check owed when that request ends.
    recv: { wallet: null, data: null, error: "", gen: 0, editing: false, checked: false, paid: false,
            pendingCheck: false, stale: true, req: null, recheckAfter: false },
    // The QR code on screen (D51): for the address `key` ("wallet/index"), an object URL of the
    // server's SVG, or `failed`. `gen` drops answers that come back after it moved on.
    qr: { gen: 0, key: null, url: null, failed: false },
    edit: null,           // the one open label editor: { kind, ref, scope, opener?, preset?, draft?, source?, sourceError?, error? }
    // KYC source names already used in the labels or as wallet defaults
    // (/api/labels/sources): null = not asked yet;
    // a failed request is asked again at the next editor opening or KYC choice.
    labelSources: { names: null, loading: false, failed: false },
    // The long lists' open folds (format.js foldMore / foldRuns, D58): ids, kept across renders.
    fold: new Set(),
    labels: { counts: null, countsError: "", fmt: "age", file: null, fileName: "", age: false, preview: null, exportWarn: "" },
    bake: "lncli",        // Settings → Node: the bake command shown (lncli / umbrel)
    // Settings: `change` = the Node forms opened by Change (c: Electrum, ln: Lightning); `ask`
    // = the open passphrase confirm (settings.js openAsk).
    cfg: { server: null, draft: [], section: "wallets", change: { c: false, ln: false }, ask: null },
    // Your Lightning node (/api/lightning, D45): the server's snapshot, nudged by the stream.
    ln: { view: null, error: "", gen: 0, macaroon: "", macaroonName: "", formKind: "lnd",
          // What the stored payments looked like at the last load (lightning.js lnPaySig):
          // a change reloads the Activity feed (D58). null = not loaded yet.
          sig: null,
          // Watching the node's on-chain wallet (/api/lightning/accounts, D48): asked on the
          // button only; `ticked` = indexes into the flat list of proposed wallets.
          acc: { loading: false, data: null, error: "", ticked: new Set() } },
  };

