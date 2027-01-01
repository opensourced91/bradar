  // ---------- Coins ----------
  // The coins to show (pure): filtered by wallet (and by the label search's matches, and by
  // `pv`: { map, filter, group } — the privacy filter and the linked-coins group), sorted by
  // value (largest first) or age (oldest first; pending coins, without a block, last).
  function coinRows(p, wallet, sort, matches, pv) {
    const rows = (p?.utxos || []).filter(u => (!wallet || p.wallets[u.wallet]?.id === wallet) &&
      (!matches || matches.has(`${u.txid}:${u.vout}`)) && pvKeeps(pv, `${u.txid}:${u.vout}`));
    const age = u => known(u.time) && u.confirmations !== 0 ? u.time : Infinity;
    return rows.slice().sort(sort === "age"
      ? (a, b) => age(a) - age(b) || b.value - a.value
      : (a, b) => b.value - a.value || age(a) - age(b));
  }
  // A KYC source's name in words (pure): the name, or "Source not named" for null.
  const sourceText = s => s === null ? "Source not named" : String(s);
  const sourceValue = s => `source:${s === null ? "*" : s}`;
  // A source entry of the privacy report (D67 §4), parsed from the server's
  // {source, first_time, last_time}: {source, first, last}; a missing or malformed time is no date.
  const sourceTime = t => typeof t === "number" && Number.isFinite(t) && t > 0 ? t : null;
  const parseSource = s => ({
    source: typeof s?.source === "string" ? s.source : null,
    first: sourceTime(s?.first_time),
    last: sourceTime(s?.last_time),
  });
  // Does the privacy filter keep coin `ref`? (pure) Without privacy data, a filter keeps nothing.
  function pvKeeps(pv, ref) {
    if (!pv) return true;
    if (pv.group && !pv.group.refs.has(ref)) return false;
    if (!pv.filter) return true;
    const c = pv.map?.get(ref);
    if (!c) return false;
    if (pv.filter === "caution") return c.level === "caution" || c.level === "exposed";
    if (pv.filter === "exposed") return c.level === "exposed";
    if (pv.filter === "kyc") return c.kyc_linked === true;
    if (pv.filter === "payout") return (Array.isArray(c.notes) ? c.notes : []).some(n => n?.kind === "exchange_payout");
    if (String(pv.filter).startsWith("source:")) {
      const want = pv.filter.slice(7);
      const names = Array.isArray(pv.sources) ? pv.sources : [];
      const indexes = Array.isArray(c.sources) ? c.sources : [];
      return indexes.some(i => Number.isInteger(i) && i >= 0 && i < names.length &&
        (want === "*" ? names[i] === null : names[i] === want));
    }
    return true;
  }
  // The Coins privacy filter's options: the fixed choices, then one "Linked to <source>" for
  // each source linked to a coin you hold (rebuilt from the report; a choice whose source
  // disappeared goes back to All, and a live update keeps a choice that is still there).
  const PV_BASE_OPTIONS = [
    ["", "All"],
    ["caution", "Caution or worse"],
    ["exposed", "Exposed"],
    ["kyc", "Linked to KYC"],
    ["payout", "Looks like an exchange payout"],
  ];
  function renderPvFilter() {
    const names = Array.isArray(S.privacy.sources) ? S.privacy.sources : [];
    const valid = new Set(names.map(sourceValue));
    if (String(S.coins.pvFilter).startsWith("source:") && !valid.has(S.coins.pvFilter)) S.coins.pvFilter = "";
    const options = PV_BASE_OPTIONS.map(([v, text]) => `<option value="${esc(v)}">${esc(text)}</option>`);
    for (const s of names) {
      options.push(`<option value="${esc(sourceValue(s))}">Linked to ${esc(sourceText(s))}</option>`);
    }
    const select = $("coins-pv");
    select.innerHTML = options.join("");
    select.value = S.coins.pvFilter;
  }
  // "Show coins" on the Privacy tab (D67 §4): open Coins filtered to a source through the Coins
  // privacy filter, clearing the other Coins filters that could hide its coins, and leave the
  // focus on the Coins heading as a tab change does.
  function showCoinsFor(filter) {
    S.coins.wallet = "";
    fillWalletSelect($("coins-wallet"), "");
    S.coins.q = "";
    $("coins-q").value = "";
    S.coins.gen += 1;
    S.coins.matches = null;
    S.coins.error = "";
    S.coins.group = null;
    S.coins.pvFilter = filter;
    S.dirty.add("coins");
    if (location.hash === "#coins") showTab("coins", true);
    else location.hash = "#coins";
  }
  // How a KYC source directly knows the opened coin, and how it knows the nearest coin that
  // explains a link (D67 §3). The words live here; the route sends the enums.
  const KNOWS_DIRECT = {
    paid_you: "paid you this coin",
    deposit: "you paid it with this coin",
    deposit_change: "this coin is the change of a deposit you paid it",
    wallet_default: "your wallet's default",
  };
  const KNOWS_NEAREST = {
    paid_you: "a coin it paid you",
    deposit: "a coin you paid it",
    deposit_change: "the change of a deposit you paid it",
    wallet_default: "a coin from your wallet's default",
  };
  // The "Linked to:" row of an opened coin (pure over S): each source with its reason, the
  // path reusing privacy-tab.js::linkStepsHTML so it reads the same in both tabs; the source
  // list folds with the shared helper. Names are user text and escaped everywhere.
  function coinSourcesHTML(u, c) {
    const ref = `${u.txid}:${u.vout}`;
    const indexes = Array.isArray(c?.sources) ? c.sources : [];
    if (!indexes.length) return "";
    const names = Array.isArray(S.privacy.sources) ? S.privacy.sources : [];
    const R = S.coins.reasons;
    const loaded = R?.ref === ref && R.data;
    const items = [];
    if (loaded && Array.isArray(R.data.sources)) {
      R.data.sources.forEach(e => {
        const how = hasOwn(KNOWS_DIRECT, e?.how) ? e.how : "";
        if (!how) return;
        const source = `<b>${esc(sourceText(typeof e.source === "string" ? e.source : null))}</b>`;
        const lid = `csrc-${ref.replace(":", "-")}-${idSafe(typeof e?.source === "string" ? `N${e.source}` : "none")}`;
        const reason = e.nearest === ref
          ? KNOWS_DIRECT[how]
          : `${linkStepsHTML(e.links, lid, S.privacy.links.has(lid))} with ${KNOWS_NEAREST[how]}`;
        items.push(`<li>${source} — ${reason}</li>`);
      });
    }
    if (items.length) {
      const fold = foldMore(items, 3, "sources", `csrc-${ref.replace(":", "-")}`);
      return `<ul class="pv-list cd-sources">${fold.items}</ul>${fold.more}`;
    }
    const fallback = indexes
      .filter(i => Number.isInteger(i) && i >= 0 && i < names.length)
      .map(i => `<li><b>${esc(sourceText(names[i]))}</b></li>`).join("");
    const msg = R?.ref === ref && R.error
      ? ` <span class="muted small">Couldn't work out why: ${esc(R.error)}</span>`
      : loaded ? "" : ` <span class="muted small">Working out why…</span>`;
    return `<ul class="pv-list cd-sources">${fallback}</ul>${msg}`;
  }
  function coinStatus(u) {
    if (u.spending) return `<span class="tag pend" title="A pending transaction is spending this coin">Spending</span>`;
    if (u.confirmations === 0) return `<span class="tag pend" title="Not confirmed yet: still in the mempool">Pending</span>`;
    return `<span class="tag">Confirmed</span>${u.change ? `<span class="tag">Change</span>` : ""}`;
  }
  // A pending coin has no age yet (no block); its Status already says pending.
  const NO_AGE = `<span aria-hidden="true">—</span><span class="sr">no age yet</span>`;
  const ORIGIN_NAMES = { kyc: "KYC", non_kyc: "non-KYC", unknown: "Unknown" };
  const cdId = ref => `cd-${ref.replace(":", "-")}`;
  const pvcId = ref => `pvc-${ref.replace(":", "-")}`;
  // D66: whether a coin's public key is visible on the blockchain — a fact about the coin,
  // apart from its privacy notes and level. The server sends the reason; the words are here.
  const KEY_VISIBLE = {
    taproot: {
      mark: "Key visible",
      line: "visible on the blockchain — a Taproot output carries its output key itself",
      why: "A Taproot output holds its tweaked public key directly, not only a hash of it, so a public key is on the blockchain from the start. A public key on the chain is what an attack on elliptic-curve keys (such as Shor's algorithm on a quantum computer) would need; a key that is only hashed is not exposed that way.",
    },
    spent_from: {
      mark: "Key visible",
      line: "visible on the blockchain — a spend from this address has already shown it",
      why: "A spend from this address is in your history: a single-key spend reveals the public key, and a script spend reveals the script. It is on the blockchain for anyone to read. A public key on the chain is what an attack on elliptic-curve keys (such as Shor's algorithm on a quantum computer) would need; a key that is only hashed is not exposed that way.",
    },
    revealed_by_next_spend: {
      mark: "Key not yet visible",
      line: "not visible yet — 2 or more of your unspent coins are at this address; the first spend from it shows the key for the coins left there, unless they are spent together",
      why: "Only a hash of the key is on the blockchain so far. The first spend from this address will reveal the public key (or script) for the coins left there, unless they are spent together in that spend.",
    },
  };
  const keyReason = c => {
    const k = c?.key_visible;
    return typeof k === "string" && hasOwn(KEY_VISIBLE, k) ? k : "";
  };
  // The neutral key-visibility marker on a coin's row (pure): "" when there is nothing to show.
  function keyMark(c) {
    const k = keyReason(c);
    return k ? ` <span class="key-mark" data-key-visible="${esc(k)}">${esc(KEY_VISIBLE[k].mark)}</span>` : "";
  }
  // The Privacy cell (pure): the chip of the coin's most serious note, or "No notes" (muted),
  // and the neutral key-visibility marker; empty while the coins' privacy isn't known.
  function pvCell(c) {
    if (!c) return "";
    const level = hasOwn(LEVEL_NAMES, c.level) ? `<span class="pv-badge pv-${c.level}">${LEVEL_NAMES[c.level]}</span>`
      : `<span class="nolvl">No notes</span>`;
    return `${level}${keyMark(c)}`;
  }
  // The coins of coin `ref`'s group, itself included; [] when it is in none.
  const groupCoins = ref => S.privacy.groups[S.privacy.groupOf.get(ref)]?.coins ?? [];
  // The letter of coin `ref`'s group ("B"), or "" when it is linked to no other coin.
  function groupLetter(ref) {
    const g = S.privacy.groups[S.privacy.groupOf.get(ref)];
    return typeof g?.letter === "string" ? g.letter : "";
  }
  // A coin's privacy notes (pure): the notes with their Why? · What you can do, its origin, and
  // "Group B · linked with N other coins" — on Coins a button that shows just that group; on
  // Privacy (`inPrivacy`) the coin is already shown in its group, so a link to its transaction.
  // "Set origin: KYC" (pure): a suggestion, offered only while the coin's origin is unknown (no
  // tag, no wallet default) and labels can be edited (not while hidden). It opens the label
  // editor of the coin's transaction with Origin preset to KYC; nothing is saved by itself.
  function setOriginButton(txid, c) {
    if (S.hide || !TXID.test(String(txid)) || c?.origin !== "unknown") return "";
    return `<button type="button" class="btn-sm" data-set-origin="${esc(txid)}">Set origin: KYC</button>` +
      ` <span class="muted small">Opens its transaction's label, ready to save.</span>`;
  }
  // A coin's notes as a list (pure): the 3 most serious, the others behind "Show N more notes";
  // `id` names the fold. "" when it has none.
  function coinNotesList(u, c, id) {
    const d = { inputs: [], outputs: [{ vout: u.vout, value: u.value }], origin: c.origin };
    const sorted = byLevel(Array.isArray(c.notes) ? c.notes : []);
    const keys = uniqueKeys(sorted, n => idSafe(`${id}-${findingIdentity(n)}`));
    const notes = sorted.map((n, i) => findingHTML({ ...n, outputs: [u.vout], inputs: [] }, d, false, "", keys[i])).filter(Boolean);
    const fold = foldMore(notes, 3, "notes", id);
    return notes.length ? `<ul class="pv-list">${fold.items}</ul>${fold.more}` : "";
  }
  // A coin's origin in words (pure): "KYC (wallet default)", "Unknown".
  function originText(c) {
    const known = hasOwn(ORIGIN_NAMES, c?.origin);
    return `<b>${known ? ORIGIN_NAMES[c.origin] : "Unknown"}</b>${known && c.origin_default === true ? " (wallet default)" : ""}`;
  }
  const PV_NOTE = "What someone reading the blockchain could learn about this coin — worked out on this device. Advice is for your signing wallet. Set the origin in the coin's label (Origin: KYC or non-KYC), or for a whole wallet in Settings → Wallets.";
  // A coin's notes on the Privacy tab (pure), under its row: the notes, its origin, a link to
  // its transaction and its history (the coin is already shown in its group).
  function coinNotesHTML(u, c) {
    const ref = `${u.txid}:${u.vout}`;
    const safe = ref.replace(":", "-");
    const valid = coinRef(ref);
    const history = valid ? ` <a class="link" id="pvn-hist-${esc(safe)}" href="${esc(historyHref("privacy", valid))}">Show history</a>` : "";
    return `<div class="coin-pv" id="${esc(pvcId(ref))}">${coinNotesList(u, c, `pvn-${safe}`) || `<p class="msg">No privacy notes for this coin.</p>`}
        <p class="coin-pv-meta"><span>Origin: ${originText(c)}</span> <a class="link" id="pvn-view-${esc(safe)}" href="#activity?tx=${esc(u.txid)}">View transaction</a>${history}</p>
        <p class="note">${PV_NOTE}</p>
      </div>`;
  }
  // A coin opened on Coins (pure over S): its address (whole), path, origin (with Set origin:
  // KYC where it is offered), when it was received; its group; its notes (top 3 + more) or
  // "No notes"; then Add label (a button: it does something) · View transaction · Show history
  // (links: they go somewhere). `c` = its privacy data, undefined while not known.
  function coinDetailHTML(u, c) {
    const ref = `${u.txid}:${u.vout}`;
    const tip = S.live.view?.phase === "live" ? S.live.view.tip : null;
    const received = u.confirmations === 0 || !known(u.time) ? "Not confirmed yet"
      : `${esc(fmtDay(u.time))}${known(tip) && u.confirmations > 0 ? ` · block ${esc(fmtNum(tip - u.confirmations + 1))}` : ""}`;
    const payout = c && (Array.isArray(c.notes) ? c.notes : []).some(n => n?.kind === "exchange_payout");
    const setOrigin = payout ? setOriginButton(u.txid, c) : "";
    const facts = [
      ["Address", `<code class="cd-addr">${esc(u.address)}</code>`],
      ["Path", `<code>${esc(`${u.chain}/${u.index}`)}</code> · ${u.chain === 1 ? "change" : "receive"}`],
      ["Origin", c ? `${originText(c)}${setOrigin ? ` ${setOrigin}` : ""}` : `<span class="muted">not known yet</span>`],
      ["Received", received],
    ];
    let linkLine = "";
    if (c) {
      const linked = Math.max(0, groupCoins(ref).length - 1);
      const letter = groupLetter(ref);
      linkLine = linked
        ? `<button type="button" class="btn-link" data-pv-group="${esc(ref)}">${esc(`${letter ? `Group ${letter} · linked` : "Linked"} with ${fmtNum(linked)} other coin${linked === 1 ? "" : "s"}`)}</button>`
        : `<span>Not linked with your other coins</span>`;
      facts.push(["Linked", linkLine]);
      const sources = coinSourcesHTML(u, c);
      if (sources) facts.push(["Linked to:", sources]);
    }
    const notes = !c ? `<p class="msg">${S.privacy.error ? "Privacy notes aren't available right now." : "Working out this coin's privacy…"}</p>`
      : coinNotesList(u, c, `cn-${ref.replace(":", "-")}`) || `<p class="nolvl">No notes</p>`;
    const k = keyReason(c);
    const key = k ? `<div class="cd-key">
          <p class="key-line"><b>Public key:</b> ${esc(KEY_VISIBLE[k].line)}.</p>
          ${detailsHTML(`key-why-${ref.replace(":", "-")}`, "pv-why key-why", "Why?", `<p>${esc(KEY_VISIBLE[k].why)}</p>`)}
        </div>` : "";
    const valid = coinRef(ref);
    const safe = ref.replace(":", "-");
    const own = !!u.label && u.label.from === "coin";
    const acts = [S.hide ? "" : `<button type="button" class="btn-sm" id="${esc(labelBtnId("coins", ref))}" data-label-act="edit" data-kind="output" data-scope="coins" data-ref="${esc(ref)}">${own ? "Edit label" : "Add label"}</button>`,
      `<a class="link" id="cd-view-${esc(safe)}" href="#activity?tx=${esc(u.txid)}">View transaction</a>`,
      valid ? `<a class="link" id="cd-hist-${esc(safe)}" href="${esc(historyHref("coins", valid))}">Show history</a>` : ""].filter(Boolean).join("");
    return `<div class="cdetail">
        <dl class="cd-facts">${facts.map(([k, v]) => `<dt>${k}</dt><dd>${v}</dd>`).join("")}</dl>
        <div class="cd-notes">${notes}${key}${c ? `<p class="note">${PV_NOTE}</p>` : ""}</div>
        <div class="cd-acts">${acts}</div>
      </div>`;
  }
  // The Coins wallet filter from a link (#coins?wallet=<id>, an Overview card): a wallet you
  // don't have shows every coin, never an error. Before the portfolio arrives the id is kept,
  // and checked when it does (renderWalletFilters).
  function setCoinsWallet(id) {
    const have = !S.p || S.p.wallets.some(w => w.id === id);
    S.coins.wallet = have ? id : "";
    fillWalletSelect($("coins-wallet"), S.coins.wallet);
    S.dirty.add("coins");
  }
  // The address bar follows the wallet filter (without a new history entry), so a reload or a
  // bookmark keeps it.
  function syncCoinsHash() {
    if (S.tab !== "coins" || S.hist.shown || !window.history?.replaceState) return;
    window.history.replaceState(null, "", S.coins.wallet ? coinsHref(S.coins.wallet) : "#coins");
  }
  function renderCoins() {
    const box = $("coins-table");
    renderCoinGroup();
    renderPvFilter();
    if (!S.p) { box.innerHTML = `<p class="msg">Loading…</p>`; return; }
    showError("coins-error", S.coins.q ? S.coins.error : "");
    showError("coins-pv-error", S.privacy.error && `Couldn't work out the coins' privacy: ${S.privacy.error}`);
    if (S.coins.q && S.coins.error) { box.innerHTML = ""; return; }
    const pv = { map: S.privacy.coins, filter: S.coins.pvFilter, group: S.coins.group, sources: S.privacy.sources };
    const rows = coinRows(S.p, S.coins.wallet, S.coins.sort, S.coins.q ? S.coins.matches : null, pv);
    if (!rows.length) {
      box.innerHTML = S.coins.q
        ? `<p class="msg">No coins match “${esc(S.coins.q)}”.</p>`
        : S.coins.pvFilter || S.coins.group
          ? `<p class="msg">${S.privacy.coins ? "No coins match this privacy filter." : "Privacy notes aren't available right now."}</p>`
          : `<p class="msg">No coins${S.coins.wallet ? " in this wallet" : ""} yet.</p>`;
      return;
    }
    const now = nowSec();
    // The first 25 coins in the chosen order; the rest behind "Show N more coins" (all of them
    // are already here: nothing more is fetched). Each coin is its own <tbody>, so a coin and its
    // open notes fold together.
    const fold = foldMore(rows.map(u => coinBodyHTML(u, now)), COINS_SHOWN, "coins", "coins-more");
    box.innerHTML = `
      <table>
        <caption class="sr">Your coins (unspent outputs)</caption>
        <thead><tr>
          <th scope="col" class="n">Amount (${unitLabel()})</th><th scope="col">Label</th><th scope="col">Wallet</th>
          <th scope="col">Age</th><th scope="col">Status</th><th scope="col">Privacy</th><th scope="col"><span class="sr">Open</span></th>
        </tr></thead>
        ${fold.items}
      </table>${fold.more}`;
  }
  const COINS_SHOWN = 25;
  // One coin (pure over S): its row — or its label editor — and, opened, its detail, in one
  // <tbody>. The whole row opens it (wire.js); its last cell is the real button for the
  // keyboard (Enter, Space), with aria-expanded.
  const CHEVRON = `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M6 3.5 10.5 8 6 12.5"/></svg>`;
  // What tells one coin's Open button from the next (pure): its outpoint and, unless amounts
  // are hidden, its amount.
  const coinName = u => `${S.hide ? "" : `${amtText(u.value)} ${unitLabel()}, `}${u.txid.slice(0, 8)}…:${u.vout}`;
  function coinBodyHTML(u, now) {
    const ref = `${u.txid}:${u.vout}`;
    if (editing("output", ref, "coins")) {
      return `<tbody>
          <tr class="editing">
            <td class="n">${amt(u.value, { unit: false })}</td>
            <td class="lbl" colspan="6">${editorHTML("output", ref, u.label && u.label.from === "coin" ? u.label.text : "", "coin", "coins")}</td>
          </tr></tbody>`;
    }
    const c = S.privacy.coins?.get(ref);
    const open = S.coins.open === ref;
    return `<tbody>
          <tr data-coin="${esc(ref)}" class="coin-row${open ? " open" : ""}">
            <td class="n">${amt(u.value, { unit: false })}</td>
            <td class="lbl">${coinLabelHTML(u.label)}</td>
            <td>${esc(walletLabel(S.p.wallets[u.wallet]?.name, u.wallet))}</td>
            <td class="age">${u.confirmations === 0 || !known(u.time) ? NO_AGE : esc(fmtAge(now - u.time))}</td>
            <td>${coinStatus(u)}</td>
            <td class="pv-cell">${pvCell(c)}</td>
            <td class="chev"><button type="button" class="coin-open" id="co-${esc(ref.replace(":", "-"))}" data-coin-open="${esc(ref)}" aria-expanded="${open}" aria-controls="${esc(cdId(ref))}">${CHEVRON}<span class="sr">${open ? "Close" : "Open"} this coin, ${esc(coinName(u))}</span></button></td>
          </tr>${open ? `
          <tr class="coin-detail" id="${esc(cdId(ref))}"><td colspan="7">${coinDetailHTML(u, c)}</td></tr>` : ""}</tbody>`;
  }
  // The active linked-coins filter, above the table.
  function renderCoinGroup() {
    const g = S.coins.group;
    $("coins-group").hidden = !g;
    $("coins-group-text").textContent = g
      ? `Showing a coin and the ${coinCount(g.refs.size - 1)} linked with it` : "";
  }
  // Open or close a coin (one at a time); the focus stays on its button.
  function toggleCoin(ref) {
    if (!(S.p?.utxos || []).some(u => `${u.txid}:${u.vout}` === ref)) return;
    S.coins.open = S.coins.open === ref ? null : ref;
    if (S.coins.open) loadCoinReasons(S.coins.open);
    else {
      const R = S.coins.reasons;
      R.gen += 1; R.ref = null; R.data = null; R.error = "";
    }
    renderCoins();
    $(`co-${ref.replace(":", "-")}`)?.focus();
  }
  // The reasons of the opened coin's linked sources (/api/privacy/sources), asked only when a
  // coin is opened (and again if a live update reloads the privacy report).
  async function loadCoinReasons(ref) {
    const R = S.coins.reasons;
    const gen = ++R.gen;
    R.ref = ref; R.data = null; R.error = "";
    try {
      const r = await api(`/api/privacy/sources?coin=${encodeURIComponent(ref)}`);
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const j = await r.json();
      if (gen !== R.gen || S.coins.open !== ref) return;
      R.data = j && typeof j === "object" && Array.isArray(j.sources) ? j : { sources: [] };
    } catch (e) {
      if (gen !== R.gen || S.coins.open !== ref) return;
      R.error = e.message;
    }
    if (S.tab === "coins") draw("coins");
  }
  // Open or close the full list of transactions of one source's path on an opened coin.
  function toggleCoinLinkList(id) {
    const L = S.privacy.links;
    if (L.has(id)) L.delete(id); else L.add(id);
    renderCoins();
    $(`${id}-btn`)?.focus();
  }
  // "Linked with N other coins": show that group only (an active filter, cleared by its button).
  function showCoinGroup(ref) {
    const c = S.privacy.coins?.get(ref);
    if (!c) return;
    S.coins.group = { ref, refs: new Set([ref, ...groupCoins(ref)]) };
    renderCoins();
    $("coins-group-clear").focus();
  }
  function clearCoinGroup() {
    S.coins.group = null;
    renderCoins();
    $("coins-pv").focus();
  }
  // Your coins' privacy, fetched by Coins and Privacy only (the portfolio never waits for it):
  // one request for the coins' notes, the groups and the advice.
  async function loadPrivacy() {
    const P = S.privacy;
    const gen = ++P.gen;
    S.stale.pv = false;
    try {
      const r = await api("/api/privacy");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const j = await r.json();
      if (gen !== P.gen) return;
      const list = a => Array.isArray(a) ? a : [];
      const held = list(j.sources).map(parseSource);
      P.sources = held.map(s => s.source);
      P.sourceInfo = held;
      P.spentSources = list(j.spent_sources).map(parseSource);
      P.coins = new Map(list(j.coins).map(c => [`${c.txid}:${c.vout}`, c]));
      P.groups = list(j.groups).filter(g => g && Array.isArray(g.coins));
      P.advice = list(j.advice).filter(a => a && typeof a === "object");
      P.wallets = list(j.wallets).filter(w => w && typeof w.wallet === "string");
      P.closeInTimeTruncated = j.close_in_time_truncated === true;
      P.lightning = j.lightning && typeof j.lightning === "object" ? j.lightning : null;
      const ns = j.next_spend;
      P.nextSpend = ns && typeof ns === "object" ? { checking: ns.checking === true, unchecked: Math.max(0, Number(ns.unchecked) || 0) } : null;
      P.groupOf = new Map(P.groups.flatMap((g, i) => g.coins.map(ref => [ref, i])));
      P.error = "";
    } catch (e) {
      if (gen !== P.gen) return;
      P.error = e.message;
    }
    refresh("coins", "privacy", "history");
    if (!S.privacy.error && S.tab === "coins" && !S.hist.shown && S.coins.open) loadCoinReasons(S.coins.open);
  }
  // A coin's label cell (pure): own label, or inherited (muted, "from address/transaction").
  function coinLabelHTML(lab) {
    if (!lab) return `<span class="muted"><span aria-hidden="true">—</span><span class="sr">no label</span></span>`;
    const inherited = lab.from !== "coin";
    return labelHTML(lab.text, "lbl-text", inherited) +
      (inherited && !S.hide ? `<span class="src">from ${lab.from === "address" ? "address" : "transaction"}</span>` : "");
  }
  // The Coins search, server-side: the matching coins, then a re-render.
  async function searchCoins() {
    const q = S.coins.q;
    const gen = ++S.coins.gen;
    S.coins.error = "";
    if (!q) { S.coins.matches = null; draw("coins"); return; }
    try {
      const r = await api(`/api/labels/coins?q=${encodeURIComponent(q)}`);
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const m = await r.json();
      if (gen !== S.coins.gen) return;
      S.coins.matches = new Set(m.matches || []);
    } catch (e) {
      if (gen !== S.coins.gen) return;
      // Like the other tabs: say the search failed — never "No coins match".
      S.coins.matches = null;
      S.coins.error = `Couldn't search your coins: ${e.message}`;
    }
    draw("coins");
  }

