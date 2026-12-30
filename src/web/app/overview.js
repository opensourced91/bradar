  // ---------- Overview ----------
  // Pending transactions come only while the app is Live. Not Live and not connected (offline,
  // or sync stopped) → they are unavailable; still connecting or catching up → they are being
  // checked, which is not "offline". (pure)
  const PENDING_OFFLINE = "Pending transactions unavailable while offline.";
  const PENDING_CHECKING = "Checking pending transactions…";
  // Not following the node: offline, sync stopped, or paused at the address ceiling.
  const STOPPED_PHASES = ["offline", "failed", "too_many_addresses"];
  const disconnected = phase => STOPPED_PHASES.includes(phase);
  const livePhase = () => S.live.down ? null : (S.live.view?.phase ?? null);
  // The pending callout's content (pure): null = nothing to show. `phase` = the engine's,
  // `error` = why it isn't connected.
  function pendingCallout(recent, phase, error = "") {
    if (!recent.loaded) return null;
    if (!recent.available) {
      const why = error ? ` <span class="callout-note">${esc(error)}</span>` : "";
      return disconnected(phase) ? { tone: "off", html: `<span>${PENDING_OFFLINE}</span>${why}` } : null;
    }
    const pending = recent.pending;
    if (!pending.length) return null;
    let incoming = 0, outgoing = 0;
    for (const p of pending) {
      if (p.net > 0) incoming += p.net; else outgoing += p.net;
    }
    const parts = [];
    if (incoming) parts.push(`<span class="in">Incoming ${amt(incoming, { signed: true })}</span>`);
    if (outgoing) parts.push(`<span class="out">Outgoing ${amt(outgoing, { signed: true })}</span>`);
    const n = pending.length;
    return { tone: "pending", html:
      `<a href="#activity" class="callout-link" id="pending-callout-link"><b>${n} pending transaction${n === 1 ? "" : "s"}</b>` +
      `${parts.length ? " · " + parts.join(" · ") : ""}` +
      `<span class="callout-note">Unconfirmed until mined — view in Activity</span></a>` };
  }

  // The total's two parts (pure): Lightning's says when its balance isn't known, so it isn't in
  // the total, and how old it is once the node stops answering.
  function totalSplitHTML(p, v) {
    const ln = lnOwned(v);
    const old = known(ln) && ["offline", "refused"].includes(v?.state) && known(v?.last_contact)
      ? ` <span class="pending">as of ${esc(fmtDayTime(v.last_contact))}</span>` : "";
    const part = known(ln) ? `Lightning ${amt(ln)}${old}` : "Lightning not included: its balance isn't known";
    return `<span>On-chain ${amt(p.total_confirmed)}</span><span class="sep" aria-hidden="true">·</span><span>${part}</span>`;
  }
  // What opening and closing channels hold (pure): not in the Lightning part above. An opening
  // channel's coins may still be in the on-chain part, until its funding transaction confirms.
  function totalMovingHTML(v) {
    const parts = [];
    if (v?.balance?.pending_open_local) parts.push(`${satsAmt(v.balance.pending_open_local)} opening`);
    if (v?.pending?.total_limbo) parts.push(`${satsAmt(v.pending.total_limbo)} on their way back`);
    return parts.length ? `<span>Not in the Lightning amount: ${parts.join(" · ")}</span>` : "";
  }
  // The chart's title (pure): with a Lightning node it holds on-chain history only.
  const chartTitle = () => lnConnected() ? "On-chain balance over time" : "Balance over time";

  function renderOverview() {
    const p = S.p;
    // The unified balance (D45): on-chain plus what you hold in Lightning channels, when known.
    const ln = lnOwned(S.ln.view);
    $("total").innerHTML = p
      ? `${amt(Number(p.total_confirmed) + (ln ?? 0), { unit: false })}<span class="unit-big">${unitLabel()}</span>`
      : `<span class="muted">Loading…</span>`;
    const node = lnConnected();
    const split = $("hero-split");
    split.innerHTML = p && node ? totalSplitHTML(p, S.ln.view) : "";
    split.hidden = !split.innerHTML;
    const moving = $("hero-moving");
    moving.innerHTML = p && node ? totalMovingHTML(S.ln.view) : "";
    moving.hidden = !moving.innerHTML;
    $("h-chart").textContent = chartTitle();
    const lnBox = $("ln-overview");
    const lnShown = node;
    lnBox.hidden = !lnShown;
    $("ln-card").innerHTML = lnShown ? lightningCardHTML(S.ln.view, nowSec()) : "";
    const callout = pendingCallout(S.recent, livePhase(), S.live.view?.error);
    const box = $("pending-callout");
    box.hidden = !callout;
    box.className = `callout${callout ? " t-" + callout.tone : ""}`;
    box.innerHTML = callout ? callout.html : "";
    $("wallet-cards").innerHTML = p ? walletCardsHTML(p) : "";
    $("recent").innerHTML = recentHTML();
  }

  // One compact card per wallet (pure), a link to Coins filtered to that wallet: the whole name,
  // the type on its own line under it, the balance with its share of the total (with a Lightning
  // node, of the on-chain total), "N coins · pending …" on one line, a thin share bar. Hidden
  // amounts mask the balance, the share and the bar alike. A share is exact at the ends: one that
  // would print as 0% reads <0.1%, and one below the whole that would print as 100% reads >99%
  // (the bar keeps its width).
  function walletCardsHTML(p) {
    if (!p.wallets.length) return `<p class="msg">No wallets configured.</p>`;
    const total = Number(p.total_confirmed) || 0;
    const scope = lnConnected() ? "on-chain" : "total";
    return p.wallets.map((w, i) => {
      const coins = p.utxos.filter(u => u.wallet === w.wallet).length;
      const share = total > 0 ? (Number(w.confirmed) / total) * 100 : 0;
      const pct = share === 0 ? "0" : share === 100 ? "100"
        : share.toFixed(1) === "0.0" ? "<0.1"
        : share < 100 && share.toFixed(0) === "100" ? ">99"
        : share.toFixed(share >= 10 ? 0 : 1);
      const shareText = S.hide ? "" :
        `<span class="wshare">${pct}%<span class="sr"> of ${scope}</span></span>`;
      const bar = S.hide ? "" :
        `<svg class="share" viewBox="0 0 100 2" preserveAspectRatio="none" aria-hidden="true" focusable="false">` +
        `<rect class="share-bg" width="100" height="2" rx="1"/><rect class="share-fg" width="${share.toFixed(2)}" height="2" rx="1"/></svg>`;
      const pending = w.unconfirmed
        ? ` · <span class="pending">pending ${amt(w.unconfirmed, { signed: true, unit: false })}</span>` : "";
      const name = walletLabel(w.name, w.wallet);
      const href = WALLET_ID.test(String(w.id)) ? coinsHref(w.id) : "#coins";
      const cardId = `wcard-${idSafe(WALLET_ID.test(String(w.id)) ? w.id : `w${i}`)}`;
      return `
        <a class="wcard" id="${esc(cardId)}" href="${href}">
          <div class="wcard-head wcard-name"><span class="wname">${esc(name)}</span><span class="kind">${esc(w.kind)}</span></div>
          <div class="wbal"><span>${amt(w.confirmed)}</span>${shareText}</div>
          <div class="wmeta">${coins} coin${coins === 1 ? "" : "s"}${pending}</div>
          ${bar}
          <span class="wlink">Coins<span class="sr"> of this wallet</span> <span aria-hidden="true">→</span></span>
        </a>`;
    }).join("");
  }

  // A row's title and type (pure): the label when there is one — the type then moves to the
  // second line — else the type, exactly as without labels.
  function rowTitle(t) {
    const type = esc(channelWord(t.channel) ?? TX_TYPES[t.type] ?? t.type);
    if (!t.label) return { title: `<span class="tx-type">${type}</span>`, typePrefix: "" };
    return { title: labelHTML(t.label.text, "tx-label", t.label.inherited), typePrefix: `${type} · ` };
  }

  function recentHTML() {
    if (S.recent.error) return `<p class="msg">Couldn't load recent activity: ${esc(S.recent.error)}</p>`;
    if (!S.recent.loaded) return `<p class="msg">Loading…</p>`;
    const rows = S.recent.pending.map(t => ({ ...t, pendingRow: true }))
      .concat(S.recent.items).slice(0, RECENT);
    if (!rows.length) return `<p class="msg">No activity yet — it appears as the app catches up with your node.</p>`;
    return `<ul class="txs compact">${rows.map((t, i) => {
      // A Lightning payment (D58: the merged feed): its row opens Activity's Lightning rows.
      if (t.source === "lightning") {
        const d = lnDir(t);
        const flight = t.status === "in_flight" ? `<span class="pending">In flight</span> · ` : "";
        return `<li><a class="tx-row" id="recent-ln-${esc(idSafe(t.cursor || String(i)))}" href="#activity?source=lightning">
          <span class="tx-ico ${d === "failed" ? "self" : d}">${ICONS[d === "failed" ? "out" : d]}</span>
          <span class="tx-main"><span class="tx-type">${lnKindText(t)}</span><span class="tx-sub">${flight}${lnSubText(t, S.ln.view, fmtDay)}</span></span>
          <span class="tx-wallets">Lightning</span>
          <span class="tx-amt ${d}">${lnAmt(t.amount_msat, d)}</span></a></li>`;
      }
      const dir = dirOf(t.type);
      const when = t.pendingRow ? `Pending · first seen ${esc(fmtDayTime(t.first_seen))}`
                                : esc(t.time ? fmtDay(t.time) : `block ${fmtNum(t.height)}`);
      const head = rowTitle(t);
      return `<li><a class="tx-row" id="recent-tx-${esc(t.txid)}" href="#activity?tx=${esc(t.txid)}">
        <span class="tx-ico ${dir}">${ICONS[dir]}</span>
        <span class="tx-main">${head.title}<span class="tx-sub">${head.typePrefix}${when}</span></span>
        <span class="tx-wallets">${t.wallets.map(id => esc(walletName(id))).join(", ")}</span>
        <span class="tx-amt ${dir}">${amt(t.net, { signed: true })}</span></a></li>`;
    }).join("")}</ul>`;
  }

  // ---------- balance-over-time chart (inline SVG; hover tooltips) ----------
  const CH = { w: 820, h: 260, ml: 92, mr: 16, mt: 16, mb: 34 };
  // "Nice" ticks for the balance axis (pure): a step of 1, 2 or 5 × 10ⁿ sats — which is also
  // 1, 2 or 5 × 10ⁿ in BTC — giving three to seven intervals from 0 to at least `max`.
  function niceTicks(max) {
    const m = Math.max(Number(max) || 0, 1);
    const raw = m / 4;
    const pow = Math.pow(10, Math.floor(Math.log10(raw)));
    const f = raw / pow;
    const step = Math.max(1, (f < 1.5 ? 1 : f < 3 ? 2 : f < 7 ? 5 : 10) * pow);
    let top = Math.ceil(m / step) * step;
    if (top < m * 1.02) top += step; // headroom: the line never sits on the top edge
    const ticks = [];
    for (let v = 0; v <= top + step / 2; v += step) ticks.push(v);
    return { step, top, ticks };
  }
  // A tick value in the current unit, with just the decimals its step needs (pure).
  function fmtAxis(sats, step) {
    if (S.hide) return MASK;
    const v = Number(sats);
    if (!isFinite(v)) return "";
    if (v === 0) return "0";
    if (S.unit === "sats") return group3(String(Math.round(v)));
    const dec = Math.min(8, Math.max(0, 8 - Math.floor(Math.log10(Math.max(step, 1)) + 1e-9)));
    return (v / 1e8).toLocaleString("en-US", { minimumFractionDigits: dec, maximumFractionDigits: dec });
  }
  // Date ticks (pure): `n` evenly spaced labels from `t0` to `t1`; with the year whenever the
  // range spans more than one calendar year, so "Mar 28" is never ambiguous.
  function dateTicks(t0, t1, n) {
    const year = u => new Date(u * 1000).getFullYear();
    const withYear = year(t0) !== year(t1);
    const out = [];
    for (let i = 0; i < n; i++) {
      const t = n > 1 ? t0 + (t1 - t0) * i / (n - 1) : t0;
      out.push({ t, label: withYear ? fmtDay(t) : fmtShortDate(t) });
    }
    return out;
  }

  // The chart in words for screen readers (pure): its title, and where it starts, its highest
  // point and where it is now. Amounts are masked when hidden, worded as such.
  function chartText(pts) {
    const title = chartTitle();
    const amount = v => S.hide ? "amount hidden" : `${amtText(v)} ${unitLabel()}`;
    const top = pts.reduce((a, b) => (b[1] > a[1] ? b : a));
    const first = pts[0], last = pts[pts.length - 1];
    return `${title}: ${amount(first[1])} on ${fmtDay(first[0])}; highest ${amount(top[1])} on ${fmtDay(top[0])}; ${amount(last[1])} since ${fmtDay(last[0])}`;
  }

  function renderChart(data) {
    const box = $("chart");
    const pts = (Array.isArray(data) ? data : [])
      .filter(p => Array.isArray(p) && p.length >= 2)
      .map(p => [Number(p[0]), Number(p[1])])
      .filter(p => isFinite(p[0]) && isFinite(p[1]));
    if (!pts.length) {
      box.innerHTML = `<p class="msg">No history yet — it fills in as the app catches up with your node.</p>`;
      return;
    }
    const { w, h, ml, mr, mt, mb } = CH;
    const x0 = ml, x1 = w - mr, y0 = mt, y1 = h - mb;
    const ts = pts.map(p => p[0]), vs = pts.map(p => p[1]), n = pts.length;
    const xMin = ts[0];
    const xMax = Math.max(ts[n - 1], nowSec(), xMin + 1); // hold the balance to "now"
    const xSpan = xMax - xMin;
    const axis = niceTicks(Math.max(...vs));
    const yTop = axis.top;
    const X = t => x0 + (t - xMin) / xSpan * (x1 - x0);
    const Y = v => y1 - (v / yTop) * (y1 - y0);
    let grid = "", labels = "";
    for (const v of axis.ticks) {
      const y = Y(v).toFixed(1);
      grid += `<line x1="${x0}" y1="${y}" x2="${x1}" y2="${y}"/>`;
      labels += `<text x="${x0 - 8}" y="${(Number(y) + 3.5).toFixed(1)}" text-anchor="end">${esc(fmtAxis(v, axis.step))}</text>`;
    }
    const xTicks = dateTicks(xMin, xMax, Math.min(5, Math.max(2, n)));
    xTicks.forEach(({ t, label }, i) => {
      const anchor = i === 0 ? "start" : i === xTicks.length - 1 ? "end" : "middle";
      labels += `<text x="${X(t).toFixed(1)}" y="${(y1 + 18).toFixed(1)}" text-anchor="${anchor}">${esc(label)}</text>`;
    });
    let d = `M ${X(ts[0]).toFixed(1)} ${Y(vs[0]).toFixed(1)}`;
    for (let i = 1; i < n; i++) {
      d += ` L ${X(ts[i]).toFixed(1)} ${Y(vs[i - 1]).toFixed(1)} L ${X(ts[i]).toFixed(1)} ${Y(vs[i]).toFixed(1)}`;
    }
    d += ` L ${X(xMax).toFixed(1)} ${Y(vs[n - 1]).toFixed(1)}`;
    const area = `${d} L ${X(xMax).toFixed(1)} ${Y(0).toFixed(1)} L ${X(xMin).toFixed(1)} ${Y(0).toFixed(1)} Z`;
    box.innerHTML =
      `<svg viewBox="0 0 ${w} ${h}" role="img" aria-label="${esc(chartText(pts))}" preserveAspectRatio="xMidYMid meet">
        <g class="chart-grid">${grid}</g>
        <path class="chart-area" d="${area}"/>
        <path class="chart-line" d="${d}"/>
        <g class="chart-axis"><line x1="${x0}" y1="${y1}" x2="${x1}" y2="${y1}"/></g>
        <g class="chart-tick">${labels}</g>
        <line class="chart-guide off" id="chart-guide" x1="0" y1="${y0}" x2="0" y2="${y1}"/>
        <circle class="chart-dot off" id="chart-hoverdot" r="3.5"/>
        <rect id="chart-hit" x="${x0}" y="${y0}" width="${x1 - x0}" height="${y1 - y0}" fill="transparent"/>
      </svg>
      <div class="chart-tip" id="chart-tip"></div>`;
    wireChartHover(box, pts.map((p, i) => ({ x: X(ts[i]), y: Y(vs[i]), ts: ts[i], v: vs[i] })));
  }

  function wireChartHover(box, P) {
    const svg = box.querySelector("svg");
    const hit = box.querySelector("#chart-hit");
    const guide = box.querySelector("#chart-guide");
    const dot = box.querySelector("#chart-hoverdot");
    const tip = box.querySelector("#chart-tip");
    if (!svg || !hit || !guide || !dot || !tip) return;
    hit.addEventListener("pointermove", e => {
      const r = svg.getBoundingClientRect();
      const vx = (e.clientX - r.left) / r.width * CH.w;
      let best = P[0], bd = Infinity;
      for (const p of P) { const dd = Math.abs(p.x - vx); if (dd < bd) { bd = dd; best = p; } }
      guide.setAttribute("x1", best.x); guide.setAttribute("x2", best.x);
      dot.setAttribute("cx", best.x); dot.setAttribute("cy", best.y);
      guide.classList.remove("off"); dot.classList.remove("off");
      tip.replaceChildren(Object.assign(document.createElement("span"), { className: "d", textContent: fmtDay(best.ts) }),
        document.createElement("br"), document.createTextNode(`${amtText(best.v)} ${unitLabel()}`));
      const br = box.getBoundingClientRect();
      tip.style.left = `${best.x / CH.w * r.width + (r.left - br.left)}px`; // CSSOM: allowed by the CSP
      tip.style.top = `${best.y / CH.h * r.height + (r.top - br.top)}px`;
      tip.classList.add("show");
    });
    hit.addEventListener("pointerleave", () => {
      guide.classList.add("off"); dot.classList.add("off"); tip.classList.remove("show");
    });
  }

