  // ---------- Lightning (D45, D62): your LND or Core Lightning node, read-only ----------
  // The unavailable Core Lightning wallet phrase `GET /api/config` and the accounts route return
  // for the on-chain wallet (D62 §7): plain information, not a missing credential permission.
  const LN_CLN_UNAVAILABLE = "unavailable on Core Lightning";
  // Which node kind a config/view describes (absent = LND, for older fixtures and vaults).
  const lnKind = c => c?.kind === "cln" ? "cln" : "lnd";
  const lnCredential = kind => kind === "cln" ? "rune" : "macaroon";
  const lnCredentialTitle = kind => kind === "cln" ? "Rune" : "Macaroon";
  const lnMissingCalls = c => (c?.missing || []).filter(m => !(lnKind(c) === "cln" && String(m) === LN_CLN_UNAVAILABLE));
  // What you hold in Lightning channels (pure), for the Overview total: the node's owned balance
  // (the channel reserve and, for a channel you opened, the commitment fee included), or the
  // local balance when a view has no owned amount; null when unknown.
  const lnOwned = v => {
    const b = v && v.balance;
    const amount = b && (b.owned ?? b.local);
    return known(amount) ? Number(amount) : null;
  };
  const lnShortKey = k => { const t = String(k ?? ""); return t.length > 20 ? `${t.slice(0, 10)}…${t.slice(-6)}` : t; };
  const lnPeer = c => c.peer_alias ? esc(c.peer_alias) : `<code>${esc(lnShortKey(c.remote_pubkey))}</code>`;
  // The connection's state for the status line and the Overview card (pure): { tone, text, note }.
  // Amber for offline / refused / syncing — never red: none of them is an error of yours.
  function lnStatusModel(v, now) {
    if (!v) return { tone: "busy", text: "Loading your Lightning node…", note: "" };
    const contact = known(v.last_contact) ? `last contact ${fmtAgo(now - v.last_contact)}` : "";
    const block = v.node ? `block ${fmtNum(v.node.block_height)}` : "";
    switch (v.state) {
      case "not_configured":
        return { tone: "off", text: "No Lightning node connected", note: "" };
      case "connecting":
        return { tone: "busy", text: "Connecting to your Lightning node…", note: "" };
      case "connected":
        return { tone: "live", text: `Connected${block ? " · " + block : ""}`, note: contact };
      case "syncing":
        return { tone: "warn", text: `Syncing with the chain${block ? " · " + block : ""}`, note: contact };
      case "offline": {
        const left = (v.retry_at ?? now) - now;
        const retry = left > 0 ? `retrying in ${fmtIn(left)}` : "retrying now";
        return { tone: "warn", text: `Offline — ${retry}`, note: [contact, v.error].filter(Boolean).join(" · ") };
      }
      case "refused":
        return { tone: "warn", text: `${lnCredentialTitle(lnKind(v))} refused`, note: v.error || "" };
      default:
        return { tone: "busy", text: "Working…", note: "" };
    }
  }
  // The local/remote bar of a channel (pure): SVG geometry, hidden with the amounts (it shows
  // how the capacity is split).
  function lnBarHTML(local, remote) {
    if (S.hide) return "";
    const l = Number(local) || 0, r = Number(remote) || 0, total = l + r;
    const lw = total > 0 ? (l / total) * 100 : 0;
    return `<svg class="ln-bar" viewBox="0 0 100 4" preserveAspectRatio="none" aria-hidden="true" focusable="false">` +
      `<rect class="ln-bar-remote" width="100" height="4" rx="2"/><rect class="ln-bar-local" width="${lw.toFixed(2)}" height="4" rx="2"/></svg>`;
  }
  // The Overview card (pure): state, what you can send and receive, how many channels. Its
  // payments are in Activity (D58: one home for payments).
  function lightningCardHTML(v, now) {
    const m = lnStatusModel(v, now);
    const b = v.balance;
    const n = (v.channels || []).length;
    const totals = b
      ? `<div class="ln-totals"><div><span class="k">Can send</span>${satsAmt(b.local)}</div><div><span class="k">Can receive</span>${satsAmt(b.remote)}</div></div>` +
        lnBarHTML(b.local, b.remote)
      : "";
    const node = v.node ? `<span class="wname">${esc(v.node.alias || "Your node")}</span>` : `<span class="wname">Your node</span>`;
    const count = v.channels ? `<div class="wmeta">${fmtNum(n)} channel${n === 1 ? "" : "s"}</div>` : "";
    return `<a href="#lightning" class="wcard ln-card t-${m.tone}" id="ln-overview-card">
        <div class="wcard-head">${node}<span class="ln-state">${esc(m.text)}</span></div>
        ${totals}${count}</a>`;
  }

  // ---------- Lightning payments (D46): their rows live in Activity (D58) ----------
  // An amount in msat as sats text (pure): "1,234.567" — decimals only for leftover msat. For
  // the routing fee, always in sats like any fee.
  function lnSatsText(msat) {
    const n = toBig(msat);
    const abs = n < 0n ? -n : n;
    const whole = group3((abs / 1000n).toString());
    const rest = abs % 1000n;
    return rest ? `${whole}.${rest.toString().padStart(3, "0")}` : whole;
  }
  const lnFee = msat => S.hide ? `fee <span class="amt masked"><span aria-hidden="true">${MASK}</span><span class="sr">amount hidden</span></span>`
    : `fee ${lnSatsText(msat)} sats`;
  // A row's direction class: in (received), out (sent), self (to yourself), failed, or note
  // for a deleted invoice whose final state is unknown (its own neutral icon, muted, no sign).
  const lnDir = r => r.status === "failed" ? "failed" : r.status === "deleted_unknown" ? "note"
    : r.kind === "received" ? "in" : r.kind === "self" ? "self" : "out";
  // The amount as HTML in the current unit (pure): green "+" received, "−" sent (never red), no
  // sign to yourself or for a failed payment; masked when hidden. A null amount is unknown and
  // blank, never 0; a known 0 still shows 0.
  const lnAmt = (msat, dir) => known(msat)
    ? msatAmt(msat, dir === "in" ? "+" : dir === "out" ? MINUS : "") : "";
  const LN_KINDS = { sent: "Sent", received: "Received", self: "To yourself" };
  const lnKindText = r => r.status === "failed" ? "Failed payment"
    : r.status === "deleted_unknown" ? "Deleted on the node · final state unknown"
    : esc(word(LN_KINDS, r.kind) || "Payment");
  // A memo (the node's text, untrusted): bidi controls stripped, cut for the row, escaped,
  // isolated — and masked with the amounts, like a label.
  const MEMO_SHOWN = 120;
  function lnMemo(text) {
    if (S.hide) return `<span class="ln-memo">${LABEL_MASK}</span>`;
    const full = cleanLabel(text);
    const chars = [...full];
    const shown = chars.length > MEMO_SHOWN ? `${chars.slice(0, MEMO_SHOWN).join("")}…` : full;
    return `<bdi class="ln-memo" title="${esc(full)}">${esc(shown)}</bdi>`;
  }
  // The node a payment went to (pure): its alias if it is one of your channels' peers, else
  // its short key; your own node for a payment to yourself.
  function lnNodeName(key, v) {
    if (!key) return "";
    if (v && v.node && v.node.pubkey === key) return "your node";
    const peer = ((v && v.channels) || []).find(c => c.remote_pubkey === key && c.peer_alias);
    return peer ? esc(peer.peer_alias) : `<code title="${esc(key)}">${esc(lnShortKey(key))}</code>`;
  }
  // What a row says under its kind (pure): the memo (received, to yourself), the node it went
  // to (sent), "Keysend" and the sender's text when there is one; then the time. `when`
  // formats the date (Recent passes fmtDay, so its dates carry a year).
  function lnSubText(r, v, when = fmtDayTime) {
    const what = r.keysend ? ["Keysend", r.memo ? lnMemo(r.memo) : ""].filter(Boolean).join(" · ")
      : r.memo ? lnMemo(r.memo)
      : r.kind === "sent" && r.destination ? `to ${lnNodeName(r.destination, v)}`
      : "";
    return [what, esc(when(r.time))].filter(Boolean).join(" · ");
  }
  // The Lightning tab's line to its payments (pure), under Balance: where they are, and how far
  // the copy of your node's history is.
  function lnPaymentsLineHTML(v) {
    const h = v && v.history;
    const waiting = v && !h && v.node && (v.state === "connected" || v.state === "syncing") &&
      !lnHistoryStopped(v);
    const progress = h && h.loading
      ? `<p class="stat-line pending" role="status">Loading your history from your node… ${fmtNum(h.payments)} payment${h.payments === 1 ? "" : "s"} and ${fmtNum(h.invoices)} invoice${h.invoices === 1 ? "" : "s"} so far</p>`
      : waiting
      ? `<p class="stat-line pending" role="status">Loading your history from your node…</p>` : "";
    const capped = h && h.capped
      ? `<p class="hint">Only your newest 100,000 payments and 100,000 invoices are kept here; older ones aren't shown.</p>` : "";
    const inexact = h && h.payments_inexact
      ? `<p class="hint">In this history, some payments have no exact amount and aren't listed.</p>` : "";
    const stopped = lnHistoryReasonsHTML(v);
    return `<p class="ln-pay-link"><a class="link" href="#activity?source=lightning">Payments and invoices → Activity</a></p>${stopped}${progress}${inexact}${capped}`;
  }
  // What changes the feed's Lightning rows: the counts, the skipped-amount note and the newest
  // movement (pure).
  const lnPaySig = v => v && v.history ? `${v.history.payments}:${v.history.invoices}:${v.history.payments_inexact ? 1 : 0}:${(v.latest || [])[0]?.cursor ?? ""}:${(v.latest || []).map(r => r.status).join(",")}` : "";
  const LN_HISTORY_LISTS = ["payments", "invoices"];
  const UNAVAILABLE = (v, feature) => ((v && v.unavailable) || []).find(u => u.feature === feature);
  // Every unavailable history reason in the view: one per list a missing call or node error
  // stopped, and another if storing that round failed.
  const lnStoppedCount = v => ((v && v.unavailable) || [])
    .filter(u => LN_HISTORY_LISTS.includes(u.feature)).length;
  const lnHistoryStopped = v => lnStoppedCount(v) > 0;
  const unavailableMessage = reason => `<p class="msg">${esc(reason)}</p>`;
  const unavailableHTML = (v, feature) => {
    const u = UNAVAILABLE(v, feature);
    return u ? unavailableMessage(u.reason) : "";
  };
  // Every stopped history reason in the view, each distinct text once (two failed steps in one
  // round file the same text twice).
  const lnHistoryReasonsHTML = v => {
    const seen = new Set();
    let html = "";
    for (const u of (v && v.unavailable) || []) {
      if (!LN_HISTORY_LISTS.includes(u.feature) || seen.has(u.reason)) continue;
      seen.add(u.reason);
      html += unavailableMessage(u.reason);
    }
    return html;
  };
  const PENDING_KINDS = { opening: "Opening", closing: "Closing", force_closing: "Force-closing", unknown: "Unknown" };
  const CLOSE_TYPES = { COOPERATIVE_CLOSE: "Closed together", LOCAL_FORCE_CLOSE: "Force-closed by you",
    REMOTE_FORCE_CLOSE: "Force-closed by the peer", BREACH_CLOSE: "Breach closed",
    FUNDING_CANCELED: "Funding canceled", ABANDONED: "Abandoned",
    CLOSED_BY_YOU: "Closed by you", CLOSED_BY_PEER: "Closed by the peer",
    CLOSED_AFTER_PROTOCOL_ERROR: "Closed after a protocol error",
    CLOSED_ONCHAIN: "Closed on-chain while offline", CLOSED: "Closed" };
  function lnChannelHTML(c) {
    const flags = [c.active ? "" : `<span class="warn-inline">inactive</span>`, c.private ? `<span class="kind">private</span>` : ""].filter(Boolean).join(" ");
    return `<li class="ln-ch">
        <div class="ln-ch-head"><span class="wname">${lnPeer(c)}</span>${flags ? `<span class="ln-flags">${flags}</span>` : ""}<span class="ln-cap">${satsAmt(c.capacity)}</span></div>
        ${lnBarHTML(c.local, c.remote)}
        <div class="ln-ch-amts"><span><span class="k">Can send</span> ${satsAmt(c.local)}</span><span><span class="k">Can receive</span> ${satsAmt(c.remote)}</span></div>
      </li>`;
  }
  function lnPendingHTML(c) {
    const kind = c.state ? `Unknown (${esc(c.state)})` : esc(PENDING_KINDS[c.kind] ?? c.kind);
    const wait = c.kind === "force_closing" && known(c.blocks_til_maturity)
      ? (c.blocks_til_maturity <= 0
        ? " · your funds can be swept now"
        : ` · your funds can be swept in ${fmtNum(c.blocks_til_maturity)} block${c.blocks_til_maturity === 1 ? "" : "s"}`) : "";
    const approx = c.approximate
      ? ` <span class="muted">(approximate — fees and pending HTLCs aren't counted)</span>` : "";
    const back = c.limbo ? `<span><span class="k">On its way back</span> ${satsAmt(c.limbo)}${approx}</span>` : "";
    return `<li class="ln-ch">
        <div class="ln-ch-head"><span class="wname">${lnPeer(c)}</span><span class="ln-flags"><span class="pending">${kind}</span>${wait}</span><span class="ln-cap">${satsAmt(c.capacity)}</span></div>
        <div class="ln-ch-amts"><span><span class="k">Yours</span> ${satsAmt(c.local)}</span>${back}</div>
      </li>`;
  }
  function lnClosedHTML(c) {
    const height = known(c.close_height) ? `block ${fmtNum(c.close_height)}` : "block unknown";
    return `<li class="ln-ch">
        <div class="ln-ch-head"><span class="wname">${lnPeer(c)}</span><span class="ln-flags">${esc(CLOSE_TYPES[c.close_type] ?? c.close_type)} · ${height}</span><span class="ln-cap">${satsAmt(c.capacity)}</span></div>
        <div class="ln-ch-amts"><span><span class="k">Back to you</span> ${satsAmt(c.settled)}</span></div>
      </li>`;
  }
  // The Lightning tab below the status line (pure).
  function lightningHTML(v) {
    if (!v) return "";
    if (v.state === "not_configured") {
      return `<section class="card"><h2>Connect your Lightning node</h2>
        <p class="hint">See your LND or Core Lightning node's channels, balances and payments next to your on-chain wallets — read over Tor, with a macaroon or rune that can only read.</p>
        <div class="actions"><button type="button" class="btn-primary" data-ln-settings>Open Settings → Node</button></div></section>`;
    }
    const parts = [];
    if (v.node) {
      const n = v.node;
      const facts = [`<span><span class="k">Version</span> ${esc(n.version)}</span>`,
        n.network ? `<span><span class="k">Network</span> ${esc(n.network)}</span>` : "",
        `<span><span class="k">Channels</span> ${fmtNum(n.active_channels)} active · ${fmtNum(n.inactive_channels)} inactive · ${fmtNum(n.pending_channels)} pending</span>`,
        `<span><span class="k">Synced</span> ${n.synced_to_chain ? "chain" : "<span class=\"pending\">not with the chain yet</span>"}${n.synced_to_graph ? " · graph" : ""}</span>`]
        .filter(Boolean).join("");
      const pf = Number.isInteger(v.privacy_findings) && v.privacy_findings >= 0 ? v.privacy_findings : null;
      const pfLine = pf === null ? "" : `<p class="ln-pv"><a class="link" href="#privacy">${pf ? esc(lnPlural(pf, "privacy finding")) : "No privacy findings"} · see Privacy</a></p>`;
      parts.push(`<section class="card"><h2>${esc(n.alias || "Your node")}</h2>
        <p class="ln-key"><code title="${esc(n.pubkey)}">${esc(lnShortKey(n.pubkey))}</code></p>
        <div class="ln-facts">${facts}</div>${pfLine}</section>`);
    }
    const b = v.balance;
    parts.push(`<section class="card"><h2>Balance</h2>${b
      ? `<div class="ln-totals big"><div><span class="k">Can send</span>${satsAmt(b.local)}</div><div><span class="k">Can receive</span>${satsAmt(b.remote)}</div></div>
         ${lnBarHTML(b.local, b.remote)}
         ${b.pending_open_local ? `<p class="stat-line">Opening: ${satsAmt(b.pending_open_local)} more to send once the channels confirm</p>` : ""}
         ${b.unsettled_local || b.unsettled_remote ? `<p class="stat-line">In flight: ${satsAmt(b.unsettled_local)} out · ${satsAmt(b.unsettled_remote)} in</p>` : ""}`
      : unavailableHTML(v, "balance") || `<p class="msg">Not known yet.</p>`}${lnPaymentsLineHTML(v)}</section>`);
    const chans = v.channels;
    // Inactive channels first (they need you), then the largest: 5, the rest folded.
    const chFold = chans && foldMore(chans.slice().sort((a, b) => Number(!b.active) - Number(!a.active) ||
      (Number(b.capacity) || 0) - (Number(a.capacity) || 0)).map(lnChannelHTML), 5, "channels", "ln-ch-more");
    parts.push(`<section class="card"><h2>Channels</h2>${chans
      ? (chans.length ? `<ul class="ln-list">${chFold.items}</ul>${chFold.more}` : `<p class="msg">No open channels.</p>`)
      : unavailableHTML(v, "channels") || `<p class="msg">Not known yet.</p>`}</section>`);
    const pend = v.pending;
    if (pend && pend.channels.length) {
      const limbo = pend.total_limbo ? `<p class="stat-line">On their way back on-chain: ${satsAmt(pend.total_limbo)}</p>` : "";
      parts.push(`<section class="card"><h2>Opening and closing</h2>${limbo}<ul class="ln-list">${pend.channels.map(lnPendingHTML).join("")}</ul></section>`);
    } else if (UNAVAILABLE(v, "pending")) {
      parts.push(`<section class="card"><h2>Opening and closing</h2>${unavailableHTML(v, "pending")}</section>`);
    }
    const closed = v.closed;
    if (closed && closed.length) {
      parts.push(`<section class="card">${detailsHTML("ln-closed", "ln-closed",
        `<h2>Closed channels <span class="muted">(${fmtNum(closed.length)})</span></h2>`,
        `<ul class="ln-list">${closed.map(lnClosedHTML).join("")}</ul>`)}</section>`);
    } else if (UNAVAILABLE(v, "closed")) {
      parts.push(`<section class="card"><h2>Closed channels</h2>${unavailableHTML(v, "closed")}</section>`);
    }
    return parts.join("");
  }
  function renderLnStatus() {
    const box = $("ln-status");
    if (S.ln.error && !S.ln.view) {
      box.className = "callout ln-status t-warn";
      box.textContent = S.ln.error;
      return;
    }
    renderNodeSummaries();
    const m = lnStatusModel(S.ln.view, nowSec());
    box.className = `callout ln-status t-${m.tone}`;
    box.innerHTML = `<b>${esc(m.text)}</b>${m.note ? `<span class="callout-note">${esc(m.note)}</span>` : ""}`;
  }
  function renderLightning() {
    renderLnStatus();
    $("ln-body").innerHTML = lightningHTML(S.ln.view);
  }
  async function loadLightning() {
    const gen = ++S.ln.gen;
    try {
      const r = await api("/api/lightning");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const v = await r.json();
      if (gen !== S.ln.gen) return; // a newer load is under way
      S.ln.view = v;
      S.ln.error = "";
      // The stored history changed (or a node was added / removed): the feed is read again,
      // like after new on-chain transactions — Overview's recent rows and Activity (D58).
      const sig = `${v.state === "not_configured" ? "none" : "node"}:${lnPaySig(v)}`;
      if (S.ln.sig !== null && sig !== S.ln.sig) {
        S.stale.recent = true;
        if (S.tab === "overview") loadRecent();
        onTxsChanged();
      }
      S.ln.sig = sig;
    } catch (e) {
      if (gen !== S.ln.gen) return;
      S.ln.error = `Couldn't read the Lightning state: ${e.message}`;
    }
    refresh("overview", "lightning", "activity");
  }

  // ---------- Settings → Node → Lightning ----------
  // An lndconnect link (pure): lndconnect://<host>:<port>?cert=<base64url DER>&macaroon=… →
  // { host, port, cert (PEM, or ""), macaroon: was one in it } — or null. The macaroon is never
  // read: on Umbrel it is the admin one.
  function parseLndconnect(link) {
    const m = /^lndconnect:\/\/([^/?#:\s]+)(?::(\d{1,5}))?\/?(?:\?([^#\s]*))?$/i.exec(String(link ?? "").trim());
    if (!m) return null;
    const params = new Map();
    for (const part of (m[3] || "").split("&")) {
      const i = part.indexOf("=");
      if (i > 0) params.set(part.slice(0, i), part.slice(i + 1));
    }
    let cert = "";
    if (params.has("cert")) {
      let b64;
      try { b64 = decodeURIComponent(params.get("cert")); } catch (_) { return null; }
      if (!/^[A-Za-z0-9_\-+/]+=*$/.test(b64)) return null;
      b64 = b64.replace(/=+$/, "").replace(/-/g, "+").replace(/_/g, "/");
      while (b64.length % 4) b64 += "=";
      const lines = b64.match(/.{1,64}/g) || [];
      cert = `-----BEGIN CERTIFICATE-----\n${lines.join("\n")}\n-----END CERTIFICATE-----\n`;
    }
    const port = m[2] ? Number(m[2]) : 8080;
    if (!(port >= 1 && port <= 65535)) return null;
    return { host: m[1].toLowerCase(), port, cert, macaroon: params.has("macaroon") };
  }
  function useLndconnect() {
    const input = $("ln-link");
    const parsed = parseLndconnect(input.value);
    input.value = ""; // the link (and the admin macaroon it may carry) leaves the page at once
    const note = $("ln-link-note");
    if (!parsed) { note.textContent = "That isn't an lndconnect link (lndconnect://…)."; return; }
    $("ln-onion").value = parsed.host;
    $("ln-port").value = String(parsed.port);
    if (parsed.cert) $("ln-cert").value = parsed.cert;
    showSaved("lightning", "");
    note.textContent = `Filled in the address${parsed.cert ? ", the port and the certificate" : " and the port"}.` +
      (parsed.macaroon ? " The link's macaroon was ignored: add the one you baked below." : "");
  }
  // The stored node as one line of Settings (pure). "unavailable on Core Lightning" is not a
  // missing call: the node's on-chain wallet has no equivalent there (D62 §7).
  function lnCurrentText(c) {
    if (!c) return "No Lightning node connected.";
    const kind = lnKind(c);
    const n = (c.calls || []).length;
    const missing = lnMissingCalls(c).map(x => String(x).split("/").pop());
    const all = n + missing.length; // the app's calls: allowed + really missing
    const credential = kind === "cln" ? "Core Lightning · rune set" : "LND · macaroon set";
    return `${shortOnion(c.onion)}:${c.port} · ${credential} · ${n} of ${all} calls allowed` +
      (missing.length ? ` (not ${missing.join(", ")})` : "") +
      ` · ${c.cert_pinned ? "certificate pinned" : "any certificate for this onion"}`;
  }
  // The plain advice for a Core Lightning rune that lacks a read: make a new one (pure).
  function lnCurrentNote(c) {
    if (!c || lnKind(c) !== "cln") return "";
    const missing = lnMissingCalls(c).map(String);
    if (!missing.length) return "";
    return `This rune doesn't allow ${missing.join(", ")}. Open Change and create a new rune with the command shown.`;
  }
  function renderLightningSettings() {
    const c = S.cfg.server?.lightning ?? null;
    $("ln-current").textContent = lnCurrentText(c);
    const note = $("ln-current-note");
    note.textContent = lnCurrentNote(c);
    note.hidden = !note.textContent;
    $("ln-mac-name").textContent = S.ln.macaroonName;
    $("ln-remove-hint").textContent = lnKind(c) === "cln"
      ? "Forgets its address, rune and certificate, and deletes the stored payments, invoices and channel transactions copied from it. Nothing changes on your node, and wallets you watch stay in Wallets."
      : "Forgets its address, macaroon and certificate, and deletes the stored payments, invoices and channel transactions copied from it. Nothing changes on your node, and the node's on-chain wallets you watch stay in Wallets.";
    renderBake();
    renderLightningKind();
    renderNodeSummaries();
    renderAccounts();
  }
  // Step 2's one command block: lncli, or the same inside Umbrel's LND container.
  function renderBake() {
    const umbrel = S.bake === "umbrel";
    $("ln-bake-box").hidden = umbrel;
    $("ln-bake-umbrel-box").hidden = !umbrel;
    $("ln-bake-lncli").setAttribute("aria-pressed", String(!umbrel));
    $("ln-bake-umb").setAttribute("aria-pressed", String(umbrel));
  }
  // Settings → Node's form for the selected node kind (pure): LND's lndconnect link, macaroon
  // steps and tls.cert, or Core Lightning's rune command, rune field and server.pem.
  function renderLightningKind() {
    const kind = S.ln.formKind;
    $("ln-kind-lnd").setAttribute("aria-pressed", String(kind === "lnd"));
    $("ln-kind-cln").setAttribute("aria-pressed", String(kind === "cln"));
    $("ln-lnd-link-box").hidden = kind !== "lnd";
    $("ln-cln-address-hint").hidden = kind !== "cln";
    $("ln-lnd-step2").hidden = kind !== "lnd";
    $("ln-cln-step2").hidden = kind !== "cln";
    $("ln-lnd-cred").hidden = kind !== "lnd";
    $("ln-cln-cred").hidden = kind !== "cln";
    $("ln-cert-label").textContent = kind === "cln" ? "Your node's server.pem" : "Your node's tls.cert";
    $("ln-cert-hint").textContent = kind === "cln"
      ? "Core Lightning's clnrest certificate (server.pem). The app then talks only to a node holding this certificate. Without one, any certificate is accepted for this onion address — the onion address itself already proves it is your node. Leave empty to keep the current setting."
      : "The app then talks only to a node holding this certificate. Without one, any certificate is accepted for this onion address — the onion address itself already proves it is your node. Leave empty to keep the current setting.";
    $("ln-port").placeholder = kind === "cln" ? "3010" : "8080";
  }
  // Switch the node kind in the open form: the kind's fields are different, so start its
  // credential and certificate empty (the stored node's are never returned anyway). The port
  // is the stored node's when switching back to its kind, else empty so the kind's default
  // applies (LND 8080, clnrest 3010).
  function setLightningKind(kind) {
    const next = kind === "cln" ? "cln" : "lnd";
    if (S.ln.formKind === next) return;
    S.ln.formKind = next;
    const stored = S.cfg.server?.lightning ?? null;
    $("ln-port").value = stored && lnKind(stored) === next ? String(stored.port ?? "") : "";
    $("ln-link").value = "";
    $("ln-cert").value = "";
    $("ln-mac-hex").value = "";
    $("ln-rune").value = "";
    S.ln.macaroon = ""; S.ln.macaroonName = "";
    $("ln-link-note").textContent = "";
    $("ln-error").textContent = "";
    showSaved("lightning", "");
    closeAsk("ln");
    renderLightningSettings();
  }
  const bakeShown = () => $(S.bake === "umbrel" ? "ln-bake-umbrel" : "ln-bake").textContent;
  const runeCreateText = () => ($("ln-rune-create").textContent || "").trim();
  const hexOf = buf => Array.from(new Uint8Array(buf), b => b.toString(16).padStart(2, "0")).join("");
  const MAX_MACAROON = 4096; // bytes, the server's limit
  async function chooseMacaroon() {
    const f = $("ln-mac-file").files && $("ln-mac-file").files[0];
    $("ln-mac-file").value = "";
    if (!f) return;
    showSaved("lightning", "");
    if (f.size > MAX_MACAROON) { $("ln-error").textContent = "This file is too large to be a macaroon."; return; }
    S.ln.macaroon = hexOf(await f.arrayBuffer());
    S.ln.macaroonName = f.name;
    $("ln-mac-hex").value = "";
    $("ln-error").textContent = "";
    renderLightningSettings();
  }
  function clearLightningForm() {
    for (const id of ["ln-cert", "ln-mac-hex", "ln-link", "ln-rune"]) $(id).value = "";
    S.ln.macaroon = ""; S.ln.macaroonName = "";
    $("ln-link-note").textContent = "";
  }
  // ---------- Settings → Wallets → Watch the node's on-chain wallet (D48) ----------
  // The proposed wallets, flat, in the order the dialog lists them (pure).
  const accWallets = data => asList(data?.proposal?.accounts).flatMap(a => asList(a.wallets));
  // Core Lightning has no watch-only wallet import (D62 §7): say so plainly, never as a missing
  // macaroon permission. The exact phrase is the one the server's `missing` carries.
  const accountsUnavailableHTML = `<div class="ln-missing"><p class="msg">The node's on-chain wallet is unavailable on Core Lightning: Core Lightning doesn't give this app a watch-only descriptor or xpub to import, so there are no accounts to watch here. Your other wallets stay as they are.</p></div>`;
  // The dialog (pure over S and the page's commands). Names from the node are escaped.
  function accountsHTML(acc) {
    const kind = lnKind(S.cfg.server?.lightning);
    if (acc.loading) return `<p class="msg">Reading your node's accounts over Tor…</p>`;
    if (acc.error) return `<p class="callout ln-status t-warn"><b>Couldn't read your node's accounts</b><span class="callout-note">${esc(acc.error)}</span></p>`;
    const data = acc.data;
    if (!data) return kind === "cln" ? accountsUnavailableHTML : "";
    if (data.missing) {
      const missing = String(data.missing);
      if (kind === "cln" && missing === LN_CLN_UNAVAILABLE) return accountsUnavailableHTML;
      if (kind === "cln") {
        return `<div class="ln-missing"><p class="msg">Your rune doesn't allow ${esc(missing)}, so the node's accounts can't be read. Create a new rune with this command on your node and save it in Settings → Node:</p>
          <pre class="cmd">${esc(runeCreateText())}</pre></div>`;
      }
      const bake = esc(($("ln-bake").textContent || "").trim());
      const umbrel = esc(($("ln-bake-umbrel").textContent || "").trim());
      return `<div class="ln-missing"><p class="msg">Your macaroon doesn't allow ${esc(missing.split("/").pop())}, so the node's accounts can't be read. Bake a new macaroon with this command on your node and save it in Settings → Node:</p>
        <pre class="cmd">${bake}</pre><p class="hint">On Umbrel:</p><pre class="cmd">${umbrel}</pre></div>`;
    }
    const p = data.proposal || {};
    let n = -1;
    const items = asList(p.accounts).map(a => {
      const counts = `${fmtNum(a.receive)} receive · ${fmtNum(a.change)} change address${a.change === 1 ? "" : "es"} used`;
      const head = `<div class="ln-acc-head"><b><bdi>${esc(a.name || "Account")}</bdi></b><span class="kind">${esc(a.kind)}</span>` +
        `${a.watch_only ? `<span class="kind">watch-only on your node</span>` : ""}<span class="muted">${esc(a.path || "")}${a.path ? " · " : ""}${counts}</span></div>`;
      if (a.skipped) return `<li class="ln-acc-item">${head}<p class="muted ln-acc-w">${esc(a.skipped)}</p></li>`;
      const wallets = asList(a.wallets).map(w => {
        n += 1;
        const id = `ln-acc-w-${n}`;
        const watched = w.watched_by != null;
        const markable = watched && asList(w.mark).length > 0;
        const box = `<input type="checkbox" id="${id}" data-ln-acc="${n}"${watched && !markable ? " disabled" : acc.ticked.has(n) ? " checked" : ""}>`;
        const state = !watched ? ""
          : markable ? `<span class="tag mine">already watched as <bdi>${esc(w.watched_by)}</bdi> — mark as the node's wallet</span>`
          : `<span class="tag mine">already watched as <bdi>${esc(w.watched_by)}</bdi></span>`;
        return `<p class="ln-acc-w">${box}<label for="${id}"><bdi>${esc(w.name)}</bdi></label>${state}<code title="${esc(w.descriptor)}">${esc(w.descriptor)}</code></p>`;
      }).join("");
      const gap = asList(a.gap).map(g => `<p class="ln-acc-gap">Your node derived ${fmtNum(g.derived)} ${g.chain === "change" ? "change" : "receive"} addresses; set the gap limit to at least ${fmtNum(g.needed)}.</p>`).join("");
      return `<li class="ln-acc-item">${head}${wallets}${gap}</li>`;
    }).join("");
    const gapLine = known(p.gap_needed)
      ? `<p class="ln-acc-gap">The gap limit is ${fmtNum(p.gap_limit)}: with it, the app may not find every coin your node has. <button type="button" class="btn-link" data-ln-gap>Set the gap limit in Settings → Node</button></p>` : "";
    const none = !accWallets(data).length ? `<p class="msg">Nothing to add from your node.</p>` : "";
    return `<ul class="ln-acc-list">${items}</ul>${none}${gapLine}
      <p class="hint">Watched wallets are ordinary wallets: rename them in Settings → Wallets. They are marked as your node's wallet, so Receive leaves them out: take their addresses from your node (for example <code>lncli newaddress p2tr</code>).</p>`;
  }
  function renderAccounts() {
    const acc = S.ln.acc;
    $("ln-acc-body").innerHTML = accountsHTML(acc);
    const addable = accWallets(acc.data).some(accTickable);
    $("ln-acc-save-box").hidden = !addable || !!acc.error || acc.loading;
  }
  async function readAccounts() {
    const acc = S.ln.acc;
    if (acc.loading) return;
    Object.assign(acc, { loading: true, error: "", data: null, ticked: new Set() });
    showSaved("lnacc", "");
    $("ln-acc-error").textContent = "";
    renderAccounts();
    try {
      const r = await api("/api/lightning/accounts");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      acc.data = await r.json();
      // Ticked at first: what isn't watched yet, of accounts your node has used.
      let n = -1;
      for (const a of asList(acc.data?.proposal?.accounts)) {
        for (const w of asList(a.wallets)) {
          n += 1;
          if (accTickable(w) && (w.watched_by != null || (a.receive + a.change) > 0)) acc.ticked.add(n);
        }
      }
    } catch (e) {
      acc.error = e.message;
    } finally {
      acc.loading = false;
      renderAccounts();
    }
  }
  // A proposed wallet can be ticked (pure): not watched yet, or watched by a wallet that doesn't
  // say yet that it is the node's (its `mark`).
  const accTickable = w => w.watched_by == null || asList(w.mark).length > 0;
  // The config save's wallets (pure): the ones in force — those a ticked mark names get its
  // markers — then the ticked proposals not watched yet, with their markers.
  function accountsPreset(server, data, ticked) {
    const marks = new Map();
    accWallets(data).forEach((w, i) => {
      if (ticked.has(i) && w.watched_by != null) for (const m of asList(w.mark)) marks.set(m.id, m);
    });
    const kept = (server?.wallets || []).map(w => {
      const m = marks.get(w.id);
      return { ...savedWallet(w), ...(m ? { source: m.source, chain: m.chain ?? null } : {}) };
    });
    const added = accWallets(data).filter((w, i) => ticked.has(i) && w.watched_by == null)
      .map(w => ({ name: w.name, descriptor: w.descriptor, origin: null, origin_source: null, source: w.source ?? null, chain: w.chain ?? null }));
    return { wallets: kept.concat(added), changes: marks.size + added.length };
  }
  function saveAccounts() {
    const acc = S.ln.acc;
    const preset = accountsPreset(S.cfg.server, acc.data, acc.ticked);
    if (!preset.changes) {
      $("ln-acc-error").textContent = "Tick at least one wallet to watch.";
      return;
    }
    saveSection("lnacc", { wallets: preset.wallets, changes: preset.changes });
  }

  // Remove, in the danger area of Settings → Node: its confirm is the passphrase ask itself.
  function askRemoveLightning() { saveSection("lightning", { lightning: { remove: true } }, "lnrm"); }

