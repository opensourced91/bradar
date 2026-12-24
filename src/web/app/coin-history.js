  // ---------- History of a coin: the steps it came through, newest first ----------
  // The server sends data only (step kinds, the notes each step added, what a coinjoin gained,
  // the index links between steps); every sentence is written here. A tree (D58): one straight
  // timeline per branch, newest first; a step that spent several coins of yours forks into one
  // column per coin, the largest on the left. Columns have a fixed width (in em, so they follow
  // the zoom); more than fit scroll sideways. The zoom is CSS `zoom` set through CSSOM
  // (`element.style.zoom`), never a style attribute (CSP).
  const TAB_NAMES = { coins: "Coins", privacy: "Privacy" };
  const STEP_ICONS = {
    merge: `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M3 3.5c0 4 4 4.5 5 6.5M13 3.5c0 4-4 4.5-5 6.5V13"/></svg>`,
    mix: `<svg viewBox="0 0 16 16" aria-hidden="true" focusable="false"><path d="M2.5 4.5h3l5 7h3M2.5 11.5h3l5-7h3"/></svg>`,
  };
  const COINJOIN_SHORT = { whirlpool: "Whirlpool", wabisabi: "WabiSabi", generic: "Coinjoin" };
  // One entry per step kind: its icon, its word, an optional detail, the title without a label.
  // A new kind is one more entry.
  const STEP_KINDS = {
    received: { icon: ICONS.in, word: "Received", title: "Received" },
    payment_with_change: { icon: ICONS.out, word: "Payment with change", title: "Sent" },
    spent_together: { icon: STEP_ICONS.merge, word: "Spent together", detail: s => `${fmtNum(s.count)} of your coins`, title: "Sent" },
    consolidation: { icon: STEP_ICONS.merge, word: "Consolidation", detail: s => `${fmtNum(s.count)} coins into one`, title: "Consolidation" },
    to_yourself: { icon: ICONS.self, word: "To yourself", title: "To yourself" },
    coinjoin: { icon: STEP_ICONS.mix, word: "Coinjoin", title: "Coinjoin",
      detail: s => `${COINJOIN_SHORT[s.coinjoin] ?? "Coinjoin"} · ${s.gained === "mixed" ? "mixed" : "not mixed"} · ${fmtNum(s.equal_outputs)} equal outputs` },
    // D48: your node's channels.
    channel_open: { icon: ICONS.out, word: "Channel open", detail: s => `with ${lnPeerText(s.peer)}`, title: "Channel open" },
    from_channel: { icon: ICONS.in, word: "From a channel", detail: s => `with ${lnPeerText(s.peer)}`, title: "From a channel" },
  };
  const stepKind = s => hasOwn(STEP_KINDS, s?.kind) ? STEP_KINDS[s.kind] : { icon: ICONS.self, word: "Transaction", title: "Transaction" };
  const asList = a => Array.isArray(a) ? a : [];

  const HISTORY_MAX = 50; // the server's cap, all branches together
  const ZOOM_STEPS = [0.3, 0.4, 0.5, 0.6, 0.75, 0.9, 1];
  const ZOOM_MIN = 0.3;
  const OVERVIEW_BELOW = 0.75; // below this, a card keeps its kind, date, title and level chip
  // A step's parents (pure): the valid arena indexes it names, at most once each.
  function parentsOf(steps, i) {
    const out = [];
    for (const p of asList(steps[i]?.parents)) {
      if (Number.isInteger(p) && p >= 0 && p < steps.length && p !== i && !out.includes(p)) out.push(p);
    }
    return out;
  }
  // Every step reachable from the coin's own (pure), breadth first — guarded against a malformed
  // or looping list, at most the server's cap.
  function historyReach(h) {
    const steps = asList(h?.steps);
    if (!steps.length) return [];
    const seen = new Set([0]);
    const order = [0];
    for (let k = 0; k < order.length && order.length < HISTORY_MAX; k++) {
      for (const p of parentsOf(steps, order[k])) {
        if (!seen.has(p) && order.length < HISTORY_MAX) { seen.add(p); order.push(p); }
      }
    }
    return order.map(i => ({ i, s: steps[i] }));
  }
  const lostAt = s => asList(s.added).some(n => n?.level === "caution" || n?.level === "exposed");
  const times = n => n === 1 ? "once" : n === 2 ? "twice" : `${fmtNum(n)} times`;
  // How many branches the tree ends in (pure): its leaves, and each cut-off group of coins.
  const branchCount = (reach, steps) => reach.filter(x => !parentsOf(steps, x.i).length || x.s.end).length;
  // The summary sentence (pure): how many transactions and branches, how often privacy was lost
  // and gained.
  function historySummary(reach, steps) {
    const n = reach.length;
    const lost = reach.filter(x => lostAt(x.s)).length;
    const gained = reach.filter(x => x.s.gained === "mixed").length;
    const capped = reach.some(x => x.s.end === "older_not_shown");
    const branches = branchCount(reach, asList(steps));
    const across = branches > 1 ? ` in ${fmtNum(branches)} branches` : "";
    const first = capped
      ? `This coin went through more than ${fmtNum(n)} transactions you know of${across}; the ${fmtNum(n)} newest are shown.`
      : `This coin went through ${fmtNum(n)} ${plural2(n, "transaction", "transactions")} you know of${across}.`;
    const join = plural2(gained, "in a coinjoin", "in coinjoins");
    const second = lost && gained ? `It lost privacy ${times(lost)} and gained it back ${times(gained)}, ${join}.`
      : lost ? `It lost privacy ${times(lost)}.`
      : gained ? `It gained privacy ${times(gained)}, ${join}.`
      : "None of them cost it privacy.";
    return `${first} ${second}`;
  }
  const stepDate = s => s.pending ? "Pending" : known(s.time) ? fmtDay(s.time) : "Date unknown";
  const followed = s => asList(s.outputs).find(o => o?.role === "followed");
  const sumOf = xs => xs.reduce((a, x) => a + (known(x.value) ? Number(x.value) : 0), 0);
  // A note a step added, in one line: its badge and the finding's sentence (no Why? here).
  function addedHTML(n, s, id = "hist") {
    if (!n || !hasOwn(FINDINGS, n.kind) || !hasOwn(LEVEL_NAMES, n.level)) return "";
    const f = followed(s);
    const d = { inputs: asList(s.inputs).map(c => ({ vin: c.n })), outputs: asList(s.outputs).map(c => ({ vout: c.n, value: c.value })), origin: f?.origin };
    const text = FINDINGS[n.kind].text({ ...n, outputs: f ? [f.n] : [], inputs: [] }, d, `${id}-${n.kind}`);
    return `<li class="pv-line">${badgeHTML(n.level)}<span class="pv-text">${text}</span></li>`;
  }
  // The notes a step added: the two most serious, the rest behind one click (the long-lists
  // rule; the server sends them most serious first).
  const addedListHTML = (s, i) => {
    const items = byLevel(asList(s.added)).map(n => addedHTML(n, s, `hist-n-${i}`)).filter(Boolean);
    if (!items.length) return "";
    const f = foldMore(items, 2, "notes", `hist-n-${i}`);
    return `<div class="st-added"><p class="st-k">Added</p><ul class="pv-list">${f.items}</ul>${f.more}</div>`;
  };
  // The worst level a step added (pure), for its chip in the overview.
  const stepLevel = s => byLevel(asList(s.added).filter(n => hasOwn(LEVEL_NAMES, n?.level)))[0]?.level ?? null;
  // A label from the server for the history page, escaped, masked when amounts are hidden.
  const histLabel = (text, cls) => !text ? "" : S.hide ? masked(cls) : labelHTML(text, cls, false);
  // The amounts of a step (pure over S): what was paid and what came back, or what arrived.
  function stepAmounts(s) {
    const f = followed(s);
    const v = f && known(f.value) ? amt(f.value) : `<span class="muted">amount unknown</span>`;
    const ext = asList(s.outputs).filter(o => o?.role === "external");
    switch (s.kind) {
      case "received": return `${v} received`;
      case "payment_with_change": case "spent_together": return `paid ${amt(sumOf(ext))} · change ${v}`;
      case "consolidation": return `merged into ${v}`;
      case "to_yourself": return `moved ${v}`;
      case "coinjoin": return `${s.gained === "mixed" ? "mixed coin" : "coin out"} ${v}`;
      case "channel_open": return `into the channel ${amt(s.capacity)} · change ${v}`;
      case "from_channel": return `${v} back from a channel of ${amt(s.capacity)}`;
      default: return v;
    }
  }
  const coinOrigin = c => originKey(c?.origin);
  const originBadge = c => {
    const o = coinOrigin(c);
    return `<span class="st-origin">${originDot({ c: { origin: o, level: null } }, "cdot sm")}${ORIGIN_NAMES[o]}</span>`;
  };
  // What one input or output was in the step (pure), for its details.
  function roleText(c, s, isInput, newest) {
    if (isInput) return c.role === "history" ? "yours — the largest" : c.role === "also_spent" ? "yours" : "someone else's";
    if (c.role === "followed") return newest ? "this coin" : ["payment_with_change", "spent_together"].includes(s.kind) ? "change → next step" : "→ next step";
    if (c.role === "yours") return "yours";
    if (s.kind === "channel_open") return "the channel";
    return s.kind === "coinjoin" ? "another participant's" : ["received", "from_channel"].includes(s.kind) ? "someone else's" : "payment";
  }
  function ioRowHTML(c, s, isInput, newest) {
    const mine = ["history", "also_spent", "followed", "yours"].includes(c.role);
    const value = known(c.value) ? amt(c.value) : `<span class="muted">amount unknown</span>`;
    const where = c.address ? `<code title="${esc(c.address)}">${esc(shortAddr(c.address))}</code>` : `<span class="muted">no address</span>`;
    return `<li><span class="io-val">${value}</span> ${where} <span class="tag${mine ? " mine" : ""}">${esc(roleText(c, s, isInput, newest))}</span></li>`;
  }
  function stepDetailHTML(st, newest) {
    const s = st.s;
    const fee = known(s.fee) ? `Fee <b>${esc(feeText(s.fee))}</b> · rate <b>${esc(feeRate(s.fee, s.vsize) ?? RATE_UNKNOWN)}</b>` : "Fee unknown";
    const tx = TXID.test(s.txid) ? `<a class="link" href="#activity?tx=${s.txid}">View in Activity</a>` : "";
    return `<div class="st-io">
        <div><h4>Coins in</h4><ul>${asList(s.inputs).map(c => ioRowHTML(c, s, true, newest)).join("")}</ul></div>
        <div><h4>Coins out</h4><ul>${asList(s.outputs).map(c => ioRowHTML(c, s, false, newest)).join("")}</ul></div>
      </div><p class="st-facts">${fee}${s.kind === "received" ? " (paid by the sender)" : ""} ${tx}</p>`;
  }
  // The coinjoin change you still hold, from a coinjoin step (pure): a Caution and its history.
  function heldChangeHTML(s, from) {
    return asList(s.held_change).map(coinRef).filter(Boolean).map(ref =>
      `<p class="st-held">${badgeHTML("caution")}<span>You also hold this coinjoin's change: it isn't mixed and stays linked to the coins you put in. <a class="link" href="${esc(historyHref(from, ref))}">Show its history</a></span></p>`).join("");
  }
  const txShort = t => TXID.test(t) ? `<a href="#activity?tx=${t}" class="txlink" title="${t}"><span aria-hidden="true">▸ </span>${shortTx(t)}</a>` : "";
  // The coins of yours step `s` spent, grouped by the step that made them (pure): one column per
  // parent, in the server's order (largest first), each with its coins and their total; then
  // the coins not traced (left out by the cap, or unknown).
  function forkColumns(steps, i) {
    const s = steps[i];
    const mine = asList(s.inputs).filter(c => (c?.role === "history" || c?.role === "also_spent") && typeof c.coin === "string");
    const txOf = c => c.coin.split(":")[0];
    const cols = parentsOf(steps, i).map(p => ({ p, coins: mine.filter(c => txOf(c) === steps[p].txid) }));
    const traced = new Set(cols.map(c => steps[c.p].txid));
    const rest = mine.filter(c => !traced.has(txOf(c)));
    return { cols, rest, n: mine.length };
  }
  // A branch's name (pure): 1, 2, … under the coin's own line; 2a, 2b under branch 2; 2a1 …
  function branchName(parent, k, depth) {
    if (!parent) return String(k + 1);
    return depth % 2 === 0 && k < 26 ? `${parent}${String.fromCharCode(97 + k)}` : `${parent}${depth % 2 === 0 ? "." : ""}${k + 1}`;
  }
  // The tag on a branch's first card: which coin(s) of the step it traces, and their amount.
  function branchTagHTML(col, k0, n, top, name) {
    const sum = col.coins.reduce((a, c) => a + (known(c.value) ? Number(c.value) : 0), 0);
    const which = col.coins.length > 1 ? `Coins ${fmtNum(k0 + 1)}–${fmtNum(k0 + col.coins.length)} of ${fmtNum(n)}`
      : top ? `Coin ${fmtNum(k0 + 1)} of ${fmtNum(n)}` : `Coin ${esc(name)}`;
    const largest = top && k0 === 0 && n > 1 ? " · the largest" : "";
    return `<span class="br-tag">${which} · <b>${col.coins.length ? amt(sum, { unit: false }) : ""}</b>${largest}</span>`;
  }
  const dotClass = s => s.gained === "mixed" ? "t-gain" : lostAt(s) ? "t-loss" : "";
  function stepCardHTML(i, s, from, newest, tag, overview) {
    const k = stepKind(s);
    const open = S.hist.open.has(i);
    const id = `st-d-${i}`;
    const origin = s.kind === "received" ? originBadge(followed(s)) : "";
    const detail = k.detail ? `<span class="st-sub">${esc(k.detail(s))}</span>` : "";
    const title = histLabel(s.label, "st-label") || esc(k.title);
    const lvl = stepLevel(s);
    const chip = lvl ? `<span class="st-lvl">${badgeHTML(lvl)}</span>` : "";
    const gained = s.gained === "mixed"
      ? `<p class="st-gain"><span class="gain-pill"><span aria-hidden="true">✓ </span>Gained</span><span>Mixed — linked to nothing before. Everything below stays behind the mix.</span></p>` : "";
    const zoomIn = overview ? ` tabindex="0" data-zoomin="${i}"` : "";
    return `<article class="st-card" id="st-c-${i}" aria-labelledby="st-h-${i}"${zoomIn}>${tag}
        <div class="st-top"><span class="st-kind k-${esc(hasOwn(STEP_KINDS, s.kind) ? s.kind : "other")}">${k.icon}${esc(k.word)}</span>${origin}${detail}${chip}<span class="st-date">${esc(stepDate(s))}</span></div>
        <h3 id="st-h-${i}" class="st-title">${title}</h3>
        <p class="st-amts">${stepAmounts(s)} ${txShort(s.txid)}</p>
        ${addedListHTML(s, i)}${gained}${heldChangeHTML(s, from)}
        <button type="button" class="st-more" id="st-b-${i}" data-st="${i}" aria-expanded="${open}" aria-controls="${id}">${open ? "Hide details" : "Details"}</button>
        <div class="st-detail" id="${id}"${open ? "" : " hidden"}>${stepDetailHTML({ i, s }, newest)}</div>
      </article>`;
  }
  // The coin itself, at the top of the tree (pure over S): label, amount, address, level, and
  // its current notes (the Coins and Privacy tabs' report) — or "Spent".
  function thisCoinHTML(h) {
    const c = h.coin || {};
    const ref = coinRef(`${c.txid}:${c.vout}`);
    const pv = ref ? S.privacy.coins?.get(ref) : null;
    const level = c.spent ? `<span class="tag">Spent</span>` : pv && hasOwn(LEVEL_NAMES, pv.level) ? badgeHTML(pv.level) : pv ? `<span class="muted small">No notes</span>` : "";
    const label = histLabel(c.label?.text, "clabel-text") || `<span class="muted">No label</span>`;
    const notes = !c.spent && pv ? asList(pv.notes).map(n => {
      if (!n || !hasOwn(FINDINGS, n.kind) || !hasOwn(LEVEL_NAMES, n.level)) return "";
      const d = { inputs: [], outputs: [{ vout: c.vout, value: c.value }], origin: pv.origin };
      return `<li class="pv-line">${badgeHTML(n.level)}<span class="pv-text">${FINDINGS[n.kind].text({ ...n, outputs: [c.vout], inputs: [] }, d, `st-this-${c.txid || "coin"}-${n.kind}`)}</span></li>`;
    }).filter(Boolean) : [];
    const now = c.spent ? `<p class="note">Already spent: it has no notes of its own any more.</p>`
      : notes.length ? `<div class="st-added"><p class="st-k">Its notes now</p><ul class="pv-list">${notes.join("")}</ul></div>`
      : pv ? `<p class="note">No privacy notes for this coin now.</p>` : "";
    return `<article class="st-card st-this" aria-labelledby="st-h-coin">
        <div class="st-top"><span class="st-kind k-this">This coin</span>${c.pending ? `<span class="tag pend">pending</span>` : ""}<span class="st-date">${level}</span></div>
        <h3 id="st-h-coin" class="st-title">${label}</h3>
        <p class="st-amts">${known(c.value) ? amt(c.value) : `<span class="muted">amount unknown</span>`} · ${originBadge(c)}${c.address ? ` · <code title="${esc(c.address)}">${esc(shortAddr(c.address))}</code>` : ""}</p>
        ${now}
      </article>`;
  }
  // Where a branch stops (pure over S), under its last step.
  function endHTML(s, cut) {
    if (s.end === "older_not_shown") {
      return `<span class="end-pill">Older steps not shown</span><span class="end-note">${cut ? `${fmtNum(cut)} more ${plural2(cut, "coin", "coins")} of yours. ` : ""}Only the ${fmtNum(HISTORY_MAX)} newest steps are shown.</span>`;
    }
    if (s.end === "channel") {
      return `<span class="end-pill">From a Lightning channel</span><span class="end-note">What happened inside the channel isn't on the chain.</span>`;
    }
    if (s.end !== "outside") return `<span class="end-pill">Nothing known before</span>`;
    // The sender, from the step's label without its origin tag — never while hidden.
    const who = !S.hide && s.label ? withOrigin(cleanLabel(s.label), "").trim() : "";
    return `<span class="end-pill">${who ? `From outside (${esc(who)})` : "From outside — nothing known before"}</span>`;
  }
  // The tree (pure over S): the coin's own line, then for each step that forks one column per
  // coin of yours it spent. A step reached twice is drawn once; the other place gets a small
  // card that points to it. Walked with an explicit stack of columns still to draw, so a
  // malformed list can't run away: every step is drawn at most once.
  function treeHTML(h, from, overview) {
    const steps = asList(h.steps);
    const drawn = new Map(); // step → the name of the branch it is drawn in ("" = the coin's own line)
    // One column: its steps down to a fork or a leaf; returns { lis, fork } as HTML.
    const column = (start, name, depth, tag) => {
      const lis = [];
      let at = start, first = true, fork = "";
      while (at !== null) {
        const s = steps[at];
        const t = first ? tag : "";
        first = false;
        if (drawn.has(at)) {
          const where = drawn.get(at) ? `Coin ${esc(drawn.get(at))}` : "this coin's own line";
          const title = histLabel(s.label, "st-label") || esc(stepKind(s).title);
          lis.push(`<li class="t-same"><span class="rail" aria-hidden="true"></span><button type="button" class="st-card st-same" data-goto="${at}">${t}<span>Same step as in ${where}: <b>${title}</b></span></button></li>`);
          break;
        }
        drawn.set(at, name);
        const { cols, rest, n } = forkColumns(steps, at);
        const forks = cols.length + (s.end && cols.length ? 1 : 0) > 1;
        const card = stepCardHTML(at, s, from, at === 0, t, overview);
        if (!cols.length) {
          lis.push(`<li class="${dotClass(s)}"><span class="rail" aria-hidden="true"></span>${card}<p class="st-end">${endHTML(s, rest.length)}</p></li>`);
          break;
        }
        if (!forks) {
          lis.push(`<li class="${dotClass(s)}"><span class="rail" aria-hidden="true"></span>${card}</li>`);
          at = cols[0].p;
          continue;
        }
        lis.push(`<li class="${dotClass(s)} forks"><span class="rail" aria-hidden="true"></span>${card}</li>`);
        let k0 = 0;
        const branches = cols.map((col, k) => {
          const bname = branchName(name, k, depth + 1);
          const btag = branchTagHTML(col, k0, n, !name, bname);
          k0 += col.coins.length;
          const sub = column(col.p, bname, depth + 1, btag);
          return `<div class="branch"><ol class="tl cont">${sub.lis.join("")}</ol>${sub.fork}</div>`;
        });
        if (s.end) {
          branches.push(`<div class="branch br-cut"><ol class="tl cont"><li><span class="rail" aria-hidden="true"></span><p class="st-end">${endHTML(s, rest.length)}</p></li></ol></div>`);
        }
        fork = `<div class="fork">${branches.join("")}</div>`;
        break;
      }
      return { lis, fork };
    };
    const top = column(0, "", 0, "");
    return `<ol class="tl"><li class="t-this"><span class="rail" aria-hidden="true"></span>${thisCoinHTML(h)}</li>${top.lis.join("")}</ol>${top.fork}`;
  }
  function historyHTML(h, from) {
    if (!h) return `<p class="msg">Loading this coin's history…</p>`;
    const reach = historyReach(h);
    if (!reach.length) return `<p class="msg">No transactions of yours are known for this coin.</p>`;
    const steps = asList(h.steps);
    const c = h.coin || {};
    const ref = coinRef(`${c.txid}:${c.vout}`);
    const pv = ref ? S.privacy.coins?.get(ref) : null;
    const z = S.hist.zoom ?? 1;
    const overview = z < OVERVIEW_BELOW;
    const level = c.spent ? `<span class="tag">Spent</span>` : pv && hasOwn(LEVEL_NAMES, pv.level) ? badgeHTML(pv.level) : "";
    const label = histLabel(c.label?.text, "clabel-text") || `<span class="muted">No label</span>`;
    const branches = branchCount(reach, steps);
    return `<section class="card hist-sum" aria-labelledby="h-hist-sum">
        <h2 id="h-hist-sum">Summary</h2>
        <p class="hs-coin">${originDot({ c: { origin: coinOrigin(c), level: pv?.level ?? null } })}<span class="hs-label">${label}</span>
          <span class="hs-amt">${known(c.value) ? amt(c.value) : ""}</span>${c.address ? `<code>${esc(shortAddr(c.address))}</code>` : ""}${level}</p>
        <p class="lead">${esc(historySummary(reach, steps))}</p>
        <p class="hs-legend"><span class="lg"><span class="lg-dot t-loss" aria-hidden="true"></span>lost privacy</span><span class="lg"><span class="lg-dot t-gain" aria-hidden="true"></span>gained privacy</span><span class="lg"><span class="lg-dot t-this" aria-hidden="true"></span>this coin</span></p>
      </section>
      <section aria-labelledby="h-hist-steps"><h2 id="h-hist-steps">Steps</h2>
        <div class="zoombar" role="group" aria-label="Zoom">
          <span class="hint">Newest at the top${branches > 1 ? ` · ${fmtNum(branches)} branches, the largest coin on the left` : ""}.${S.hide ? " Amounts and labels are hidden." : ""}${overview ? " Click a step to zoom in on it." : ""}</span>
          <span class="zb-right"><button type="button" class="btn-sm" id="z-out" data-zoom="out" aria-label="Zoom out"${z <= ZOOM_MIN ? " disabled" : ""}>−</button><span class="mono z-val" id="z-val" aria-live="polite">${Math.round(z * 100)}%</span><button type="button" class="btn-sm" id="z-in" data-zoom="in" aria-label="Zoom in"${z >= 1 ? " disabled" : ""}>+</button><button type="button" class="btn-sm" id="z-fit" data-zoom="fit">Fit the whole tree</button></span>
        </div>
        <div class="tree-scroll" id="tree-scroll"><div class="tree${overview ? " overview" : ""}" id="hist-tree">${treeHTML(h, from, overview)}</div></div></section>`;
  }
  // The fading right edge: on while there is more to the right (a class, no style attribute).
  function treeEdge() {
    const sc = $("tree-scroll");
    if (!sc || !known(sc.scrollWidth)) return;
    sc.classList.toggle("at-end", sc.scrollLeft + sc.clientWidth >= sc.scrollWidth - 2);
  }
  // The zoom that fits the tree's width in the steps area (pure over the two widths), never
  // above 100 % or below the smallest step; null when either is unknown.
  function fitZoom(treeWidth, areaWidth) {
    if (!(treeWidth > 0) || !(areaWidth > 0)) return null;
    return Math.max(ZOOM_MIN, Math.min(1, Math.floor((areaWidth / treeWidth) * 100) / 100));
  }
  // The tree's natural width (at 100 %): measured with the zoom reset, through CSSOM.
  function treeWidthAt100() {
    const t = $("hist-tree");
    if (!t) return null;
    t.style.zoom = "1";
    return t.scrollWidth;
  }
  // Apply the current zoom through CSSOM, after a render.
  function applyZoom() {
    const t = $("hist-tree");
    if (t) t.style.zoom = String(S.hist.zoom ?? 1);
    treeEdge();
  }
  function setZoom(z, centre) {
    S.hist.zoom = Math.max(ZOOM_MIN, Math.min(1, z));
    renderHistory();
    if (centre !== undefined) focusCard(centre);
  }
  // Bring step `i`'s card into the middle of the view and give it the focus (tabindex -1: it
  // takes the focus without becoming a tab stop).
  function focusCard(i) {
    const card = $(`st-c-${i}`);
    if (!card) return;
    card.scrollIntoView?.({ block: "center", inline: "center" });
    if (card.getAttribute("tabindex") === null) card.setAttribute("tabindex", "-1");
    card.focus();
  }
  function zoomBy(dir) {
    const z = S.hist.zoom ?? 1;
    const next = dir === "in" ? ZOOM_STEPS.find(v => v > z + 0.001) ?? 1 : [...ZOOM_STEPS].reverse().find(v => v < z - 0.001) ?? ZOOM_MIN;
    setZoom(next);
    $(dir === "in" ? (next >= 1 ? "z-out" : "z-in") : (next <= ZOOM_MIN ? "z-in" : "z-out"))?.focus();
  }
  // After a fit, the browser's own measure has the last word: while the zoomed tree still
  // overflows the area (rounding, text that doesn't scale with the zoom), shrink by what's left
  // over — at most three passes.
  function settleFit() {
    for (let k = 0; k < 3; k++) {
      const sc = $("tree-scroll");
      const z = S.hist.zoom ?? 1;
      if (!sc || !(sc.scrollWidth > sc.clientWidth + 1) || z <= ZOOM_MIN) return;
      S.hist.zoom = Math.max(ZOOM_MIN, Math.floor(z * (sc.clientWidth / sc.scrollWidth) * 100) / 100);
      renderHistory();
    }
  }
  function zoomFit() {
    const z = fitZoom(treeWidthAt100(), $("tree-scroll")?.clientWidth);
    setZoom(z ?? 1);
    if (z !== null && z < 1) settleFit();
    $("z-fit")?.focus();
  }
  function renderHistory() {
    if (!S.hist.shown) return;
    const H = S.hist;
    const back = $("history-back");
    back.setAttribute("href", `#${H.from}`);
    back.textContent = `← ${TAB_NAMES[H.from] || "Coins"}`;
    showError("history-error", H.error);
    // Redrawn in place (a step's details, a fold, Hide amounts): the sideways scroll stays.
    const left = $("tree-scroll")?.scrollLeft;
    $("history-body").innerHTML = H.error ? "" : historyHTML(H.data, H.from);
    if (H.error || !H.data) return;
    if (known(left) && left > 0) $("tree-scroll").scrollLeft = left;
    // A tree wider than the steps area opens fitted (once per coin; the zoom then stays).
    if (H.zoom === null) {
      const z = fitZoom(treeWidthAt100(), $("tree-scroll")?.clientWidth);
      H.zoom = 1;
      if (z !== null && z < 1) {
        H.zoom = z;
        $("history-body").innerHTML = historyHTML(H.data, H.from);
        applyZoom();
        settleFit();
        return;
      }
    }
    applyZoom();
  }
  // Open the history of coin `ref` (null: the address held no valid reference), from `tab`.
  function showHistory(tab, ref, focus) {
    const from = TAB_NAMES[tab] ? tab : "coins";
    showView(from, true);
    document.title = "History of a coin · B-Radar";
    const H = S.hist;
    if (H.ref !== ref) { H.open = new Set(); H.data = null; H.zoom = null; }
    H.from = from;
    H.ref = ref;
    H.error = ref ? "" : "That isn't a coin reference — open a coin's history from Coins or Privacy.";
    renderHistory();
    if (focus) $("h-history").focus();
    if (S.stale.pv) loadPrivacy();
    if (ref) loadCoinHistory();
  }
  async function loadCoinHistory() {
    const H = S.hist;
    const gen = ++H.gen;
    const ref = H.ref;
    let data = null, error = "";
    try {
      const r = await api(`/api/privacy/history?coin=${encodeURIComponent(ref)}`);
      if (r.status === 401) return goHome();
      if (r.status === 404) error = "This coin isn't in your history: it may be someone else's, or not seen by your node yet.";
      else if (r.status === 400) error = "That isn't a coin reference — open a coin's history from Coins or Privacy.";
      else if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      else data = await r.json();
    } catch (e) {
      error = `Couldn't work out this coin's history: ${e.message}`;
    }
    if (gen !== H.gen || H.ref !== ref) return;
    H.data = data;
    H.error = error;
    renderHistory();
  }
  // A step's details: open or closed in place; focus stays on its button.
  function toggleStep(i) {
    const O = S.hist.open;
    if (O.has(i)) O.delete(i); else O.add(i);
    renderHistory();
    $(`st-b-${i}`)?.focus();
  }
  // "Same step as in …": show that step's card — at 100 % when zoomed out to the overview.
  function goToStep(i) {
    if ((S.hist.zoom ?? 1) < OVERVIEW_BELOW) setZoom(1, i);
    else focusCard(i);
  }
