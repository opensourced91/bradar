  // ---------- Privacy: summary, what you can do, who knows what, the groups an observer could link ----------
  // The server sends data only (levels, groups with their letters and the links between their
  // coins, advice kinds); every sentence is written here. Amounts and labels follow Hide
  // amounts; addresses and origins stay visible, so a coin can still be told apart.
  const LEVELS = ["exposed", "caution", "note"];
  const ORIGIN_MARK = { kyc: "K", non_kyc: "N", unknown: "?" };
  const originKey = o => hasOwn(ORIGIN_MARK, o) ? o : "unknown";
  const levelKey = l => hasOwn(LEVEL_NAMES, l) ? l : "none";
  const shortTx = t => `${String(t).slice(0, 4)}…${String(t).slice(-4)}`;
  const plural2 = (n, one, many) => n === 1 ? one : many;
  const orList = xs => xs.length < 2 ? (xs[0] ?? "") : `${xs.slice(0, -1).join(", ")} or ${xs[xs.length - 1]}`;
  const badgeHTML = l => `<span class="pv-badge pv-${l}">${LEVEL_NAMES[l]}</span>`;

  // Every coin the report lists, joined with the portfolio's row for it (amount, label,
  // address). A coin the portfolio doesn't list (yet) still shows, without an amount. (pure)
  function privacyCoins(P, p) {
    const rows = new Map((p?.utxos || []).map(u => [`${u.txid}:${u.vout}`, u]));
    const out = new Map();
    for (const [ref, c] of P.coins || []) {
      const [txid, vout] = ref.split(":");
      out.set(ref, { ref, c, u: rows.get(ref) || { txid, vout: Number(vout), value: null, address: "", label: null } });
    }
    return out;
  }
  // The origin dot: a fill per origin and its letter (never colour alone) — the origin only; a
  // coin's level is the chip on the same row.
  function originDot(x, cls = "cdot") {
    const o = originKey(x.c.origin);
    return `<svg class="${cls}" viewBox="0 0 26 26" aria-hidden="true" focusable="false">` +
      `<circle cx="13" cy="13" r="9" class="o-${o}"/>` +
      `<text x="13" y="13" class="mark mark-${o}">${ORIGIN_MARK[o]}</text></svg>`;
  }
  // A coin's label for the Privacy tab: its own or inherited, masked when hidden.
  function pvLabel(x) {
    const lab = x.u.label;
    if (!lab || !lab.text) return S.hide ? masked("clabel-text") : `<span class="muted">No label</span>`;
    return labelHTML(lab.text, "clabel-text", lab.from !== "coin");
  }
  const coinAmt = (x, opts) => known(x.u.value) ? amt(x.u.value, opts)
    : `<span class="muted">amount unknown</span>`;

  // The summary's first two sentences (pure): counts per level, groups and loose coins. With no
  // named group it says what this app found; a close-in-time pair points below.
  function summaryText(counts, named, loose, close = false) {
    const n = counts.total;
    const e = counts.exposed, c = counts.caution, t = counts.note, z = counts.none;
    const groups = named
      ? `Your coins form <b>${fmtNum(named)} ${plural2(named, "group", "groups")} an observer could link</b>.`
      : `This app found no link on the blockchain between any two of your coins.${close ? " Some were spent close in time, though: see below." : ""}`;
    const looseText = named && loose
      ? ` ${fmtNum(loose)} ${plural2(loose, "coin isn't", "coins aren't")} linked to any other.` : "";
    if (!e && !c && !t) {
      return { levels: `None of your ${coinCount(n)} ${plural2(n, "has", "have")} a privacy note.`, groups: `${groups}${looseText}` };
    }
    let first = e
      ? `<b>${fmtNum(e)} of your ${coinCount(n)} ${plural2(e, "is", "are")} Exposed</b>`
      : `None of your ${coinCount(n)} is Exposed`;
    if (c) first += `${e ? " and" : ", but"} ${fmtNum(c)} ${plural2(c, "needs", "need")} caution`;
    first += ".";
    const rest = [];
    if (t) rest.push(`${fmtNum(t)} ${plural2(t, "has", "have")} a note`);
    if (z) rest.push(`${e || c || t ? "the other " : ""}${fmtNum(z)} ${plural2(z, "has", "have")} none`);
    let second = rest.join("; ");
    if (second) second = `${second[0].toUpperCase()}${second.slice(1)}.`;
    return { levels: `${first}${second ? ` ${second}` : ""}`, groups: `${groups}${looseText}` };
  }
  // A share of a total (pure): one that rounds to 0 but isn't nothing says <1%, never "0%";
  // a zero balance gives 0%, never a division by zero.
  function shareText(part, total) {
    if (!(total > 0)) return "0%";
    const pct = Math.round((part / total) * 100);
    return part > 0 && pct === 0 ? "<1%" : `${pct}%`;
  }
  // Your balance (or, amounts hidden, your coins) by level: a thin stacked SVG bar and its key.
  function levelBarHTML(list) {
    const byValue = !S.hide && list.some(x => known(x.u.value) && x.u.value > 0);
    const weight = x => byValue ? (known(x.u.value) ? Math.max(0, Number(x.u.value)) : 0) : 1;
    const segs = [...LEVELS, "none"].map(k => {
      const cs = list.filter(x => levelKey(x.c.level) === k);
      return { k, name: k === "none" ? "No notes" : LEVEL_NAMES[k], n: cs.length, w: cs.reduce((a, x) => a + weight(x), 0) };
    });
    const total = segs.reduce((a, s) => a + s.w, 0);
    const say = s => byValue ? shareText(s.w, total) : coinCount(s.n);
    let x = 0;
    const rects = segs.filter(s => s.w > 0).map(s => {
      const w = (s.w / total) * 100;
      const r = `<rect x="${x.toFixed(2)}" width="${Math.max(0, w - 0.4).toFixed(2)}" height="8" class="lv lv-${s.k}"/>`;
      x += w;
      return r;
    }).join("");
    const head = byValue ? "Your balance by level"
      : `Your coins by level <span class="muted">(counted, not weighed${S.hide ? " — amounts are hidden" : ""})</span>`;
    const label = `${byValue ? "Balance" : "Coins"} by privacy level: ${segs.map(s => `${s.name} ${say(s)}`).join(", ")}`;
    return `<div class="lvwrap"><div class="lvhead">${head}</div>
      <svg class="lvbar" viewBox="0 0 100 8" preserveAspectRatio="none" role="img" aria-label="${esc(label)}">${rects}</svg>
      <ul class="lvkeys">${segs.map(s => `<li><span class="lvkey lv-${s.k}" aria-hidden="true"></span>${s.name} <b>${esc(say(s))}</b></li>`).join("")}</ul></div>`;
  }
  // The Exposed line of a group (or loose coin) tied to both origins (pure): which side is only
  // in coins already spent, since the card shows only the coins you hold. Named source `sources`
  // name the KYC side when known; without them the sentence reads as before.
  function mixSentence(g, who, sources = [], id = "mix") {
    const known = sourceListHTML(sources, id) || "a KYC source";
    const k = g.kyc_spent_only === true, n = g.non_kyc_spent_only === true;
    if (k && n) return `${who} is linked to coins known to ${known} and to non-KYC coins, all already spent.`;
    // One side held, the other spent: a loose coin is itself the held side.
    if (k) return g.letter ? `${who} links non-KYC coins to a coin known to ${known} and already spent.`
      : `${who}, marked non-KYC, is linked to a coin known to ${known} and already spent.`;
    if (n) return g.letter ? `${who} links coins known to ${known} to a non-KYC coin and already spent.`
      : `${who}, known to ${known}, is linked to a non-KYC coin and already spent.`;
    return g.letter ? `${who} links coins known to ${known} with coins marked non-KYC.`
      : `${who} is linked to coins known to ${known} and to coins marked non-KYC.`;
  }
  // A group card's line when a side it carries comes only from coins already spent (pure): the
  // card lists only the coins you hold, so it says where the KYC link comes from. Always for
  // KYC; for non-KYC only when the card is tagged KYC + non-KYC.
  function spentOriginText(g, sources = [], id = "spent") {
    const known = sourceListHTML(sources, id) || "a KYC source";
    const k = g.kyc === true && g.kyc_spent_only === true;
    const n = g.kyc === true && g.non_kyc === true && g.non_kyc_spent_only === true;
    if (k && n) return `Linked to coins known to ${known} and to non-KYC coins, all already spent.`;
    if (k) return `Linked to a coin known to ${known} and already spent.`;
    if (n) return "Linked to a coin marked non-KYC and already spent.";
    return "";
  }
  // The named KYC sources linked to group `g` (pure over the report's `sources` and the coins'
  // source indexes): sorted, no duplicates. Empty when S.privacy isn't loaded or nothing is named.
  function groupSourceNames(g, all) {
    const names = Array.isArray(S.privacy?.sources) ? S.privacy.sources : [];
    const out = [];
    for (const r of Array.isArray(g?.coins) ? g.coins : []) {
      for (const i of Array.isArray(all?.get(r)?.c?.sources) ? all.get(r).c.sources : []) {
        if (Number.isInteger(i) && i >= 0 && i < names.length && typeof names[i] === "string" && !out.includes(names[i])) out.push(names[i]);
      }
    }
    return out.sort();
  }
  // `groups`: every group, at the server's indexes; `advice`: the report's advice. A group tying
  // KYC and non-KYC coins is said in the advice that names it (`mixedIn`); only one that no
  // advice names keeps its Exposed line here, so the finding is said once and never lost.
  function privacySummaryHTML(list, groups, all, advice = []) {
    const counts = { total: list.length, exposed: 0, caution: 0, note: 0, none: 0 };
    for (const x of list) counts[levelKey(x.c.level)] += 1;
    const held = groups.filter(g => g.coins.length);
    const named = held.filter(g => g.letter).length;
    const loose = held.filter(g => !g.letter).length;
    const close = advice.some(a => a?.kind === "close_in_time" && hasOwn(LEVEL_NAMES, a.level) &&
      Array.isArray(a.pairs) && a.pairs.length > 0);
    const t = summaryText(counts, named, loose, close);
    const visible = list.filter(x => {
      const k = keyReason(x.c);
      return k === "taproot" || k === "spent_from";
    });
    const keyLine = visible.length
      ? `<p class="lead" id="pv-key">${coinCount(visible.length)} (${amt(sumValue(visible))}) ${plural2(visible.length, "has its", "have their")} public key visible on the blockchain.</p>`
      : "";
    const said = new Set(advice.flatMap(a => mixedIn(a)));
    const mixes = groups.map((g, i) => ({ g, i }))
      .filter(({ g, i }) => g.coins.length && g.kyc === true && g.non_kyc === true && !said.has(i))
      .map(({ g, i }) => {
        const x = all.get(g.coins[0]);
        const who = g.letter ? `Group ${esc(g.letter)}` : `The coin at <code>${esc(shortAddr(x?.u.address || ""))}</code>`;
        const names = groupSourceNames(g, all);
        const named = names.length > 0;
        return `<p class="alert-line">${badgeHTML("exposed")}<span><b>${mixSentence(g, who, names, `sum-mix-${i}`)}</b> An observer who knows ${named ? "those coins are yours" : "a KYC coin is yours"} can tie the others to you as well.</span></p>`;
      }).join("");
    return `<section class="card pv-summary" aria-labelledby="h-pv-sum">
      <h2 id="h-pv-sum">Summary</h2>
      <p class="lead">${t.levels}</p>
      <p class="lead">${t.groups}</p>${keyLine}${mixes}${levelBarHTML(list)}${nextSpendLineHTML(S.privacy.nextSpend)}</section>`;
  }
  // The quiet line on the next-spend checks (pure): how many payments aren't checked yet, or
  // that checking is off. Nothing while every payment is checked.
  function nextSpendLineHTML(ns) {
    if (!ns) return "";
    if (!ns.checking) return `<p class="hint" id="pv-next">Checking how your payments were spent next is off (Settings → Privacy).</p>`;
    const n = ns.unchecked;
    return n > 0 ? `<p class="hint" id="pv-next">${esc(fmtNum(n))} of your payments ${n === 1 ? "hasn't" : "haven't"} been checked yet for how ${n === 1 ? "it was" : "they were"} spent next.</p>` : "";
  }
  // Why two listed coins are linked (pure). The server sends every step of the way; the page
  // makes it short: the same step twice is dropped, steps in one transaction become one, and a
  // run of steps of one kind becomes one phrase ("coinjoin change through 4 coinjoins"). More
  // than three phrases: the first, "via N more transactions", the last. Whenever a transaction
  // isn't named on the line, a button opens the full list — every transaction a link to its
  // Activity detail.
  const LINK_NOUN = { spent_together: "spent together", change: "change of a payment", single_output: "spent into one coin",
    toxic_change: "coinjoin change" };
  const LINK_TX = { spent_together: "spent together in tx", change: "change of tx", single_output: "spent into one coin in tx",
    toxic_change: "coinjoin change of tx" };
  const LINK_RUN = { spent_together: n => `spent together in ${n} transactions`, change: n => `change of ${n} payments`,
    single_output: n => `spent into one coin in ${n} transactions`, toxic_change: n => `coinjoin change through ${n} coinjoins` };
  // Several kinds in one transaction, in a fixed order whatever the order of the steps.
  function mergedNoun(kinds) {
    const has = k => kinds.includes(k);
    if (kinds.length === 1) return LINK_NOUN[kinds[0]];
    if (kinds.length === 2 && has("spent_together")) {
      if (has("change")) return "spent together with its change";
      if (has("toxic_change")) return "spent together with its coinjoin change";
      if (has("single_output")) return "spent together into one coin";
    }
    return Object.keys(LINK_NOUN).filter(has).map(k => LINK_NOUN[k]).join(" and ");
  }
  const txLinkHTML = t => `<a href="#activity?tx=${t}" class="txlink" title="${t}">${shortTx(t)}</a>`;
  // The plan of one line (pure): `phrases` (one per run: its words, its transactions) and `txs`
  // (one per transaction, in order) — or `same` for coins at one address.
  function linkPlan(steps) {
    const seen = new Set();
    const txs = [];
    let same = false;
    for (const st of Array.isArray(steps) ? steps : []) {
      if (st?.kind === "same_address") { same = true; continue; }
      if (!hasOwn(LINK_NOUN, st?.kind) || !TXID.test(st.txid)) continue;
      const key = `${st.kind}:${st.txid}`;
      if (seen.has(key)) continue; // the same step twice
      seen.add(key);
      const last = txs[txs.length - 1];
      if (last && last.txid === st.txid) last.kinds.push(st.kind); // one transaction, one step
      else txs.push({ txid: st.txid, kinds: [st.kind] });
    }
    for (const t of txs) t.kinds = Object.keys(LINK_NOUN).filter(k => t.kinds.includes(k));
    const phrases = [];
    for (const t of txs) {
      const key = t.kinds.join("+");
      const last = phrases[phrases.length - 1];
      if (last && last.key === key) last.txs.push(t.txid);
      else phrases.push({ key, kinds: t.kinds, txs: [t.txid] });
    }
    return { same, txs, phrases };
  }
  function phraseHTML(ph) {
    const n = ph.txs.length;
    // The brackets stay with the txid: a line never wraps between "(" and the link.
    if (n === 1) return `${mergedNoun(ph.kinds)} <span class="clink-tx">(${txLinkHTML(ph.txs[0])})</span>`;
    return ph.kinds.length === 1 ? LINK_RUN[ph.kinds[0]](fmtNum(n)) : `${mergedNoun(ph.kinds)} in ${fmtNum(n)} transactions`;
  }
  // The line between two coins (pure). `id` names the full list (and its button); `open` = shown.
  function linkStepsHTML(steps, id = "clk", open = false) {
    const plan = linkPlan(steps);
    if (!plan.txs.length) return plan.same ? "same address" : "linked through your history";
    const ps = plan.phrases;
    let parts;
    if (ps.length > 3) {
      const middle = ps.slice(1, -1).reduce((a, p) => a + p.txs.length, 0);
      parts = [phraseHTML(ps[0]), `via ${fmtNum(middle)} more ${plural2(middle, "transaction", "transactions")}`, phraseHTML(ps[ps.length - 1])];
    } else {
      parts = ps.map(phraseHTML);
    }
    const line = parts.join(", then ");
    // Every transaction already named on the line: nothing to open.
    if (ps.length <= 3 && ps.every(p => p.txs.length === 1)) return line;
    const n = plan.txs.length;
    const items = plan.txs.map(t => `<li>${t.kinds.length === 1 ? LINK_TX[t.kinds[0]] : `${mergedNoun(t.kinds)} in tx`} ${txLinkHTML(t.txid)}</li>`).join("");
    return `${line} <button type="button" class="clink-more" id="${esc(id)}-btn" data-clk="${esc(id)}" aria-expanded="${open}" aria-controls="${esc(id)}">${open ? "Hide the transactions" : `Show all ${fmtNum(n)} transactions`}</button>` +
      `<ol class="clink-all" id="${esc(id)}"${open ? "" : " hidden"}>${items}</ol>`;
  }
  function coinRowHTML(x, maxV) {
    const open = S.privacy.open === x.ref;
    const o = originKey(x.c.origin);
    const w = !S.hide && known(x.u.value) && maxV > 0 ? Math.max(1.5, (Number(x.u.value) / maxV) * 100) : 0;
    const bar = S.hide ? "" : `<svg class="vbar" viewBox="0 0 100 3" preserveAspectRatio="none" aria-hidden="true" focusable="false"><rect width="100" height="3" rx="1.5" class="vbg"/><rect width="${w.toFixed(1)}" height="3" rx="1.5" class="vfg"/></svg>`;
    const level = hasOwn(LEVEL_NAMES, x.c.level) ? badgeHTML(x.c.level) : `<span class="muted small">No notes</span>`;
    const notes = open ? `<div class="crow-notes">${coinNotesHTML(x.u, x.c)}</div>` : "";
    return `<li class="crow-item${open ? " open" : ""}"><button type="button" class="crow" id="pvb-${esc(x.ref.replace(":", "-"))}" data-pvc="${esc(x.ref)}" aria-expanded="${open}" aria-controls="${esc(pvcId(x.ref))}">
        ${originDot(x)}
        <span class="cmain"><span class="clabel">${pvLabel(x)}</span>
          <span class="csub">${ORIGIN_NAMES[o]} · <code>${esc(shortAddr(x.u.address || ""))}</code></span></span>
        <span class="cval">${coinAmt(x, { unit: false })}${bar}</span>
        <span class="clevel">${level}</span>
      </button>${notes}</li>`;
  }
  const worstLevel = xs => LEVELS.find(l => xs.some(x => x.c.level === l)) || "";
  const sumValue = xs => xs.reduce((a, x) => a + (known(x.u.value) ? Number(x.u.value) : 0), 0);
  // ---- close in time (pure): two groups spent within a few blocks of each other ----
  const CLOSE_WHY = "Coins spent within about an hour of each other are often one person's — someone moving coins from two wallets in one sitting. Chain analysis uses that timing to link groups that share no transaction.";
  const CLOSE_TODO = "Let time pass between spending from groups you keep apart — hours or days, not minutes — and avoid spending them one right after the other.";
  // A group as the sentence names it: "group B" (a button to its card), or the loose coin.
  function groupName(g, all) {
    if (g?.letter) return gref(g);
    const x = all.get(g?.coins?.[0]);
    return x ? `the coin at <code>${esc(shortAddr(x.u.address || ""))}</code>` : "a coin linked to no other";
  }
  const txLinkIf = t => TXID.test(String(t)) ? txLinkHTML(t) : "";
  const blocksText = n => Number(n) === 0 ? "in the same block" : `${fmtNum(n)} block${Number(n) === 1 ? "" : "s"} apart`;
  // One pair of groups spent close in time, as a line of the advice (pure): `who` = the first
  // group's name in the sentence; `chip` = the level's chip says how serious this pair is (only
  // when the pairs differ — otherwise the item's own chip already says it).
  function closeHTML(c, who, groups, all, chip = true) {
    if (!c || !hasOwn(LEVEL_NAMES, c.level)) return "";
    const other = groupName(groups[c.group], all);
    const times = Number(c.times) > 1 ? ` — ${fmtNum(c.times)} times within 6 blocks` : "";
    const txs = [txLinkIf(c.txid), txLinkIf(c.other_txid)].filter(Boolean);
    const then = c.level === "caution"
      ? "An observer who knows the KYC coins are yours could tie the non-KYC ones to you too."
      : "An observer could conclude both are one person's.";
    return `<li class="adv-pair">${chip ? badgeHTML(c.level) : ""}<span>` +
      `${who} and ${other} were spent close in time: ${blocksText(c.blocks)}${txs.length === 2 ? ` (${txs.join(" and ")})` : ""}${times}. ${then}</span></li>`;
  }
  // Coins in order of importance (pure): the most serious level first, then the largest.
  const byImportance = xs => xs.slice().sort((a, b) =>
    levelRank(a.c.level) - levelRank(b.c.level) || (known(b.u.value) ? Number(b.u.value) : -1) - (known(a.u.value) ? Number(a.u.value) : -1));
  const COINS_IN_CARD = 5;
  function groupCardHTML(g, all, maxV, groups = [], adviceRefs = new Map()) {
    const xs = g.coins.map(r => all.get(r)).filter(Boolean);
    const id = `gc-${esc(g.letter)}`;
    // The card walks the group's tree, so the order is kept: its 5 most important coins stay,
    // and the coins between them (with the lines that link them) fold in place.
    const shown = new Set([...byImportance(xs).slice(0, COINS_IN_CARD), ...xs.filter(x => S.privacy.reveal.has(x.ref))]);
    const items = [], keep = [], at = [];
    xs.forEach((x, i) => {
      items.push(coinRowHTML(x, maxV)); keep.push(shown.has(x)); at.push(x);
      if (i < xs.length - 1) {
        const lid = `clk-${esc(g.letter)}-${i}`;
        items.push(`<li class="clink"><span class="clink-line" aria-hidden="true"></span><div class="clink-text"><span class="clink-k">linked:</span> ${linkStepsHTML(g.links?.[i], lid, S.privacy.links.has(lid))}</div></li>`);
        keep.push(shown.has(x) && shown.has(xs[i + 1])); at.push(null);
      }
    });
    const chain = foldRuns(items, keep, `gcf-${g.letter}`, (from, to, open) => {
      const cs = at.slice(from, to + 1).filter(Boolean);
      const n = `${fmtNum(cs.length)} ${plural2(cs.length, "coin", "coins")}`;
      return open ? `Hide ${n}` : `${fmtNum(cs.length)} more ${plural2(cs.length, "coin", "coins")} · ${amt(sumValue(cs))}`;
    });
    const lv = worstLevel(xs);
    const mixed = g.kyc === true && g.non_kyc === true ? `<span class="mixtag">KYC + non-KYC</span>` : "";
    // The spent side of a KYC + non-KYC mix is said by the advice that names the group.
    const mixSaid = g.kyc === true && g.non_kyc === true && S.privacy.advice.some(a => mixedIn(a).includes(groups.indexOf(g)));
    const spent = mixSaid ? "" : spentOriginText(g, groupSourceNames(g, all), `gcard-${g.letter || "x"}-spent`);
    return `<section class="gcard${lv ? ` gl-${lv}` : ""}" aria-labelledby="${id}">
      <header class="gc-head"><h3 id="${id}" tabindex="-1">Group ${esc(g.letter)}</h3>
        <span class="gmeta">${fmtNum(xs.length)} coins linked · ${amt(sumValue(xs))}</span>${mixed}</header>
      ${spent ? `<p class="note gnote gspent">${spent}</p>` : ""}<ul class="chain">${chain}</ul>
      ${backLinksHTML(adviceRefs.get(groups.indexOf(g)))}</section>`;
  }
  // `groups`: every group (indexes as the server sends them); `loose`: the unnamed ones.
  function looseCardHTML(groups, all, maxV, loose = groups.filter(g => !g.letter), adviceRefs = new Map()) {
    const xs = loose.flatMap(g => g.coins.map(r => all.get(r))).filter(Boolean);
    if (!xs.length) return "";
    // Coins with notes first (the most serious first), then the largest: 5, the rest folded.
    const fold = foldMore(byImportance(xs).map(x => coinRowHTML(x, maxV)), COINS_IN_CARD, "coins", "gc-none-more");
    const refs = [...new Set(loose.flatMap(g => adviceRefs.get(groups.indexOf(g)) || []))].sort((a, b) => a - b);
    return `<section class="gcard gloose" aria-labelledby="gc-none">
      <header class="gc-head"><h3 id="gc-none">Not linked</h3>
        <span class="gmeta">${coinCount(xs.length)} · ${amt(sumValue(xs))}</span></header>
      <ul class="chain loose">${fold.items}</ul>${fold.more}
      <p class="note gnote">None of these is linked to another coin you hold.</p>${backLinksHTML(refs)}</section>`;
  }
  // ---- what you can do (pure): one entry per advice kind ----
  const ORIGIN_WORDS = { kyc: "KYC", non_kyc: "non-KYC" };
  // A side of "never mix": its named groups, then its loose coins counted ("2 unlinked KYC coins").
  function sideText(ids, groups, origin) {
    const gs = ids.map(i => groups[i]).filter(Boolean);
    const names = gs.filter(g => g.letter).map(g => `<button type="button" class="gref" data-gref="${esc(g.letter)}">group ${esc(g.letter)}</button>`);
    const loose = gs.filter(g => !g.letter).length;
    const what = `${ORIGIN_WORDS[origin]} ${plural2(loose, "coin", "coins")}`;
    if (loose === 1) names.push(`${names.length ? "an" : "your"} unlinked ${what}`);
    else if (loose) names.push(`${names.length ? "" : "your "}${fmtNum(loose)} unlinked ${what}`);
    return names;
  }
  const looseRefs = (ids, groups) => ids.map(i => groups[i]).filter(g => g && !g.letter).flatMap(g => g.coins);
  // The groups whose KYC + non-KYC mix a piece of advice says (pure): never mix says it for its
  // KYC side, keep apart for its group. The summary keeps a line only for a mix none says.
  const asIdx = v => Array.isArray(v) ? v.filter(i => Number.isInteger(i)) : [];
  function mixedIn(a) {
    if (a?.kind === "never_mix") return asIdx(a.kyc);
    if (a?.kind === "keep_apart" && Number.isInteger(a.group)) return [a.group];
    return [];
  }
  // The Exposed sentences of the mixed groups among `ids` (pure), as the advice starts them.
  // Each group names only its own linked sources (`groupSourceNames`), not the item's union.
  function mixLines(ids, groups, all, id = "mix") {
    return ids.map(i => groups[i]).filter(g => g && g.kyc === true && g.non_kyc === true).map((g, k) => {
      const x = all?.get(g.coins[0]);
      const who = g.letter ? `Group ${esc(g.letter)}` : `The coin at <code>${esc(shortAddr(x?.u.address || ""))}</code>`;
      const names = groupSourceNames(g, all);
      const named = names.length > 0;
      return `<b>${mixSentence(g, who, names, `${id}-${k}`)}</b> An observer who knows ${named ? "those coins are yours" : "a KYC coin is yours"} can tie the others to you as well. `;
    }).join("");
  }
  // The groups a piece of advice is about (pure): named in it, or holding a coin it lists —
  // for each evidence card's "Advice: ↑ 1" links.
  function adviceGroups(a, groupOf) {
    const out = new Set([...asIdx(a?.kyc), ...asIdx(a?.non_kyc), ...(Number.isInteger(a?.group) ? [a.group] : [])]);
    for (const p of Array.isArray(a?.pairs) ? a.pairs : []) for (const i of asIdx(p)) out.add(i);
    for (const s of Array.isArray(a?.by_source) ? a.by_source : []) for (const i of asIdx(s?.groups)) out.add(i);
    for (const k of ["coins", "change", "mixed"]) {
      for (const r of Array.isArray(a?.[k]) ? a[k] : []) if (groupOf.has(r)) out.add(groupOf.get(r));
    }
    return out;
  }
  const gref = g => g?.letter ? `<button type="button" class="gref" data-gref="${esc(g.letter)}">group ${esc(g.letter)}</button>` : "this coin";
  const ADVICE = {
    never_mix: {
      title: (a, gs, n) => {
        const names = sourceListHTML(a.sources, `adv-${n}-never-title`);
        return `Never spend ${orList(sideText(a.kyc || [], gs, "kyc"))}${names ? ` (known to ${names})` : ""} with ${orList(sideText(a.non_kyc || [], gs, "non_kyc"))}`;
      },
      // A mixed group's headline already says the point: the generic sentence then goes, so
      // the item says it once. The source names are written when there are any (D67 §5).
      text: (a, gs, all, n) => {
        const names = sourceListHTML(a.sources, `adv-${n}-never-text`);
        return mixLines(asIdx(a.kyc), gs, all, `adv-${n}-never-mix`) || (names
          ? `On one side, coins tied to a coin known to ${names}; on the other, only coins marked non-KYC. Spent together, an observer who knows those coins are yours could tie the non-KYC coins to you as well.`
          : "On one side, coins tied to a coin known to a KYC source; on the other, only coins marked non-KYC. Spent together, an observer who knows the KYC coin is yours could tie the non-KYC coins to you as well.");
      },
      coins: (a, gs) => [...looseRefs(a.kyc || [], gs), ...looseRefs(a.non_kyc || [], gs)],
      why: "Chain analysis assumes every coin spent in one transaction has one owner. Coins already tied to your identity pass that link on to whatever they are spent with.",
      todo: "In your signing wallet's coin control, never select these coins for the same payment. Keeping KYC and non-KYC coins in separate wallets or accounts makes it hard to do by mistake.",
    },
    keep_apart: {
      title: (a, gs) => `Keep ${gref(gs[a.group])} apart from your other coins`,
      text: (a, gs, all, n) => {
        const names = sourceListHTML(a.sources, `adv-${n}-apart`);
        return mixLines([a.group], gs, all, `adv-${n}-apart-mix`) + (gs[a.group]?.kyc === true
          ? (names
            ? `It holds a coin known to ${names}, or is linked to one. Spending it with coins from other sources would link those sources to your identity.`
            : "It holds a coin known to a KYC source, or is linked to one. Spending it with coins from other sources would link those sources to your identity.")
          : "An observer can already link some of its coins with near certainty. Whatever you spend with them joins that link.");
      },
      coins: () => [],
      why: "Anyone who knows one coin of a group is yours can follow the others. Each coin spent with them widens what they can see.",
      todo: "Spend this group on its own, or only with coins already linked to it.",
    },
    keep_sources_apart: {
      title: () => "Keep each source's coins apart",
      text: () => "Spending coins linked to different sources together lets one source reach coins only another knew.",
      // One line per named source, its groups as buttons and loose coins counted (as never mix
      // does); a long list of sources folds with the shared helper.
      detail: (a, gs, all, n) => {
        const rows = (Array.isArray(a.by_source) ? a.by_source : [])
          .filter(s => s && typeof s.source === "string")
          .map((s, i) => {
            const ids = asIdx(s.groups);
            const items = ids.map(j => gs[j]).filter(g => g && g.letter).map(g =>
              `<button type="button" class="gref" data-gref="${esc(g.letter)}">group ${esc(g.letter)}</button>`);
            const loose = ids.map(j => gs[j]).filter(g => g && !g.letter).length;
            if (loose) items.push(`${fmtNum(loose)} unlinked ${plural2(loose, "coin", "coins")}`);
            const list = inlineListHTML(items, 3, "groups", `adv-${n}-src-${i}-groups`);
            return `<li><b>${esc(s.source)}</b> is linked to ${list || "no coins"}.</li>`;
          });
        if (!rows.length) return "";
        const fold = foldMore(rows, 3, "sources", `adv-${n}-sources`);
        return `<ul class="adv-pairs">${fold.items}</ul>${fold.more}`;
      },
      coins: (a, gs) => {
        const seen = new Set();
        const out = [];
        for (const s of Array.isArray(a.by_source) ? a.by_source : []) {
          for (const r of looseRefs(asIdx(s?.groups), gs)) if (!seen.has(r)) { seen.add(r); out.push(r); }
        }
        return out;
      },
      why: "Each source you named knows some of your coins. Chain analysis assumes the coins spent in one transaction have one owner, so spending coins linked to different sources together would let a source link the other's coins to you.",
      todo: "Spend each source's coins on their own — in separate wallets or accounts, and never selected together in your signing wallet's coin control.",
    },
    freeze_dust: {
      title: () => "Keep the dust frozen",
      text: a => (a.coins || []).length === 1
        ? "A tiny coin arrived from someone else — possibly a dusting attack."
        : `${fmtNum((a.coins || []).length)} tiny coins arrived from someone else — possibly a dusting attack.`,
      coins: a => a.coins || [],
      why: FINDINGS.dust.why,
      todo: "Freeze these coins in your signing wallet (coin control) so they are never spent with your other coins.",
    },
    change_with_mixed: {
      title: () => "Don't spend coinjoin change with mixed coins",
      text: () => "The change of a coinjoin isn't mixed and stays linked to the coins you put in. Spent with a mixed coin, it undoes the mix.",
      coins: a => [...(a.change || []), ...(a.mixed || [])],
      why: FINDINGS.toxic_change.why,
      todo: "Spend the change on its own or mix it again; spend each mixed coin on its own.",
    },
    mixed_together: {
      title: () => "Don't merge mixed coins together",
      text: () => "Spent together, your mixed coins are linked again — an observer can follow them as one owner's.",
      coins: a => a.coins || [],
      why: "A coinjoin hides which output is whose. Spending two of its outputs in one transaction shows they have one owner.",
      todo: "Spend each mixed coin on its own, in its own payment.",
    },
    same_address: {
      title: () => "Coins at the same address are already linked — spending them together costs no extra privacy",
      text: (a, gs) => `These coins${gs[a.group]?.letter ? ` of ${gref(gs[a.group])}` : ""} sit at one address, so an observer already sees them as one owner's.`,
      coins: a => a.coins || [],
      why: "Every coin sent to an address is public under that address. Spending them together reveals nothing an observer couldn't already see.",
      todo: "If you need to spend one of them, spending them all at once is fine. Use a fresh address for every payment from now on.",
    },
  };
  // The pair's name in a sentence, capitalised: "Group A", "The coin at …".
  const capName = (g, all) => { const n = groupName(g, all); return g?.letter ? n.replace(">group ", ">Group ") : `T${n.slice(1)}`; };
  // Pairs listed in the advice, most serious and closest first: past this many a line says how many
  // there are. A reported wallet can carry 32,000 pairs (the server's bound); laying them all out
  // freezes the page for seconds, while 200 stay under the 50 ms interaction budget.
  const PAIRS_LISTED = 200;
  ADVICE.close_in_time = {
    title: () => "Don't spend separated groups close together",
    text: a => `Timing alone can link groups that share no transaction${a.kyc === true ? " — here a group tied to a coin known to a KYC source and one of only non-KYC coins" : ""}.`,
    // One line per pair, with what the groups' data says of it (each group lists the other): the
    // most serious and closest first, three in view and the rest folded.
    detail: (a, gs, all, n) => {
      const list = g => Array.isArray(g.close_in_time) ? g.close_in_time : [];
      const found = (Array.isArray(a.pairs) ? a.pairs : []).filter(p => Array.isArray(p) && gs[p[0]] && gs[p[1]])
        .map(([x, y]) => [x, list(gs[x]).find(c => c?.group === y)]).filter(([, c]) => c && hasOwn(LEVEL_NAMES, c.level))
        .sort(([, c], [, d]) => levelRank(c.level) - levelRank(d.level) || Number(c.blocks) - Number(d.blocks));
      const listed = found.slice(0, PAIRS_LISTED);
      // One level for every listed pair: the item's chip says it, the lines don't repeat it.
      const chips = new Set(listed.map(([, c]) => c.level)).size > 1;
      const lines = listed.map(([x, c]) => closeHTML(c, capName(gs[x], all), gs, all, chips)).filter(Boolean);
      if (!lines.length) return "";
      const fold = foldMore(lines, 3, "pairs", `adv-${n}-pairs`);
      const cut = found.length > PAIRS_LISTED
        ? `<p class="note">${fmtNum(found.length)} pairs in all; the ${fmtNum(PAIRS_LISTED)} most serious and closest are listed.</p>` : "";
      return `<ul class="adv-pairs">${fold.items}</ul>${fold.more}${cut}`;
    },
    coins: () => [],
    why: CLOSE_WHY,
    todo: CLOSE_TODO,
  };
  ADVICE.change_position = {
    title: a => `Your change is always ${esc(word(SIDE_WORDS, a.position) ?? "in the same place")} in ${esc(walletName(a.wallet))}`,
    text: a => {
      const n = (S.privacy.wallets.find(w => w.wallet === a.wallet)?.notes || []).find(x => x?.kind === "change_position")?.spends;
      return `${known(n) ? `In all ${esc(fmtNum(n))} of this wallet's spends with change. ` : ""}An observer who has noticed the pattern can pick out your change in every payment from this wallet, and follow it into the next one.`;
    },
    coins: () => [],
    why: FINDINGS.change_position.why,
    todo: CHANGE_POSITION_TODO,
  };
  // ---- your wallets' fingerprint (pure): each trait counted over a wallet's spends ----
  const countOf = m => Object.values(m && typeof m === "object" ? m : {}).reduce((a, n) => a + (Number(n) || 0), 0);
  // Each trait as { html, tag } — `tag` ("version:v2", "change:last") names it, so a finding
  // about it can be matched.
  function fpLinesHTML(w) {
    const line = (what, yes, of) => `<li><span class="fp-k">${esc(what)}</span> <b>${esc(fmtNum(yes))}</b> of ${esc(fmtNum(of))}</li>`;
    const lines = [];
    const push = (html, tag = "") => lines.push({ html, tag });
    const tally = (m, table, trait) => {
      const of = countOf(m);
      for (const [k, n] of Object.entries(m && typeof m === "object" ? m : {})) {
        if (hasOwn(table, k)) push(line(table[k], n, of), `${trait}:${k}`);
      }
    };
    tally(w.version, VERSION_WORDS, "version");
    tally(w.locktime, LOCKTIME_WORDS, "locktime");
    // The sequence style, except "RBF on": the RBF line below counts it (and RBF from mixed inputs).
    const { rbf: _rbf, ...sequenceLines } = SEQUENCE_WORDS;
    tally(w.sequence, sequenceLines, "sequence");
    // A trait shows only when it happens: counted 0 of N, it isn't listed.
    const share = (sh, what) => { if (sh && Number(sh.of) > 0 && Number(sh.yes) > 0) push(line(what, sh.yes, sh.of)); };
    share(w.rbf, "RBF on");
    share(w.sorted, "sorted (BIP69)");
    share(w.low_r, "short signatures");
    share(w.whole_fee_rate, "whole-number fee rate");
    if (known(w.same_fee_rate) && Number(w.whole_fee_rate?.yes) > 0) {
      push(`<li><span class="fp-k">the same whole number each time:</span> <b>${esc(rateWord(w.same_fee_rate))}</b></li>`);
    }
    const sel = w.oldest_first;
    if (sel && Number(sel.of) > 0 && Number(sel.yes) > 0) {
      push(`<li><span class="fp-k">oldest coins first</span> <b>${esc(fmtNum(sel.yes))}</b> of ${esc(fmtNum(sel.of))} ${plural2(Number(sel.of), "spend", "spends")} with 3+ inputs</li>`);
    }
    const changes = countOf(w.change);
    for (const [k, n] of Object.entries(w.change && typeof w.change === "object" ? w.change : {})) {
      if (hasOwn(SIDE_WORDS, k)) push(line(`change ${k === "middle" ? "in the middle" : k}`, n, changes), `change:${k}`);
    }
    return lines;
  }
  // The traits a wallet's findings are about (pure): its change's place, the styles it switched
  // between.
  function findingTraits(notes) {
    const tags = new Set();
    for (const n of notes) {
      if (n?.kind === "change_position") tags.add(`change:${n.position}`);
      if (n?.kind === "fingerprint_changed") {
        for (const st of [n.from, n.to]) {
          for (const t of ["version", "locktime", "sequence"]) if (st && typeof st[t] === "string") tags.add(`${t}:${st[t]}`);
        }
      }
    }
    return tags;
  }
  const FP_ALL = 6, FP_MIN = 3;
  // The months a wallet's spends span (pure): "Sep 2020 – Nov 2026", said once when both
  // fall in one month, and nothing without a first and last block time. Dates are not amounts:
  // Hide amounts never masks them.
  function fpSpanText(w) {
    const first = w?.first_time, last = w?.last_time;
    if (!known(first) || !known(last)) return "";
    const a = fmtMonthShort(first), b = fmtMonthShort(last);
    return a === b ? a : `${a} – ${b}`;
  }
  function fingerprintCardHTML(w, refs = []) {
    const wnotes = Array.isArray(w.notes) ? w.notes : [];
    // The traits a finding is about first and always shown; the others behind one click.
    const tags = findingTraits(wnotes);
    const all = fpLinesHTML(w);
    const lines = [...all.filter(l => tags.has(l.tag)), ...all.filter(l => !tags.has(l.tag))];
    // Up to FP_ALL traits: all shown. Above, the ones a finding is about, at least FP_MIN — a
    // card is never only a "Show…" button.
    const tagged = lines.filter(l => tags.has(l.tag)).length;
    const fold = foldMore(lines.map(l => l.html), lines.length <= FP_ALL ? lines.length : Math.max(tagged, FP_MIN), "traits", `fp-${w.wallet}-more`);
    // Its change habit is said in What you can do (with this count); other findings stay here.
    const said = refs.length > 0;
    const wnotesShown = wnotes.filter(n => !(said && n?.kind === "change_position"));
    const fpKeys = uniqueKeys(wnotesShown, n => idSafe(`fp-${w.wallet}-${findingIdentity(n)}`));
    const notes = wnotesShown.map((n, i) => findingHTML({ ...n, outputs: [], inputs: [] }, {}, false, "", fpKeys[i])).filter(Boolean);
    const missing = Number(w.missing) || 0;
    const span = fpSpanText(w);
    return `<section class="gcard fpcard" aria-label="${esc(walletName(w.wallet))}">
      <header class="gc-head"><h3 id="fp-${esc(w.wallet)}" tabindex="-1">${esc(walletName(w.wallet))}</h3><span class="gmeta">${esc(fmtNum(w.spends))} ${plural2(Number(w.spends), "spend", "spends")}${span ? ` · ${esc(span)}` : ""}</span></header>
      ${lines.length ? `<ul class="fp-traits">${fold.items}</ul>${fold.more}` : ""}
      ${missing ? `<p class="note">${esc(fmtNum(missing))} of these ${plural2(Number(w.spends), "spend has", "spends have")} no details yet. <b>Rescan from scratch</b> (Settings → Data) fetches them.</p>` : ""}
      ${notes.length ? `<ul class="pv-list">${notes.join("")}</ul>` : ""}${backLinksHTML(refs)}</section>`;
  }
  function fingerprintsHTML(wallets, byWallet = new Map()) {
    const order = id => { const i = (S.p?.wallets || []).findIndex(w => w.id === id); return i < 0 ? Infinity : i; };
    const ws = [...wallets].sort((a, b) => order(a.wallet) - order(b.wallet));
    return `<section aria-labelledby="h-pv-fp"><h2 id="h-pv-fp">Evidence — your wallets' fingerprint</h2>
      <p class="hint">How each wallet builds its spends. The same traits every time let an observer narrow down which wallet software you use and follow your spends by it. Only your own spends count: a payment you receive shows the sender's habits, not yours.</p>
      ${ws.length ? `<div class="gcards">${ws.map(w => fingerprintCardHTML(w, byWallet.get(w.wallet) || [])).join("")}</div>`
        : `<p class="msg">None of your wallets has spent yet, so there is no fingerprint to show.</p>`}</section>`;
  }
  // A coin an item of advice is about (on Privacy, a button that moves to its row; in Lightning
  // advice, where the row may be far, a plain chip).
  function chipHTML(x, go = false) {
    const inner = `${originDot(x)}${pvLabel(x)} <span class="chip-amt">${coinAmt(x)}</span>`;
    return go ? `<button type="button" class="chip" data-coin-go="${esc(x.ref)}">${inner}<span class="sr"> — show this coin</span></button>`
      : `<span class="chip">${inner}</span>`;
  }
  // One item of What you can do (pure): its number `n` (the evidence cards point back to it),
  // its level chip, title, one sentence, the coins or the fingerprint it concerns, Why?.
  // What a piece of advice is about (its kind and the groups, coins, wallet or sources),
  // independent of its place in the list: a new item above it does not change its key.
  const groupIdentity = (groups, i) => {
    const g = Array.isArray(groups) ? groups[i] : null;
    if (!g) return `g${Number.isInteger(i) ? i : "?"}`;
    if (typeof g.letter === "string" && g.letter) return `L${g.letter}`;
    return `C${Array.isArray(g.coins) ? g.coins.slice().sort().join(",") : ""}`;
  };
  function adviceIdentity(a, groups) {
    const sorted = xs => (Array.isArray(xs) ? xs.map(String).sort().join(",") : "");
    switch (a?.kind) {
      case "never_mix": return idSafe(`never_mix:${sorted(asIdx(a.kyc).map(i => groupIdentity(groups, i)))}|${sorted(asIdx(a.non_kyc).map(i => groupIdentity(groups, i)))}|${sorted(a.sources)}`);
      case "keep_apart": return idSafe(`keep_apart:${groupIdentity(groups, a.group)}|${sorted(a.sources)}`);
      case "keep_sources_apart": return idSafe(`keep_sources_apart:${sorted((Array.isArray(a.by_source) ? a.by_source : []).map(s => s?.source))}`);
      case "freeze_dust": return idSafe(`freeze_dust:${sorted(a.coins)}`);
      case "change_with_mixed": return idSafe(`change_with_mixed:${sorted([...(Array.isArray(a.change) ? a.change : []), ...(Array.isArray(a.mixed) ? a.mixed : [])])}`);
      case "mixed_together": return idSafe(`mixed_together:${sorted(a.coins)}`);
      case "same_address": return idSafe(`same_address:${groupIdentity(groups, a.group)}|${sorted(a.coins)}`);
      case "close_in_time": return idSafe(`close_in_time:${sorted((Array.isArray(a.pairs) ? a.pairs : []).map(p => Array.isArray(p) ? p.map(i => groupIdentity(groups, i)).sort().join("-") : ""))}`);
      case "change_position": return idSafe(`change_position:${a.wallet ?? ""}|${a.position ?? ""}`);
      default: return idSafe(String(a?.kind || "advice"));
    }
  }
  function adviceItemHTML(a, groups, all, n = 0, key = "") {
    if (!a || !hasOwn(ADVICE, a.kind) || !hasOwn(LEVEL_NAMES, a.level)) return "";
    const k = ADVICE[a.kind];
    const chips = k.coins(a, groups).map(r => all.get(r)).filter(Boolean).map(x => chipHTML(x, true));
    if (a.kind === "change_position" && typeof a.wallet === "string") {
      chips.push(`<button type="button" class="gref" data-fp-go="${esc(a.wallet)}">Fingerprint: ${esc(walletName(a.wallet))}</button>`);
    }
    const detail = k.detail ? k.detail(a, groups, all, n) : "";
    const num = n ? `<span class="adv-n" aria-hidden="true">${fmtNum(n)}.</span>` : "";
    const whyKey = key || `adv-${adviceIdentity(a, groups)}`;
    return `<li class="pv-item adv"><div class="pv-line">${num}${badgeHTML(a.level)}<div class="adv-body">` +
      `<p class="adv-title"${n ? ` id="adv-${n}" tabindex="-1"` : ""}>${k.title(a, groups, n)}</p><p class="adv-d">${k.text(a, groups, all, n)}</p>${detail}` +
      `${chips.length ? `<span class="chips">${chips.join("")}</span>` : ""}</div></div>` +
      detailsHTML(`${whyKey}-why`, "pv-why", "Why? · What you can do",
        `<p>${esc(k.why)}</p><p><b>What you can do:</b> ${esc(k.todo)}</p>`) + `</li>`;
  }
  const ADVICE_SHOWN = 5;
  function adviceHTML(advice, groups, all) {
    let n = 0;
    const counts = new Map();
    const items = advice.map(a => {
      if (!a || !hasOwn(ADVICE, a.kind) || !hasOwn(LEVEL_NAMES, a.level)) return "";
      const base = `adv-${adviceIdentity(a, groups)}`;
      const c = (counts.get(base) || 0) + 1;
      counts.set(base, c);
      const h = adviceItemHTML(a, groups, all, n + 1, c === 1 ? base : `${base}-${c}`);
      if (h) n += 1;
      return h;
    }).filter(Boolean);
    // The server sends the advice most serious first: the first 5, the rest folded.
    const fold = foldMore(items, ADVICE_SHOWN, "", "adv-more");
    return `<section aria-labelledby="h-pv-adv"><h2 id="h-pv-adv">What you can do</h2>${items.length
      ? `<ol class="pv-list advice numbered">${fold.items}</ol>${fold.more}`
      : `<p class="msg">Nothing to advise right now. Keep using a fresh address for every payment, and coin control when you spend.</p>`}</section>`;
  }
  // ---- who knows what (D67 §4, pure) — the sources that know your coins, by amount or name ----
  const WHO_SHOWN = 5;
  // A source's place by name: named sources alphabetically, then *Source not named* last.
  function sourceOrder(a, b) {
    if (a.source === null || b.source === null) {
      return a.source === null ? (b.source === null ? 0 : 1) : -1;
    }
    return a.source < b.source ? -1 : a.source > b.source ? 1 : 0;
  }
  // "Tagged Sep 20, 2020 – Dec 19, 2026" from the server's first and last block times (pure):
  // one date when both fall on one day, nothing when neither is dated. Dates are not amounts.
  function whoDatesText(first, last) {
    const a = known(first) ? fmtDay(first) : "";
    const b = known(last) ? fmtDay(last) : "";
    if (!a && !b) return "";
    if (!a || a === b) return `Tagged ${b || a}`;
    if (!b) return `Tagged ${a}`;
    return `Tagged ${a} – ${b}`;
  }
  // A coin's value as the level bar weighs it (D67 §4): a known value, else nothing.
  const balanceWeight = x => known(x.u.value) ? Math.max(0, Number(x.u.value)) : 0;
  // One row of Who knows what (pure): name, dates, number of coins, amount, share, Show coins.
  // Amounts are rendered only when they show, never masked here (D67 §4).
  function whoRowHTML(r, totalValue) {
    const name = r.all ? "All sources together" : sourceText(r.source);
    const dates = whoDatesText(r.first, r.last);
    const count = r.gone ? "no coins left" : coinCount(r.count);
    const nums = !S.hide && !r.gone
      ? `<span class="who-amt">${amt(r.amount)}</span><span class="who-share">${esc(shareText(r.amount, totalValue))} of your balance</span>`
      : "";
    const show = r.show
      ? `<div class="who-act"><button type="button" class="btn-sm who-show" data-show-coins="${esc(r.filter)}">Show coins<span class="sr"> for ${esc(name)}</span></button></div>`
      : "";
    return `<li class="who-row${r.all ? " who-all" : ""}${r.gone ? " who-gone" : ""}">
        <div class="who-main"><span class="who-name">${esc(name)}</span>${r.all ? `<span class="who-sub">If all your sources shared their data.</span>` : ""}${dates ? `<span class="who-dates">${esc(dates)}</span>` : ""}</div>
        <div class="who-fig"><span class="who-count">${esc(count)}</span>${nums}</div>${show}
      </li>`;
  }
  // Who knows what (pure over the report's coins and `P` = S.privacy): *All sources together*
  // (each coin counted once), one row per source with unspent coins (largest amount first, then
  // by name; by name under Hide amounts), then the sources with no coins left by name. A coin
  // linked to more than one source makes the rows add up to more than the total: one line says
  // so. Without any KYC origin: one sentence on how to tag.
  function whoKnowsHTML(list, P = S.privacy) {
    const names = Array.isArray(P.sources) ? P.sources : [];
    const infos = Array.isArray(P.sourceInfo) && P.sourceInfo.length === names.length
      ? P.sourceInfo : names.map(s => ({ source: s, first: null, last: null }));
    const spent = Array.isArray(P.spentSources) ? P.spentSources : [];
    if (!names.length && !spent.length) {
      return `<section aria-labelledby="h-pv-who"><h2 id="h-pv-who">Who knows what</h2>
        <p class="msg" id="pv-who-empty">Tag a coin's label or a payment you made to a source with <code>#kyc</code> or <code>#kyc:name</code> to see who can link your coins.</p></section>`;
    }
    const totalValue = list.reduce((a, x) => a + balanceWeight(x), 0);
    const coinIndexes = c => Array.isArray(c.sources)
      ? c.sources.filter(i => Number.isInteger(i) && i >= 0 && i < names.length) : [];
    const held = names.map((name, i) => {
      const cs = list.filter(x => coinIndexes(x.c).includes(i));
      const info = infos[i] || {};
      return {
        source: name, first: sourceTime(info.first), last: sourceTime(info.last),
        count: cs.length, amount: cs.reduce((a, x) => a + balanceWeight(x), 0),
        gone: false, filter: sourceValue(name), show: cs.length > 0,
      };
    });
    const gone = spent.map(s => ({
      source: typeof s?.source === "string" ? s.source : null,
      first: sourceTime(s?.first), last: sourceTime(s?.last),
      count: 0, amount: 0, gone: true, filter: "", show: false,
    })).sort(sourceOrder);
    const ordered = held.slice().sort((a, b) => {
      const byAmount = S.hide ? 0 : b.amount - a.amount;
      return byAmount || sourceOrder(a, b);
    });
    const union = list.filter(x => coinIndexes(x.c).length > 0);
    const times = [...held, ...gone].flatMap(r => [r.first, r.last]).filter(known);
    const first = times.reduce((m, t) => m === null || t < m ? t : m, null);
    const last = times.reduce((m, t) => m === null || t > m ? t : m, null);
    const all = {
      all: true, source: null, first, last,
      count: union.length, amount: union.reduce((a, x) => a + balanceWeight(x), 0),
      gone: false, filter: "kyc", show: union.length > 0,
    };
    const rows = [all, ...ordered, ...gone];
    const sumCounts = held.reduce((a, r) => a + r.count, 0);
    const shared = sumCounts > union.length
      ? `<p class="note" id="pv-who-shared">A coin can be linked to more than one source.</p>` : "";
    const fold = foldMore(rows.map(r => whoRowHTML(r, totalValue)), WHO_SHOWN, "sources", "who-more");
    return `<section aria-labelledby="h-pv-who"><h2 id="h-pv-who">Who knows what</h2>
      <ul class="who-list">${fold.items}</ul>${fold.more}${shared}</section>`;
  }
  // The numbers (1-based) of the advice items each group is about, and each wallet (pure) — the
  // same numbering as adviceHTML (items it can't word are skipped).
  function adviceIndex(advice, groups, groupOf) {
    const byGroup = new Map(), byWallet = new Map();
    let n = 0;
    for (const a of advice) {
      if (!a || !hasOwn(ADVICE, a.kind) || !hasOwn(LEVEL_NAMES, a.level)) continue;
      n += 1;
      for (const g of adviceGroups(a, groupOf)) { if (!byGroup.has(g)) byGroup.set(g, []); byGroup.get(g).push(n); }
      if (a.kind === "change_position" && typeof a.wallet === "string") {
        if (!byWallet.has(a.wallet)) byWallet.set(a.wallet, []);
        byWallet.get(a.wallet).push(n);
      }
    }
    return { byGroup, byWallet };
  }
  // "Advice: ↑ 1 · ↑ 5" at the end of an evidence card (pure): buttons to those items.
  function backLinksHTML(ns) {
    if (!ns || !ns.length) return "";
    return `<p class="why-link">Advice: ${ns.map(k => `<button type="button" class="gref" data-adv-go="${k}"><span aria-hidden="true">↑ </span>${fmtNum(k)}<span class="sr"> — item ${fmtNum(k)} of What you can do</span></button>`).join(" · ")}</p>`;
  }
  // ---- your Lightning node (pure): findings and advice from the server's data, words here ----
  const lnPlural = (n, one, many = `${one}s`) => `${fmtNum(n)} ${Number(n) === 1 ? one : many}`;
  const LN_FINDINGS = {
    ln_clearnet_address: {
      text: f => `Your node announces ${esc(andList([f.ipv4 ? lnPlural(f.ipv4, "IPv4 address", "IPv4 addresses") : "", f.ipv6 ? lnPlural(f.ipv6, "IPv6 address", "IPv6 addresses") : ""].filter(Boolean)))} to the Lightning network.`,
      sees: "An observer can look up where your node runs — your internet provider, often your town.",
      why: "Every address a node announces is public: anyone reading the network's list of nodes sees it next to your node's key and its channels.",
      todo: "Announce only your onion address. In LND that means running with Tor (tor.active and tor.v3), listening on this machine only, and setting no externalip or externalhosts. In Core Lightning that means announcing no public announce-addr, listening on this machine only (bind-addr on the loopback address), and setting a Tor proxy (proxy) with always-use-proxy=true. Then restart the node.",
    },
    ln_hybrid: {
      text: () => "Your node announces both an onion address and a clearnet one.",
      sees: "An observer who reaches your node over Tor can tie the onion to its clearnet address — the onion no longer hides where it runs.",
      why: "A hybrid node is reachable both ways. Anyone who knows one address learns the other from the announcement.",
      todo: "Announce only your onion address.",
    },
    ln_leaf_node: {
      text: f => Number(f.channels) === 1
        ? `Your node has a single open channel${f.private ? ", a private one" : ""}.`
        : `All ${esc(fmtNum(f.channels))} of your node's open channels are private.`,
      sees: "Your peer can tell that every payment through that channel starts or ends at your node: there is nowhere else for it to go.",
      why: "A node that routes for others hides its own payments among theirs. With one channel, or only private ones, nothing else passes through it.",
      todo: "If you can, keep more than one channel open. For receiving, a well-connected peer or a second channel makes your payments less obvious.",
    },
    ln_invoice_hints: {
      text: f => `${esc(lnPlural(f.invoices, "invoice"))} you issued carried route hints — the newest on ${esc(fmtDay(f.latest))}.`,
      sees: "Whoever is shown such an invoice learns a private channel of yours, and through it the transaction that funded it.",
      why: "A private channel isn't in the network's list, so an invoice paid through it has to name it (a route hint). The hint identifies the channel's funding on the chain.",
      todo: "Share invoices only with the people paying them. To receive without hints, keep a public channel open, or accept that each payer learns that channel.",
    },
    ln_kyc_link: {
      text: f => {
        const parts = [];
        if (Number(f.channels)) parts.push(`${lnPlural(f.channels, "public channel")}`);
        if (Number(f.maybe_public)) parts.push(`${lnPlural(f.maybe_public, "channel")} that may have been public`);
        return `${esc(andList(parts))} of your node ${Number(f.channels) + Number(f.maybe_public) === 1 ? "was" : "were"} funded with coins you marked KYC.`;
      },
      sees: "An observer who knows those coins are yours — the exchange that sent them, anyone it shares with — can tie your node to your name.",
      why: "A public channel's announcement points at its funding transaction. Coins tied to your identity in that transaction carry it over to the node.",
      todo: "Fund channels with coins you marked non-KYC.",
    },
  };
  const LN_ADVICE = {
    ln_fund_non_kyc: { title: () => "Fund channels with non-KYC coins", text: () => "A public channel points at its funding; coins you marked KYC there tie your node to your identity.", coins: () => [] },
    ln_onion_only: { title: () => "Announce only your onion address", text: () => "A clearnet address tells anyone where your node runs, and links it to your onion.", coins: () => [] },
    ln_private_or_taproot: {
      title: a => a.public ? "Prefer private or Taproot channels" : "Prefer Taproot channels",
      text: a => [a.public ? "Coins you hold are tied to a public channel, whose announcement names its funding." : "",
        a.classic ? "Coins you hold came out of a classic channel's close, whose script marks it as Lightning." : ""].filter(Boolean).join(" "),
      coins: () => [],
    },
    ln_fund_one_group: {
      title: () => "Don't fund a channel with coins from separate groups",
      text: a => `${esc(lnPlural((a.txids || []).length, "channel funding", "channel fundings"))} spent several of your coins together, linking them to each other and to the channel.`,
      coins: () => [],
    },
    ln_keep_change_apart: {
      title: () => "Keep the change of a public channel's funding apart",
      text: () => "It is tied to your node by the channel's announcement. Spent with other coins, it ties them to your node too.",
      coins: a => a.coins || [],
    },
  };
  function lnFindingHTML(f, key = "") {
    if (!f || !hasOwn(LN_FINDINGS, f.kind) || !hasOwn(LEVEL_NAMES, f.level)) return "";
    const k = LN_FINDINGS[f.kind];
    const id = key || `ln-${findingIdentity(f)}`;
    return `<li class="pv-item"><div class="pv-line">${badgeHTML(f.level)}<span class="pv-text">${k.text(f)}</span></div>` +
      `<p class="ln-sees">What an observer sees: ${esc(k.sees)}</p>` +
      detailsHTML(`${id}-why`, "pv-why", "Why? · What you can do",
        `<p>${esc(k.why)}</p><p><b>What you can do:</b> ${esc(k.todo)}</p>`) + `</li>`;
  }
  function lnAdviceHTML(a, all) {
    if (!a || !hasOwn(LN_ADVICE, a.kind) || !hasOwn(LEVEL_NAMES, a.level)) return "";
    const k = LN_ADVICE[a.kind];
    const chips = k.coins(a).map(r => all.get(r)).filter(Boolean);
    return `<li class="pv-item adv"><div class="pv-line">${badgeHTML(a.level)}<div class="adv-body">` +
      `<p class="adv-title">${esc(k.title(a))}</p><p class="adv-d">${k.text(a)}</p>` +
      `${chips.length ? `<span class="chips">${chips.map(chipHTML).join("")}</span>` : ""}</div></div></li>`;
  }
  // "Your Lightning node" (pure over S): only with a node.
  const LN_FINDING_NAMES = {
    ln_clearnet_address: "announced addresses",
    ln_hybrid: "announced addresses",
    ln_leaf_node: "the open channels",
    ln_invoice_hints: "invoice route hints",
    ln_kyc_link: "KYC-funded public channels",
  };
  // Findings that couldn't be checked, with why: never shown as "nothing to see" (D62).
  // Kinds that share a name (clearnet and hybrid are both announced addresses) print once.
  function lnUnavailableHTML(L) {
    const seen = new Set(), items = [];
    for (const u of asList(L.unavailable)) {
      if (!u || !hasOwn(LN_FINDING_NAMES, u.kind) || typeof u.reason !== "string" || !u.reason) continue;
      const name = LN_FINDING_NAMES[u.kind];
      if (seen.has(name)) continue;
      seen.add(name);
      items.push(`${name} — ${esc(u.reason)}`);
    }
    return items.length ? `<p class="note">Not checked: ${items.join("; ")}</p>` : "";
  }
  // The node's addresses and channels in one line (pure): kinds and counts only, never an address.
  function lnFactsText(L) {
    const parts = [];
    const a = L.announced;
    if (a && typeof a === "object") {
      const clear = (Number(a.ipv4) || 0) + (Number(a.ipv6) || 0);
      const onion = Number(a.onion) || 0;
      const other = Number(a.other) || 0;
      if (other > 0) {
        const n = plural2(other, "address", "addresses");
        parts.push(onion > 0
          ? `Your node announces an onion address and ${fmtNum(other)} other ${n} this app can't classify. A name can lead to where it runs.`
          : `Your node announces ${fmtNum(other)} ${n} this app can't classify. A name can lead to where it runs.`);
      }
      if (!clear && !(other > 0) && onion > 0) parts.push("Your node announces only an onion address — an observer can reach it without learning where it runs.");
      else if (!clear && !(other > 0) && !(onion > 0)) parts.push("Your node announces no address.");
    }
    const c = L.channels;
    if (c && typeof c === "object") {
      const open = `Open channels: ${fmtNum(c.public)} public · ${fmtNum(c.private)} private`;
      if (c.taproot == null) parts.push(`${open}. Your node does not report whether its channels are Taproot.`);
      else parts.push(`${open} · ${fmtNum(c.taproot)} Taproot.`);
    }
    return parts;
  }
  function lnPrivacyHTML(L, all) {
    if (!L || typeof L !== "object") return "";
    const rawFindings = asList(L.findings);
    const fkeys = uniqueKeys(rawFindings, f => `ln-${findingIdentity(f)}`);
    const findings = rawFindings.map((f, i) => lnFindingHTML(f, fkeys[i])).filter(Boolean);
    const advice = asList(L.advice).map(a => lnAdviceHTML(a, all)).filter(Boolean);
    const facts = lnFactsText(L).map(t => `<p class="stat-line">${esc(t)}</p>`).join("");
    const notChecked = lnUnavailableHTML(L);
    const unchecked = Number(L.invoices_unchecked) || 0;
    const unclear = Number(L.announced?.other) > 0;
    return `<section aria-labelledby="h-pv-ln"><h2 id="h-pv-ln">Your Lightning node</h2>
      <p class="hint">What someone watching the Lightning network or the chain could learn about your node — worked out on this device from what your node already shares with this app.</p>
      ${facts}
      ${findings.length ? `<ul class="pv-list">${findings.join("")}</ul>` : (notChecked || unclear ? "" : `<p class="msg">Nothing an observer could learn about your node stands out.</p>`)}
      ${notChecked}
      ${unchecked ? `<p class="note">${esc(lnPlural(unchecked, "older invoice"))} ${unchecked === 1 ? "hasn't" : "haven't"} been checked for route hints yet. <b>Rescan from scratch</b> (Settings → Data) fetches ${unchecked === 1 ? "it" : "them"} again.</p>` : ""}
      ${advice.length ? `<h3>What you can do</h3><ol class="pv-list advice">${advice.join("")}</ol>` : ""}</section>`;
  }
  // The whole tab (pure over S): the summary, the group cards, the advice.
  function privacyTabHTML() {
    const P = S.privacy;
    if (!P.coins) return P.error ? "" : `<p class="msg">Working out your coins' privacy…</p>`;
    const all = privacyCoins(P, S.p);
    if (!all.size) return `<p class="msg">You hold no coins yet. Once you do, this tab shows what someone reading the blockchain could link between them.</p>`;
    // The groups, keeping only coins the report lists.
    const groups = P.groups.map(g => ({ ...g, coins: g.coins.filter(r => all.has(r)) }));
    const list = [...all.values()];
    const maxV = Math.max(0, ...list.map(x => known(x.u.value) ? Number(x.u.value) : 0));
    const named = groups.filter(g => g.letter && g.coins.length);
    const idx = adviceIndex(P.advice, groups, P.groupOf);
    const closeStopped = P.closeInTimeTruncated
      ? `<p class="note">Close-in-time analysis reached its limit, so the pairs and counts shown may be incomplete.</p>`
      : "";
    // Actions first, then the evidence: each finding is said once, in What you can do; the
    // cards hold the facts and point back to it.
    return `${privacySummaryHTML(list, groups, all, P.advice)}${closeStopped}
      ${adviceHTML(P.advice, groups, all)}
      ${whoKnowsHTML(list, P)}
      <section aria-labelledby="h-pv-groups"><h2 id="h-pv-groups">Evidence — coins an observer could link</h2>
        <p class="hint">Each card is a group of coins an observer could link to one owner; the line between two coins says why. Letters follow the oldest coin of each group. A coin's dot is its origin: K (KYC), N (non-KYC), ? (unknown).${S.hide ? " Amounts and labels are hidden; each coin shows its address and origin." : ""}</p>
        <div class="gcards">${named.map(g => groupCardHTML(g, all, maxV, groups, idx.byGroup)).join("")}${looseCardHTML(groups, all, maxV, undefined, idx.byGroup)}</div>
      </section>
      ${fingerprintsHTML(P.wallets, idx.byWallet)}
      ${lnPrivacyHTML(P.lightning, all)}`;
  }
  function renderPrivacy() {
    showError("privacy-error", S.privacy.error && `Couldn't work out your coins' privacy: ${S.privacy.error}`);
    $("privacy-body").innerHTML = privacyTabHTML();
  }
  // Open or close a coin's notes on the Privacy tab (one at a time).
  function togglePrivacyCoin(ref) {
    if (!S.privacy.coins?.has(ref)) return;
    S.privacy.open = S.privacy.open === ref ? null : ref;
    renderPrivacy();
  }
  // Open or close the full list of transactions of one link line; focus stays on its button.
  function toggleLinkList(id) {
    const L = S.privacy.links;
    if (L.has(id)) L.delete(id); else L.add(id);
    renderPrivacy();
    $(`${id}-btn`)?.focus();
  }
  // An item's coin: show its row (opening the fold it is in) and move the focus to it.
  function showPrivacyCoin(ref) {
    if (!S.privacy.coins?.has(ref)) return;
    const g = S.privacy.groups[S.privacy.groupOf.get(ref)];
    if (g && !g.letter) S.fold.add("gc-none-more"); else S.privacy.reveal.add(ref);
    renderPrivacy();
    const b = $(`pvb-${ref.replace(":", "-")}`);
    b?.scrollIntoView?.({ block: "center" });
    b?.focus();
  }
  // "↑ 3" on an evidence card: move to item 3 of What you can do (opening the fold it is in).
  function showAdvice(n) {
    if (n > ADVICE_SHOWN && !S.fold.has("adv-more")) { S.fold.add("adv-more"); renderPrivacy(); }
    const h = $(`adv-${n}`);
    h?.scrollIntoView?.({ block: "center" });
    h?.focus();
  }
  // "Fingerprint: Savings" in a piece of advice: move to that wallet's card.
  function showFingerprint(wallet) {
    const h = $(`fp-${wallet}`);
    h?.scrollIntoView?.({ block: "center" });
    h?.focus();
  }
  // "group A" in a piece of advice: move to that group's card.
  function showGroupCard(letter) {
    const h = $(`gc-${letter}`);
    h.scrollIntoView?.({ block: "center" });
    h.focus();
  }

