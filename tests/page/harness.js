  // The page tests' harness (D56): the DOM stand-in, the browser globals, the fixtures, boot()
  // and the check helpers. Not a script on its own: tests/page/page_test.js evaluates it as the
  // start of one function body (with `root`, the repository), the sections follow in order,
  // then report() — or fail() on an error.
  // The served /app.js: its parts joined, in the order parts.txt lists them (D56).
  const APP = readFile(`${root}/src/web/app/parts.txt`).split("\n").filter(n => n)
    .map(n => readFile(`${root}/src/web/app/${n}`)).join("");
  // The page shell's own ids are always on the page; the rendered parts come and go with innerHTML.
  const PAGE = readFile(`${root}/src/web/index.html`);
  const INDEX_IDS = new Set([...PAGE.matchAll(/\bid="([^"]+)"/g)].map(m => m[1]));
  const INDEX_ORDER = new Map([...PAGE.matchAll(/\bid="([^"]+)"/g)].map((m, i) => [m[1], i]));
  const idsIn = html => [...String(html).matchAll(/\bid="([^"]*)"/g)].map(m => unesc(m[1]));
  const fx = name => JSON.parse(readFile(`${root}/tests/page/fixtures/${name}.json`));
  const fxText = name => readFile(`${root}/tests/page/fixtures/${name}`);
  const G = globalThis;
  const results = [];
  const check = (ok, what) => results.push([!!ok, what]);
  const eq = (a, b, what) => check(JSON.stringify(a) === JSON.stringify(b),
    `${what}${JSON.stringify(a) === JSON.stringify(b) ? "" : ` — got ${JSON.stringify(a)}, want ${JSON.stringify(b)}`}`);

  // ---------------- the URL rule (D51) ----------------
  // Every request the page makes to a gated route goes through api() (the X-BT-Key header);
  // the event stream alone takes the key as ?k=. The stand-in records every URL the page puts
  // where the browser would request it without the header — an src/href (property, attribute
  // or markup), a new Image, an EventSource — and every fetch without the header; the last
  // check of the run says whether any went to a gated route. The gated routes outside /api/
  // (server/mod.rs GATED_ROUTES; the Rust test pages_reach_gated_routes_only_through_api keeps the
  // page sources to the same rule statically):
  const GATED_OTHER = ["/config", "/passphrase", "/rescan"];
  const EVENTS_PATH = "/api/events";
  const bypasses = []; // "how: url", over every page booted in this run
  const pathOf = url => String(url).replace(/^https?:\/\/[^/]+/, "");
  const gated = url => {
    const p = pathOf(url);
    return p.startsWith("/api/") || GATED_OTHER.some(r => p === r || p.startsWith(`${r}?`));
  };
  // A URL the browser fetches by itself (cookie only): never a gated route.
  const noteUrl = (how, url) => { if (typeof url === "string" && gated(url)) bypasses.push(`${how}: ${url}`); };
  // The event stream: its own path only, with the key in the query.
  const noteStream = url => {
    if (!pathOf(url).startsWith(`${EVENTS_PATH}?k=`)) bypasses.push(`EventSource: ${url}`);
  };

  // ---------------- the DOM stand-in ----------------
  const unesc = s => String(s).replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'").replace(/&amp;/g, "&");
  const escHtml = s => String(s).replace(/[&<>"']/g,
    c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  let registry;
  let presentIds = new Map();
  let contentBoxes = new Set(); // containers whose innerHTML holds ids (live boxes)
  let activeBox = null;          // the box whose markup held the focused element when it was focused
  let nextBoxSeq = 0;
  const addIds = html => { for (const id of idsIn(html)) presentIds.set(id, (presentIds.get(id) || 0) + 1); };
  const dropIds = html => { for (const id of idsIn(html)) {
    const n = (presentIds.get(id) || 0) - 1;
    if (n > 0) presentIds.set(id, n); else presentIds.delete(id);
  } };
  // Document order of the boxes: the shell's own order, then nested boxes by their parent.
  function boxRank(b) {
    if (b.id && INDEX_ORDER.has(b.id)) return [0, INDEX_ORDER.get(b.id)];
    if (b._parent) return [...boxRank(b._parent), b._seq];
    return [1, b._seq];
  }
  function byRank(a, b) {
    const x = boxRank(a), y = boxRank(b);
    for (let i = 0; i < Math.max(x.length, y.length); i++) {
      const d = (x[i] ?? -1) - (y[i] ?? -1);
      if (d) return d;
    }
    return 0;
  }
  const inBox = (box, anc) => { for (let p = box; p; p = p._parent) if (p === anc) return true; return false; };
  function detachBox(b) {
    dropIds(b._html);
    b._renderedIds = new Set();
    contentBoxes.delete(b);
    for (const c of [...b._children]) detachBox(c);
    b._children.clear();
    b._parent = null;
    b._detached = true;
  }
  // Attributes of one start tag: { name: value } (values unescaped).
  function attrsOf(tag) {
    const out = {};
    const re = /([\w:-]+)(?:="([^"]*)")?/g;
    let m;
    re.exec(tag); // the tag name
    while ((m = re.exec(tag))) out[m[1]] = m[2] === undefined ? "" : unesc(m[2]);
    return out;
  }
  // Every start tag in `html` matching `pred(name, attrs)`, as stand-in elements.
  function tagsIn(html, pred) {
    const found = [];
    const re = /<([a-z0-9]+)(\s[^>]*)?>/gi;
    let m;
    while ((m = re.exec(html))) {
      const a = attrsOf(m[0].slice(0, -1));
      if (pred(m[1].toLowerCase(), a)) found.push(elFromAttrs(m[1], a));
    }
    return found;
  }
  function elFromAttrs(tag, a) {
    const el = new El(a.id, tag);
    for (const [k, v] of Object.entries(a)) {
      if (k.startsWith("data-")) el.dataset[k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase())] = v;
      else el.attrs[k] = v;
    }
    el.className = a.class || "";
    return el;
  }
  // A click target whose closest(selector) finds `el` for the selector forms app.js uses.
  function targetFor(el) {
    const matches = sel => {
      let m;
      if ((m = /^\[data-([\w-]+)(?:=([\w-]+))?\]$/.exec(sel))) {
        const key = m[1].replace(/-([a-z])/g, (_, c) => c.toUpperCase());
        return key in el.dataset && (m[2] === undefined || el.dataset[key] === m[2]);
      }
      if ((m = /^(\w+)\.([\w-]+)$/.exec(sel))) {
        return el.tagName.toLowerCase() === m[1] && el.className.split(/\s+/).includes(m[2]);
      }
      return false;
    };
    return { closest: sel => (matches(sel) ? el : null) };
  }
  class El {
    constructor(id, tag) {
      this.id = id; this.tagName = (tag || "div").toUpperCase();
      this.hidden = false; this._html = ""; this.value = ""; this.disabled = false;
      this.className = ""; this.dataset = {}; this.style = {}; this.attrs = {};
      this.listeners = {}; this.title = ""; this.selectionStart = 0; this.selectionEnd = 0;
      this.offsetHeight = 0;
      this._renderedIds = new Set(); this._parent = null; this._children = new Set();
      this._seq = ++nextBoxSeq; this._detached = false;
      const cls = new Set();
      this.classList = { add: c => cls.add(c), remove: c => cls.delete(c), contains: c => cls.has(c),
                         toggle: (c, on) => (on ?? !cls.has(c)) ? cls.add(c) : cls.delete(c) };
    }
    get textContent() { return unesc(this._html.replace(/<[^>]*>/g, "")); }
    set textContent(v) { this._html = escHtml(v ?? ""); }
    get innerHTML() { return this._html; }
    set innerHTML(v) {
      const old = this._html;
      const active = document.activeElement;
      // Replacing a container's markup drops focus inside it (not elsewhere, even if another
      // element has the same id) and starts its inputs afresh.
      if (active && active !== document.body && activeBox && inBox(activeBox, this)) {
        document.activeElement = document.body;
        activeBox = null;
      }
      dropIds(old);
      for (const c of [...this._children]) detachBox(c);
      this._children.clear();
      this._html = String(v);
      this._renderedIds = new Set(idsIn(this._html));
      addIds(this._html);
      // Where this container itself sits: a rendered id inside another box is nested there.
      this._parent = null;
      if (this.id && !INDEX_IDS.has(this.id)) {
        const holders = [...contentBoxes].filter(b => b !== this && b._renderedIds.has(this.id));
        holders.sort(byRank);
        this._parent = holders[0] || null;
      }
      if (this._parent) this._parent._children.add(this);
      this._detached = false;
      if (this._renderedIds.size) contentBoxes.add(this); else contentBoxes.delete(this);
      for (const m of this._html.matchAll(/\s(src|href)="([^"]*)"/g)) noteUrl(`markup ${m[1]}`, unesc(m[2]));
      // Inputs rendered with a value: the registry's element takes it (like a browser).
      for (const input of tagsIn(this._html, (n, a) => n === "input" && a.id)) {
        const el = document.getElementById(input.attrs.id);
        el.value = input.attrs.value ?? "";
        el.selectionStart = el.selectionEnd = 0;
      }
      // Selects too: the selected option's value, else the first option's.
      const selRe = /<select\s[^>]*id="([^"]+)"[^>]*>([\s\S]*?)<\/select>/g;
      let sm;
      while ((sm = selRe.exec(this._html))) {
        const opts = tagsIn(sm[2], n => n === "option");
        const pick = opts.find(o => "selected" in o.attrs) || opts[0];
        document.getElementById(unesc(sm[1])).value = pick ? pick.attrs.value ?? "" : "";
      }
    }
    get outerHTML() { return `<${this.tagName.toLowerCase()} class="${this.className}">${this._html}</${this.tagName.toLowerCase()}>`; }
    setAttribute(k, v) { this.attrs[k] = String(v); if (k === "src" || k === "href") noteUrl(`${k} attribute`, String(v)); }
    get src() { return this._src; }
    set src(v) { this._src = v; noteUrl("src property", v); }
    get href() { return this._href; }
    set href(v) { this._href = v; noteUrl("href property", v); }
    getAttribute(k) { return k in this.attrs ? this.attrs[k] : null; }
    removeAttribute(k) { delete this.attrs[k]; if (k === "src") this.src = undefined; }
    addEventListener(t, f) { (this.listeners[t] ||= []).push(f); }
    dispatch(t, ev = {}) { for (const f of this.listeners[t] || []) f(ev); }
    click(target) { this.dispatch("click", { target: target || targetFor(this) }); }
    focus() {
      document.activeElement = this;
      activeBox = null;
      if (!this.id) return;
      const holders = [...contentBoxes].filter(b => !b._detached && b._renderedIds.has(this.id));
      holders.sort(byRank);
      activeBox = holders[0] || null;
    }
    setSelectionRange(from, to) { this.selectionStart = from; this.selectionEnd = to; }
    get isConnected() { return this.id ? INDEX_IDS.has(this.id) || (presentIds.get(this.id) || 0) > 0 : false; }
    querySelector() { return null; }
    querySelectorAll() { return []; }
    replaceChildren(...nodes) {
      const old = this._html;
      const active = document.activeElement;
      if (active && active !== document.body && activeBox && inBox(activeBox, this)) {
        document.activeElement = document.body;
        activeBox = null;
      }
      dropIds(old);
      for (const c of [...this._children]) detachBox(c);
      this._children.clear();
      this._html = nodes.map(n => n instanceof El ? n.outerHTML : escHtml(n.textContent ?? "")).join("");
      this._renderedIds = new Set(idsIn(this._html));
      addIds(this._html);
      this._detached = false;
      if (this._renderedIds.size) contentBoxes.add(this); else contentBoxes.delete(this);
    }
    closest() { return null; }
    remove() {}
  }
  const document = {
    title: "", activeElement: null, body: new El(undefined, "body"),
    documentElement: new El(undefined, "html"),
    getElementById(id) { return registry.get(id) || registry.set(id, new El(id)).get(id); },
    createElement: tag => new El(undefined, tag),
    createTextNode: t => ({ textContent: t }),
    querySelectorAll: () => [],
  };
  const $ = id => document.getElementById(id);

  // ---------------- browser globals ----------------
  let fetchLog, routes, clipboard, timers, sources, storage, storageThrows;
  // A route's reply: [status, body, headers?] — or a promise of one (an answer held back).
  function response(status, body, headers = {}) {
    const text = typeof body === "string" ? body : JSON.stringify(body);
    const named = Object.fromEntries(Object.entries(headers).map(([k, v]) => [k.toLowerCase(), v]));
    return { status, ok: status >= 200 && status < 300,
             json: async () => JSON.parse(text), text: async () => text,
             blob: async () => ({ size: text.length, type: named["content-type"] || "" }),
             headers: { get: k => named[String(k).toLowerCase()] ?? null } };
  }
  G.fetch = async (url, opts = {}) => {
    fetchLog.push({ url, method: opts.method || "GET", body: opts.body, headers: opts.headers || {} });
    if (gated(url) && !(opts.headers && "X-BT-Key" in opts.headers)) noteUrl("fetch without X-BT-Key", url);
    for (const [pattern, reply] of routes) {
      if (typeof pattern === "string" ? url === pattern : pattern.test(url)) {
        const r = await (typeof reply === "function" ? reply(url, opts) : reply);
        return response(r[0], r[1], r[2]);
      }
    }
    return response(404, "no route in the test");
  };
  G.Image = class { set src(v) { noteUrl("new Image", v); } };
  G.EventSource = class {
    constructor(url) { noteStream(url); this.url = url; this.listeners = {}; this.readyState = 1; sources.push(this); }
    addEventListener(t, f) { (this.listeners[t] ||= []).push(f); }
    emit(t, data) { for (const f of this.listeners[t] || []) f({ data: JSON.stringify(data) }); }
    close() { this.readyState = 2; }
  };
  G.setTimeout = f => { timers.push(f); return timers.length; };
  G.clearTimeout = () => {};
  G.setInterval = () => 0;
  G.document = document;
  // Object URLs: each one new, every revoke kept (the QR code's must be let go, D51).
  const blobs = { made: [], revoked: new Set() };
  G.URL = { createObjectURL: b => { blobs.made.push(b); return `blob:test/${blobs.made.length}`; },
            revokeObjectURL: u => { blobs.revoked.add(u); } };
  G.window = G;
  G.scrollX = 0;
  G.scrollY = 0;
  G.scrollTo = (x, y) => { G.scrollX = x; G.scrollY = y; };
  G.navigator = { clipboard: { writeText: async t => { clipboard.push(t); } } };
  G.history = { replaceState: (_s, _t, url) => { G.location.hash = url; } };
  const winListeners = {};
  G.addEventListener = (t, f) => { (winListeners[t] ||= []).push(f); };
  const fire = t => { for (const f of winListeners[t] || []) f({}); };
  // Layout stubs: the harness has no CSS layout, so the top bar's computed position and height
  // are what a test sets; a ResizeObserver runs its callbacks when the test fires it.
  let barPosition = "sticky", resizers = [];
  const fireResize = () => { for (const o of resizers) for (const t of o.targets) o.cb([{ target: t }], o); };
  G.getComputedStyle = el => ({ position: el && el.id === "topbar" ? barPosition : "static" });
  G.ResizeObserver = class {
    constructor(cb) { this.cb = cb; this.targets = []; resizers.push(this); }
    observe(el) { this.targets.push(el); }
    unobserve(el) { this.targets = this.targets.filter(t => t !== el); }
    disconnect() { this.targets = []; }
  };
  Object.defineProperty(G, "localStorage", { configurable: true, get() {
    if (storageThrows) throw new Error("SecurityError: storage disabled");
    return { getItem: k => (k in storage ? storage[k] : null), setItem: (k, v) => { storage[k] = String(v); },
             removeItem: k => { delete storage[k]; } };
  } });

  const PAGE_KEY = "k".repeat(64);
  const QR_SVG = '<svg xmlns="http://www.w3.org/2000/svg" width="300" height="300"></svg>';
  // Fresh page: a new DOM, the fixture routes, app.js evaluated again.
  const portfolio = fx("portfolio_live");
  const config = fx("config");
  const LN_NONE = { kind: "lnd", state: "not_configured", error: null, retry_at: null, last_contact: null,
    node: null, balance: null, channels: null, pending: null, closed: null, history: null, latest: [],
    unavailable: [], version: 1 };
  function boot({ hash = "", keepStorage = false, throwStorage = false, p = portfolio, recent = fx("tx_recent"), ln = LN_NONE } = {}) {
    registry = new Map();
    presentIds = new Map();
    contentBoxes = new Set();
    activeBox = null;
    nextBoxSeq = 0;
    document.activeElement = null;
    document.documentElement = new El(undefined, "html");
    barPosition = "sticky";
    resizers = [];
    for (const k of Object.keys(winListeners)) delete winListeners[k];
    fetchLog = []; clipboard = []; timers = []; sources = [];
    // A signed-in page: the page key the unlock page stored (D44).
    if (!keepStorage) storage = { "bradar.key": PAGE_KEY };
    storageThrows = throwStorage;
    G.location = { hash, href: "" };
    routes = [
      ["/api/portfolio/stored", [200, p]],
      ["/api/history", [200, fx("history")]],
      ["/api/live", [200, fx("live")]],
      [`/api/transactions?limit=5`, [200, recent]],
      [/^\/api\/transactions\?type=sent/, [200, fx("tx_sent")]],
      [/^\/api\/transactions\?type=received&before=/, [200, { items: [], next_cursor: null }]],
      [/^\/api\/transactions(\?|$)/, [200, fx("tx_all")]],
      [/^\/api\/transactions\/[0-9a-f]{64}$/, url => {
        const id = url.split("/").pop();
        for (const d of [fx("detail_sent"), fx("detail_pending")]) if (d.txid === id) return [200, d];
        return [404, "not found"];
      }],
      ["/api/config", [200, config]],
      // No Lightning node unless a test says otherwise (D45).
      ["/api/lightning", () => [200, ln]],
      // Hand-built over the portfolio fixture's coins (the shape the Rust tests pin down).
      ["/api/privacy", [200, fx("privacy")]],
      [/^\/api\/privacy\/sources\?coin=/, url => {
        const ref = decodeURIComponent(url.split("coin=")[1]);
        const all = fx("privacy_sources");
        return [200, all[ref] || { sources: [] }];
      }],
      [/^\/api\/receive\?wallet=sg6uwpvu/, [200, fx("receive_ms")]],
      [/^\/api\/receive\?wallet=3r0wrtd9&index=25/, [409, fxText("receive_409.txt")]],
      [/^\/api\/receive\?wallet=3r0wrtd9&index=(\d+)/, url => {
        const n = Number(/index=(\d+)/.exec(url)[1]);
        return [200, { ...fx("receive_seg"), index: n }];
      }],
      [/^\/api\/receive\?wallet=3r0wrtd9$/, [200, fx("receive_seg")]],
      // The QR code: an SVG, as the server sends it (D51: fetched with the key, shown as blob:).
      [/^\/api\/receive\/qr\?/, [200, QR_SVG, { "Content-Type": "image/svg+xml" }]],
    ];
    (0, eval)(APP);
    return G.BT;
  }
  // A save through its passphrase confirm (D58): the Save button opens the ask `key`, the
  // passphrase is typed, its Save is pressed.
  async function saveWith(saveId, key, pass) {
    $(saveId).click(); await settle();
    $(`${key}-pass`).value = pass;
    $(`${key}-ok`).click(); await settle();
  }
  const S_hasCoin = ref => !!G.BT?.S?.privacy?.coins?.get?.(ref);
  const settle = async () => { for (let i = 0; i < 20; i++) await null; };
  const nowSecJS = () => Math.floor(Date.now() / 1000);
  const liveState = fx("live");

  // Every amount in the fixtures, as BTC and as sats text (what "hide amounts" must mask).
  const AMOUNTS = [portfolio.total_confirmed, ...portfolio.wallets.map(w => w.confirmed),
    ...portfolio.utxos.map(u => u.value), ...fx("tx_all").items.map(t => Math.abs(t.net)),
    ...fx("tx_all").pending.map(t => Math.abs(t.net)), 1000].filter(v => v > 0);
  const asBtc = s => { const f = String(s % 1e8).padStart(8, "0"); return `${Math.floor(s / 1e8)}.${f.slice(0, 2)} ${f.slice(2, 5)} ${f.slice(5)}`; };
  const asSats = s => String(s).replace(/\B(?=(\d{3})+(?!\d))/g, ",");

  // One line per check, then the count; exit 1 if any failed.
  function report() {
    const failed = results.filter(r => !r[0]);
    const lines = results.map(([ok, what]) => `${ok ? "ok  " : "FAIL"} ${what}`);
    lines.push(`${results.length - failed.length}/${results.length} checks passed`);
    console.log(lines.join("\n"));
    NS.exit(failed.length ? 1 : 0);
  }

  // An error in a section: the checks so far, then the error; exit 2.
  function fail(e) {
    // The checks so far, then the error: where it stopped is the first thing to know.
    console.log(results.map(([ok, what]) => `${ok ? "ok  " : "FAIL"} ${what}`).concat(`ERROR ${e}\n${e && e.stack}`).join("\n"));
    NS.exit(2);
  }
