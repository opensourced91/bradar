  // ---------- label editing (Activity details, Coins, Receive) ----------
  // POST one label; the stored text (null = removed), or undefined on failure (shown in
  // `errorId`). Toasts "Label saved" / "Label removed" and refreshes what shows labels.
  // The editor's error line is also kept in S.edit, so a redraw shows it again.
  async function postLabel(kind, ref, text, errorId, edit = null) {
    const say = msg => {
      if (errorId === "lbl-edit-error") {
        if (S.edit !== edit) {
          if (msg) toast(`Label not saved: ${msg}`);
          return;
        }
        S.edit.error = msg || "";
        if ($(errorId) && !S.hide) showError(errorId, msg);
        else if (msg) toast(`Label not saved: ${msg}`);
        return;
      }
      showError(errorId, msg);
    };
    say("");
    try {
      const r = await api("/api/labels", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ type: kind, ref, label: text }),
      });
      if (r.status === 401) { goHome(); return undefined; }
      if (r.status === 404) { say("This isn't one of your transactions, coins or addresses."); return undefined; }
      if (!r.ok) { say((await failure(r)).message); return undefined; }
      const j = await r.json();
      toast(j.label ? "Label saved" : "Label removed");
      S.labels.counts = null;
      afterLabelsChanged();
      return j.label ?? null;
    } catch (e) {
      say(`Couldn't reach the app: ${e.message}`);
      return undefined;
    }
  }
  // Forget the source suggestions (a label change or a wallet save may have changed them).
  function resetLabelSources() {
    S.labelSources = { names: null, loading: false, failed: false };
  }
  // Labels changed: fresh details for what is open, row titles, coins, recent.
  async function afterLabelsChanged() {
    resetLabelSources(); // suggestions may name a new source
    const tx = S.tx;
    const ids = new Set(tx.open);
    tx.details.clear();
    await Promise.all([...ids].map(id => fetchDetail(id).catch(() => null)));
    // The opened transaction goes through the same one-at-a-time read, so a reread already in
    // flight gets one more after it and cannot put the old label back.
    if (tx.focus?.txid) await loadFocus();
    S.stale.recent = true;
    if (S.tab === "overview") loadRecent();
    if (tx.loaded && tx.pages <= 1) await loadTransactions(false, true);
    else { S.stale.tx = true; refresh("activity"); }
    if (S.coins.q) searchCoins();
    await loadPortfolio();
  }
  function rerenderLabels() {
    refresh("activity", "coins");
    // A hidden view can keep the old markup of an editor opened before the user moved to another
    // tab. When another editor opens or one closes, redraw such a view too, so only one editor
    // is ever in the document.
    for (const v of ["activity", "coins"]) {
      if (v !== shownView() && viewHasEditor(v)) draw(v);
    }
  }
  // Keep what is typed in the open label editor (its label, Source field and error lines) in
  // S.edit, so a redraw draws it again. The input and change handlers call this after updating
  // the fields; a draw must not read the old mark-up when another editor is being opened.
  function keepLabelDraft() {
    if (!S.edit) return;
    const input = $("lbl-edit-input");
    if (input && input.isConnected) S.edit.draft = input.value;
    const source = $("lbl-edit-source");
    if (source && source.isConnected) S.edit.source = source.value;
    const err = $("lbl-edit-error");
    if (err && err.isConnected) S.edit.error = err.textContent;
    const sourceErr = $("lbl-edit-source-error");
    if (sourceErr && sourceErr.isConnected) S.edit.sourceError = sourceErr.textContent;
  }
  // Close the open label editor; the focus goes back to the button that opened it.
  function closeLabelEditor() {
    const opener = S.edit && S.edit.opener;
    S.edit = null;
    rerenderLabels();
    if (opener) focusSoon(opener);
  }
  // The KYC source names already used in your labels or as wallet defaults
  // (/api/labels/sources), for the Source fields' suggestions: asked once per change, when
  // KYC is shown; a failure leaves the fields working without suggestions and asks again at
  // the next opening or KYC choice.
  async function loadLabelSources(retry = false) {
    const L = S.labelSources;
    if (L.names !== null || L.loading || (L.failed && !retry)) return;
    L.loading = true;
    L.failed = false;
    let names = null;
    try {
      const r = await api("/api/labels/sources");
      if (r.status === 401) { goHome(); return; }
      if (r.ok) {
        const j = await r.json();
        names = Array.isArray(j && j.sources) ? j.sources.filter(s => typeof s === "string") : [];
      }
    } catch (_) { /* the field works without suggestions */ }
    finally { L.loading = false; }
    if (L === S.labelSources) {
      L.names = names;
      L.failed = names === null;
      if (names !== null) fillSourceLists();
    }
  }
  function fillSourceLists() {
    const html = sourceOptionsHTML(S.labelSources.names);
    for (const id of ["lbl-edit-source-list", "recv-lbl-source-list"]) {
      const el = $(id);
      if (el) el.innerHTML = html;
    }
    for (let i = 0; i < (S.cfg?.draft?.length || 0); i++) {
      const el = $(`w-source-list-${i}`);
      if (el) el.innerHTML = html;
    }
  }
  // "Set origin: KYC" on a coin's note: the label editor of its transaction, in Activity, with
  // Origin preset to KYC — the normal editor, so nothing is saved until Save (and Cancel or
  // Escape drops it).
  function setOriginKyc(txid) {
    if (S.hide || !TXID.test(String(txid))) return;
    S.edit = { kind: "tx", ref: txid, scope: "focus", opener: labelBtnId("tx", txid, "focus"), preset: "kyc" };
    loadLabelSources(true);
    rerenderLabels();
    const target = `#activity?tx=${txid}`;
    if (location.hash === target) { showTab("activity", false); showTxFocus(txid); } else location.hash = target;
  }
  async function labelAction(btn) {
    const act = btn.dataset.labelAct;
    if (act === "edit") {
      S.edit = { kind: btn.dataset.kind, ref: btn.dataset.ref, scope: btn.dataset.scope || "", opener: btn.id || "" };
      rerenderLabels();
      $("lbl-edit-origin").value = originOf($("lbl-edit-input").value);
      syncSource($("lbl-edit-input").value, "lbl-edit", true);
      $("lbl-edit-input").focus();
    } else if (act === "cancel") {
      closeLabelEditor();
    } else if (act === "save" || act === "remove") {
      const edit = S.edit;
      if (act === "save" && !commitSourceField("lbl-edit")) {
        keepLabelDraft();
        $("lbl-edit-source")?.focus();
        return;
      }
      keepLabelDraft();
      const text = act === "save" ? $("lbl-edit-input").value : "";
      const saved = await postLabel(btn.dataset.kind, btn.dataset.ref, text, "lbl-edit-error", edit);
      if (saved !== undefined && S.edit === edit) closeLabelEditor();
    }
  }
  function onLabelInput(e) {
    const t = e.target;
    if (!t) return;
    if (t.id === "lbl-edit-input") {
      clampLabel(t);
      $("lbl-edit-count").textContent = `${charCount(t.value)} / ${MAX_LABEL}`;
      $("lbl-edit-origin").value = originOf(t.value); // a typed tag shows in the selector
      syncSource(t.value, "lbl-edit");
    } else if (t.id === "lbl-edit-source") {
      checkSourceInput(t, "lbl-edit");
    }
    keepLabelDraft();
  }
  // The Origin selector rewrites the tag in the label field (`input`), or says why it can't.
  function applyOrigin(select, input, count, errorId) {
    const prefix = select.id.replace(/-origin$/, "");
    const next = withOrigin(input.value, select.value);
    if (charCount(next) > MAX_LABEL) {
      showError(errorId, `No room for the tag: shorten the label first (${MAX_LABEL} characters at most).`);
      select.value = originOf(input.value);
      syncSource(input.value, prefix);
      return;
    }
    showError(errorId, "");
    input.value = next;
    count.textContent = `${charCount(next)} / ${MAX_LABEL}`;
    syncSource(next, prefix, select.value === "kyc");
  }
  function onOriginChange(e) {
    const t = e.target;
    if (!t) return;
    if (t.id === "lbl-edit-origin") {
      applyOrigin(t, $("lbl-edit-input"), $("lbl-edit-count"), "lbl-edit-error");
    } else if (t.id === "lbl-edit-source") {
      applySourceField(t, "lbl-edit");
    }
    keepLabelDraft();
  }
  // Type-to-search, debounced: one request once typing pauses.
  function debounce(f, ms) {
    let t;
    return () => { clearTimeout(t); t = setTimeout(f, ms); };
  }

  // ---------- Settings → Data → Labels: counts, export, import ----------
  async function loadLabelCounts() {
    try {
      const r = await api("/api/labels");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      S.labels.counts = await r.json();
      S.labels.countsError = "";
    } catch (e) { S.labels.counts = null; S.labels.countsError = e.message; }
    renderLabelsSection();
  }
  const plural = (n, one, many) => `${fmtNum(n)} ${n === 1 ? one : many}`;
  // The summary line (pure).
  function labelStats(c) {
    if (!c) return "";
    return `<b>${plural(c.total, "label", "labels")}</b> on this device · ${plural(c.transactions, "transaction", "transactions")} · ` +
      `${plural(c.coins, "coin", "coins")} · ${plural(c.addresses, "address", "addresses")}`;
  }
  const exportName = (fmt, day) => `bradar-labels-${day}.jsonl${fmt === "age" ? ".age" : ""}`;
  const todayUTC = () => new Date().toISOString().slice(0, 10);
  function renderLabelsSection() {
    const L = S.labels;
    $("lbl-stats").innerHTML = L.counts ? labelStats(L.counts)
      : L.countsError ? `Couldn't count your labels: ${esc(L.countsError)}` : "Loading…";
    const plain = L.fmt === "jsonl";
    $("lbl-fmt-age").checked = !plain;
    $("lbl-fmt-plain").checked = plain;
    $("lbl-fmt-age-l").className = plain ? "" : "on";
    $("lbl-fmt-plain-l").className = plain ? "on" : "";
    $("lbl-plain-warn").hidden = !plain;
    $("lbl-name-age").textContent = exportName("age", todayUTC());
    $("lbl-name-plain").textContent = exportName("jsonl", todayUTC());
    $("lbl-export").textContent = plain ? "Export plain-text labels…" : "Export labels…";
    $("lbl-export-warn").textContent = L.exportWarn;
    $("lbl-export-warn").hidden = !L.exportWarn;
    $("lbl-fname").textContent = L.fileName;
    $("lbl-age-box").hidden = !(L.file && L.age && !L.preview);
    renderPreview();
  }
  // Export… asks for the passphrase (the same inline confirm as every save, D58), then posts.
  function exportLabels() {
    showError("lbl-export-error", "");
    S.labels.exportWarn = "";
    renderLabelsSection();
    const fmt = S.labels.fmt;
    const what = fmt === "age" ? "encrypted with your passphrase" : "as plain text (BIP329) — anyone who gets the file can read it";
    openAsk("lbl", "data", `Export your labels ${what}.`, pass => postExport(fmt, pass), "Export");
  }
  const EXPORT_WARNING_HEADER = "x-labels-export-warning";
  const EXPORT_OVER_LIMIT = "This export is over the import limit (64 MB or 500,000 lines). Keep it; to import it back with this app, split it into smaller files (decrypt it first if it is encrypted).";
  // "" when exported, else the error to show in the confirm.
  async function postExport(fmt, passphrase) {
    const r = await api("/api/labels/export", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ passphrase, format: fmt }),
    });
    if (r.status === 200) {
      const disposition = r.headers?.get?.("content-disposition") || "";
      const m = /filename="([^"]+)"/.exec(disposition);
      S.labels.exportWarn = r.headers?.get?.(EXPORT_WARNING_HEADER) ? EXPORT_OVER_LIMIT : "";
      download(await r.blob(), m ? m[1] : exportName(fmt, todayUTC()));
      renderLabelsSection();
      toast("Labels exported");
      return "";
    }
    if (r.status === 409) return "No labels to export yet.";
    if (r.status === 401) { closeAsk(); goHome(); return ""; }
    return (await failure(r, "Wrong passphrase.")).message;
  }
  // Hand a file to the browser's download (a same-page blob: URL, revoked right after).
  function download(blob, name) {
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 1000);
  }

  const IMPORT_MAX = 64 * 1024 * 1024;
  const AGE_HEADER = "age-encryption.org/v1\n";
  // Does the file start with age's header? (pure)
  function isAge(buf) {
    const b = new Uint8Array(buf, 0, Math.min(buf.byteLength, AGE_HEADER.length));
    return b.length === AGE_HEADER.length && [...AGE_HEADER].every((c, i) => b[i] === c.charCodeAt(0));
  }
  function resetImport() {
    Object.assign(S.labels, { file: null, fileName: "", age: false, preview: null });
    $("lbl-import-pass").value = "";
    $("lbl-file").value = "";
    renderLabelsSection();
  }
  async function chooseImport() {
    $("lbl-imported").textContent = "";
    const f = $("lbl-file").files && $("lbl-file").files[0];
    showError("lbl-import-error", "");
    if (!f) return;
    if (f.size > IMPORT_MAX) { resetImport(); showError("lbl-import-error", "This file is larger than 64 MB."); return; }
    const buf = await f.arrayBuffer();
    $("lbl-file").value = ""; // so choosing the same file again, once corrected, is a change
    Object.assign(S.labels, { file: buf, fileName: f.name, age: isAge(buf), preview: null });
    renderLabelsSection();
    if (S.labels.age) $("lbl-import-pass").focus();
    else previewImport();
  }
  async function previewImport() {
    const L = S.labels;
    const err = "lbl-import-error";
    showError(err, "");
    if (!L.file) return;
    const headers = { "Content-Type": "application/octet-stream" };
    if (L.age) {
      const pass = $("lbl-import-pass").value;
      if (!pass) { showError(err, "Enter the passphrase this file was encrypted with."); $("lbl-import-pass").focus(); return; }
      headers["x-labels-passphrase"] = encodeURIComponent(pass);
    }
    try {
      const r = await api("/api/labels/import", { method: "POST", headers, body: L.file });
      if (r.status === 200) {
        L.preview = await r.json();
        $("lbl-import-pass").value = "";
        renderLabelsSection();
        $("lbl-import-yes")?.focus();
      } else if (r.status === 401) {
        goHome();
      } else {
        const f = await failure(r, "This passphrase doesn't open the file.");
        showError(err, f.message);
        if (f.wrong) $("lbl-import-pass").value = "";
      }
    } catch (e) {
      showError(err, `Couldn't reach the app: ${e.message}`);
    }
  }
  const KIND_WORDS = { tx: "transaction", addr: "address", output: "coin", input: "input", xpub: "wallet key" };
  // How many records an import would write (pure).
  const importCount = p => (p.new || 0) + (p.replace || 0) + (p.details || 0);
  // The preview box (pure): counts, the replacements old → new, the confirm.
  function previewHTML(p) {
    const box = (n, what) => `<div><span class="k">${fmtNum(n)}</span><span class="l">${what}</span></div>`;
    const counts = [box(p.new, "new"), box(p.replace, "replace a label you have"),
      box(p.ignored, "ignored — not in your wallets"), box(p.shortened, "shortened to 255 characters")];
    if (p.details) counts.push(box(p.details, "origin / spendable changes"));
    if (p.unchanged) counts.push(box(p.unchanged, "already the same"));
    // Hide amounts hides labels here too, on both sides (the file's and yours).
    const side = (text, cls) => S.hide ? masked(cls) : `<bdi class="${cls}">${esc(cleanLabel(text))}</bdi>`;
    const rows = (p.replacements || []).map(x =>
      `<tr><td class="what">${esc(KIND_WORDS[x.type] ?? x.type)}</td><td>${side(x.old, "old")} → ${side(x.new, "new")}</td></tr>`).join("");
    const more = p.more_replacements ? `<tr><td class="what"></td><td class="muted">…and ${fmtNum(p.more_replacements)} more</td></tr>` : "";
    const n = importCount(p);
    const go = n
      ? `<button type="button" class="btn-primary" id="lbl-import-yes" data-import="yes">Import ${plural(n, "label", "labels")}</button>`
      : `<span class="muted">Nothing to import: these labels are already here, or not for your wallets.</span>`;
    const early = p.history_complete === false && p.ignored > 0
      ? `<p class="note">Some labels may be yours: the app hasn't finished syncing, so import this file again once the app is live.</p>`
      : "";
    return `<p id="lbl-preview-h"><b>Import these labels?</b></p>
      <div class="counts">${counts.join("")}</div>
      ${early}
      ${rows || more ? `<table class="diff"><tbody>${rows}${more}</tbody></table>` : ""}
      <div class="actions">${go}<button type="button" id="lbl-import-no" data-import="no">Cancel</button></div>`;
  }
  function renderPreview() {
    const p = S.labels.preview;
    $("lbl-preview").hidden = !p;
    $("lbl-preview").innerHTML = p ? previewHTML(p) : "";
  }
  // The confirm's result line (pure): what was written, and what was dropped because it no
  // longer matches your wallets (one was removed, a pending transaction left the mempool…).
  function importedText(j) {
    const dropped = j.dropped ? ` · ${fmtNum(j.dropped)} no longer match your wallets` : "";
    return `Imported ${plural(j.imported, "label", "labels")}${dropped}`;
  }
  async function confirmImport() {
    const p = S.labels.preview;
    if (!p) return;
    const err = "lbl-import-error";
    try {
      const r = await api("/api/labels/import/confirm", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ token: p.token }),
      });
      if (r.status === 401) return goHome();
      if (r.status === 200) {
        const j = await r.json();
        resetImport();
        if (focusIdle()) $("lbl-choose").focus({ preventScroll: true });
        $("lbl-imported").textContent = importedText(j);
        loadLabelCounts();
        afterLabelsChanged();
      } else if (r.status === 429) {
        showError(err, BUSY); // the import still waits: the same button works again
      } else {
        const why = (await failure(r)).message;
        resetImport();
        showError(err, why);
      }
    } catch (e) {
      showError(err, `Couldn't reach the app: ${e.message}`);
    }
  }
  function cancelImport() {
    const p = S.labels.preview;
    if (p) {
      api("/api/labels/import/cancel", {
        method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ token: p.token }),
      }).catch(() => { /* it expires anyway */ });
    }
    resetImport();
    $("lbl-choose").focus({ preventScroll: true });
  }

