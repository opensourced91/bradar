  // ---------- Receive (no amounts on this tab) ----------
  // The wallets Receive offers (pure): not your node's (it only sees payments to addresses it
  // derived itself), not a change-only one. A summary without the flag counts as offered.
  const receiveWallets = p => (p?.wallets || []).filter(w => w.receive !== false);
  function receiveWallet() {
    const ws = receiveWallets(S.p);
    return ws.find(w => w.id === S.recv.wallet) || ws[0] || null;
  }
  function renderReceive() {
    const ws = receiveWallets(S.p);
    const current = receiveWallet();
    $("recv-wallets").hidden = !ws.length;
    $("recv-card").hidden = !ws.length;
    $("recv-node").hidden = !(S.p?.wallets || []).some(w => w.node);
    $("recv-none").hidden = !!ws.length || !(S.p?.wallets || []).length || !$("recv-node").hidden;
    $("recv-wallets").innerHTML = ws.map(w =>
      `<button type="button" data-wallet="${esc(w.id)}" aria-pressed="${current && w.id === current.id}">${esc(walletLabel(w.name, w.wallet))}</button>`).join("");
    $("recv-multisig").hidden = !(current && current.multisig);
    const d = shownReceive();
    if (d) {
      let i = 0; // alternate the shade across lines, group by group
      $("recv-address").innerHTML = addressLines(d.address).map(line =>
        `<span class="addr-line">${line.map(g => `<span class="${i++ % 2 ? "alt" : ""}">${esc(g)}</span>`).join(" ")}</span>`).join(" ");
      $("recv-index").textContent = `Receive address #${d.index}` +
        (d.index >= d.max_index ? " · the last one before the gap limit" : "");
    } else {
      $("recv-address").textContent = S.recv.error ? "" : (ws.length ? "Loading…" : "");
      $("recv-index").textContent = "";
    }
    // Not checked with your node (never, or since the last disconnection): the history may be
    // missing a payment, so the address may already have been used. A paid address keeps its notice.
    $("recv-unchecked").hidden = !d || (livePhase() === "live" && S.recv.checked);
    $("recv-paid").hidden = !d || !S.recv.paid;
    $("recv-copy").disabled = !d;
    $("recv-copy-uri").disabled = !d;
    $("recv-next").disabled = !d || d.index >= d.max_index;
    showError("recv-error", S.recv.error);
    // The optional label sits behind a button: this screen is shown to the person paying.
    $("recv-lbl").hidden = !d || S.hide;
    const open = !!d && S.recv.editing && !S.hide;
    $("recv-lbl-add").hidden = open;
    $("recv-lbl-add").textContent = d && d.label ? "Edit label" : "Add label";
    $("recv-lbl-edit").hidden = !open;
    const list = $("recv-lbl-source-list");
    if (list) list.innerHTML = sourceOptionsHTML(S.labelSources.names);
    // Like every label editor: a counter, and Remove only when there is a label — the button
    // never shows its text (this screen faces the payer).
    $("recv-lbl-remove").hidden = !(open && d.label);
    syncQr();
  }
  // The address Receive shows: the server's answer, if it is for the wallet picked.
  function shownReceive() {
    const current = receiveWallet();
    const d = S.recv.data;
    return d && current && d.wallet === current.id ? d : null;
  }

  // The QR code (D51). An <img src="/api/…"> would send the cookie but not the page key (a 401,
  // a broken image), so it is fetched through api() and shown from an object URL of the answer.
  // Only on Receive, only for the address shown: never another address's code next to it.
  const qrKey = d => `${d.wallet}/${d.index}`;
  // Fetch what's missing (Receive on screen, an address without its code), then show it.
  function syncQr() {
    const d = shownReceive();
    if (d && shownView() === "receive" && S.qr.key !== qrKey(d)) loadQr(d);
    else if (!d && S.qr.key) dropQr();
    showQr(d);
  }
  // The image and its failure line, from S.qr — the image only when it is `d`'s code.
  function showQr(d) {
    const mine = !!d && S.qr.key === qrKey(d);
    const img = $("recv-qr");
    if (mine && S.qr.url) {
      if (img.src !== S.qr.url) img.src = S.qr.url; // a re-render doesn't reload it
      img.alt = `QR code of the address ${d.address}`;
      img.hidden = false;
    } else {
      img.hidden = true;
      img.removeAttribute("src");
    }
    $("recv-qr-failed").hidden = !(mine && S.qr.failed);
  }
  // Forget the code on screen and any answer on its way (a new address, Receive left, Lock).
  function dropQr() {
    if (S.qr.url) URL.revokeObjectURL(S.qr.url);
    S.qr = { gen: S.qr.gen + 1, key: null, url: null, failed: false };
    showQr(null);
  }
  async function loadQr(d) {
    dropQr();
    const gen = S.qr.gen;
    S.qr.key = qrKey(d);
    let url = null;
    try {
      const r = await api(`/api/receive/qr?wallet=${encodeURIComponent(d.wallet)}&index=${d.index}`);
      if (r.status === 401) return goHome();
      // Only an SVG from our server becomes the image: anything else is a failure.
      const type = (r.headers.get("Content-Type") || "").split(";")[0].trim().toLowerCase();
      if (r.ok && type === "image/svg+xml") url = URL.createObjectURL(await r.blob());
    } catch (_) { /* the server is gone: the failure line */ }
    if (gen !== S.qr.gen) { // a late answer: another address, or Receive left meanwhile
      if (url) URL.revokeObjectURL(url);
      return;
    }
    S.qr.url = url;
    S.qr.failed = !url;
    showQr(shownReceive());
  }
  function countReceiveLabel() {
    $("recv-lbl-count").textContent = `${charCount($("recv-lbl-input").value)} / ${MAX_LABEL}`;
  }
  function openReceiveLabel() {
    const d = S.recv.data;
    if (!d) return;
    S.recv.editing = true;
    S.recv.gen += 1; // a receive answer on its way must not replace or close the editor
    $("recv-lbl-input").value = cleanLabel(d.label ?? "");
    $("recv-lbl-origin").value = originOf($("recv-lbl-input").value);
    countReceiveLabel();
    showError("recv-lbl-error", "");
    renderReceive();
    syncSource($("recv-lbl-input").value, "recv-lbl", true);
    $("recv-lbl-input").focus();
  }
  async function saveReceiveLabel(remove = false) {
    const d = S.recv.data;
    if (!d) return;
    if (!remove && !commitSourceField("recv-lbl")) {
      $("recv-lbl-source")?.focus();
      return;
    }
    const text = remove ? "" : $("recv-lbl-input").value;
    const saved = await postLabel("addr", d.address, text, "recv-lbl-error");
    if (saved === undefined) return;
    if (S.recv.data === d) d.label = saved;
    closeReceiveLabel();
  }
  // Close the label editor; a live check deferred while it was open runs once typing stops.
  function closeReceiveLabel() {
    S.recv.editing = false;
    renderReceive();
    if (S.recv.pendingCheck) {
      S.recv.pendingCheck = false;
      recheckReceive();
    }
  }
  // Ask again from the address shown (Live arriving, a live change, a label editor closing).
  // A label being typed is not interrupted. When the shown address was checked while Live, keep
  // it if it has just been paid; from the unchecked state a fresh answer replaces it.
  function recheckReceive(keepIfUsed = S.recv.checked) {
    if (S.recv.editing) { S.recv.pendingCheck = true; return; }
    if (shownView() !== "receive" || S.recv.paid) return;
    loadReceive(shownReceive()?.index, keepIfUsed);
  }
  // `keepIfUsed`: the address on screen was checked while Live; if the server now has a later
  // unused one, the shown address was just paid — keep it there and say so. Without it (a visit,
  // Next address, the wallet button, Live arriving from unchecked) the fresh answer replaces it.
  async function loadReceive(index, keepIfUsed = false) {
    const w = receiveWallet();
    if (!w) return;
    const shown = shownReceive();
    const askedLive = livePhase() === "live";
    S.recv.wallet = w.id;
    const gen = ++S.recv.gen;
    S.recv.error = "";
    const q = `wallet=${encodeURIComponent(w.id)}${known(index) ? `&index=${index}` : ""}`;
    try {
      const r = await api(`/api/receive?${q}`);
      if (r.status === 401) return goHome();
      if (!r.ok) {
        const err = new Error((await r.text()) || `error ${r.status}`);
        err.status = r.status;
        throw err;
      }
      const d = await r.json();
      if (gen !== S.recv.gen) return;
      if (keepIfUsed && shown && shown.wallet === d.wallet && d.index !== shown.index) {
        S.recv.paid = true;
        S.recv.checked = true;
        S.recv.error = "";
        renderReceive();
        return;
      }
      S.recv.data = d;
      S.recv.error = "";
      S.recv.editing = false;
      S.recv.paid = false;
      S.recv.checked = askedLive && livePhase() === "live";
    } catch (e) {
      if (gen !== S.recv.gen) return;
      S.recv.error = e.message;
      S.recv.checked = false;
      // A 409 says no unused address is left there: never leave the old one on screen beside
      // the error. Without an index the request was for the first unused one too.
      if (e.status === 409 || !known(index)) {
        S.recv.data = null;
        S.recv.paid = false;
      }
    }
    renderReceive();
  }

