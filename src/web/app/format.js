  // ---------- amounts (Bitcoin Design Guide: satcomma, trailing zeros kept) ----------
  // Hide amounts uses two masks only: MASK for anything that is an amount or reveals one (a
  // balance, a fee, a fee rate, a chart tick or tooltip), LABEL_MASK_TEXT for a label. Where
  // the page shows HTML, an sr-only "amount hidden" / "label hidden" goes with them.
  const MASK = "•••• ••• •••";
  const LABEL_MASK_TEXT = "••••";
  const MINUS = "−";
  const group3 = digits => digits.replace(/\B(?=(\d{3})+(?!\d))/g, ",");
  function toBig(n) {
    if (typeof n === "bigint") return n;
    // An integer as text or a safe number: exact. Anything else goes through Number.
    if (/^-?[0-9]+$/.test(String(n))) return BigInt(String(n));
    const x = Number(n);
    return Number.isFinite(x) ? BigInt(Math.trunc(x)) : 0n;
  }
  // 8 decimals, grouped 2-3-3 ("0.00 123 456"); `abs` is a non-negative BigInt.
  function fmtBTC(abs) {
    const whole = group3((abs / 100000000n).toString());
    const frac = (abs % 100000000n).toString().padStart(8, "0");
    return `${whole}.${frac.slice(0, 2)} ${frac.slice(2, 5)} ${frac.slice(5, 8)}`;
  }
  const unitLabel = () => S.unit === "btc" ? "BTC" : "sats";
  // An amount as text: masked when hidden; "+"/"−" when `signed` (negative always gets "−").
  function amtText(sats, signed = false) {
    if (S.hide) return MASK;
    const n = toBig(sats);
    const abs = n < 0n ? -n : n;
    const sign = n < 0n ? MINUS : (signed && n > 0n ? "+" : "");
    return sign + (S.unit === "btc" ? fmtBTC(abs) : group3(abs.toString()));
  }
  // A fee: always in sats, whatever the BTC/sats switch — fees are compared in sats (and as a
  // rate in sat/vB), never in BTC. Masked like any amount when hidden.
  const feeText = sats => S.hide ? MASK : `${group3(toBig(sats).toString())} sats`;
  // An amount as HTML, with its unit unless `unit: false`.
  function amt(sats, { signed = false, unit = true } = {}) {
    const u = unit ? ` <span class="unit">${unitLabel()}</span>` : "";
    if (S.hide) return `<span class="amt masked"><span aria-hidden="true">${MASK}</span><span class="sr">amount hidden</span></span>${u}`;
    return `<span class="amt">${amtText(sats, signed)}</span>${u}`;
  }

  // A Lightning amount in msat, in the current unit (D58: the Activity feed follows the switch
  // for Lightning too). Integer arithmetic only (BigInt): in BTC the leftover msat are three more
  // decimals as one more group ("0.00 123 456 789"), in sats three decimals ("123,456.789");
  // none when the amount is whole sats. `sign` is "+", MINUS or "" — the caller's.
  function msatText(msat, sign = "") {
    if (S.hide) return MASK;
    const n = toBig(msat);
    const abs = n < 0n ? -n : n;
    const sats = abs / 1000n, rest = abs % 1000n;
    const frac = rest ? rest.toString().padStart(3, "0") : "";
    if (S.unit === "btc") return `${sign}${fmtBTC(sats)}${frac ? ` ${frac}` : ""}`;
    return `${sign}${group3(sats.toString())}${frac ? `.${frac}` : ""}`;
  }
  // The same as HTML, with its unit; masked when hidden.
  function msatAmt(msat, sign = "") {
    const u = ` <span class="unit">${unitLabel()}</span>`;
    if (S.hide) return `<span class="amt masked"><span aria-hidden="true">${MASK}</span><span class="sr">amount hidden</span></span>${u}`;
    return `<span class="amt">${msatText(msat, sign)}</span>${u}`;
  }

  // A Lightning balance in sats, whatever the BTC/sats switch (D58: Lightning is in sats
  // everywhere but the Activity feed). Masked when hidden, like any amount.
  function satsAmt(sats) {
    const u = ` <span class="unit">sats</span>`;
    if (S.hide) return `<span class="amt masked"><span aria-hidden="true">${MASK}</span><span class="sr">amount hidden</span></span>${u}`;
    const n = toBig(sats);
    return `<span class="amt">${n < 0n ? MINUS : ""}${group3((n < 0n ? -n : n).toString())}</span>${u}`;
  }

  // ---------- labels (D34): your words, escaped everywhere, masked with the amounts ----------
  const MAX_LABEL = 255;
  // Defense in depth: the server already strips bidi controls; a label never reorders the page.
  const BIDI = /[\u202A-\u202E\u2066-\u2069\u200E\u200F\u061C]/g;
  const cleanLabel = s => String(s ?? "").replace(BIDI, "");
  const LABEL_MASK = `<span aria-hidden="true">${LABEL_MASK_TEXT}</span><span class="sr">label hidden</span>`;
  const masked = cls => `<span class="${cls} inherited">${LABEL_MASK}</span>`;
  // A label as HTML: escaped, isolated (<bdi>), muted when inherited; masked when hidden.
  function labelHTML(text, cls, inherited) {
    if (S.hide) return masked(cls);
    const t = esc(cleanLabel(text));
    return `<bdi class="${cls}${inherited ? " inherited" : ""}" title="${t}">${t}</bdi>`;
  }
  // Characters as the server counts them (Unicode scalar values, D34) — not the UTF-16 units
  // an HTML `maxlength` counts, which would stop an emoji label at half the limit.
  const charCount = v => [...String(v ?? "")].length;
  // Keep a label field within MAX_LABEL characters, counted the same way.
  function clampLabel(input) {
    const chars = [...String(input.value ?? "")];
    if (chars.length > MAX_LABEL) input.value = chars.slice(0, MAX_LABEL).join("");
  }
  // Origin tags: a word of their own in the label, any case — the server reads the same rule.
  // Both tags at once say nothing (Unknown).
  const ORIGIN_TAGS = { kyc: "#kyc", nokyc: "#nokyc" };
  const ORIGIN_WORD = /^#(kyc|nokyc)$/i;
  function originOf(text) {
    const words = String(text ?? "").split(/\s+/);
    const kyc = words.some(w => /^#kyc$/i.test(w)), non = words.some(w => /^#nokyc$/i.test(w));
    return kyc && !non ? "kyc" : non && !kyc ? "nokyc" : "";
  }
  // The label with its origin tag set to `origin` ("" = none): other tags removed, the new one
  // appended. Words are re-joined with single spaces.
  function withOrigin(text, origin) {
    const words = String(text ?? "").trim().split(/\s+/).filter(w => w && !ORIGIN_WORD.test(w));
    if (Object.prototype.hasOwnProperty.call(ORIGIN_TAGS, origin)) words.push(ORIGIN_TAGS[origin]);
    return words.join(" ");
  }
  const originOptions = current => [["", "Unknown"], ["kyc", "KYC"], ["nokyc", "non-KYC"]]
    .map(([v, t]) => `<option value="${v}"${v === current ? " selected" : ""}>${t}</option>`).join("");
  // A coin's effective origin, and where it comes from (pure; `c` = its privacy data, D40): the
  // selector edits only this label's own tag, so the editor says what decides today — a tag
  // in another label, or the wallet's default. "" when the coin's privacy data isn't loaded.
  const ORIGIN_FROM_WORDS = { coin: "from this coin's label", address: "from its address's label", transaction: "from its transaction's label" };
  function effectiveOriginText(c) {
    if (!c || typeof c !== "object") return "";
    const name = hasOwn(ORIGIN_NAMES, c.origin) ? ORIGIN_NAMES[c.origin] : "Unknown";
    const from = c.origin_default === true ? "the wallet's default" : word(ORIGIN_FROM_WORDS, c.origin_from);
    return `Effective origin: <b>${esc(name)}</b>${from ? ` — ${esc(from)}` : ""}`;
  }
  // The inline editor (pure): one at a time, so its input has a fixed id.
  // `S.edit.preset` ("kyc"): the Origin selector starts at that origin — the label text gets its
  // tag, shown in the field — and nothing is saved until Save (the "Set origin: KYC" action).
  function editorHTML(kind, ref, current, what) {
    const own = cleanLabel(current);
    const preset = S.edit && S.edit.kind === kind && S.edit.ref === ref ? S.edit.preset : "";
    const v = preset && charCount(withOrigin(own, preset)) <= MAX_LABEL ? withOrigin(own, preset) : own;
    const effective = kind === "output" ? effectiveOriginText(S.privacy.coins?.get(ref)) : "";
    const data = `data-kind="${esc(kind)}" data-ref="${esc(ref)}"`;
    return `<div class="label-edit">
        <div class="field"><label for="lbl-edit-input">Label for this ${esc(what)}</label>
          <input type="text" id="lbl-edit-input" autocomplete="off" value="${esc(v)}"></div>
        <div class="field field-origin"><label for="lbl-edit-origin">Origin</label>
          <select id="lbl-edit-origin" aria-describedby="lbl-edit-origin-hint${effective ? " lbl-edit-effective" : ""}">${originOptions(originOf(v))}</select>
          <span class="sr" id="lbl-edit-origin-hint">Adds the tag #kyc or #nokyc to the label</span>
          ${effective ? `<span class="effective" id="lbl-edit-effective">${effective}</span>` : ""}</div>
        <span class="count" id="lbl-edit-count">${charCount(v)} / ${MAX_LABEL}</span>
        <button type="button" class="btn-primary" data-label-act="save" ${data}>Save label</button>
        <button type="button" data-label-act="cancel">Cancel</button>
        ${own ? `<button type="button" class="btn-link" data-label-act="remove" ${data}>Remove label</button>` : ""}
        <span class="error" id="lbl-edit-error" role="alert"></span>
      </div>`;
  }
  const editing = (kind, ref) => !S.hide && S.edit && S.edit.kind === kind && S.edit.ref === ref;
  const editButton = (kind, ref, has, text) => S.hide ? "" :
    `<button type="button" class="btn-link" data-label-act="edit" data-kind="${esc(kind)}" data-ref="${esc(ref)}">${text ?? (has ? "Edit label" : "Add label")}</button>`;

  // ---------- long lists (D58): the important lines always, the rest behind one click ----------
  // One helper for every list that can grow, in two forms. Each item is ONE element's HTML
  // ("<li …>…</li>", "<tbody …>…</tbody>") whose start tag carries no id: a folded item gets an
  // id (the button's aria-controls) and `hidden`. Which folds are open is kept in S.fold, so a
  // re-render (a live update, the unit switch, Hide amounts) keeps them; amounts inside folds and
  // gaps go through amt() like any other, so they follow the unit and are masked when hidden.
  const foldItem = (html, id, hide) => String(html).replace(/^(\s*<[a-z0-9]+)/i, `$1 id="${esc(id)}"${hide ? " hidden" : ""}`);
  // Form 1 — `items` already in order of importance: the first `n`, then a "Show N more <noun>"
  // button that reveals the rest in place ("Show fewer <noun>" folds them again). Nothing folds
  // when at most one item would. → { items: HTML, more: the button's HTML, "" when none }.
  function foldMore(items, n, noun, id) {
    if (items.length <= n + 1) return { items: items.join(""), more: "" };
    const open = S.fold.has(id);
    const ids = items.slice(n).map((_, k) => `${id}-${k}`);
    const rest = ids.length;
    const label = (open ? `Show fewer ${noun}` : n ? `Show ${fmtNum(rest)} more ${noun}` : `Show the ${fmtNum(rest)} ${noun}`).trim();
    return {
      items: items.slice(0, n).join("") + items.slice(n).map((h, k) => foldItem(h, ids[k], !open)).join(""),
      more: `<button type="button" class="fold-more" id="${esc(id)}-btn" data-fold="${esc(id)}" aria-expanded="${open}" aria-controls="${esc(ids.join(" "))}">${esc(label)}</button>`,
    };
  }
  // Form 2 — a list whose ORDER is information (a transaction's inputs and outputs: "input #8"):
  // every item keeps its place; `keep[i]` marks the important ones, and each run of two or more
  // others folds where it is behind a gap row that opens in place. `gap(from, to, open)` gives
  // the gap's words (HTML) for items from..to (0-based, inclusive). Returns the list's HTML.
  // While a run is open, a second gap row after its last item closes it from below, with the same
  // words, `data-fold`, `aria-expanded` and `aria-controls` and its own id (the button's is
  // `${gid}-end-btn`); it is not in the HTML when the run is closed. Both rows close the run, and
  // `toggleFold` then focuses the top row (it sits where the run was), so a long open run needs
  // no scroll back up.
  function foldRuns(items, keep, id, gap) {
    let html = "";
    for (let i = 0; i < items.length;) {
      let j = i;
      while (j < items.length && !keep[j]) j++;
      if (j - i < 2) { html += items.slice(i, Math.max(j, i + 1)).join(""); i = Math.max(j, i + 1); continue; }
      const gid = `${id}-g${i}`;
      const open = S.fold.has(gid);
      const ids = items.slice(i, j).map((_, k) => `${gid}-${k}`);
      const controls = esc(ids.join(" "));
      const words = gap(i, j - 1, open);
      const gapRow = suffix => `<li class="fold-gap"><button type="button" class="io-gap" id="${esc(gid)}${suffix}-btn" data-fold="${esc(gid)}" aria-expanded="${open}" aria-controls="${controls}">` +
        `<span aria-hidden="true">${open ? "▾" : "▸"}</span> ${words}</button></li>`;
      html += gapRow("") +
        items.slice(i, j).map((h, k) => foldItem(h, ids[k], !open)).join("") +
        (open ? gapRow("-end") : "");
      i = j;
    }
    return html;
  }
  // A fold's button pressed: open or close it, re-render the view on screen; the focus stays on
  // the button (it is drawn again in the same place, with the same id).
  function toggleFold(id) {
    if (S.fold.has(id)) S.fold.delete(id); else S.fold.add(id);
    draw(shownView());
    $(`${id}-btn`)?.focus();
  }
  // Notes in order of importance (pure): Exposed, Caution, Note — a stable sort, so notes of one
  // level keep the server's order.
  const LEVEL_RANK = { exposed: 0, caution: 1, note: 2 };
  const levelRank = l => hasOwn(LEVEL_RANK, l) ? LEVEL_RANK[l] : 3;
  const byLevel = (xs, level = x => x?.level) =>
    xs.map((x, i) => [x, i]).sort((a, b) => levelRank(level(a[0])) - levelRank(level(b[0])) || a[1] - b[1]).map(p => p[0]);

  // ---------- dates, numbers ----------
  const fmtNum = n => group3(String(Math.trunc(Number(n) || 0)));
  const fmtDay = u => new Date(u * 1000).toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });
  const fmtDayTime = u => new Date(u * 1000).toLocaleString("en-US", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
  const fmtMonth = u => new Date(u * 1000).toLocaleDateString("en-US", { year: "numeric", month: "long" });
  // "Sep 2020" — a month and year, short: the months a wallet's spends span (D43).
  const fmtMonthShort = u => new Date(u * 1000).toLocaleDateString("en-US", { year: "numeric", month: "short" });
  const fmtShortDate = u => new Date(u * 1000).toLocaleDateString("en-US", { month: "short", day: "numeric" });
  const nowSec = () => Math.floor(Date.now() / 1000);
  // A coin's age from its block time.
  function fmtAge(sec) {
    const d = Math.floor(sec / 86400);
    if (!(sec >= 0) || d < 1) return "< 1 day";
    if (d < 60) return `${d} day${d === 1 ? "" : "s"}`;
    if (d < 730) return `${Math.floor(d / 30)} months`;
    return `${Math.floor(d / 365)} years`;
  }
  // "12 min ago" — `sec` seconds in the past (a clock running behind reads "just now").
  function fmtAgo(sec) {
    if (!(sec > 0)) return "just now";
    if (sec < 60) return `${Math.floor(sec)} s ago`;
    if (sec < 3600) return `${Math.floor(sec / 60)} min ago`;
    if (sec < 86400) return `${Math.floor(sec / 3600)} h ago`;
    return `${Math.floor(sec / 86400)} d ago`;
  }
  // "30 s" (after "in") — in steps of 10 s (and minutes past one), so the live region isn't
  // chatty. Only for a time still ahead: the caller says "now" itself once it is reached.
  function fmtIn(sec) {
    if (sec < 10) return "a few seconds";
    if (sec < 60) return `${Math.ceil(sec / 10) * 10} s`;
    return `${Math.ceil(sec / 60)} min`;
  }
  const shortAddr = a => a.length > 22 ? `${a.slice(0, 10)}…${a.slice(-6)}` : a;
  // An address in groups of four characters, for reading aloud or comparing.
  const addressGroups = a => String(a).match(/.{1,4}/g) || [];
  // The groups laid out in lines (pure): one line up to 8 groups, else two balanced lines
  // (the longer first) — so a line never ends with an orphaned fragment, and a line only
  // ever breaks between groups.
  function addressLines(a) {
    const g = addressGroups(a);
    if (g.length <= 8) return [g];
    const half = Math.ceil(g.length / 2);
    return [g.slice(0, half), g.slice(half)];
  }

  // ---------- transaction kinds ----------
  // A channel tx of your node (D48) reads as what it did to the channel, not Sent/Received.
  const CHANNEL_WORDS = { open: "Channel open", close: "Channel close", sweep: "Channel close · swept" };
  const channelWord = c => c && hasOwn(CHANNEL_WORDS, c.role) ? CHANNEL_WORDS[c.role] : null;
  // A channel's peer as plain text (pure over S): its alias when it is one of your open
  // channels' peers, else its short key. The caller escapes it.
  function lnPeerText(key) {
    const peer = ((S.ln.view && S.ln.view.channels) || []).find(c => c.remote_pubkey === key && c.peer_alias);
    return peer ? cleanLabel(peer.peer_alias) : lnShortKey(key);
  }
  // "with <peer> · capacity <amount>" (HTML; the amount masked when hidden).
  const channelText = c => `with <bdi>${esc(lnPeerText(c.peer))}</bdi> · capacity ${amt(c.capacity)}`;
  const TX_TYPES = { received: "Received", sent: "Sent", to_yourself: "To yourself",
                     between_wallets: "Between wallets" };
  const dirOf = type => type === "received" ? "in" : type === "sent" ? "out" : "self";
  // Direction icons back up the color (never color alone); hidden from screen readers.
  const ICONS = {
    in: `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M12 4 4 12M4 5.5V12h6.5"/></svg>`,
    out: `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M4 12 12 4M5.5 4H12v6.5"/></svg>`,
    self: `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M3 6h9l-2.5-2.5M13 10H4l2.5 2.5"/></svg>`,
  };
  const COINBASE_PREV = "0".repeat(64);

  // A wallet's display name: its own, else "Wallet N" by its place in the config (1-based) —
  // the same on every tab, Settings included.
  const walletLabel = (name, index) => name || `Wallet ${index + 1}`;
  function walletName(id) {
    const w = S.p?.wallets.find(w => w.id === id);
    return w ? walletLabel(w.name, w.wallet) : "removed wallet";
  }

  // ---------- small UI helpers ----------
  let toastTimer;
  function toast(msg) {
    const t = $("toast");
    t.textContent = msg;
    t.classList.add("show");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => t.classList.remove("show"), 1600);
  }
  function showError(id, msg) {
    const el = $(id);
    el.textContent = msg || "";
    el.hidden = !msg;
  }
  function copy(text, what) {
    try {
      const p = navigator.clipboard?.writeText(text);
      if (p && p.catch) p.catch(() => toast("Couldn't copy — select the text instead"));
      toast(`${what} copied`);
    } catch (_) {
      toast("Couldn't copy — select the text instead");
    }
  }
  // Locked (a 401, the stream's `locked`, Lock): forget the page key, back to the start page.
  const goHome = () => { dropQr(); forgetKey(); location.href = "/"; };

  // ---------- what a refused request says ----------
  // A wrong passphrase inside a session is a 403 — so is a request the CSRF guard refuses
  // (server/gate.rs guard_origin; the Host guard's 403 has no body). The guard's exact text
  // tells them apart: the page must never call a blocked request a wrong passphrase.
  const ORIGIN_REFUSED = "forbidden: request origin not allowed";
  const blockedText = () =>
    `This request was blocked: reload the page from http://127.0.0.1${location.port ? `:${location.port}` : ""} and try again.`;
  // 429: the one passphrase slot is taken by another request that is still running (another
  // tab, an export, a wrong guess in its one-second pause…). The server's own text ("busy — try
  // again in a moment") says less.
  const BUSY = "Busy — another passphrase check is running. Try again in a moment.";
  // A failed response as { wrong, message } (async: reads the body once). `wrongText` = what a
  // real wrong-passphrase 403 says on this form; without one, any 403 is "blocked".
  async function failure(r, wrongText) {
    let text = "";
    try { text = await r.text(); } catch (_) { /* no body */ }
    if (r.status === 403) {
      return wrongText && text && text !== ORIGIN_REFUSED
        ? { wrong: true, message: wrongText } : { wrong: false, message: blockedText() };
    }
    if (r.status === 429) return { wrong: false, message: BUSY };
    return { wrong: false, message: text || `Error (${r.status}).` };
  }

