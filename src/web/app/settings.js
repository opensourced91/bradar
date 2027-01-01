  // ---------- Settings (D32, D58): Wallets · Node · Privacy · Security · Data ----------
  const SECTIONS = ["wallets", "node", "privacy", "security", "data"];
  function showSection(name) {
    S.cfg.section = name;
    for (const s of SECTIONS) {
      $(`set-${s}`).hidden = s !== name;
      $(`sub-${s}`).setAttribute("aria-pressed", String(s === name));
    }
    if (name === "data") { renderLabelsSection(); loadLabelCounts(); }
    if (name === "node" || name === "wallets") renderLightningSettings();
  }

  // A config's wallets as editable draft rows (pure).
  function draftWallets(list) {
    return (list || []).map(w => ({
      id: w.id ?? "", name: w.name, descriptor: w.descriptor, origin: walletOrigin(w.origin),
      origin_source: walletOrigin(w.origin) === "kyc" && typeof w.origin_source === "string" ? w.origin_source : "",
      kind: w.kind, source: w.source ?? null, chain: w.chain ?? null,
      multisig: !!w.multisig, first_address: w.first_address, orig: { name: w.name, descriptor: w.descriptor }, editing: false,
    }));
  }

  // `saved`: the section just saved — only its form takes the stored values, so unsaved typing
  // in the others stays; without it (the first load, or a 409 reload) every form does.
  async function loadConfig(saved = null) {
    const fill = (...sections) => saved === null || sections.includes(saved);
    S.stale.cfg = false;
    try {
      const r = await api("/api/config");
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const prev = S.cfg.server;
      const c = await r.json();
      S.cfg.server = c;
      if (saved === null || saved === "wallets") S.cfg.draft = draftWallets(c.wallets);
      else if (saved === "lnacc") {
        syncDraft(); // typing still in an open editor is a pending change too
        S.cfg.draft = mergeWalletDraft(S.cfg.draft, prev?.wallets || [], c.wallets || []);
      }
      if (fill("connection")) fillConnectionForm(c);
      if (fill("security")) $("s-autolock").value = c.auto_lock_minutes ?? 15;
      if (fill("privacy")) {
        $("p-dust").value = c.dust_threshold_sats ?? 1000;
        $("p-next").checked = c.check_next_spends !== false;
      }
      if (fill("lightning")) fillLightningForm(c);
      showError("cfg-load-error", "");
      if (fill("wallets", "lnacc")) renderWalletRows();
      renderLightningSettings();
    } catch (e) {
      S.stale.cfg = true;
      showError("cfg-load-error", `Couldn't load your settings: ${e.message}`);
    }
  }
  function fillConnectionForm(c) {
    $("c-tor").value = c.tor_proxy ?? "";
    $("c-onion").value = c.electrum_onion ?? "";
    $("c-port").value = c.electrum_port ?? "";
    $("c-gap").value = c.gap_limit ?? 20;
  }
  // The node's address and kind only: its credential and certificate never come back (D45, D62).
  function fillLightningForm(c) {
    $("ln-onion").value = c.lightning?.onion ?? "";
    $("ln-port").value = c.lightning?.port ?? "";
    S.ln.formKind = lnKind(c.lightning);
    renderLightningKind();
  }

  // Keep what is typed in rows being edited before a re-render.
  function syncDraft() {
    S.cfg.draft.forEach((w, i) => {
      if (!w.editing) return;
      const name = $(`w-name-${i}`), desc = $(`w-desc-${i}`), origin = $(`w-origin-${i}`), source = $(`w-source-${i}`);
      if (name) w.name = name.value;
      if (desc) w.descriptor = desc.value;
      if (origin) w.origin = walletOrigin(origin.value);
      if (source) w.origin_source = source.value.trim();
    });
  }

  // A wallet's default KYC source (D67 §1, §6) as text: trimmed, "" when none.
  const walletSource = v => String(v ?? "").trim();
  // Why `raw` isn't a valid source name (same rule as the label editor), or "" when it is.
  const walletSourceError = raw => {
    const v = walletSource(raw);
    return !v || sourceName(v) !== null ? "" : `A source name has 1 to ${MAX_SOURCE_NAME} letters, digits, - or _.`;
  };
  // A wallet's source as a config save spells it: the valid lower-cased name, or null (none, or
  // the origin isn't KYC; `Config::validate` drops a name on any other origin too).
  const walletSourceOut = w => {
    if (walletOrigin(w.origin) !== "kyc") return null;
    const v = walletSource(w.origin_source);
    return v ? sourceName(v) : null;
  };
  // A wallet in force as a config save sends it back (pure): every stored field, unchanged.
  const savedWallet = w => ({ name: w.name, descriptor: w.descriptor, origin: walletOrigin(w.origin) || null,
                              origin_source: walletSourceOut(w),
                              source: w.source ?? null, chain: w.chain ?? null });
  // A wallet's default origin as the config spells it: "kyc", "non_kyc", or "" for none.
  const walletOrigin = v => v === "kyc" || v === "non_kyc" ? v : "";
  const WALLET_ORIGINS = [["", "Unknown"], ["kyc", "KYC"], ["non_kyc", "non-KYC"]];
  // The Origin selector of wallet row `i` (pure).
  function walletOriginField(i, current) {
    const options = WALLET_ORIGINS
      .map(([v, t]) => `<option value="${v}"${v === walletOrigin(current) ? " selected" : ""}>${t}</option>`).join("");
    return `<div class="field"><label for="w-origin-${i}">Origin</label>
              <select id="w-origin-${i}" aria-describedby="w-origin-hint-${i}">${options}</select>
              <span class="hint field-hint" id="w-origin-hint-${i}">For this wallet's coins whose labels have no #kyc or #nokyc tag.</span></div>`;
  }
  // The optional Source field of wallet row `i` (pure): shown only with KYC, with the label
  // editor's name rule and suggestions (D67 §1, §6).
  function walletSourceField(i, origin, name) {
    const visible = walletOrigin(origin) === "kyc";
    const v = visible ? String(name ?? "") : "";
    return `<div class="field field-source" id="w-source-field-${i}"${visible ? "" : " hidden"}>
              <label for="w-source-${i}">Source</label>
              <input type="text" id="w-source-${i}" list="w-source-list-${i}" autocomplete="off" placeholder="e.g. exchange-a" value="${esc(v)}" aria-describedby="w-source-hint-${i}">
              <datalist id="w-source-list-${i}">${sourceOptionsHTML(S.labelSources.names)}</datalist>
              <span class="hint field-hint" id="w-source-hint-${i}">Optional: the KYC source that paid this wallet's coins, the same name you would put after #kyc: in a label.</span>
              <span class="error" id="w-source-error-${i}" role="alert"></span>
            </div>`;
  }
  // The danger area at the bottom of a wallet's editor (pure): Remove, confirmed inline.
  function walletDangerHTML(w, i) {
    const name = esc(walletLabel(w.name, i));
    const what = w.orig ? "When you save, its stored history and its labels are deleted from this device."
                        : "It isn't saved yet: nothing else is deleted.";
    if (!w.removeAsk) {
      return `<div class="danger">
          <p><b>Remove this wallet</b> <span class="muted">${what}</span></p>
          <button type="button" class="btn-sm btn-danger" id="w-rm-ask-${i}" data-act="w-remove-ask" data-i="${i}">Remove wallet…</button>
        </div>`;
    }
    return `<div class="danger">
        <div class="confirm" role="alertdialog" aria-labelledby="w-rm-q-${i}">
          <p id="w-rm-q-${i}">Remove <bdi>'${name}'</bdi>? ${what}</p>
          <div class="actions">
            <button type="button" class="btn-sm btn-danger" id="w-rm-yes-${i}" data-act="w-remove" data-i="${i}">Remove</button>
            <button type="button" class="btn-sm" data-act="w-remove-no" data-i="${i}">Cancel</button>
          </div>
        </div>
      </div>`;
  }

  // Does this draft row differ from the wallet in force (pure)? Done only closes the editor.
  function walletUnsaved(server, r) {
    const w = r.orig && (server?.wallets || []).find(x => x.id === r.id);
    const source = x => walletOrigin(x.origin) === "kyc" ? walletSource(x.origin_source) : "";
    return !w || r.name.trim() !== w.name || r.descriptor.trim() !== w.descriptor.trim() ||
      walletOrigin(r.origin) !== walletOrigin(w.origin) || source(r) !== source(w);
  }
  // The draft after saving the node's wallets (pure): unchanged rows take the stored wallets,
  // a changed row keeps its edits and takes the stored markers (`source`, `chain`), removed and
  // added rows stay, and the wallets the save added appear at the end.
  function mergeWalletDraft(draft, before, after) {
    const oldIds = new Set((before || []).map(w => w.id));
    const stored = new Map((after || []).map(w => [w.id, w]));
    const rows = draft.map(r => {
      const w = r.id ? stored.get(r.id) : null;
      if (!w) return r; // an added, unsaved row; a removed wallet has no row to reach here
      if (!walletUnsaved({ wallets: after }, r)) return draftWallets([w])[0];
      return { ...r, kind: w.kind, source: w.source ?? null, chain: w.chain ?? null,
               multisig: !!w.multisig, first_address: w.first_address };
    });
    const kept = new Set(rows.map(r => r.id).filter(Boolean));
    for (const w of after || []) if (!oldIds.has(w.id) && !kept.has(w.id)) rows.push(draftWallets([w])[0]);
    return rows;
  }
  function renderWalletRows() {
    const rows = S.cfg.draft;
    const pending = rows.length !== (S.cfg.server?.wallets || []).length || rows.some(r => walletUnsaved(S.cfg.server, r));
    $("w-unsaved").hidden = !pending;
    $("w-list").innerHTML = rows.length ? rows.map((w, i) => {
      if (w.editing) {
        return `
          <div class="wrow editing">
            <div class="field"><label for="w-name-${i}">Name</label>
              <input type="text" id="w-name-${i}" autocomplete="off" value="${esc(w.name)}" placeholder="e.g. Savings"></div>
            <div class="field"><label for="w-desc-${i}">Descriptor</label>
              <input type="text" id="w-desc-${i}" class="mono" autocomplete="off" spellcheck="false" value="${esc(w.descriptor)}" placeholder="wpkh([fingerprint/84h/0h/0h]xpub…/&lt;0;1&gt;/*)"></div>
            ${walletOriginField(i, w.origin)}
            ${walletSourceField(i, w.origin, w.origin_source)}
            <div class="actions">
              <button type="button" class="btn-sm" data-act="w-done" data-i="${i}">Done</button>
            </div>
            ${walletDangerHTML(w, i)}
          </div>`;
      }
      const changed = w.orig && (w.orig.descriptor.trim() !== w.descriptor.trim());
      const first = w.first_address && !changed
        ? `<div class="wrow-line"><span class="muted">${w.chain === "change" ? "First change address" : "First receive address"}</span> <code>${esc(w.first_address)}</code>` +
          (w.multisig ? ` <span class="warn-inline">verify it on your coordinator</span>` : "") + `</div>` : "";
      return `
        <div class="wrow">
          <div class="wrow-head"><span class="wname">${esc(walletLabel(w.name, i))}${walletUnsaved(S.cfg.server, w) ? ` <span class="tag pend">not saved</span>` : ""}${w.source === "node" && !changed ? ` <span class="tag">Lightning node</span>` : ""}</span>${w.kind && !changed ? `<span class="kind">${esc(w.kind)}</span>` : ""}</div>
          <div class="wrow-line"><code class="desc" title="${esc(w.descriptor)}">${esc(w.descriptor.length > 72 ? `${w.descriptor.slice(0, 48)}…${w.descriptor.slice(-20)}` : w.descriptor)}</code></div>
          ${first}
          ${w.origin ? `<div class="wrow-line"><span class="muted">Origin</span> ${ORIGIN_NAMES[w.origin]}${w.origin === "kyc" && w.origin_source ? ` · <span class="muted">Source</span> ${esc(w.origin_source)}` : ""}</div>` : ""}
          <div class="actions">
            <button type="button" class="btn-sm" id="w-edit-${i}" data-act="w-edit" data-i="${i}">Edit</button>
          </div>
        </div>`;
    }).join("") : `<p class="msg">No wallets — add one.</p>`;
    rows.forEach((w, i) => {
      const field = $(`w-source-field-${i}`);
      if (field) field.hidden = !(w.editing && walletOrigin(w.origin) === "kyc");
    });
  }

  // A draft row's wallet id as the server will see it: the loaded id while the descriptor text
  // is untouched, else the id the server computed for the new text (`newId`, see resolveIds) —
  // undefined until asked, which counts as a different wallet (the safe side: ask first).
  const draftId = r => r.orig && r.descriptor.trim() === r.orig.descriptor.trim() ? r.id
    : (r.idFor === r.descriptor.trim() ? r.newId : undefined);
  // Wallets this save would forget (pure), decided like the server decides (D21): a loaded
  // wallet whose id no draft row has any more — removed, or its descriptor changed into another
  // wallet. A descriptor re-typed in an equivalent form keeps its id, so its history stays.
  // [{ name, changed, id }].
  function walletsToForget(server, draft) {
    const kept = new Set(draft.map(draftId).filter(Boolean));
    return (server?.wallets || []).flatMap((w, i) => {
      if (!w.id || kept.has(w.id)) return [];
      return [{ name: walletLabel(w.name, i), changed: draft.some(r => r.id === w.id), id: w.id }];
    });
  }
  // Ask the server for the id of every draft row whose descriptor text changed (or is new).
  // Returns an error message, or "" when every row has its id.
  async function resolveIds(draft) {
    for (const [i, r] of draft.entries()) {
      const d = r.descriptor.trim();
      if ((r.orig && d === r.orig.descriptor.trim()) || r.idFor === d) continue;
      const resp = await api("/api/wallet-id", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ descriptor: d }),
      });
      if (resp.status === 401) { goHome(); return "locked"; }
      if (!resp.ok) return `${walletLabel(r.name.trim(), i)}: ${(await failure(resp)).message}`;
      r.newId = (await resp.json()).id;
      r.idFor = d;
    }
    return "";
  }
  // What a wallets save changes, in words (pure): "'Spending' renamed to 'Daily'", "'Old'
  // removed", … — in the order of the list, the removed ones last.
  function walletChanges(server, draft) {
    const loaded = (server?.wallets || []).map((w, i) => ({ w, i }));
    const out = [];
    const kept = new Set();
    draft.forEach((r, j) => {
      const name = walletLabel(r.name.trim(), j);
      const o = r.orig && r.id ? loaded.find(x => x.w.id === r.id) : null;
      if (!o) { out.push(`'${name}' added`); return; }
      kept.add(r.id);
      if (r.name.trim() !== o.w.name) out.push(`'${walletLabel(o.w.name, o.i)}' renamed to '${name}'`);
      if (r.descriptor.trim() !== o.w.descriptor.trim()) out.push(`'${name}' given a new descriptor`);
      if (walletOrigin(r.origin) !== walletOrigin(o.w.origin)) out.push(`'${name}' set to ${ORIGIN_NAMES[walletOrigin(r.origin)] || "Unknown"} origin`);
      const oldSource = walletOrigin(o.w.origin) === "kyc" ? walletSource(o.w.origin_source) : "";
      const newSource = walletOrigin(r.origin) === "kyc" ? walletSource(r.origin_source) : "";
      if (newSource !== oldSource) out.push(newSource
        ? `'${name}' ${oldSource ? "source changed to" : "source set to"} ${newSource}`
        : `'${name}' source cleared`);
    });
    for (const { w, i } of loaded) if (!kept.has(w.id)) out.push(`'${walletLabel(w.name, i)}' removed`);
    return out;
  }

  // The body for POST /config (pure): the server config `server` the values were read from,
  // with only `section`'s fields changed — so saving one section never touches another.
  // `lightning` is sent only by its own section (absent = the server keeps the node, its
  // credential and certificate: the page never has them to send back).
  function sectionPayload(server, section, values, passphrase) {
    const body = {
      passphrase,
      revision: server.revision, // the settings this save starts from: an older revision is refused
      wallets: (server.wallets || []).map(savedWallet),
      tor_proxy: server.tor_proxy,
      electrum_onion: server.electrum_onion,
      electrum_port: server.electrum_port,
      gap_limit: server.gap_limit,
      auto_lock_minutes: server.auto_lock_minutes,
      dust_threshold_sats: server.dust_threshold_sats,
      check_next_spends: server.check_next_spends !== false,
    };
    if (section === "wallets" || section === "lnacc") body.wallets = values.wallets;
    if (section === "connection") {
      body.tor_proxy = values.tor_proxy;
      body.electrum_onion = values.electrum_onion;
      body.electrum_port = values.electrum_port;
      body.gap_limit = values.gap_limit;
    }
    if (section === "security") body.auto_lock_minutes = values.auto_lock_minutes;
    if (section === "privacy") {
      body.dust_threshold_sats = values.dust_threshold_sats;
      body.check_next_spends = values.check_next_spends;
    }
    if (section === "lightning") body.lightning = values.lightning;
    return body;
  }

  // Collect a section's fields from the form; `server` is the config they are read against.
  function sectionValues(section, server = S.cfg.server) {
    if (section === "wallets") {
      syncDraft();
      // A wallet's markers stay while it is the same wallet (its id); a new descriptor drops them.
      return { wallets: S.cfg.draft.map(w => {
        const same = !!w.id && draftId(w) === w.id;
        return { name: w.name.trim(), descriptor: w.descriptor.trim(), origin: walletOrigin(w.origin) || null,
                 origin_source: walletSourceOut(w),
                 source: same ? w.source ?? null : null, chain: same ? w.chain ?? null : null };
      }) };
    }
    if (section === "connection") {
      return { tor_proxy: $("c-tor").value.trim(), electrum_onion: $("c-onion").value.trim(),
               electrum_port: Number($("c-port").value), gap_limit: Number($("c-gap").value) };
    }
    if (section === "privacy") return { dust_threshold_sats: Number($("p-dust").value), check_next_spends: $("p-next").checked };
    if (section === "lightning") {
      // Only what was entered: a credential or certificate left empty is kept by the server for
      // the same node kind. LND's payload stays as it was (no kind field); a CLN node or a save
      // that switches away from one names the kind.
      const kind = S.ln.formKind;
      const ln = { onion: $("ln-onion").value.trim(), port: Number($("ln-port").value || (kind === "cln" ? 3010 : 8080)) };
      if (kind === "cln" || server?.lightning?.kind === "cln") ln.kind = kind;
      if (kind === "cln") {
        const rune = $("ln-rune").value.trim();
        if (rune) ln.rune = rune;
      } else {
        const mac = S.ln.macaroon || $("ln-mac-hex").value.replace(/\s+/g, "");
        if (mac) ln.macaroon = mac;
      }
      const cert = $("ln-cert").value.trim();
      if (cert) ln.cert = cert;
      return { lightning: ln };
    }
    return { auto_lock_minutes: Number($("s-autolock").value) };
  }

  // Each section's elements: `ask` is the prefix of its passphrase confirm (openAsk); `fields`
  // what the user edits in it (an edit clears the saved confirmation and closes an open ask,
  // which would save what it said before the edit).
  const SECTION_IDS = {
    wallets: { ask: "w", error: "w-error", save: "w-save", saved: "w-saved", fields: ["w-list"] },
    connection: { ask: "c", error: "c-error", save: "c-save", saved: "c-saved", fields: ["c-tor", "c-port", "c-onion", "c-gap"] },
    security: { ask: "s", error: "s-error", save: "s-save", saved: "s-saved", fields: ["s-autolock"] },
    privacy: { ask: "p", error: "p-error", save: "p-save", saved: "p-saved", fields: ["p-dust", "p-next"] },
    lightning: { ask: "ln", error: "ln-error", save: "ln-save", saved: "ln-saved", fields: ["ln-onion", "ln-port", "ln-cert", "ln-mac-hex", "ln-rune"] },
    lnacc: { ask: "lnacc", error: "ln-acc-error", save: "ln-acc-save", saved: "ln-acc-saved", fields: [] },
  };
  // Every save restarts the connection to your node with the config just saved (the server
  // stops it before writing the vault and starts it again after), whichever section it was.
  const SAVED_NEXT = {
    wallets: "reconnecting to your node with your wallets as saved.",
    connection: "reconnecting to your node with the new settings.",
    security: "reconnecting to your node.",
    privacy: "reconnecting to your node.",
    lightning: "connecting to your Lightning node.",
    lnacc: "watching your node's wallet; reconnecting to your node.",
  };
  // The confirmation shown next to a section's Save button after a save (pure).
  function savedText(section, when) {
    const two = n => String(n).padStart(2, "0");
    return `Saved at ${two(when.getHours())}:${two(when.getMinutes())} — ${SAVED_NEXT[section]}`;
  }
  // Show or clear a section's saved confirmation; it stays until the section is edited or saved again.
  function showSaved(section, text) {
    const el = $(SECTION_IDS[section].saved);
    el.innerHTML = text ? `<span aria-hidden="true">✓</span> ${esc(text)}` : "";
  }

  // ---------- the passphrase, asked when Save is pressed (D58) ----------
  // An ask is an inline confirm under its form (markup in index.html, ids `<k>-ask`,
  // `<k>-ask-text`, `<k>-pass`, `<k>-ok`, `<k>-ask-no`, `<k>-ask-error`): one sentence saying
  // what will be saved, the passphrase field (focused), Save and Cancel. One is open at a time.
  // `run(passphrase)` makes the request and returns "" when done, else the error to show — the
  // confirm then stays open. The field is emptied before every attempt, right or wrong, so a
  // passphrase never stays in the page.
  const ASKS = ["w", "lnacc", "c", "ln", "lnrm", "p", "s", "lbl"];
  function openAsk(key, section, text, run, okLabel = "Save") {
    closeAsk();
    S.cfg.ask = { key, section, run, busy: false };
    $(`${key}-ask-text`).textContent = `${text} Enter your passphrase to confirm.`;
    $(`${key}-ask-error`).textContent = "";
    $(`${key}-pass`).value = "";
    $(`${key}-ok`).textContent = okLabel;
    $(`${key}-ask`).hidden = false;
    $(`${key}-pass`).focus();
  }
  // Close the open ask (if `key`, only that one). `back` = Cancel: focus returns to the
  // button that opened it.
  function closeAsk(key = null, back = false) {
    const a = S.cfg.ask;
    if (!a || (key && a.key !== key)) return;
    $(`${a.key}-pass`).value = "";
    $(`${a.key}-ask`).hidden = true;
    if (a.key === "w") $("w-forget").hidden = true;
    S.cfg.ask = null;
    if (back) $(ASK_OPENER[a.key])?.focus();
  }
  const ASK_OPENER = { w: "w-save", lnacc: "ln-acc-save", c: "c-save", ln: "ln-save", lnrm: "ln-remove",
                       p: "p-save", s: "s-save", lbl: "lbl-export" };
  async function submitAsk(key) {
    const a = S.cfg.ask;
    if (!a || a.key !== key || a.busy) return;
    const field = $(`${key}-pass`), err = $(`${key}-ask-error`), ok = $(`${key}-ok`);
    const passphrase = field.value;
    field.value = "";
    err.textContent = "";
    if (!passphrase) { err.textContent = "Enter your passphrase."; field.focus(); return; }
    // The save can take a few seconds: the connection to your node stops and starts again.
    const label = ok.textContent;
    a.busy = true;
    ok.disabled = true;
    ok.textContent = key === "lbl" ? "Exporting…" : key === "lnrm" ? "Removing…" : "Saving…";
    let error;
    try { error = await a.run(passphrase); } catch (e) { error = `Couldn't reach the app: ${e.message}`; }
    ok.disabled = false;
    ok.textContent = label;
    a.busy = false;
    if (S.cfg.ask !== a) return; // closed meanwhile (a 401, a reload)
    if (!error) { closeAsk(key); return; }
    err.textContent = error;
    field.focus();
  }

  // What a section's save will change, in one sentence (pure over the values).
  function askText(section, values, server, draft) {
    if (section === "wallets") {
      const ch = walletChanges(server, draft);
      return ch.length ? `Save ${plural(ch.length, "change", "changes")} to your wallets: ${ch.join(", ")}.` : "Save your wallets as they are.";
    }
    if (section === "lnacc") return `Save ${plural(values.changes, "change", "changes")} to your wallets: the node's wallets you ticked.`;
    if (section === "connection") {
      return `Save the Electrum connection: ${shortOnion(values.electrum_onion)}:${values.electrum_port} through the Tor proxy ${values.tor_proxy}, gap limit ${values.gap_limit}.`;
    }
    if (section === "lightning") {
      const ln = values.lightning;
      const kind = ln.kind || server?.lightning?.kind || "lnd";
      if (ln.remove) {
        return `Remove your Lightning node from this app? Its address, ${lnCredential(lnKind(server?.lightning))} and certificate are deleted from the vault, and the stored payments, invoices and channel transactions are deleted from history.db; nothing changes on your node.`;
      }
      const cred = kind === "cln" ? (ln.rune ? ", a new rune" : "") : (ln.macaroon ? ", a new macaroon" : "");
      const base = `Save your Lightning node: ${shortOnion(ln.onion)}:${ln.port}${cred}${ln.cert ? ", a pinned certificate" : ""}.`;
      const moved = server?.lightning && (server.lightning.onion !== ln.onion || lnKind(server.lightning) !== kind)
        ? " If this is a different node, the stored payments, invoices and channel transactions copied from the old one are deleted."
        : "";
      return `${base}${moved}`;
    }
    if (section === "privacy") {
      return `Save privacy settings: possible dust below ${fmtNum(values.dust_threshold_sats)} sats; checking how your payments were spent next ${values.check_next_spends ? "on" : "off"}.`;
    }
    return `Save auto-lock: lock after ${plural(values.auto_lock_minutes, "minute", "minutes")} without activity.`;
  }

  // The refused number field and its sentence (pure): null when the server can read them all.
  // A fraction, a negative, a port past 65535, or a value past its type's maximum; the ranges
  // themselves are the server's to refuse, in its own words.
  function numberError(section, v) {
    const odd = (n, max = 4294967296) => !(Number.isInteger(n) && n >= 0 && n < max);
    const portText = "The port must be a whole number from 1 to 65535.";
    if (section === "connection" && odd(v.electrum_port, 65536)) return { id: "c-port", text: portText };
    if (section === "connection" && odd(v.gap_limit)) return { id: "c-gap", text: "The gap limit must be a whole number from 1 to 1000." };
    if (section === "security" && odd(v.auto_lock_minutes)) return { id: "s-autolock", text: "Auto-lock must be a whole number of minutes from 1 to 720." };
    if (section === "privacy" && odd(v.dust_threshold_sats, 2 ** 64)) return { id: "p-dust", text: "The dust threshold must be a whole number of sats from 1 to 100,000." };
    if (section === "lightning" && !v.lightning.remove && odd(v.lightning.port, 65536)) return { id: "ln-port", text: portText };
    return null;
  }

  // Save one section: check what can be checked here, then ask for the passphrase. `preset`:
  // the values (the node's wallets, a removal) instead of the form's; `key`: another ask than
  // the section's own (the removal of the Lightning node).
  async function saveSection(section, preset = null, key = SECTION_IDS[section].ask) {
    const ids = SECTION_IDS[section];
    const err = $(ids.error);
    err.textContent = "";
    showSaved(section, "");
    closeAsk();
    if (!S.cfg.server) { err.textContent = "Settings are still loading."; return; }
    // The settings the values are read from, captured before any await: the request is built
    // from this copy, so a reload while the confirm is open cannot pair old values with the
    // new revision.
    const server = S.cfg.server;
    const draft = S.cfg.draft;
    const values = preset || sectionValues(section, server);
    if (section === "lightning" && !values.lightning.remove) {
      const ln = values.lightning;
      const kind = ln.kind || server?.lightning?.kind || "lnd";
      const storedKind = server.lightning?.kind || "lnd";
      if (!ln.onion) { err.textContent = "Enter your node's onion address."; $("ln-onion").focus(); return; }
      const needsCredential = !server.lightning || storedKind !== kind;
      if (needsCredential && kind === "cln" && !ln.rune) {
        err.textContent = "Add the rune (the string `lightning-cli createrune` prints).";
        $("ln-rune").focus(); return;
      }
      if (needsCredential && kind !== "cln" && !ln.macaroon) {
        err.textContent = "Add the macaroon (the file or its hex).";
        return;
      }
    }
    const bad = numberError(section, values);
    if (bad) { err.textContent = bad.text; $(bad.id)?.focus(); return; }
    let okLabel = section === "lightning" && values.lightning.remove ? "Remove" : "Save";
    let forgetting = [];
    if (section === "wallets") {
      if (!values.wallets.length) { err.textContent = "Add at least one wallet."; return; }
      const bare = values.wallets.findIndex(w => !w.descriptor);
      if (bare >= 0) {
        const row = S.cfg.draft[bare];
        err.textContent = `${walletLabel(values.wallets[bare].name, bare)} needs a descriptor.`;
        if (!row.editing) {
          row.editing = true;
          row.removeAsk = false;
          if (walletOrigin(row.origin) === "kyc") loadLabelSources(true);
          renderWalletRows();
        }
        $(`w-desc-${bare}`)?.focus();
        return;
      }
      // A KYC wallet's optional source name follows the label editor's rule; a refused name
      // stays in its field with the reason and keeps the save closed (D67 §1, §6).
      syncDraft();
      for (const [i, w] of draft.entries()) {
        if (walletOrigin(w.origin) !== "kyc") continue;
        const why = walletSourceError(w.origin_source);
        if (why) {
          if (w.editing) { showError(`w-source-error-${i}`, why); $(`w-source-${i}`)?.focus(); }
          else { err.textContent = `Wallet ${i + 1}: ${why}`; }
          return;
        }
        const name = walletSource(w.origin_source) ? sourceName(w.origin_source) : "";
        w.origin_source = name || "";
        if (w.editing) { const input = $(`w-source-${i}`); if (input) input.value = name || ""; }
      }
      // The server forgets these only after checking the passphrase; say so first — about the
      // wallets the server would really forget, by their ids.
      let unresolved;
      try { unresolved = await resolveIds(draft); } catch (e) { unresolved = `Couldn't reach the app: ${e.message}`; }
      if (unresolved) { err.textContent = unresolved === "locked" ? "" : unresolved; return; }
      forgetting = walletsToForget(server, draft);
      if (forgetting.length) okLabel = "Delete history, labels & save";
    }
    openAsk(key, section, askText(section, values, server, draft), pass => postSection(server, section, values, pass, key), okLabel);
    if (forgetting.length) showForget(forgetting);
  }

  // The server's 409 text when a save is based on settings no longer in force (routes/config.rs
  // SETTINGS_CHANGED; a Rust test keeps the two equal). Another 409 (an old vault) has its own text.
  const SETTINGS_CHANGED = "settings changed meanwhile — reload";
  // What the user reads after that 409: only what the page knows — the settings changed after
  // it read them (another tab, or an earlier save whose answer was lost), this request changed
  // nothing, and the reloaded forms replaced the typing.
  const STALE_SAVE = "Your settings changed after this page read them (in another tab, or by an earlier save whose answer was lost). This save changed nothing: nothing was saved by this request. The page now shows the current settings; anything typed in the forms may have been lost. Make your change again.";
  // The same when reloading the settings failed: they are not shown yet.
  const STALE_SAVE_OFFLINE = "Your settings changed after this page read them (in another tab, or by an earlier save whose answer was lost). This save changed nothing: nothing was saved by this request. Reload the page to see the current settings; anything typed in the forms may have been lost.";

  // Where a save's 409 message goes: the section's own error line, unless the reloaded settings
  // hide the part holding it (the Lightning form once a node is configured, the node's wallet
  // box once it is gone, the connection form behind its summary, a section card not shown), then
  // the line at the top of Settings.
  function saveErrorTarget(section, key) {
    const card = { wallets: "set-wallets", connection: "set-node", security: "set-security",
                   privacy: "set-privacy", lightning: "set-node", lnacc: "set-wallets" }[section];
    const hidden = (card && $(card).hidden) ||
      (section === "lightning" && $("ln-form").hidden) ||
      (section === "lnacc" && ($("ln-acc-box").hidden || $("ln-acc-save-box").hidden)) ||
      (section === "connection" && $("c-form").hidden);
    return key === "lnrm" || hidden ? "cfg-load-error" : SECTION_IDS[section].error;
  }

  // The request of a save (today's: the same endpoint and payload). "" when saved, else the
  // error to show in the ask. `server` is the config snapshot the values were read from.
  async function postSection(server, section, values, passphrase, key = SECTION_IDS[section].ask) {
    const r = await api("/config", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(sectionPayload(server, section, values, passphrase)),
    });
    if (r.status === 401) { closeAsk(); goHome(); return ""; }
    if (r.status === 409) {
      const text = await r.text();
      // The settings this save was based on are no longer in force (another save, another tab
      // or a lost answer): close the confirm so its old values can never be sent again, load
      // the current settings, and say so where it is visible. Never resend the save.
      closeAsk();
      await loadConfig();
      showError(saveErrorTarget(section, key), text !== SETTINGS_CHANGED ? (text || "Error (409).")
        : S.stale.cfg ? STALE_SAVE_OFFLINE : STALE_SAVE);
      return "";
    }
    // 400: invalid descriptor, onion, proxy, gap limit… — the server's text says which.
    if (r.status !== 200) return (await failure(r, "Wrong passphrase.")).message;
    closeAsk();
    if (section === "connection") S.cfg.change.c = false;
    if (section === "lightning") {
      S.cfg.change.ln = false;
      clearLightningForm();
      S.ln.acc = { loading: false, data: null, error: "", ticked: new Set() };
      loadLightning();
    }
    showSaved(section, savedText(section, new Date()));
    S.stale.history = S.stale.recent = S.stale.tx = true;
    if (S.labels.preview) resetImport(); // a saved config drops a waiting labels import
    if (section === "wallets") resetLabelSources(); // a removed wallet's labels took their source names
    if (section === "lnacc") { S.ln.acc = { loading: false, data: null, error: "", ticked: new Set() }; renderAccounts(); }
    S.recv = { wallet: S.recv.wallet, data: null, error: "", gen: S.recv.gen + 1, editing: false,
               checked: false, paid: false, pendingCheck: false, stale: true, req: null, recheckAfter: false };
    await loadConfig(section);
    await loadPortfolio();
    return "";
  }

  // One line of the removal confirmation (pure). `n` = { transactions, labels } once known.
  function forgetLine(w, n) {
    const what = w.changed
      ? `Changing the descriptor of '${w.name}' removes the old wallet: it permanently deletes its history and labels from this device`
      : `Removing '${w.name}' permanently deletes its history and labels from this device`;
    const counts = n ? ` (${plural(n.transactions, "transaction", "transactions")}, ${plural(n.labels, "label", "labels")})` : "";
    return `${what}${counts}. Your coins are not affected — only this app's record of them.`;
  }
  // Inside the wallets' ask: what the save deletes, wallet by wallet.
  function showForget(wallets) {
    // textContent, never innerHTML: names are user text.
    const items = wallets.map(w => {
      const li = document.createElement("li");
      li.textContent = forgetLine(w, null);
      return li;
    });
    $("w-confirm-list").replaceChildren(...items);
    $("w-forget").hidden = false;
    // What each removal would delete, counted by the server without deleting anything.
    wallets.forEach(async (w, i) => {
      if (!w.id) return;
      try {
        const r = await api(`/api/labels/forget-preview?wallet=${encodeURIComponent(w.id)}`);
        if (r.ok) items[i].textContent = forgetLine(w, await r.json());
      } catch (_) { /* the line without counts stays */ }
    });
  }

  // The Origin selector changed: show or hide its Source field; leaving KYC clears the name
  // (D67 §1, §6). Choosing KYC asks for the suggestions again, like the label editor.
  function walletOriginChanged(i) {
    const w = S.cfg.draft[i], sel = $(`w-origin-${i}`);
    if (!w || !sel) return;
    const origin = walletOrigin(sel.value);
    w.origin = origin;
    const show = origin === "kyc";
    const field = $(`w-source-field-${i}`), input = $(`w-source-${i}`);
    if (field) field.hidden = !show;
    showError(`w-source-error-${i}`, "");
    if (!show) {
      if (input) input.value = "";
      w.origin_source = "";
      return;
    }
    loadLabelSources(true);
    const list = $(`w-source-list-${i}`);
    if (list) list.innerHTML = sourceOptionsHTML(S.labelSources.names);
  }
  // Typing in a wallet's Source field only checks the draft: the message shows by the field.
  function walletSourceInput(i) {
    const input = $(`w-source-${i}`);
    if (input) showError(`w-source-error-${i}`, walletSourceError(input.value));
  }
  // The Source field changed (blur): lower-case a valid name, or keep the message.
  function walletSourceChanged(i) {
    const input = $(`w-source-${i}`), w = S.cfg.draft[i];
    if (!input) return;
    const raw = walletSource(input.value);
    const why = raw ? walletSourceError(raw) : "";
    showError(`w-source-error-${i}`, why);
    if (why) return;
    const name = raw ? sourceName(raw) : "";
    input.value = name || "";
    if (w) w.origin_source = name || "";
  }
  // Check a row's Source before closing its editor: normalizes a valid name, refuses an
  // invalid one by the field (returns true when the row may close).
  function checkWalletSource(i) {
    const w = S.cfg.draft[i];
    if (!w || walletOrigin(w.origin) !== "kyc") return true;
    const raw = walletSource(w.origin_source);
    const why = raw ? walletSourceError(raw) : "";
    showError(`w-source-error-${i}`, why);
    if (why) return false;
    const name = raw ? sourceName(raw) : "";
    if (name) {
      w.origin_source = name;
      const input = $(`w-source-${i}`);
      if (input) input.value = name;
    } else w.origin_source = "";
    return true;
  }
  function walletAction(act, i) {
    syncDraft();
    const rows = S.cfg.draft;
    if (act === "w-edit" && rows[i]) {
      rows[i].editing = true;
      if (walletOrigin(rows[i].origin) === "kyc") loadLabelSources(true);
    }
    if (act === "w-done" && rows[i]) {
      if (!checkWalletSource(i)) { $(`w-source-${i}`)?.focus(); return; }
      rows[i].editing = false; rows[i].removeAsk = false;
    }
    if (act === "w-remove-ask" && rows[i]) rows[i].removeAsk = true;
    if (act === "w-remove-no" && rows[i]) rows[i].removeAsk = false;
    if (act === "w-remove") rows.splice(i, 1);
    closeAsk("w"); // the list changed: an open confirm is stale
    renderWalletRows();
    if (act === "w-edit") $(`w-name-${i}`)?.focus();
    if (act === "w-done") $(`w-edit-${i}`)?.focus({ preventScroll: true });
    if (act === "w-remove-ask") $(`w-rm-yes-${i}`)?.focus();
    if (act === "w-remove-no") $(`w-rm-ask-${i}`)?.focus({ preventScroll: true });
    if (act === "w-remove") $("w-save").focus();
  }
  // Escape closes the remove-wallet question open in a row, focusing its opener again.
  function cancelWalletRemove() {
    const i = (S.cfg?.draft || []).findIndex(w => w.removeAsk);
    if (i < 0) return false;
    walletAction("w-remove-no", i);
    return true;
  }
  function addWallet() {
    syncDraft();
    S.cfg.draft.push({ id: "", name: "", descriptor: "", origin: "", origin_source: "", kind: null, multisig: false, first_address: null, orig: null, editing: true });
    closeAsk("w");
    renderWalletRows();
    $(`w-name-${S.cfg.draft.length - 1}`)?.focus();
  }

  // ---------- Settings → Node: a summary line once set up, the form behind Change ----------
  // An onion address shortened for a summary (pure): its start and the end of its name.
  const shortOnion = a => { const t = String(a ?? ""); return t.length > 28 ? `${t.slice(0, 10)}…${t.slice(-12)}` : t; };
  // The Electrum connection as one line of Settings (pure).
  const electrumText = c => `${shortOnion(c.electrum_onion)}:${c.electrum_port} · Tor ${c.tor_proxy} · gap limit ${c.gap_limit}`;
  // The connection's state in a word or two, for the summary lines (pure).
  const ELECTRUM_STATE = { live: "Live", connecting: "Connecting", catching_up: "Catching up", offline: "Offline",
                           failed: "Sync stopped", too_many_addresses: "Sync paused" };
  const LN_STATE = { connected: "Connected", connecting: "Connecting", syncing: "Syncing", offline: "Offline" };
  const lnStateText = (state, kind) => state === "refused"
    ? `${lnCredentialTitle(kind)} refused` : (LN_STATE[state] || "");
  const stateTone = s => s === "Live" || s === "Connected" ? "t-live" : s === "Connecting" || s === "Catching up" ? "" : "t-warn";
  function renderNodeSummaries() {
    const c = S.cfg.server;
    $("pill-restart").title = `Runs a rescan from scratch. ${rescanNote(lightningConfigured())}`;
    const cSet = !!c?.electrum_onion;
    $("c-summary-box").hidden = !cSet || S.cfg.change.c;
    $("c-form").hidden = cSet && !S.cfg.change.c;
    $("c-cancel").hidden = !cSet;
    if (cSet) $("c-summary").textContent = electrumText(c);
    const cs = S.live.view ? ELECTRUM_STATE[S.live.view.phase] || "" : "";
    $("c-state").textContent = cs;
    $("c-state").className = `sum-state ${stateTone(cs)}`;
    // The reason, printed here too so it reads without a mouse (the pill's tooltip can't be focused).
    const why = (S.live.view && disconnected(S.live.view.phase) && S.live.view.error) || "";
    if ($("c-reason").textContent !== why) $("c-reason").textContent = why;
    $("c-reason").hidden = !why;
    const ln = c?.lightning ?? null;
    $("ln-summary-box").hidden = !ln || S.cfg.change.ln;
    $("ln-form").hidden = !!ln && !S.cfg.change.ln;
    $("ln-cancel").hidden = !ln;
    $("ln-remove-box").hidden = !ln;
    const kind = lnKind(ln);
    const ls = ln && S.ln.view ? lnStateText(S.ln.view.state, kind) : "";
    $("ln-state").textContent = ls;
    $("ln-state").className = `sum-state ${stateTone(ls)}`;
    $("ln-acc-box").hidden = !ln;
    const cln = !!ln && kind === "cln";
    $("ln-acc-intro-lnd").hidden = cln;
    $("ln-acc-read").hidden = cln;
    $("ln-acc-read-box").hidden = cln;
  }
  // Change opens the form; Cancel closes it with the stored values back in.
  function changeNode(which) {
    S.cfg.change[which] = true;
    renderNodeSummaries();
    $(which === "c" ? "c-tor" : S.ln.formKind === "cln" ? "ln-onion" : "ln-link").focus();
  }
  function cancelNode(which) {
    S.cfg.change[which] = false;
    closeAsk(which);
    if (which === "c") { fillConnectionForm(S.cfg.server); $("c-error").textContent = ""; }
    else { fillLightningForm(S.cfg.server); clearLightningForm(); $("ln-error").textContent = ""; }
    renderNodeSummaries();
    renderLightningSettings();
    $(which === "c" ? "c-change" : "ln-change").focus();
  }

  // ---------- change passphrase (re-encrypts the vault only; the session stays) ----------
  // Its own three fields: the current passphrase is its confirmation, so nothing more is asked.
  const MIN_PASS = 12; // same minimum as the server (access.rs MIN_PASSPHRASE_CHARS)
  async function changePassphrase() {
    const err = $("pw-error");
    err.textContent = "";
    $("pw-saved").textContent = "";
    const current = $("pw-current").value;
    const next = $("pw-new").value;
    if (!current) { err.textContent = "Enter your current passphrase."; $("pw-current").focus(); return; }
    if ([...next].length < MIN_PASS) {
      err.textContent = `Choose a new passphrase of at least ${MIN_PASS} characters.`;
      $("pw-new").focus(); return;
    }
    if (next !== $("pw-confirm").value) {
      err.textContent = "The new passphrase and its confirmation don't match.";
      $("pw-confirm").focus(); return;
    }
    const btn = $("pw-change");
    btn.disabled = true;
    try {
      const r = await api("/passphrase", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ current, new: next }),
      });
      if (r.status === 200) {
        for (const id of ["pw-current", "pw-new", "pw-confirm"]) $(id).value = "";
        $("pw-saved").innerHTML = `<span aria-hidden="true">✓</span> Passphrase changed — use the new one next time you unlock.`;
      } else if (r.status === 401) {
        goHome();
      } else {
        // 400: the server's own reason (e.g. the new passphrase is too short).
        const f = await failure(r, "Current passphrase is wrong.");
        err.textContent = f.message;
        if (f.wrong) { $("pw-current").value = ""; $("pw-current").focus(); }
      }
    } catch (e) {
      err.textContent = `Couldn't reach the app: ${e.message}`;
    } finally {
      btn.disabled = false;
    }
  }

  // ---------- Rescan from scratch (Data; also the pill's Restart) ----------
  // What a rescan from scratch does, in words: shared by the rescan question and the pill's
  // Restart button. Lightning is named only when a node is configured (pure).
  const rescanNote = configured =>
    "Your on-chain transactions and labels stay." +
    (configured
      ? " Your Lightning node's stored payments, invoices and channel transactions are deleted first and fetched again; what the node no longer has is lost."
      : "");
  // Whether a Lightning node is configured: the loaded config, else the view read at open,
  // so the pill's Restart says the right thing before Settings has been opened.
  const lightningConfigured = () => {
    if (S.cfg.server) return !!S.cfg.server.lightning;
    const v = S.ln.view;
    return !!v && known(v.state) && v.state !== "not_configured";
  };
  function askRescan() {
    $("rescan-error").textContent = "";
    $("rescan-question").textContent =
      `Re-check every address with your node now? Over Tor this can take a few minutes. ${rescanNote(lightningConfigured())}`;
    $("rescan-confirm").hidden = false;
    $("rescan-yes").focus();
  }
  // Cancel or Escape closes the question; the focus goes back to the button that opened it.
  function hideRescanConfirm(back = false) {
    $("rescan-confirm").hidden = true;
    if (back) $("rescan-ask").focus({ preventScroll: true });
  }
  async function rescan(fromPill) {
    const err = $("rescan-error");
    err.textContent = "";
    hideRescanConfirm();
    const say = fromPill ? toast : m => { err.textContent = m; };
    try {
      const r = await api("/rescan", { method: "POST" });
      if (r.status === 202) toast(fromPill ? "Restarting…" : "Rescan started — progress shows at the top");
      else if (r.status === 401) goHome();
      // 409: a rescan is running, or a save is restarting the connection — the server says which.
      else if (r.status === 409) say((await r.text()) || "A rescan is already running — watch the status at the top.");
      else say((await failure(r)).message);
    } catch (e) {
      toast(`Couldn't reach the app: ${e.message}`);
    }
  }

  // Lock = POST /logout via fetch (a form post would send `Origin: null` under no-referrer).
  async function lock() {
    $("lock").disabled = true;
    try { await api("/logout", { method: "POST" }); } catch (_) { /* server gone */ }
    goHome();
  }
