    // ---- 13. unlock and names: blocked vs wrong passphrase, pending wording, names, ids, masks ----
    // A 403 from the CSRF guard is "blocked", never "wrong passphrase"; a real one still is.
    BT = boot({ hash: "#settings" }); await settle();
    G.location.port = "47512";
    const blocked = await BT.failure({ status: 403, text: async () => "forbidden: request origin not allowed" }, "Wrong passphrase.");
    check(!blocked.wrong && blocked.message.includes("blocked") && blocked.message.includes("http://127.0.0.1:47512"),
          "a CSRF-guard 403 says the request was blocked, with the address to reload");
    const hostBlocked = await BT.failure({ status: 403, text: async () => "" }, "Wrong passphrase.");
    check(!hostBlocked.wrong && hostBlocked.message.includes("blocked"), "a bodiless 403 (Host guard) is blocked too");
    const wrongPass = await BT.failure({ status: 403, text: async () => "wrong passphrase" }, "Wrong passphrase.");
    eq([wrongPass.wrong, wrongPass.message], [true, "Wrong passphrase."], "a real wrong passphrase stays a wrong passphrase");
    eq((await BT.failure({ status: 429, text: async () => "busy — try again in a moment" })).message,
       "Busy — another passphrase check is running. Try again in a moment.", "429: the page's busy wording");
    eq((await BT.failure({ status: 400, text: async () => "the passphrase must be at least 12 characters" })).message,
       "the passphrase must be at least 12 characters", "400: the server's own reason");
    routes.unshift(["/config", [403, "forbidden: request origin not allowed"]]);
    await saveWith("c-save", "c", "correct horse battery staple");
    check($("c-ask-error").textContent.includes("blocked") && !$("c-ask-error").textContent.includes("Wrong passphrase") &&
          $("c-pass").value === "" && !$("c-ask").hidden, "Save: a blocked request is not a wrong passphrase (the field cleared, the confirm open)");
    routes.unshift(["/config", [403, "wrong passphrase"]]);
    $("c-pass").value = "not it"; $("c-ok").click(); await settle();
    eq([$("c-ask-error").textContent, $("c-pass").value, $("c-ask").hidden, document.activeElement === $("c-pass")], ["Wrong passphrase.", "", false, true],
       "Save: a wrong passphrase says so in the confirm, which stays open with the field cleared and focused");
    $("c-ask-no").click(); await settle();
    routes.unshift(["/passphrase", [403, "forbidden: request origin not allowed"]]);
    $("pw-current").value = "correct horse battery staple"; $("pw-new").value = "another good passphrase"; $("pw-confirm").value = "another good passphrase";
    $("pw-change").click(); await settle();
    check($("pw-error").textContent.includes("blocked"), "Change passphrase: blocked, not 'current passphrase is wrong'");
    BT.showSection("data"); await settle();
    routes.unshift(["/api/labels/export", [403, "forbidden: request origin not allowed"]]);
    await saveWith("lbl-export", "lbl", "pw");
    check($("lbl-ask-error").textContent.includes("blocked") && $("lbl-pass").value === "", "Export: blocked, not a wrong passphrase");
    routes.unshift(["/api/labels/export", [403, "wrong passphrase"]]);
    $("lbl-pass").value = "nope"; $("lbl-ok").click(); await settle();
    check($("lbl-ask-error").textContent === "Wrong passphrase." && !$("lbl-ask").hidden && $("lbl-pass").value === "", "Export: a wrong passphrase keeps the confirm open");
    $("lbl-ask-no").click(); await settle();
    routes.unshift(["/api/labels/import", [403, "forbidden: request origin not allowed"]]);
    const plain2 = new Uint8Array([...'{"type":"tx"}'].map(c => c.charCodeAt(0))).buffer;
    $("lbl-file").files = [{ name: "l.jsonl", size: 13, arrayBuffer: async () => plain2 }];
    $("lbl-file").dispatch("change"); await settle();
    check($("lbl-import-error").textContent.includes("blocked") && !$("lbl-import-error").textContent.includes("doesn't open"),
          "Import: blocked, not 'this passphrase doesn't open the file'");
    // On the page: the confirm says what no longer matched; a 429 keeps the preview.
    eq(BT.importedText({ imported: 12, dropped: 3 }), "Imported 12 labels · 3 no longer match your wallets", "imported · dropped");
    eq(BT.importedText({ imported: 1, dropped: 0 }), "Imported 1 label", "nothing dropped, nothing said");
    routes.unshift(["/api/labels/import", [200, { ...preview, token: "u".repeat(64) }]]);
    $("lbl-file").dispatch("change"); await settle();
    routes.unshift(["/api/labels/import/confirm", [429, "busy — try again in a moment"]]);
    $("lbl-preview").click(targetFor(tagsIn($("lbl-preview").innerHTML, (n, a) => n === "button" && a["data-import"] === "yes")[0])); await settle();
    check(!$("lbl-preview").hidden && $("lbl-import-error").textContent.startsWith("Busy"), "a busy confirm keeps the preview");
    routes.unshift(["/api/labels/import/confirm", [200, { imported: 2, dropped: 3 }]]);
    $("lbl-preview").click(targetFor(tagsIn($("lbl-preview").innerHTML, (n, a) => n === "button" && a["data-import"] === "yes")[0])); await settle();
    eq($("lbl-imported").textContent, "Imported 2 labels · 3 no longer match your wallets", "the confirm's result counts the dropped records");
    // A saved config drops a waiting import on the page too (the server already did).
    $("lbl-file").dispatch("change"); await settle();
    check(!$("lbl-preview").hidden, "(a preview is waiting)");
    routes.unshift(["/config", [200, ""]]);
    await saveWith("c-save", "c", "pw");
    check($("lbl-preview").hidden && BT.S.labels.preview === null, "a saved config closes the waiting import preview");
    // Every reset of the Receive state carries `editing`.
    check(BT.S.recv.editing === false, "the Receive state after a config save has editing: false");

    // Unnamed wallets are "Wallet N" in Settings too, as on every other tab.
    const unnamed = JSON.parse(JSON.stringify(config));
    unnamed.wallets[1].name = "";
    routes.unshift(["/api/config", [200, unnamed]]);
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); await settle();
    G.location.hash = "#settings"; fire("hashchange"); await settle();
    check($("w-list").innerHTML.includes('<span class="wname">Wallet 2</span>') && !$("w-list").innerHTML.includes("Unnamed"),
          "Settings names an unnamed wallet 'Wallet 2'");
    eq(BT.walletsToForget(unnamed, []).map(w => w.name)[1], "Wallet 2", "…and so does the removal confirmation");
    eq(BT.walletLabel("", 0), "Wallet 1", "one helper: 'Wallet N' by place in the config");

    // An equivalent re-typing keeps the wallet (the server's id decides); a real change asks.
    const segRow = { ...config.wallets[0] };
    const draftOf = (descriptor, newId) => config.wallets.map((w, i) => ({ id: w.id, name: w.name, descriptor: i === 0 ? descriptor : w.descriptor,
      orig: { name: w.name, descriptor: w.descriptor }, ...(i === 0 && newId ? { newId, idFor: descriptor } : {}) }));
    eq(BT.walletsToForget(config, draftOf(segRow.descriptor)), [], "unchanged descriptors: nothing forgotten");
    eq(BT.walletsToForget(config, draftOf(segRow.descriptor.replace(/h/g, "'"), segRow.id)), [], "the same id from the server: nothing forgotten");
    eq(BT.walletsToForget(config, draftOf("wpkh(other)", "zzzzzzzz")).map(w => [w.name, w.changed]), [["Segwit", true]],
       "another id: the old wallet would be forgotten");
    eq(BT.walletsToForget(config, draftOf("wpkh(not asked yet)")).length, 1, "an id not asked yet counts as another wallet (ask first)");
    routes.unshift(["/api/config", [200, config]]);
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); await settle();
    G.location.hash = "#settings"; fire("hashchange"); await settle();
    let idAsks = [];
    routes.unshift(["/api/wallet-id", (url, opts) => { idAsks.push(JSON.parse(opts.body).descriptor); return [200, { id: config.wallets[0].id }]; }]);
    routes.unshift(["/config", [200, ""]]);
    const editBtn = tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "0")[0];
    $("w-list").click(targetFor(editBtn)); await settle();
    const retyped = config.wallets[0].descriptor.includes("h") ? config.wallets[0].descriptor.replace(/h/g, "'") : config.wallets[0].descriptor + " ";
    $("w-desc-0").value = retyped;
    fetchLog.length = 0;
    await saveWith("w-save", "w", "pw");
    check(idAsks.length === 1 && $("w-forget").hidden && fetchLog.some(c => c.url === "/config"),
          "an equivalent descriptor: the server's id says same wallet — saved without the deletion warning");
    routes.unshift(["/api/wallet-id", [400, "not a valid descriptor: bad"]]);
    $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "0")[0])); await settle();
    $("w-desc-0").value = "wpkh(bad)"; fetchLog.length = 0;
    $("w-save").click(); await settle();
    check($("w-error").textContent === "Segwit: not a valid descriptor: bad" && $("w-ask").hidden && fetchLog.every(c => c.url !== "/config"),
          "an invalid descriptor: the server's reason, nothing saved");

    // Activity says "offline" only when offline; while connecting it is checking.
    BT = boot({ hash: "#activity" });
    routes.unshift([/^\/api\/transactions(\?|$)/, [200, { items: [], next_cursor: null, pending_available: false }]]);
    await settle();
    sources[0].emit("state", { ...liveState, phase: "connecting" }); await settle();
    BT.S.stale.tx = true; await BT.route(false); await settle();
    check($("tx-list").innerHTML.includes("Checking pending transactions…") && !$("tx-list").innerHTML.includes("offline"),
          "connecting: 'Checking pending transactions…', never 'offline'");
    sources[0].emit("state", { ...liveState, phase: "offline", retry_at: null }); await settle();
    BT.renderAll();
    check($("tx-list").innerHTML.includes("Pending transactions unavailable while offline."), "offline: unavailable while offline");

    // The countdown never reads "retrying in now".
    eq(BT.pillModel({ phase: "offline", tip: 140, retry_at: 70, last_contact: 40 }, 70, false).text,
       "Offline — retrying now · last seen block 140, 30 s ago", "pill: retrying now once the countdown is over");
    check(!/in now/.test(BT.pillModel({ phase: "offline", retry_at: 10 }, 70, false).text), "…also when the retry time is past");

    // D47: the address ceiling — an amber pill of its own (no countdown, no Restart), the reason
    // and what helps in Settings → Wallets, pending unavailable; gone again once Live.
    const ceiling = { ...liveState, phase: "too_many_addresses", retry_at: null, address_limit: 20000,
                      error: "your wallets need more watched addresses than this app supports (20,000)" };
    eq(BT.pillModel(ceiling, 70, false),
       { tone: "off", pulse: false, title: ceiling.error, text: "Sync paused — your wallets need more than 20,000 addresses" },
       "pill: the address ceiling, amber, with the number");
    sources[0].emit("state", ceiling); await settle();
    check($("pill").className === "pill t-off" && $("pill-restart").hidden, "…amber (never red), no Restart");
    const ceilingHtml = $("w-ceiling").innerHTML.replace(/\s+/g, " ");
    check(!$("w-ceiling").hidden && ceilingHtml.includes("(20,000)") &&
          /remove a wallet here first/.test(ceilingHtml) &&
          /lower the gap limit in Settings → Node/.test(ceilingHtml) &&
          /frees only the unused addresses/.test(ceilingHtml) && !/\bConnection\b/.test(ceilingHtml),
          "Settings → Wallets says the ceiling, the number, to remove a wallet first and what lowering frees");
    BT.renderAll();
    check($("tx-list").innerHTML.includes("Pending transactions unavailable while offline."), "…pending unavailable meanwhile");
    sources[0].emit("state", liveState); await settle();
    check($("w-ceiling").hidden, "…and the note goes once the engine is Live again");

    // D47: a change renders only the tab on screen; the others render when shown.
    {
      // Counts every write of an element's innerHTML from now on.
      const spy = el => {
        let n = 0;
        const d = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(el), "innerHTML");
        Object.defineProperty(el, "innerHTML", { configurable: true,
          get() { return d.get.call(this); }, set(v) { n++; d.set.call(this, v); } });
        return () => n;
      };
      const toTab = async t => { G.location.hash = `#${t}`; fire("hashchange"); await settle(); };
      const portfolioGets = () => fetchLog.filter(f => f.url === "/api/portfolio/stored").length;
      // Startup: the page's own load and the first state event share one request.
      BT = boot({ hash: "#overview" });
      sources[0].emit("state", liveState); await settle();
      eq(portfolioGets(), 1, "startup: the portfolio is fetched once");
      // A later change while a load is in flight gets one more request after it, not a share.
      BT.onState({ ...liveState, version: 31, store_version: 31 }); BT.onState({ ...liveState, version: 32, store_version: 32 });
      await settle();
      eq(portfolioGets(), 3, "a change during a load: one more request after it (coalesced)");
      // Coins drawn once, then back to Overview: a nudge there doesn't rebuild the coins.
      await toTab("coins");
      check($("coins-table").innerHTML.includes("<tr"), "Coins drawn");
      await toTab("overview");
      const coinsWrites = spy($("coins-table")), totalWrites = spy($("total"));
      BT.onState({ ...liveState, version: 40, store_version: 40, tip: 141 }); await settle();
      eq(coinsWrites(), 0, "a nudge on Overview doesn't rebuild Coins");
      check(totalWrites() >= 1, "…while Overview itself is redrawn");
      check(BT.S.dirty.has("coins") && BT.S.dirty.has("privacy"), "…the hidden tabs are marked to render when shown");
      // Switching to the marked tab renders it once — when its privacy notes arrive.
      const privacyGets = () => fetchLog.filter(f => f.url === "/api/privacy").length;
      const pvBefore = privacyGets();
      await toTab("coins");
      eq(coinsWrites(), 1, "switching to a stale Coins renders it once");
      eq(privacyGets(), pvBefore + 1, "…with fresh privacy notes");
      check(!BT.S.dirty.has("coins"), "…and it is no longer marked");
      // A nudge while on Coins: one render, once the notes are back (not one per load).
      BT.onState({ ...liveState, version: 41, store_version: 41, tip: 142 }); await settle();
      eq(coinsWrites(), 2, "a nudge on Coins renders it once");
      // Hide amounts toggled here is right on the next tab, and back.
      const coinAmt = asBtc(portfolio.utxos[0].value), totalAmt = asBtc(portfolio.total_confirmed);
      check($("coins-table").innerHTML.includes(coinAmt), "Coins shows a coin's amount");
      $("hide-toggle").click(); await settle();
      check(!$("coins-table").innerHTML.includes(coinAmt) && $("coins-table").innerHTML.includes("amount hidden"),
            "Hide amounts on Coins: masked here");
      await toTab("overview");
      check($("total").innerHTML.includes("amount hidden") && !$("total").innerHTML.includes(totalAmt),
            "…and on Overview once shown");
      $("hide-toggle").click(); await settle();
      check($("total").innerHTML.includes(totalAmt), "turned off on Overview: the total is back");
      await toTab("coins");
      check($("coins-table").innerHTML.includes(coinAmt), "…and Coins' amounts once Coins is shown");
    }

    // A failed Coins search is shown as an error, not as "No coins match".
    BT = boot({ hash: "#coins" }); await settle();
    routes.unshift([/^\/api\/labels\/coins\?q=/, [500, "database is locked"]]);
    $("coins-q").value = "cold"; $("coins-q").dispatch("input"); timers[timers.length - 1](); await settle();
    check(!$("coins-error").hidden && $("coins-error").textContent === "Couldn't search your coins: database is locked" &&
          !$("coins-table").innerHTML.includes("No coins match"), "a failed Coins search shows the error");
    routes.unshift([/^\/api\/labels\/coins\?q=/, [200, { matches: [] }]]);
    $("coins-q").value = "colder"; $("coins-q").dispatch("input"); timers[timers.length - 1](); await settle();
    check($("coins-error").hidden && $("coins-table").innerHTML.includes("No coins match"), "…and a search that works clears it");

    // Coins says Add label without an own label (an inherited one doesn't count).
    const cp = JSON.parse(JSON.stringify(portfolio));
    cp.utxos.forEach(u => { u.label = null; });
    cp.utxos[0].label = { text: "Mine", from: "coin" };
    cp.utxos[1].label = { text: "From the address", from: "address" };
    BT = boot({ hash: "#coins", p: cp }); await settle();
    const refOf = u => `${u.txid}:${u.vout}`;
    // The label button is in the opened coin: a real button (it does something), never a link.
    const actText = ref => {
      BT.S.coins.open = ref; BT.renderAll();
      const b = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit" && a["data-ref"] === ref)[0];
      const m = new RegExp(`data-ref="${ref}">([^<]*)<`).exec($("coins-table").innerHTML);
      return b && b.className === "btn-sm" && m ? m[1] : null;
    };
    eq([actText(refOf(cp.utxos[0])), actText(refOf(cp.utxos[1])), actText(refOf(cp.utxos[2]))], ["Edit label", "Add label", "Add label"],
       "Coins: the opened coin's button says Edit label with an own label, Add label otherwise (inherited or none)");
    BT.S.coins.open = null; BT.renderAll();

    // The Receive editor has the counter and Remove label (only with a label, never its text).
    BT = boot({ hash: "#overview" }); await settle();
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    $("recv-lbl-add").click(); await settle();
    check($("recv-lbl-remove").hidden && $("recv-lbl-count").textContent === "0 / 255", "Receive editor: a counter; no Remove without a label");
    $("recv-lbl-input").value = "Alice — invoice 12"; $("recv-lbl-input").dispatch("input");
    eq($("recv-lbl-count").textContent, "18 / 255", "the Receive counter follows the typing");
    let rPosts = [];
    routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); rPosts.push(b); return [200, { label: b.label || null }]; }]);
    $("recv-lbl-save").click(); await settle();
    $("recv-lbl-add").click(); await settle();
    check(!$("recv-lbl-remove").hidden && /id="recv-lbl-remove" hidden>Remove label<\/button>/.test(readFile(`${root}/src/web/index.html`)),
          "with a label: Remove label (its text not on the button)");
    check(!["recv-lbl", "recv-address", "recv-index"].some(id => id !== "recv-lbl" && $(id).textContent.includes("Alice")),
          "the saved label is not shown on the Receive screen");
    $("recv-lbl-remove").click(); await settle();
    eq([rPosts[rPosts.length - 1].label, $("toast").textContent, $("recv-lbl-add").textContent], ["", "Label removed", "Add label"],
       "Remove label posts an empty label; back to Add label");

    // ---- 17. failed loads say what failed, and filter failures clear or keep the right rows ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      routes.unshift(["/api/labels", [500, "database <b>error</b>"]]);
      $("sub-data").click(); await settle();
      check(!$("lbl-stats").textContent.includes("Loading") &&
            $("lbl-stats").textContent === "Couldn't count your labels: database <b>error</b>" &&
            $("lbl-stats").innerHTML.includes("&lt;b&gt;error&lt;/b&gt;"),
            "failed label counts say what failed, escaped");
      routes.unshift(["/api/labels", [200, { total: 3, transactions: 1, coins: 1, addresses: 1 }]]);
      $("sub-data").click(); await settle();
      check($("lbl-stats").textContent === "3 labels on this device · 1 transaction · 1 coin · 1 address",
            "a later label count clears the error");

      BT = boot({ hash: "#settings" }); await settle();
      BT.onState(liveState); await settle();
      routes.unshift(["/api/transactions?limit=5", [500, "database <b>error</b>"]]);
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      check($("recent").textContent.includes("Couldn't load recent activity: database <b>error</b>"),
            "a failed recent list says what failed");
      $("unit-sats").click(); await settle();
      check($("recent").textContent.includes("Couldn't load recent activity: database <b>error</b>") &&
            !$("recent").textContent.includes("Loading") && $("recent").innerHTML.includes("&lt;b&gt;error&lt;/b&gt;"),
            "the recent list keeps the error after a redraw");
      routes.unshift(["/api/transactions?limit=5", [200, fx("tx_recent")]]);
      BT.onState({ ...liveState, store_version: liveState.store_version + 1 }); await settle();
      check(!$("recent").textContent.includes("Couldn't load") &&
            ($("recent").innerHTML.match(/<li>/g) || []).length === 5,
            "a later recent answer clears the error and shows the rows");

      BT = boot({ hash: "#activity" }); await settle();
      BT.onState(liveState); await settle();
      const rowCount = () => ($("tx-list").innerHTML.match(/class="tx-row"/g) || []).length;
      check(rowCount() > 0, "Activity loaded its rows first");
      routes.unshift([/^\/api\/transactions(\?|$)/, [500, "database error"]]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check(rowCount() > 0 && !$("tx-error").hidden &&
            $("tx-error").textContent === "Couldn't load activity: database error",
            "a failed background refresh of the same filter keeps its rows");
      routes.unshift([/^\/api\/transactions\?type=sent/, [500, "database error"]]);
      $("act-type").value = "sent"; $("act-type").dispatch("change"); await settle();
      check(rowCount() === 0 && !$("tx-error").hidden &&
            $("tx-error").textContent === "Couldn't load activity: database error",
            "a failed new filter clears the old filter's rows");
      $("unit-sats").click(); await settle();
      check(rowCount() === 0 && !$("tx-list").textContent.includes("Loading") && !$("tx-error").hidden,
            "a redraw after a failed new filter keeps the error, not Loading…");
      routes.unshift([/^\/api\/transactions\?type=received/, [200, fx("tx_all")]]);
      $("act-type").value = "received"; $("act-type").dispatch("change"); await settle();
      check(rowCount() > 0 && $("tx-error").hidden, "a filter that works brings the rows back and clears the error");
    }

    // ---- 18. Activity recovers from failed loads without stale rows, Loading… or lost focus ----
    {
      const TX = /^\/api\/transactions(\?|$)/;
      const go = async h => { G.location.hash = h; fire("hashchange"); await settle(); };
      const rowCount = () => ($("tx-list").innerHTML.match(/class="tx-row"/g) || []).length;

      // A redraw while the first load is in flight, then its failure: no "Loading activity…" stays.
      BT = boot({ hash: "#overview" }); await settle(); BT.onState(liveState); await settle();
      const held = []; routes.unshift([TX, () => new Promise(ok => held.push(ok))]);
      await go("#activity"); $("unit-sats").click(); await settle();
      while (held.length) { held.shift()([500, "database error"]); await settle(); }
      check(!$("tx-list").textContent.includes("Loading") && !$("tx-error").hidden,
            "a failed first load doesn't stay on Loading… after a redraw");

      const failSent = async () => {
        routes.unshift([/type=sent/, [500, "database error"]]);
        $("act-type").value = "sent"; $("act-type").dispatch("change"); await settle();
      };

      // A failed new filter drops the old list's state; the next change reads the filter again.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      const firstTx = BT.S.tx.items.find(t => t.txid).txid;
      BT.S.tx.open.add(firstTx);
      BT.S.tx.details.set(firstTx, fx("detail_sent"));
      BT.S.tx.pages = 2;
      BT.S.tx.pending = [{ txid: "ab".repeat(32) }];
      $("tx-new").hidden = false;
      await failSent();
      check(BT.S.tx.open.size === 0 && BT.S.tx.details.size === 0 && BT.S.tx.pages === 0 &&
            BT.S.tx.pending.length === 0 && $("tx-new").hidden,
            "a failed new filter drops the old rows' pages, open rows, details and banner");
      routes.unshift([TX, [200, fx("tx_all")]]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check(rowCount() > 0 && $("tx-new").hidden, "the next change reads the failed filter again");

      // A label saved elsewhere after a failed filter leaves Activity stale, so returning reads it.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      await failSent(); await go("#coins");
      routes.unshift([TX, [200, fx("tx_all")]]);
      await BT.afterLabelsChanged(); await settle(); await go("#activity");
      check(rowCount() > 0, "back on Activity after a label save, the list is read again");

      // Saving a label before Activity was ever opened leaves it stale to read when opened.
      BT = boot({ hash: "#overview" }); await settle();
      await BT.afterLabelsChanged(); await settle();
      await go("#activity");
      check(rowCount() > 0, "a label saved before Activity opens doesn't leave it on Loading…");

      // A failed source switch restores the focus to its button.
      const sourceBtn = id => targetFor(tagsIn($("act-source").innerHTML, (n, a) => n === "button" && a["data-source"] === id)[0]);
      BT = boot({ hash: "#activity", ln: fx("lightning") }); await settle(); BT.onState(liveState); await settle();
      routes.unshift([/^\/api\/transactions\?source=onchain$/, [500, "database error"]]);
      document.activeElement = null;
      $("act-source").click(sourceBtn("onchain")); await settle();
      check(document.activeElement === $("act-src-onchain") && BT.S.tx.refocus === null && !$("tx-error").hidden,
            "a failed source filter restores the focus to its button");

      // A failed show-failed-payments switch has no button left: focus goes to the pressed source.
      BT = boot({ hash: "#overview", ln: fx("lightning") }); await settle(); BT.onState(liveState); await settle();
      routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, fx("feed_lightning")]]);
      await go("#activity?source=lightning");
      check($("tx-list").innerHTML.includes("data-ln-failed"), "the failed-payments switch is shown");
      routes.unshift([/^\/api\/transactions\?source=lightning&failed=1$/, [500, "database error"]]);
      const failedBtn = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && "data-ln-failed" in a)[0];
      $("tx-list").click(targetFor(failedBtn)); await settle();
      check(document.activeElement === $("act-src-lightning") && BT.S.tx.refocus === null && !$("tx-error").hidden,
            "a failed failed-payments switch focuses the pressed source button");

      // Lightning pressed, then All before the answer; All's read fails: its rows stay, and a
      // later refresh leaves the focus where the reader put it.
      BT = boot({ hash: "#activity", ln: fx("lightning") }); await settle(); BT.onState(liveState); await settle();
      const late = []; routes.unshift([TX, () => new Promise(ok => late.push(ok))]);
      $("act-source").click(sourceBtn("lightning")); await settle();
      BT.setTxSource("all"); await settle();
      while (late.length) { late.shift()([500, "database error"]); await settle(); }
      check(rowCount() > 0 && BT.S.tx.refocus === null, "a failed load that keeps its rows leaves no focus waiting");
      routes.unshift([TX, [200, fx("tx_all")]]);
      document.activeElement = $("act-type");
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check(document.activeElement === $("act-type"), "a later refresh doesn't take the focus");
    }

    // ---- 19. a failed load's redraw keeps the focus and closes an editor it removed ----
    {
      BT = boot({ hash: "#overview" }); await settle(); BT.onState(liveState); await settle();
      const card = $("wcard-3r0wrtd9");
      card.focus();
      routes.unshift(["/api/transactions?limit=5", [500, "database error"]]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check($("recent").textContent.includes("Couldn't load recent activity") &&
            document.activeElement === card && card.isConnected,
            "a failed recent list keeps the focus on a wallet card");

      const d = JSON.parse(JSON.stringify(fx("detail_sent")));
      d.labels = { tx: null, inputs: d.inputs.map(() => null), outputs: d.outputs.map(() => null) };
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift([`/api/transactions/${d.txid}`, [200, d]]);
      const button = (box, want) => targetFor(tagsIn(box.innerHTML, (n, a) => n === "button" && want(a))[0]);
      $("tx-list").click(button($("tx-list"), a => a["data-tx"] === d.txid)); await settle();
      $("tx-list").click(button($(`txd-${d.txid}`), a => a["data-label-act"] === "edit" && a["data-kind"] === "tx")); await settle();
      check(BT.S.edit !== null && $("lbl-edit-input").isConnected, "the label editor is open in its row");
      routes.unshift([/^\/api\/transactions\?type=sent/, [500, "database error"]]);
      $("act-type").value = "sent"; $("act-type").dispatch("change"); await settle();
      check(BT.S.edit === null && !$("lbl-edit-input").isConnected,
            "a failed new filter closes the label editor its rows held");
    }

    // ---- 20. the page key: a late tab leaves a newer tab's key in place ----
    {
      const NEW_KEY = "n".repeat(64);
      // Two pages share the storage. This page loaded with PAGE_KEY; another page unlocked
      // again and stored NEW_KEY. A late 401 here must not remove the newer key.
      BT = boot({ hash: "#overview" }); await settle();
      storage["bradar.key"] = NEW_KEY;
      routes.unshift(["/api/portfolio/stored", [401, "locked"]]);
      sources[0].emit("state", { ...liveState, version: liveState.version + 1 }); await settle();
      eq([storage["bradar.key"], G.location.href], [NEW_KEY, "/"],
         "a late 401 in a tab with an old key leaves the newer tab's key in place");
      // Reloading the newer tab still finds its key and sends it.
      BT = boot({ hash: "#overview", keepStorage: true }); await settle();
      check(fetchLog.length > 0 && fetchLog.every(f => f.headers["X-BT-Key"] === NEW_KEY) &&
            sources[0].url === `/api/events?k=${NEW_KEY}`,
            "the newer tab reloads with its key still stored");

      // The suspended tab's stream delivers `locked` after the new unlock stored its key.
      BT = boot({ hash: "#overview" }); await settle();
      storage["bradar.key"] = NEW_KEY;
      sources[0].emit("locked", {}); await settle();
      eq([storage["bradar.key"], G.location.href], [NEW_KEY, "/"],
         "a late locked event in an old tab leaves the newer key in place");

      // The stream broke and GET /api/live answers 401: the other 401 path to goHome.
      BT = boot({ hash: "#overview" }); await settle();
      storage["bradar.key"] = NEW_KEY;
      routes.unshift(["/api/live", [401, "locked"]]);
      sources[0].emit("error", {}); await settle();
      eq([storage["bradar.key"], G.location.href], [NEW_KEY, "/"],
         "a 401 on /api/live in an old tab leaves the newer key in place");

      // The same key: an ended session's own key is still removed.
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/portfolio/stored", [401, "locked"]]);
      sources[0].emit("state", { ...liveState, version: liveState.version + 1 }); await settle();
      check(!("bradar.key" in storage) && G.location.href === "/",
            "a 401 with this page's own key still removes it");

      // No stored key (another tab already forgot it): nothing is removed or recreated.
      BT = boot({ hash: "#overview" }); await settle();
      delete storage["bradar.key"];
      routes.unshift(["/api/portfolio/stored", [401, "locked"]]);
      sources[0].emit("state", { ...liveState, version: liveState.version + 1 }); await settle();
      check(!("bradar.key" in storage) && G.location.href === "/",
            "a 401 with no stored key leaves storage without one");

      // Lock in the newer tab sends its key and removes it.
      storage["bradar.key"] = NEW_KEY;
      BT = boot({ hash: "#overview", keepStorage: true }); await settle();
      routes.unshift(["/logout", [303, ""]]);
      $("lock").click(); await settle();
      check(fetchLog.some(f => f.url === "/logout" && f.headers["X-BT-Key"] === NEW_KEY) &&
            !("bradar.key" in storage) && G.location.href === "/",
            "Lock in the newer tab sends its key and removes it");

      // Lock in the old tab (its key no longer matches the session) leaves the newer key.
      BT = boot({ hash: "#overview" }); await settle();
      storage["bradar.key"] = NEW_KEY;
      routes.unshift(["/logout", [303, ""]]);
      $("lock").click(); await settle();
      check(fetchLog.some(f => f.url === "/logout" && f.headers["X-BT-Key"] === PAGE_KEY) &&
            storage["bradar.key"] === NEW_KEY && G.location.href === "/",
            "Lock in the old tab leaves the newer tab's key in place");
    }

    // ---- 21. small windows: bar scrolls away, field borders show, footer names the node ----
    {
      const CSS = readFile(`${root}/src/web/app.css`);
      const AUTH = readFile(`${root}/src/web/auth.css`);
      const INDEX = readFile(`${root}/src/web/index.html`);
      const bare = text => text.replace(/\/\*[\s\S]*?\*\//g, "");
      // The rules of a stylesheet (or of a block), top-level @media blocks skipped.
      const rules = text => {
        const css = bare(text);
        const out = [];
        for (let i = 0; i < css.length;) {
          const open = css.indexOf("{", i);
          if (open < 0) break;
          const prelude = css.slice(i, open).trim();
          let depth = 0, j = open;
          for (; j < css.length; j++) {
            if (css[j] === "{") depth++;
            else if (css[j] === "}" && --depth === 0) break;
          }
          if (!prelude.startsWith("@")) out.push({ sel: prelude.split(",").map(s => s.trim()), decls: css.slice(open + 1, j) });
          i = j + 1;
        }
        return out;
      };
      const declsOf = (list, selector) => list.filter(r => r.sel.includes(selector)).map(r => r.decls).join(";");
      const mediaBlock = (css, at) => {
        const s = bare(css);
        const start = s.indexOf(at);
        if (start < 0) return "";
        const open = s.indexOf("{", start);
        let depth = 0;
        for (let j = open; j >= 0 && j < s.length; j++) {
          if (s[j] === "{") depth++;
          else if (s[j] === "}" && --depth === 0) return s.slice(open + 1, j);
        }
        return "";
      };
      const appRules = rules(CSS);
      check(/position:\s*sticky/.test(declsOf(appRules, ".topbar")) && /top:\s*0/.test(declsOf(appRules, ".topbar")),
            "larger windows: the top bar stays at the top");
      check(/scroll-padding-top:\s*5rem/.test(declsOf(appRules, "html")),
            "…with an initial scroll padding before the script runs");
      // The padding follows the bar's real height while it is sticky (its status text can make
      // it wrap) and goes when the bar is static (the stylesheet's 1rem applies then).
      BT = boot({ hash: "#overview" }); await settle();
      const bar = $("topbar");
      bar.offsetHeight = 63; barPosition = "sticky"; fireResize();
      const pad63 = document.documentElement.style.scrollPaddingTop;
      check(parseFloat(pad63) >= 63, "the sticky bar's height sets the scroll padding (at least 63 px)");
      bar.offsetHeight = 142; fireResize();
      const pad142 = document.documentElement.style.scrollPaddingTop;
      check(parseFloat(pad142) >= 142 && parseFloat(pad142) > parseFloat(pad63),
            "…it grows with the bar when the status text wraps it (63 → 142 px)");
      barPosition = "static"; fire("resize");
      check(document.documentElement.style.scrollPaddingTop === "",
            "…and is cleared when the bar is static on a small window");
      barPosition = "sticky"; fire("resize");
      check(parseFloat(document.documentElement.style.scrollPaddingTop) >= 142,
            "…and comes back at the bar's height when a window resize makes it sticky again");
      const small = mediaBlock(CSS, "@media (max-width: 760px), (max-height: 500px)");
      const smallRules = rules(small);
      check(small !== "" && /position:\s*static/.test(declsOf(smallRules, ".topbar")) &&
            /scroll-padding-top:\s*1rem/.test(declsOf(smallRules, "html")),
            "at most 760 px wide or 500 px high: the bar scrolls away with the page");

      const colorOf = (text, name) => {
        const m = new RegExp(`${name}:\\s*(#[0-9a-fA-F]{6})`).exec(bare(text));
        return m ? m[1] : null;
      };
      const luminance = hex => {
        const n = parseInt(hex.slice(1), 16);
        const c = v => { v /= 255; return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; };
        return 0.2126 * c((n >> 16) & 255) + 0.7152 * c((n >> 8) & 255) + 0.0722 * c(n & 255);
      };
      const contrast = (a, b) => {
        const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x);
        return (hi + 0.05) / (lo + 0.05);
      };
      const borderContrast = (text, list, selector) => {
        const m = /border:\s*1px solid var\((--[a-z0-9-]+)\)/.exec(declsOf(list, selector));
        if (!m) return null;
        const col = colorOf(text, m[1]);
        const bg = colorOf(text, "--bg"), panel = colorOf(text, "--panel");
        return col && bg && panel ? [contrast(col, bg), contrast(col, panel)] : null;
      };
      const visibleBorder = pair => !!pair && pair.every(r => r >= 3);
      const inputSel = 'input[type="text"]';
      check(visibleBorder(borderContrast(CSS, appRules, inputSel)), "an empty text field's border has at least 3:1 on the page and on cards");
      check(visibleBorder(borderContrast(CSS, appRules, "textarea")), "…and so does a text area's border");
      const authRules = rules(AUTH);
      check(colorOf(AUTH, "--lv-note") && visibleBorder(borderContrast(AUTH, authRules, "input")),
            "…on the setup and unlock pages too");
      check(/border:\s*1px solid var\(--line\)/.test(declsOf(appRules, "button")) &&
            /border:\s*1px solid var\(--line\)/.test(declsOf(appRules, "select")) &&
            /outline:\s*2px solid var\(--btc\)/.test(declsOf(appRules, ":focus-visible")),
            "buttons, selects and the orange focus ring stay as they are");

      const footer = ((INDEX.match(/<footer[^>]*>([\s\S]*?)<\/footer>/) || [])[1] || "").replace(/<[^>]+>/g, "").replace(/\s+/g, " ").trim();
      check(/queried from your own node over Tor/.test(footer) && /Nothing is sent anywhere else\./.test(footer),
            "the footer says your node is asked over Tor and nothing else is sent");
      check(!/Nothing leaves this machine/.test(footer), "…not that nothing leaves this machine");
    }
