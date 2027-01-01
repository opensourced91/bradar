    // ---- 8. settings: each section saves only its own fields ----
    BT = boot({ hash: "#settings" }); await settle();
    const fields = ["tor_proxy", "electrum_onion", "electrum_port", "gap_limit", "auto_lock_minutes", "dust_threshold_sats"];
    const base = BT.sectionPayload(config, "none", {}, "pw");
    eq([base.revision, config.revision], [0, 0], "the payload carries the config revision it was read with");
    const conn = BT.sectionPayload(config, "connection",
      { tor_proxy: "127.0.0.1:9150", electrum_onion: "x.onion", electrum_port: 1, gap_limit: 30 }, "pw");
    eq(fields.filter(f => conn[f] !== base[f]), ["tor_proxy", "electrum_onion", "electrum_port", "gap_limit"], "connection changes only its fields");
    eq(conn.wallets, base.wallets, "connection keeps the wallets");
    const sec = BT.sectionPayload(config, "security", { auto_lock_minutes: 5 }, "pw");
    eq(fields.filter(f => sec[f] !== base[f]), ["auto_lock_minutes"], "security changes only auto-lock");
    const wal = BT.sectionPayload(config, "wallets", { wallets: [{ name: "A", descriptor: "d" }] }, "pw");
    eq(fields.filter(f => wal[f] !== base[f]), [], "wallets change no connection/security field");
    const priv = BT.sectionPayload(config, "privacy", { dust_threshold_sats: 2500 }, "pw");
    eq(fields.filter(f => priv[f] !== base[f]), ["dust_threshold_sats"], "privacy changes only the dust threshold");
    // D53: the next-spend setting travels with every section's save, and only Privacy changes it.
    const offCfg = { ...config, check_next_spends: false };
    eq([BT.sectionPayload(offCfg, "connection", conn, "pw").check_next_spends, BT.sectionPayload(config, "security", { auto_lock_minutes: 5 }, "pw").check_next_spends],
       [false, true], "other sections keep the next-spend setting as stored (absent = on)");
    eq(BT.sectionPayload(config, "privacy", { dust_threshold_sats: 1000, check_next_spends: false }, "pw").check_next_spends, false, "Privacy saves the next-spend setting");
    // Through the real form + POST.
    routes.unshift(["/config", (url, opts) => [200, ""]]);
    // D58: the passphrase is asked when Save is pressed — no field in the form, an inline confirm.
    const SET = readFile(`${root}/src/web/index.html`);
    check(!/type="password"/.test(SET.slice(SET.indexOf('id="c-form"'), SET.indexOf('id="c-ask"'))) &&
          !/type="password"/.test(SET.slice(SET.indexOf('id="set-privacy"'), SET.indexOf('id="p-ask"'))),
          "no passphrase field in the forms themselves");
    $("c-gap").value = "25";
    $("c-save").click(); await settle();
    check(fetchLog.every(c => c.url !== "/config") && !$("c-ask").hidden && document.activeElement === $("c-pass"),
          "Save opens the confirm, the passphrase field focused; nothing sent yet");
    eq($("c-ask-text").textContent, `Save the Electrum connection: ${config.electrum_onion.slice(0, 10)}…${config.electrum_onion.slice(-12)}:${config.electrum_port} through the Tor proxy ${config.tor_proxy}, gap limit 25. Enter your passphrase to confirm.`,
       "…with one sentence saying what will be saved");
    $("c-ask").dispatch("keydown", { key: "Escape" }); await settle();
    check($("c-ask").hidden && document.activeElement === $("c-save") && fetchLog.every(c => c.url !== "/config"), "Escape cancels, focus back on Save");
    $("c-save").click(); await settle();
    $("c-ok").click(); await settle();
    check(fetchLog.every(c => c.url !== "/config") && $("c-ask-error").textContent === "Enter your passphrase." && !$("c-ask").hidden,
          "no passphrase: nothing sent, the confirm stays");
    $("c-pass").value = "correct horse battery staple";
    $("c-pass").dispatch("keydown", { key: "Enter" }); await settle();
    const post = fetchLog.find(c => c.url === "/config");
    const sent = JSON.parse(post.body);
    eq([sent.gap_limit, sent.passphrase, sent.auto_lock_minutes, sent.tor_proxy, sent.wallets.length],
       [25, "correct horse battery staple", config.auto_lock_minutes, config.tor_proxy, config.wallets.length],
       "Save connection posts the server config with only the connection changed");
    check($("c-pass").value === "" && $("c-ask").hidden, "Enter saves; the field is cleared and the confirm closes");
    check(!fetchLog.some(c => /correct horse/.test(c.url)) && !Object.values(storage).some(v => /correct horse/.test(v)) &&
          !$("c-ask").innerHTML.includes("correct horse"), "the passphrase never reaches a URL, the storage or the DOM");
    // Wallets: removing one asks first; nothing is posted until confirmed.
    fetchLog.length = 0;
    const wl = $("w-list").innerHTML;
    check(wl.includes("Multisig 2-of-3 · SegWit") && wl.includes("verify it on your coordinator") && wl.includes(config.wallets[2].first_address),
          "wallet rows: type label, first receive address, multisig advice");
    check(wl.includes("Vault &lt;b&gt;2-of-3&lt;/b&gt;"), "wallet row names are escaped");
    check(!tagsIn(wl, (n, a) => a["data-act"] === "w-remove" || a["data-act"] === "w-remove-ask").length,
          "a wallet row: Edit only — Remove lives in its editor's danger area");
    $("w-list").click(targetFor(tagsIn(wl, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "1")[0])); await settle();
    const ed = $("w-list").innerHTML;
    check(ed.indexOf('data-act="w-done"') < ed.indexOf('class="danger"') && ed.includes("When you save, its stored history and its labels are deleted"),
          "the editor: Done, then the danger area at the bottom, saying what is deleted");
    $("w-list").click(targetFor(tagsIn(ed, (n, a) => n === "button" && a["data-act"] === "w-remove-ask")[0])); await settle();
    check($("w-list").innerHTML.includes("Remove <bdi>'Taproot'</bdi>?") && document.activeElement === $("w-rm-yes-1"), "Remove… asks inline, focus on Remove");
    $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-remove-no")[0])); await settle();
    check(BT.S.cfg.draft.length === 3 && !$("w-list").innerHTML.includes("Remove <bdi>"), "Cancel keeps the wallet");
    $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-remove-ask")[0])); await settle();
    $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-remove")[0])); await settle();
    BT.S.labelSources = { names: ["taproot-source"], loading: false, failed: false };
    $("w-save").click(); await settle();
    check(!$("w-ask").hidden && !$("w-forget").hidden && fetchLog.every(c => c.url !== "/config"), "saving a removal: the confirm says what is deleted first");
    check($("w-ask-text").textContent.startsWith("Save 1 change to your wallets: 'Taproot' removed."), "…what will be saved, in one sentence");
    check($("w-confirm-list").textContent.includes("Removing 'Taproot' permanently deletes its history"), "the confirmation names the wallet");
    eq($("w-ok").textContent, "Delete history, labels & save", "…and its button says it deletes");
    $("w-pass").value = "correct horse battery staple";
    $("w-ok").click(); await settle();
    const wpost = JSON.parse(fetchLog.find(c => c.url === "/config").body);
    eq(wpost.wallets.map(w => w.name), ["Segwit", "Vault <b>2-of-3</b>"], "confirmed: the wallets without the removed one");
    eq([wpost.gap_limit, wpost.auto_lock_minutes], [config.gap_limit, config.auto_lock_minutes], "…and nothing else changed");
    check(BT.S.labelSources.names === null && BT.S.labelSources.failed === false,
          "saving wallets resets the source suggestions (the removed wallet's labels are gone)");
    // A wallet's default origin: shown on its row, kept by every other section's save, set by
    // the Origin selector of the wallet editor, posted with the wallets.
    eq(base.wallets.map(w => w.origin), ["kyc", null, null], "the payload carries each wallet's default origin");
    eq(conn.wallets.map(w => w.origin), ["kyc", null, null], "saving another section keeps the default origins");
    BT = boot({ hash: "#settings" }); await settle();
    routes.unshift(["/config", [200, ""]]);
    let WL = $("w-list").innerHTML;
    check(WL.includes('<span class="muted">Origin</span> KYC') && (WL.match(/>Origin</g) || []).length === 1,
          "a wallet with a default origin shows it; the others show nothing");
    $("w-list").click(targetFor(tagsIn(WL, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "1")[0])); await settle();
    WL = $("w-list").innerHTML;
    const sel = tagsIn(WL, (n, a) => n === "select" && a.id === "w-origin-1")[0];
    check(sel && sel.attrs["aria-describedby"] === "w-origin-hint-1" && WL.includes('<label for="w-origin-1">Origin</label>') &&
          WL.includes('id="w-origin-hint-1">For this wallet\'s coins whose labels have no #kyc or #nokyc tag.</span>'),
          "the editor has an Origin selector, labelled, with its one-line hint");
    eq(tagsIn(WL, n => n === "option").map(o => o.attrs.value), ["", "kyc", "non_kyc"], "its options: Unknown · KYC · non-KYC");
    check(WL.includes('<option value="" selected>Unknown</option>') && WL.includes('<option value="non_kyc">non-KYC</option>') && $("w-origin-1").value === "",
          "no default: Unknown is selected");
    $("w-origin-1").value = "non_kyc";
    $("w-list").click(targetFor(tagsIn(WL, (n, a) => n === "button" && a["data-act"] === "w-done" && a["data-i"] === "1")[0])); await settle();
    check($("w-list").innerHTML.includes('<span class="muted">Origin</span> non-KYC'), "Done: the row shows the new origin");
    fetchLog.length = 0;
    await saveWith("w-save", "w", "pw");
    const opost = JSON.parse(fetchLog.find(c => c.url === "/config").body);
    eq(opost.wallets.map(w => [w.name, w.origin]), [["Segwit", "kyc"], ["Taproot", "non_kyc"], ["Vault <b>2-of-3</b>", null]],
       "Save wallets posts each wallet's origin");
    check($("w-forget").hidden && fetchLog.every(c => c.url !== "/api/wallet-id"), "an origin change forgets nothing and asks nothing more");
    eq(BT.walletChanges(config, [{ ...BT.S.cfg.draft[0], name: "Daily" }, { id: "", name: "New", descriptor: "x", origin: "", orig: null }]),
       ["'Segwit' renamed to 'Daily'", "'New' added", "'Taproot' removed", "'Vault <b>2-of-3</b>' removed"], "the changes in words");
    // Editing a wallet that has a default keeps it selected.
    $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "0")[0])); await settle();
    check($("w-origin-0").value === "kyc" && $("w-list").innerHTML.includes('<option value="kyc" selected>KYC</option>'), "a wallet's default is selected in its editor");

    // D67 §1, §6: a KYC wallet's optional Source field — the label editor's name rule and
    // suggestions, its row summary, the change list, the payload and the report reload.
    BT = boot({ hash: "#settings" }); await settle();
    const walletSourceFetches = [];
    routes.unshift(["/api/labels/sources", url => { walletSourceFetches.push(url); return [200, { sources: ["exchange-a", "exchange-b"] }]; }]);
    let SWH = $("w-list").innerHTML;
    $("w-list").click(targetFor(tagsIn(SWH, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "1")[0])); await settle();
    eq([$("w-source-field-1").hidden, walletSourceFetches.length], [true, 0],
       "no KYC origin: the Source field is hidden and no suggestions are asked");
    $("w-origin-1").value = "kyc"; $("w-list").dispatch("change", { target: $("w-origin-1") }); await settle();
    check(!$("w-source-field-1").hidden && $("w-list").innerHTML.includes('id="w-source-hint-1"') &&
          $("w-list").innerHTML.includes('placeholder="e.g. exchange-a"'),
          "choosing KYC shows the optional Source field, with its hint");
    eq(walletSourceFetches.length, 1, "choosing KYC asks /api/labels/sources once");
    check($("w-source-list-1").innerHTML.includes('<option value="exchange-a"></option>') &&
          $("w-source-list-1").innerHTML.includes('<option value="exchange-b"></option>'),
          "…and suggests the names the route returns");
    $("w-source-1").value = "Exchange-B"; $("w-list").dispatch("input", { target: $("w-source-1") });
    eq([$("w-source-error-1").hidden, $("w-source-error-1").textContent], [true, ""], "a valid name shows no error");
    $("w-list").dispatch("change", { target: $("w-source-1") });
    eq($("w-source-1").value, "exchange-b", "a valid name is lower-cased on change, like the label editor");
    $("w-source-1").value = "bad!"; $("w-list").dispatch("input", { target: $("w-source-1") });
    $("w-list").dispatch("change", { target: $("w-source-1") });
    check($("w-source-1").value === "bad!" && !$("w-source-error-1").hidden &&
          $("w-source-error-1").textContent.includes("1 to 32"),
          "an invalid name shows the label editor's message by the field");
    const done1 = () => targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-done" && a["data-i"] === "1")[0]);
    $("w-list").click(done1()); await settle();
    check(BT.S.cfg.draft[1].editing && !$("w-source-error-1").hidden, "Done keeps the editor open while the name is invalid");
    $("w-source-1").value = "Exchange-B"; $("w-list").dispatch("change", { target: $("w-source-1") });
    $("w-list").click(done1()); await settle();
    SWH = $("w-list").innerHTML;
    check(SWH.includes('<span class="muted">Origin</span> KYC · <span class="muted">Source</span> exchange-b'),
          "the row summary shows the origin and its named source");
    check(BT.walletChanges(config, BT.S.cfg.draft).includes("'Taproot' source set to exchange-b") &&
          BT.walletChanges(config, BT.S.cfg.draft).includes("'Taproot' set to KYC origin"),
          "the change list before saving names the source");
    // Changing the origin away from KYC hides and clears the source.
    $("w-list").click(targetFor(tagsIn(SWH, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "1")[0])); await settle();
    $("w-origin-1").value = "non_kyc"; $("w-list").dispatch("change", { target: $("w-origin-1") }); await settle();
    check($("w-source-field-1").hidden && $("w-source-1").value === "" && BT.S.cfg.draft[1].origin_source === "",
          "changing away from KYC hides and clears the source");
    $("w-origin-1").value = "kyc"; $("w-list").dispatch("change", { target: $("w-origin-1") }); await settle();
    $("w-source-1").value = "Exchange-B"; $("w-list").dispatch("change", { target: $("w-source-1") });
    $("w-list").click(done1()); await settle();
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    await saveWith("w-save", "w", "pw");
    const spost = JSON.parse(fetchLog.find(c => c.url === "/config").body);
    eq(spost.wallets.map(w => [w.name, w.origin, w.origin_source]),
       [["Segwit", "kyc", null], ["Taproot", "kyc", "exchange-b"], ["Vault <b>2-of-3</b>", null, null]],
       "Save wallets posts each wallet's named KYC source");
    check(fetchLog.every(c => c.url !== "/rescan") && BT.S.stale.pv,
          "a source change starts no rescan and re-reads the report");
    fetchLog.length = 0;
    G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check(fetchLog.some(c => c.url === "/api/privacy"), "…the report is re-read on the Privacy tab");
    // The change list names a changed or cleared source too.
    const srv = { wallets: [{ ...config.wallets[1], origin: "kyc", origin_source: "exchange-b" }] };
    eq(BT.walletChanges(srv, [{ ...BT.S.cfg.draft[1], origin: "kyc", origin_source: "other" }]),
       ["'Taproot' source changed to other"], "the change list names a changed source");
    eq(BT.walletChanges(srv, [{ ...BT.S.cfg.draft[1], origin: "kyc", origin_source: "exchange-b" }]),
       [], "…and no line when the source is unchanged");
    eq(BT.walletChanges(srv, [{ ...BT.S.cfg.draft[1], origin: "kyc", origin_source: "" }]),
       ["'Taproot' source cleared"], "…and a cleared source");

    // A server error (D29 text) shows as text, never markup.
    routes.unshift(["/config", [400, "Electrum host must be a v3 onion <img src=x onerror=alert(1)>"]]);
    await saveWith("c-save", "c", "pw");
    check($("c-ask-error").textContent.includes("<img src=x") && !$("c-ask-error").innerHTML.includes("<img"), "an error text is shown as text");

    // A stale save (409) reloads the current settings and says what happened; it is never
    // resent by itself, and making the change again with the reloaded revision succeeds.
    BT = boot({ hash: "#settings" }); await settle();
    BT.showSection("security"); await settle();
    const newerCfg = JSON.parse(JSON.stringify(config));
    newerCfg.auto_lock_minutes = 45;
    newerCfg.revision = 7;
    routes.unshift(["/config", [409, "settings changed meanwhile — reload"]]);
    routes.unshift(["/api/config", [200, newerCfg]]);
    fetchLog.length = 0;
    $("s-autolock").value = "30";
    $("c-gap").value = "55";
    $("p-dust").value = "4321";
    await saveWith("s-save", "s", "pw");
    const stalePosts = fetchLog.filter(c => c.url === "/config");
    const stalePostAt = fetchLog.findIndex(c => c.url === "/config");
    const staleGetAt = fetchLog.findIndex(c => c.url === "/api/config");
    eq(stalePosts.length, 1, "a stale save is sent once — never resent by itself");
    check(stalePostAt >= 0 && staleGetAt > stalePostAt, "on 409 the page loads the settings again");
    check($("s-ask").hidden && $("s-saved").textContent === "" &&
          $("s-error").textContent.includes("Your settings changed after this page read them") &&
          $("s-error").textContent.includes("This save changed nothing") &&
          $("s-error").textContent.includes("The page now shows the current settings") &&
          $("s-error").textContent.includes("anything typed in the forms may have been lost") &&
          $("s-error").textContent.includes("Make your change again."),
          "on 409 the confirm closes and the message says what happened and that typing may be lost");
    eq([$("s-autolock").value, BT.S.cfg.server.revision, JSON.parse(stalePosts[0].body).revision],
       [45, 7, 0], "the page shows the current settings; the refused save carried the old revision");
    eq([String($("c-gap").value), String($("p-dust").value)], ["20", "1000"],
       "on 409 the full reload still refills every section, not only the saved one");
    routes.unshift(["/config", [200, ""]]);
    routes.unshift(["/api/config", [200, newerCfg]]);
    fetchLog.length = 0;
    $("s-autolock").value = "30";
    await saveWith("s-save", "s", "pw");
    const retryPost = fetchLog.find(c => c.url === "/config");
    check(retryPost && JSON.parse(retryPost.body).revision === 7 && $("s-ask").hidden && $("s-error").textContent === "",
          "making the change again sends the current revision and succeeds");

    // A lost answer leaves the page on the old copy; saving another section then sends the old
    // revision and gets 409, after which the page reloads the current settings and says so.
    BT = boot({ hash: "#settings" }); await settle();
    BT.showSection("security"); await settle();
    const savedCfg = JSON.parse(JSON.stringify(config));
    savedCfg.auto_lock_minutes = 30;
    savedCfg.revision = 1;
    const lostSent = [];
    let lostFirst = true;
    routes.unshift(["/config", (url, opts) => {
      lostSent.push(JSON.parse(opts.body));
      if (lostFirst) { lostFirst = false; throw new Error("Failed to fetch"); }
      return [409, "settings changed meanwhile — reload"];
    }]);
    routes.unshift(["/api/config", [200, savedCfg]]);
    fetchLog.length = 0;
    $("s-autolock").value = "30";
    $("s-save").click(); await settle();
    $("s-pass").value = "pw"; $("s-ok").click(); await settle();
    check($("s-ask-error").textContent === "Couldn't reach the app: Failed to fetch" && !$("s-ask").hidden,
          "a lost answer leaves the confirm open with the network error");
    eq([BT.S.cfg.server.revision, $("s-autolock").value], [0, "30"],
       "the page still holds the settings it read before the save");
    BT.showSection("privacy"); await settle();
    $("p-dust").value = "2500";
    await saveWith("p-save", "p", "pw");
    eq(lostSent.map(b => [b.revision, b.auto_lock_minutes, b.dust_threshold_sats]),
       [[0, 30, 1000], [0, 15, 2500]], "both saves from the old copy carry its revision 0");
    check($("p-ask").hidden && $("p-error").textContent.includes("Your settings changed after this page read them") &&
          $("p-error").textContent.includes("anything typed in the forms may have been lost"),
          "the next section's save gets 409, closes the confirm and says what happened");
    eq([BT.S.cfg.server.revision, $("s-autolock").value, $("p-dust").value],
       [1, 30, 1000], "the page reloads the current settings; the unsaved typing is gone");
    check(lostSent.length === 2, "the refused save is not sent again by itself");

    // A confirm opened on old settings keeps the settings it was opened on, so a reload while
    // it is open cannot send old wallets with the newer revision and delete a wallet.
    BT = boot({ hash: "#settings" }); await settle();
    BT.showSection("security"); await settle();
    const newerWallets = JSON.parse(JSON.stringify(config));
    newerWallets.revision = 7;
    newerWallets.wallets.push({ ...newerWallets.wallets[0], id: "zzzzzzzz", name: "Added in B", descriptor: "wpkh(other)" });
    let down = true;
    routes.unshift(["/api/config", () => { if (down) throw new Error("Failed to fetch"); return [200, newerWallets]; }]);
    routes.unshift(["/config", [409, "settings changed meanwhile — reload"]]);
    await saveWith("s-save", "s", "pw");               // 409, and the reload fails
    BT.showSection("wallets"); await settle();
    $("w-save").click(); await settle();               // the wallets confirm opens on the old list
    G.location.hash = "#overview"; fire("hashchange"); await settle();
    down = false;
    G.location.hash = "#settings"; fire("hashchange"); await settle();   // the router reloads
    routes.unshift(["/config", [200, ""]]); fetchLog.length = 0;
    $("w-pass").value = "pw"; $("w-ok").click(); await settle();
    const oldSent = fetchLog.filter(c => c.url === "/config").map(c => JSON.parse(c.body));
    check(oldSent.length === 1 && oldSent[0].revision === 0 && oldSent[0].wallets.length === config.wallets.length,
          "old wallets are never sent with the new revision");

    // When the reload hides the form holding a section's error line (a Lightning node is now
    // configured), the message shows at the top of Settings instead.
    const newerLn = JSON.parse(JSON.stringify(config));
    newerLn.revision = 1;
    newerLn.lightning = { kind: "lnd", onion: "b".repeat(56) + ".onion", port: 8080, calls: [], missing: [], cert_pinned: false };
    BT = boot({ hash: "#settings" }); await settle(); BT.showSection("node"); await settle();
    $("ln-onion").value = "a".repeat(56) + ".onion"; $("ln-port").value = "8080"; $("ln-mac-hex").value = "00";
    routes.unshift(["/api/config", [200, newerLn]]);
    routes.unshift(["/config", [409, "settings changed meanwhile — reload"]]);
    await saveWith("ln-save", "ln", "pw");
    check($("ln-form").hidden && $("cfg-load-error").textContent.includes("Your settings changed after this page read them") &&
          $("cfg-load-error").textContent.includes("nothing was saved"),
          "when the reload hides the form, the message is visible at the top of Settings");

    // The node-wallet save's message: by its button when the Wallets card is shown, at the top
    // of Settings when the user moved to another section before the 409 came back.
    const accData = { missing: null, proposal: { gap_limit: 20, accounts: [
      { name: "default", kind: "Native SegWit", path: "m/84'/0'/0'", receive: 3, change: 2, watch_only: false, skipped: null,
        wallets: [{ name: "Node", descriptor: "wpkh(node)", id: "cccccccc", chains: "both", watched_by: null }], gap: [] }] } };
    const withLn = JSON.parse(JSON.stringify(config));
    withLn.lightning = { kind: "lnd", onion: "b".repeat(56) + ".onion", port: 8080, calls: [], missing: [], cert_pinned: false };
    for (const moveTo of [null, "node"]) {
      BT = boot({ hash: "#settings" });
      routes.unshift(["/api/config", [200, withLn]]);
      await settle(); BT.showSection("wallets"); await settle();
      routes.unshift(["/api/lightning/accounts", [200, accData]]);
      $("ln-acc-read").click(); await settle();
      routes.unshift(["/config", () => { if (moveTo) BT.showSection(moveTo); return [409, "settings changed meanwhile — reload"]; }]);
      $("ln-acc-save").click(); await settle();
      $("lnacc-pass").value = "pw"; $("lnacc-ok").click(); await settle();
      const said = id => $(id).textContent.includes("This save changed nothing");
      if (!moveTo) check(said("ln-acc-error"), "the message is by the node-wallet Save button");
      else check(said("cfg-load-error"), "with the Wallets card hidden, the message is at the top");
    }

    // ---- 9. hostile wallet names everywhere ----
    const hostile = JSON.parse(JSON.stringify(portfolio));
    hostile.wallets[0].name = `<img src=x onerror=alert(1)>"'`;
    BT = boot({ p: hostile }); await settle();
    for (const tab of ["overview", "activity", "coins", "receive"]) { G.location.hash = `#${tab}`; fire("hashchange"); await settle(); }
    const all = ["wallet-cards", "recent", "tx-list", "coins-table", "recv-wallets", "act-wallet", "coins-wallet"].map(id => $(id).innerHTML).join("\n");
    check(!all.includes("<img") && all.includes("&lt;img src=x onerror=alert(1)&gt;&quot;&#39;"), "a hostile wallet name is escaped on every tab");

    // ---- 10. live: reload rules ----
    const plan = BT.planReload(liveState, { ...liveState, version: liveState.version + 1 });
    eq(plan, { portfolio: false, store: false, pendingTxs: false }, "a version-only change reloads nothing");
    eq(BT.planReload(liveState, { ...liveState, store_version: 99 }).store, true, "a store change reloads stored data");
    eq(BT.pillModel({ phase: "offline", tip: 140, retry_at: 100, last_contact: 40 }, 70, false).text,
       "Offline — retrying in 30 s · last seen block 140, 30 s ago", "pill: offline countdown");

    // ---- 11. truthful inputs, compact wallets, axes, fees, receive lines, badges, no plans ----
    BT = boot({ hash: "#overview" }); await settle();
    sources[0].emit("state", liveState); await settle();
    const UNKNOWN_COIN = "Unknown coin — amount and address not stored";
    const ext = { prev_txid: "ab".repeat(32), prev_vout: 0, owner: null, change: false, path: null };
    eq(BT.ioLabel({ ...ext, value: null, address: null }, true, false), UNKNOWN_COIN, "an input of unknown value says so");
    eq(BT.ioLabel({ ...ext, value: 5000, address: null }, true, false), "Non-standard script (no address)",
       "a known value without an address is a non-standard script");
    eq(BT.ioLabel({ ...ext, prev_txid: "0".repeat(64), value: null, address: null }, true, false),
       "coinbase — newly mined coins", "a coinbase input keeps its label");
    check(BT.ioLabel({ ...ext, value: null, address: null }, true, true).startsWith("Unknown while pending"),
          "a pending tx's unresolved coin says why it is unknown");
    eq(BT.ioLabel({ ...ext, value: 1, address: "bc1qx" }, false, false), "bc1qx", "a normal address is shown as is");
    // Through the real detail view: a tx with an external input of unknown value and no size.
    const legacy = JSON.parse(JSON.stringify(fx("detail_sent")));
    legacy.txid = "cd".repeat(32);
    legacy.vsize = null;
    legacy.inputs.push({ vin: 1, prev_txid: "ef".repeat(32), prev_vout: 3, value: null, address: null,
                         owner: null, change: false, path: null });
    legacy.inputs.push({ vin: 2, prev_txid: "12".repeat(32), prev_vout: 0, value: 777, address: null,
                         owner: null, change: false, path: null });
    routes.unshift([`/api/transactions/${legacy.txid}`, [200, legacy]]);
    G.location.hash = `#activity?tx=${legacy.txid}`; fire("hashchange"); await settle();
    const focus = $("tx-focus").innerHTML;
    check(focus.includes(UNKNOWN_COIN) && focus.includes("amount unknown"), "detail: the unknown input and its amount say so");
    check(focus.includes("rate <b>unknown</b>") && !focus.includes(" vB</b>"), "detail: no size → the rate is unknown, no size shown");
    check(!/catch-up|older version|not loaded/i.test(focus), "detail: no wording about versions or a later catch-up");
    check(focus.includes("Non-standard script (no address)") && focus.includes("0.00 000 777"), "detail: a non-standard input with its value");
    check(!focus.includes("0.00 000 000") && !focus.includes("no standard address") && !focus.replace("rate <b>unknown</b>", "").includes(">unknown<"),
          "an unknown value is never shown as zero, nor as the old labels");
    // Fees always in sats, under both units; amounts follow the switch.
    const feeChecks = () => {
      const l = $("tx-list").innerHTML, f = $("tx-focus").innerHTML;
      return l.includes("fee 1,000 sats · ") && f.includes("Fee <b>1,000 sats</b>") && !/fee [0-9.]+ [0-9]{3} [0-9]{3} BTC/.test(l);
    };
    check(feeChecks() && $("tx-list").innerHTML.includes("−0.00 031 000"), "BTC unit: fees in sats, amounts in BTC");
    $("unit-sats").click(); await settle();
    check(feeChecks() && $("tx-list").innerHTML.includes("−31,000"), "sats unit: fees in sats, amounts in sats");
    $("unit-btc").click(); await settle();
    eq(BT.feeText(123456), "123,456 sats", "a fee's text");
    // The Confirmed badge is neutral; green stays for received amounts.
    check($("tx-list").innerHTML.includes('<span class="tag">Confirmed</span>') && !/tag ok/.test($("tx-list").innerHTML),
          "Confirmed is a neutral badge in Activity");
    check($("tx-list").innerHTML.includes('class="tx-amt in"'), "received amounts keep their green class");
    // Coins: a pending coin's age is "—", and Confirmed is neutral there too.
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    const coinsHTML = $("coins-table").innerHTML;
    check(coinsHTML.includes('<td class="age"><span aria-hidden="true">—</span><span class="sr">no age yet</span></td>') && !coinsHTML.includes("<td>pending</td>"),
          "a pending coin's age is —");
    check(!/tag ok/.test(coinsHTML) && coinsHTML.includes('<span class="tag">Confirmed</span>'), "Confirmed is neutral in Coins");
    // Overview: the wallet cards come after the chart, compact.
    const INDEX = readFile(`${root}/src/web/index.html`);
    const CSS = readFile(`${root}/src/web/app.css`);
    check(INDEX.indexOf('id="chart"') < INDEX.indexOf('id="wallet-cards"') &&
          INDEX.indexOf('id="wallet-cards"') < INDEX.indexOf('id="recent"'), "wallet cards sit below the chart, above recent activity");
    check(/\.cards \{[^}]*calc\(\(100% - 2\.4rem\) \/ 4\)/.test(CSS), "at most four cards per row");
    G.location.hash = "#overview"; fire("hashchange"); await settle();
    const wc = $("wallet-cards").innerHTML;
    const segCard = wc.split('<a class="wcard"')[1];
    check(/<div class="wcard-head wcard-name"><span class="wname">Segwit<\/span><span class="kind">Native SegWit<\/span><\/div>/.test(segCard),
          "card: the whole name (no title, no ellipsis), then the type on its own line");
    check(/\.wcard-name \{[^}]*flex-direction: column/.test(CSS) && /\.wcard-name \.wname \{[^}]*white-space: normal/.test(CSS),
          "…laid out one under the other, the name wrapping instead of cut");
    check(segCard.startsWith(' id="wcard-3r0wrtd9" href="#coins?wallet=3r0wrtd9">') && segCard.includes('<span class="wlink">Coins'),
          "a card is a link to Coins filtered to its wallet");
    check(/<div class="wmeta">5 coins · <span class="pending">pending /.test(segCard), "card: 'N coins · pending …' on one line");
    check(segCard.indexOf('class="wmeta"') < segCard.indexOf('class="share"') && segCard.includes('viewBox="0 0 100 2"'),
          "card: a thin share bar last");
    check(segCard.includes('<span class="wshare">97%'), "card: the share next to the balance");
    $("hide-toggle").click(); await settle();
    const hiddenCards = $("wallet-cards").innerHTML;
    check(!hiddenCards.includes("wshare") && !hiddenCards.includes('class="share"') && !hiddenCards.includes("0.00 046 000"),
          "hide amounts masks balances, shares and bars");
    $("hide-toggle").click(); await settle();
    // A wallet's share never prints a false 0% or 100% (the bar width is unchanged).
    const shareCard = (confirmed, total) => BT.walletCardsHTML({
      wallets: [{ wallet: 0, id: "3r0wrtd9", name: "Segwit", kind: "Native SegWit", confirmed }],
      utxos: [], total_confirmed: total });
    const shareOf = (confirmed, total) => (shareCard(confirmed, total).match(/<span class="wshare">([^%]*)%/) || [])[1];
    eq([shareOf(0, 1000), shareOf(500, 18000000), shareOf(525, 10000), shareOf(996, 1000), shareOf(1000, 1000), shareOf(994, 1000)],
       ["0", "<0.1", "5.3", ">99", "100", "99"],
       "a wallet's share: 0 and 100 exact, a tiny one <0.1%, 99.6 as >99%, 5.25 as 5.3%, 99.4 as 99%");
    BT.S.hide = true;
    check(!shareCard(525, 10000).includes("wshare"), "…and Hide amounts still masks it");
    BT.S.hide = false;
    // On a phone every field is 1rem, so iOS Safari does not zoom the page on focus.
    const mediaBlock = (css, query) => {
      const at = css.indexOf(query);
      const open = at < 0 ? -1 : css.indexOf("{", at);
      let depth = 0;
      for (let i = open; i >= 0 && i < css.length; i++) {
        if (css[i] === "{") depth++;
        else if (css[i] === "}" && --depth === 0) return css.slice(open + 1, i).replace(/\/\*[\s\S]*?\*\//g, "");
      }
      return "";
    };
    const setsRem = (block, selector) => [...block.matchAll(/([^{}]+)\{([^{}]*)\}/g)]
      .some(m => m[1].split(",").map(s => s.trim()).includes(selector) && /(?:^|;)\s*font-size:\s*1rem\s*(?:;|$)/.test(m[2]));
    const phone = mediaBlock(CSS, "@media (max-width: 760px)");
    const appFields = ["select", 'input[type="text"]', 'input[type="number"]', 'input[type="password"]', 'input[type="search"]', "input.mono", "textarea", "textarea.mono"];
    check(appFields.every(s => setsRem(phone, s)), "phone: select and every text field (mono and textarea too) is 1rem");
    const AUTH = readFile(`${root}/src/web/auth.css`);
    check(["input", "input.mono", ".card input"].every(s => setsRem(mediaBlock(AUTH, "@media (max-width: 760px)"), s)),
          "…and the setup and unlock pages' fields, the unlock card's included");
    const viewports = [INDEX, readFile(`${root}/src/web/setup.html`), readFile(`${root}/src/web/unlock.html`)]
      .map(html => (html.match(/<meta name="viewport" content="([^"]*)"/) || [])[1] || "");
    check(viewports.every(v => v && !/maximum-scale|user-scalable/i.test(v)), "…with pinch-zoom kept (no maximum-scale or user-scalable)");
    // Axes: nice ticks in the current unit; years when the range spans several.
    const mant = v => Number(String(v).replace(/0+$/, "").replace(/^0+/, "") || 0);
    const nice = [1, 2, 5, 97500, 123456789, 2.1e9, 999].map(m => BT.niceTicks(m));
    check(nice.every((t, i) => [1, 2, 5].includes(mant(t.step)) && t.top >= [1, 2, 5, 97500, 123456789, 2.1e9, 999][i] &&
          t.ticks.every(v => v % t.step === 0) && t.ticks.length >= 3 && t.ticks.length <= 9),
          "ticks are multiples of a 1/2/5×10ⁿ step, covering the maximum");
    eq(BT.niceTicks(97500), { step: 20000, top: 100000, ticks: [0, 20000, 40000, 60000, 80000, 100000] }, "97,500 sats → 0…100,000 by 20,000");
    eq([BT.fmtAxis(40000, 20000), BT.fmtAxis(5e8, 1e8), BT.fmtAxis(25e6, 5e6)], ["0.0004", "5", "0.25"], "BTC tick labels: just the decimals the step needs");
    const chartHTML = $("chart").innerHTML;
    check(chartHTML.includes(">0.0010<") && chartHTML.includes(">0.0004<") && !chartHTML.includes("0.0010725"), "the chart uses the nice ticks");
    const d2020 = Date.UTC(2020, 8, 14) / 1000, d2026 = Date.UTC(2026, 10, 1) / 1000;
    check(BT.dateTicks(d2020, d2026, 5).every(t => /\d{4}$/.test(t.label)), "a multi-year range labels its years");
    check(BT.dateTicks(Date.UTC(2026, 1, 1) / 1000, Date.UTC(2026, 9, 1) / 1000, 5).every(t => !/\d{4}$/.test(t.label)),
          "a range within one year leaves the year out");
    check(chartHTML.includes(", 2020<"), "the chart's dates carry the year");
    $("unit-sats").click(); await settle();
    check($("chart").innerHTML.includes(">100,000<") && $("chart").innerHTML.includes(">20,000<"), "sats unit: the same nice ticks in sats");
    $("unit-btc").click(); await settle();
    // Receive: whole groups per line, two balanced lines when long, never an orphan.
    const lineOk = (a, lines) => lines.flat().join("") === a && lines.flat().every((g, i, all) => g.length === 4 || i === all.length - 1);
    const p2wpkh = fx("receive_seg").address, p2tr = "bc1p" + "q".repeat(58), p2pkh = "1BvBMSEYstWetqTFn5Au4m4GFg7xJaNVN2";
    eq(BT.addressLines(p2wpkh).map(l => l.length), [6, 5], "a 42-character address: two lines of 6 and 5 groups");
    eq(BT.addressLines(p2tr).map(l => l.length), [8, 8], "a 62-character address: two lines of 8");
    eq(BT.addressLines("bc1q" + "x".repeat(28)).map(l => l.length), [8], "a short address: one line");
    check([p2wpkh, p2tr, p2pkh].every(a => lineOk(a, BT.addressLines(a))), "lines break only on 4-character group boundaries");
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    eq(($("recv-address").innerHTML.match(/class="addr-line"/g) || []).length, 2, "the address renders as two lines");
    // No plans in the UI: not in the served page, not in anything rendered.
    const served = INDEX + readFile(`${root}/src/web/setup.html`) + readFile(`${root}/src/web/unlock.html`);
    check(!/epic|roadmap|coming soon|arrive with/i.test(served.replace(/<!--[\s\S]*?-->/g, "")), "no roadmap words in the served pages");
    for (const tab of ["overview", "activity", "coins", "receive"]) { G.location.hash = `#${tab}`; fire("hashchange"); await settle(); }
    const rendered = ["wallet-cards", "recent", "chart", "tx-list", "tx-focus", "coins-table", "recv-address", "recv-index"]
      .map(id => $(id).textContent).join("\n");
    check(!/epic|roadmap|coming soon|arrive with|\bphase\b|\bD\d+\b/i.test(rendered), "no roadmap words or decision numbers rendered");

    // Rescan, Restart and Setup say what is deleted; Lightning is named only with a node.
    const ONION_T = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion";
    const nodeCfg = kind => ({ ...config, lightning: { kind, onion: ONION_T, port: kind === "cln" ? 3010 : 8080,
      calls: [], missing: [], cert_pinned: false } });
    const readRescan = async cfg => {
      BT = boot({ hash: "#overview" });
      await settle();
      if (cfg) routes.unshift(["/api/config", [200, cfg]]);
      G.location.hash = "#settings"; fire("hashchange"); await settle();
      $("sub-data").click(); await settle();
      $("rescan-ask").click(); await settle();
      return [$("rescan-question").textContent, $("pill-restart").title];
    };
    const PLAIN = "Your on-chain transactions and labels stay.";
    const LIGHTNING_LOSS = "Your Lightning node's stored payments, invoices and channel transactions are deleted first and fetched again; what the node no longer has is lost.";
    const [qNone, tNone] = await readRescan(null);
    check(qNone === `Re-check every address with your node now? Over Tor this can take a few minutes. ${PLAIN}` &&
          !qNone.includes("Lightning") && tNone.includes(PLAIN) && !tNone.includes("Lightning"),
          "rescan question and Restart title, no node: the on-chain data stays, Lightning is never mentioned");
    for (const kind of ["lnd", "cln"]) {
      const [q, t] = await readRescan(nodeCfg(kind));
      check(q === `Re-check every address with your node now? Over Tor this can take a few minutes. ${PLAIN} ${LIGHTNING_LOSS}` &&
            t.includes(PLAIN) && t.includes(LIGHTNING_LOSS),
            `rescan question and Restart title, ${kind}: the stored Lightning history is deleted and fetched again, what the node no longer has is lost`);
    }
    check(INDEX.replace(/\s+/g, " ").includes("Your on-chain data stays on screen; progress shows in the status at the top.") &&
          !INDEX.includes("nothing is deleted"), "the rescan hint says only the on-chain data stays on screen");
    const setupPage = readFile(`${root}/src/web/setup.html`).replace(/\s+/g, " ");
    check(setupPage.includes("if you forget it, you re-enter your descriptors, and your labels come back only from a labels export or older copies of vault.age and history.db, if you still know the passphrase that opens them."),
          "the Setup page says labels come back only from a labels export or older copies of the old files, which need a passphrase you still know");

    // ---- saving one section leaves the typing in the other sections alone ----
    {
      const wHtml = () => $("w-list").innerHTML;
      const wBtn = (act, i) => targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === act && a["data-i"] === String(i))[0]);
      const typedIn = async () => {
        $("c-tor").value = "127.0.0.1:9150";
        $("c-onion").value = "x".repeat(56) + ".onion";
        $("c-port").value = "50002";
        $("c-gap").value = "55";
        $("s-autolock").value = "30";
        $("p-dust").value = "4321";
        $("p-next").checked = false;
        $("ln-onion").value = "y".repeat(56) + ".onion";
        $("ln-port").value = "8080";
        $("ln-mac-hex").value = "00";
        $("w-list").click(wBtn("w-edit", 1)); await settle();
        $("w-name-1").value = "Typed name";
        $("w-list").click(wBtn("w-done", 1)); await settle();
      };
      const TYPED = { "c-gap": "55", "s-autolock": "30", "p-dust": "4321", "ln-onion": "y".repeat(56) + ".onion", "ln-port": "8080" };
      const SAVE_ONE = [
        { section: "connection", k: "c", save: "c-save", own: ["c-gap"], settled: () => String($("c-gap").value) === "20" },
        { section: "security", k: "s", save: "s-save", own: ["s-autolock"], settled: () => String($("s-autolock").value) === "15" },
        { section: "privacy", k: "p", save: "p-save", own: ["p-dust"], settled: () => String($("p-dust").value) === "1000" && $("p-next").checked === true },
        { section: "lightning", k: "ln", save: "ln-save", own: ["ln-onion", "ln-port"],
          settled: () => $("ln-onion").value === "" && $("ln-port").value === "" },
        { section: "wallets", k: "w", save: "w-save", own: ["w-name-1"],
          settled: () => !wHtml().includes("Typed name") },
      ];
      for (const c of SAVE_ONE) {
        BT = boot({ hash: "#settings" }); await settle();
        BT.showSection(c.section === "connection" || c.section === "lightning" ? "node" : c.section); await settle();
        await typedIn();
        routes.unshift(["/config", [200, ""]]);
        await saveWith(c.save, c.k, "pw");
        const fieldsOk = Object.entries(TYPED).every(([id, v]) => c.own.includes(id) || $(id).value === v);
        const nextOk = c.section === "privacy" ? $("p-next").checked === true : $("p-next").checked === false;
        const walletOk = c.section === "wallets" ? !wHtml().includes("Typed name") : wHtml().includes("Typed name");
        check(fieldsOk && nextOk && walletOk, `saving ${c.section} leaves typing in every other section and the changed wallet alone`);
        check(c.settled(), `saving ${c.section} refills its own fields from the stored settings`);
      }
      // Typing in an open wallet editor survives a save in another section too.
      BT = boot({ hash: "#settings" }); await settle();
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-name-1").value = "Still typing";
      $("c-gap").value = "55";
      routes.unshift(["/config", [200, ""]]);
      await saveWith("s-save", "s", "pw");
      check($("w-name-1").value === "Still typing" && wHtml().includes('id="w-name-1"') && $("c-gap").value === "55",
            "saving another section keeps the open wallet editor and its typing");
    }

    // ---- the page refuses a number the server cannot read, before the passphrase ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      BT.showSection("node"); await settle();
      const base = { "c-port": "50001", "c-gap": "20", "s-autolock": "15", "p-dust": "1000", "ln-port": "8080" };
      const setBase = () => { for (const [id, v] of Object.entries(base)) $(id).value = v; };
      $("ln-onion").value = "a".repeat(56) + ".onion";
      $("ln-mac-hex").value = "00";
      const refuses = async (saveId, field, value, errId, sentence) => {
        setBase();
        $(field).value = value;
        $(saveId).click(); await settle();
        check($(errId).textContent === sentence && document.activeElement === $(field) && !BT.S.cfg.ask &&
              fetchLog.every(c => c.url !== "/config"),
              `${field} = ${value}: refused beside Save before the passphrase, focus on the field — ${sentence}`);
      };
      await refuses("c-save", "c-port", "70000", "c-error", "The port must be a whole number from 1 to 65535.");
      await refuses("c-save", "c-port", "50001.5", "c-error", "The port must be a whole number from 1 to 65535.");
      await refuses("c-save", "c-port", "-1", "c-error", "The port must be a whole number from 1 to 65535.");
      await refuses("c-save", "c-gap", "1.5", "c-error", "The gap limit must be a whole number from 1 to 1000.");
      await refuses("c-save", "c-gap", "-5", "c-error", "The gap limit must be a whole number from 1 to 1000.");
      await refuses("c-save", "c-gap", "4294967296", "c-error", "The gap limit must be a whole number from 1 to 1000.");
      await refuses("s-save", "s-autolock", "15.5", "s-error", "Auto-lock must be a whole number of minutes from 1 to 720.");
      await refuses("s-save", "s-autolock", "-1", "s-error", "Auto-lock must be a whole number of minutes from 1 to 720.");
      await refuses("s-save", "s-autolock", "4294967296", "s-error", "Auto-lock must be a whole number of minutes from 1 to 720.");
      await refuses("p-save", "p-dust", "1000.5", "p-error", "The dust threshold must be a whole number of sats from 1 to 100,000.");
      await refuses("p-save", "p-dust", "-100", "p-error", "The dust threshold must be a whole number of sats from 1 to 100,000.");
      await refuses("p-save", "p-dust", String(2 ** 64), "p-error", "The dust threshold must be a whole number of sats from 1 to 100,000.");
      await refuses("ln-save", "ln-port", "70000", "ln-error", "The port must be a whole number from 1 to 65535.");
      // What the server can read stays its own to refuse: a range or an empty field opens the ask.
      setBase();
      $("c-gap").value = "5000";
      $("c-save").click(); await settle();
      check(!!BT.S.cfg.ask && $("c-error").textContent === "", "a range the server owns (gap limit 5000) still opens the passphrase ask");
      $("c-ask-no").click(); await settle();
      setBase();
      $("c-port").value = "";
      $("c-save").click(); await settle();
      check(!!BT.S.cfg.ask, "an empty port still opens the ask (the server's range message says why)");
      $("c-ask-no").click(); await settle();
      // Also for the dust threshold: above u32 it is still readable by the server.
      setBase();
      $("p-dust").value = "5000000000";
      $("p-save").click(); await settle();
      check(!!BT.S.cfg.ask, "a dust threshold above u32 but in u64 opens the ask (its range is the server's)");
      $("p-ask-no").click(); await settle();
    }

    // ---- a change in the wallet list says "not saved" until saved or put back ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      const wHtml = () => $("w-list").innerHTML;
      const wBtn = (act, i) => targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === act && a["data-i"] === String(i))[0]);
      const idxHtml = readFile(`${root}/src/web/index.html`);
      check(/id="w-unsaved"[^>]*hidden>Changes not saved yet: press Save wallets to keep them\.<\/span>/.test(idxHtml),
            "the Save wallets line says that changes are not saved yet");
      check($("w-unsaved").hidden && !wHtml().includes("not saved"), "wallets as stored: no not-saved mark");
      // Done with a change: the row and the Save line say it is not saved yet.
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-origin-1").value = "non_kyc";
      $("w-list").click(wBtn("w-done", 1)); await settle();
      check(!$("w-unsaved").hidden && wHtml().includes('<span class="tag pend">not saved</span>'),
            "Done with a change: the row and the Save wallets line say it is not saved");
      // Saving another section leaves the draft and its mark alone.
      routes.unshift(["/config", [200, ""]]);
      await saveWith("s-save", "s", "pw");
      check(!$("w-unsaved").hidden && wHtml().includes("not saved"), "saving another section keeps the not-saved mark");
      // Back to the stored value: both marks go.
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-origin-1").value = "";
      $("w-list").click(wBtn("w-done", 1)); await settle();
      check($("w-unsaved").hidden && !wHtml().includes("not saved"), "back to the stored value: the not-saved marks go");
      // A rename, undone the same way; then an added wallet, removed again.
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-name-1").value = "Daily";
      $("w-list").click(wBtn("w-done", 1)); await settle();
      check(!$("w-unsaved").hidden && wHtml().includes("not saved"), "a renamed wallet is marked not saved too");
      $("w-add").click(); await settle();
      $("w-name-3").value = "Spare";
      $("w-list").click(wBtn("w-done", 3)); await settle();
      check(!$("w-unsaved").hidden && (wHtml().match(/not saved/g) || []).length === 2, "a new wallet is marked not saved beside the changed one");
      $("w-list").click(wBtn("w-edit", 3)); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove-ask")[0])); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove")[0])); await settle();
      check(!$("w-unsaved").hidden && (wHtml().match(/not saved/g) || []).length === 1, "a removed new wallet leaves the renamed one marked");
      // Saving wallets: the marks go with the saved values.
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-name-1").value = "Taproot";
      $("w-list").click(wBtn("w-done", 1)); await settle();
      check($("w-unsaved").hidden, "the rename undone: no mark");
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-origin-1").value = "non_kyc";
      $("w-list").click(wBtn("w-done", 1)); await settle();
      const savedCfg = JSON.parse(JSON.stringify(config));
      savedCfg.wallets[1].origin = "non_kyc";
      savedCfg.revision = 1;
      routes.unshift(["/config", [200, ""]]);
      routes.unshift(["/api/config", [200, savedCfg]]);
      await saveWith("w-save", "w", "pw");
      check($("w-unsaved").hidden && !wHtml().includes("not saved") && wHtml().includes("Origin</span> non-KYC"),
            "saved: the stored value shows without a not-saved mark");
      // A removed wallet shows the Save line only: no row is left to tag.
      BT = boot({ hash: "#settings" }); await settle();
      $("w-list").click(wBtn("w-edit", 2)); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove-ask")[0])); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove")[0])); await settle();
      check(!$("w-unsaved").hidden && !wHtml().includes("not saved"), "a wallet removed from the list: the Save wallets line alone says not saved");
    }

    // ---- change passphrase: the result stays beside the button ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      BT.showSection("security"); await settle();
      const idxHtml = readFile(`${root}/src/web/index.html`);
      check(idxHtml.includes('<span class="saved" id="pw-saved" role="status" aria-live="polite"></span>'),
            "Change passphrase has its own status line beside the button");
      routes.unshift(["/passphrase", [200, ""]]);
      $("pw-current").value = "old passphrase words";
      $("pw-new").value = "new passphrase words";
      $("pw-confirm").value = "new passphrase words";
      $("pw-change").click(); await settle();
      check($("pw-saved").textContent === "✓ Passphrase changed — use the new one next time you unlock." &&
            $("pw-saved").innerHTML.startsWith('<span aria-hidden="true">✓</span>') &&
            $("toast").textContent !== "Passphrase changed — use the new one next time you unlock",
            "Change passphrase: the confirmation stays beside the button, not in a toast");
      eq([$("pw-current").value, $("pw-new").value, $("pw-confirm").value], ["", "", ""], "…the fields are emptied");
      BT.renderAll(); await settle();
      check($("pw-saved").textContent.includes("Passphrase changed"), "…and stays after a redraw");
      $("pw-current").value = "old passphrase words"; $("pw-new").value = $("pw-confirm").value = "short";
      $("pw-change").click(); await settle();
      check($("pw-saved").textContent === "" && $("pw-error").textContent.includes("at least 12"),
            "a new try clears the old confirmation");
    }

    // ---- missing descriptor: name the wallet and focus its field; the gap limit is explained ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      $("w-add").click(); await settle();
      $("w-save").click(); await settle();
      check($("w-error").textContent === "Wallet 4 needs a descriptor." && document.activeElement === $("w-desc-3") && !BT.S.cfg.ask,
            "Settings: a wallet with no descriptor is named and its field focused, before the passphrase");
      $("w-name-3").value = "Spare";
      $("w-save").click(); await settle();
      check($("w-error").textContent === "Spare needs a descriptor." && document.activeElement === $("w-desc-3"),
            "…a named wallet is called by its name");
      BT = boot({ hash: "#settings" }); await settle();
      $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "0")[0])); await settle();
      $("w-desc-0").value = "";
      $("w-save").click(); await settle();
      check($("w-error").textContent === "Segwit needs a descriptor." && document.activeElement === $("w-desc-0"),
            "Settings: a stored wallet cleared of its descriptor: named, focus on its field");
      BT = boot({ hash: "#settings" }); await settle();
      $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "0")[0])); await settle();
      $("w-desc-0").value = "";
      $("w-list").click(targetFor(tagsIn($("w-list").innerHTML, (n, a) => n === "button" && a["data-act"] === "w-done" && a["data-i"] === "0")[0])); await settle();
      $("w-save").click(); await settle();
      check($("w-error").textContent === "Segwit needs a descriptor." && $("w-list").innerHTML.includes('id="w-desc-0"') &&
            document.activeElement === $("w-desc-0") && !BT.S.cfg.ask,
            "Settings: a stored wallet with its editor closed and no descriptor: its editor opens, the field focused");
      const idxHtml = readFile(`${root}/src/web/index.html`);
      const setupHtml = readFile(`${root}/src/web/setup.html`);
      const gapHint = "How many unused addresses in a row the app looks past before it stops. Raise it only if your wallet skipped more than this: coins further on aren't found.";
      check(/id="c-gap"[^>]*aria-describedby="c-gap-hint"/.test(idxHtml) && idxHtml.includes(`id="c-gap-hint">${gapHint}</span>`),
            "Settings → Node: the gap limit field says what it does");
      check(/id="cfg-gap"[^>]*aria-describedby="cfg-gap-hint"/.test(setupHtml) && setupHtml.includes(`id="cfg-gap-hint">${gapHint}</p>`),
            "Setup: the gap limit field says what it does");
    }

    // ---- watching the node's wallets merges into the wallet draft ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      const wHtml = () => $("w-list").innerHTML;
      const wBtn = (act, i) => targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === act && a["data-i"] === String(i))[0]);
      // Pending: rename + origin + source on Taproot (descriptor unchanged); Vault removed; Spare added.
      $("w-list").click(wBtn("w-edit", 1)); await settle();
      $("w-name-1").value = "Renamed";
      $("w-origin-1").value = "kyc"; $("w-list").dispatch("change", { target: $("w-origin-1") }); await settle();
      $("w-source-1").value = "Exchange-A"; $("w-list").dispatch("change", { target: $("w-source-1") }); await settle();
      $("w-list").click(wBtn("w-done", 1)); await settle();
      $("w-list").click(wBtn("w-edit", 2)); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove-ask")[0])); await settle();
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-remove")[0])); await settle();
      $("w-add").click(); await settle();
      $("w-name-2").value = "Spare"; $("w-desc-2").value = "wpkh(spare)";
      $("w-list").click(wBtn("w-done", 2)); await settle();
      check(BT.S.cfg.draft.length === 3 && !BT.S.cfg.draft.some(w => w.id === "sg6uwpvu") && !$("w-unsaved").hidden,
            "(before the node save: the draft holds a change, a removal and an added wallet)");
      // The server after the node-wallet save: Segwit and Taproot marked as node wallets (Taproot
      // with a change chain), Vault still stored, and a new node wallet added.
      const after = JSON.parse(JSON.stringify(config));
      after.revision = 1;
      after.wallets[0].source = "node";
      after.wallets[1].source = "node"; after.wallets[1].chain = "change";
      after.wallets.push({ name: "Node wallet", descriptor: "wpkh(node)", id: "nodewallet", kind: "Native SegWit",
        multisig: false, first_address: null, origin: null, source: "node", chain: null });
      const sentWallets = after.wallets.map(w => ({ name: w.name, descriptor: w.descriptor, origin: w.origin ?? null,
        origin_source: w.origin_source ?? null, source: w.source ?? null, chain: w.chain ?? null }));
      routes.unshift(["/api/config", [200, after]]);
      routes.unshift(["/config", [200, ""]]);
      fetchLog.length = 0;
      BT.saveSection("lnacc", { wallets: sentWallets, changes: 1 }); await settle();
      $("lnacc-pass").value = "pw"; $("lnacc-ok").click(); await settle();
      const posted = JSON.parse(fetchLog.find(f => f.url === "/config").body);
      check(!posted.wallets.some(w => w.name === "Renamed"), "(the node save sends the stored wallets, not the draft)");
      const draft = BT.S.cfg.draft;
      eq(draft.map(w => [w.id, w.name]), [["3r0wrtd9", "Segwit"], ["8vjeplfv", "Renamed"], ["", "Spare"], ["nodewallet", "Node wallet"]],
         "the node save adds its new wallet and keeps the draft's changed, added and removed rows");
      eq([draft[0].source, draft[0].chain], ["node", null], "an unchanged row takes the stored values (the new node marker)");
      eq([draft[1].name, draft[1].descriptor === config.wallets[1].descriptor, draft[1].origin, draft[1].origin_source,
          draft[1].source, draft[1].chain],
         ["Renamed", true, "kyc", "exchange-a", "node", "change"],
         "a changed row keeps its name, descriptor, origin and source name and takes the stored source and chain");
      check(!draft.some(w => w.id === "sg6uwpvu") && BT.walletChanges(after, draft).includes("'Vault <b>2-of-3</b>' removed"),
            "a wallet removed in the draft stays removed and pending");
      check(draft[2].id === "" && draft[2].orig === null && draft[2].name === "Spare", "an added, unsaved row stays");
      check(!$("w-unsaved").hidden && (wHtml().match(/not saved/g) || []).length === 2 &&
            wHtml().includes('<span class="tag">Lightning node</span>'),
            "the new wallet and unchanged row are not marked; the changed and added rows stay marked; the node marker shows");
      // The next Save wallets keeps the node's markers and the draft's edits.
      routes.unshift(["/config", [200, ""]]);
      routes.unshift(["/api/config", [200, after]]);
      routes.unshift(["/api/wallet-id", [200, { id: "spareid" }]]);
      routes.unshift([/^\/api\/labels\/forget-preview/, [200, { transactions: 0, labels: 0 }]]);
      fetchLog.length = 0;
      $("w-save").click(); await settle();
      $("w-pass").value = "pw"; $("w-ok").click(); await settle();
      const next = JSON.parse(fetchLog.filter(f => f.url === "/config").pop().body);
      eq(next.wallets.map(w => [w.name, w.origin ?? null, w.origin_source ?? null, w.source, w.chain]),
         [["Segwit", "kyc", null, "node", null],
          ["Renamed", "kyc", "exchange-a", "node", "change"],
          ["Spare", null, null, null, null],
          ["Node wallet", null, null, "node", null]],
         "the next Save wallets keeps the stored node markers on the changed row and the new wallet");
    }

    // ---- typing in an open wallet editor survives saving the node's wallets ----
    {
      BT = boot({ hash: "#settings" }); await settle();
      const wHtml = () => $("w-list").innerHTML;
      $("w-list").click(targetFor(tagsIn(wHtml(), (n, a) => n === "button" && a["data-act"] === "w-edit" && a["data-i"] === "1")[0])); await settle();
      $("w-name-1").value = "Typed, no Done";
      const after = JSON.parse(JSON.stringify(config));
      after.revision = 1;
      after.wallets.push({ name: "Node wallet", descriptor: "wpkh(node)", id: "nodewallet", kind: "Native SegWit",
        multisig: false, first_address: null, origin: null, source: "node", chain: null });
      const sent = after.wallets.map(w => ({ name: w.name, descriptor: w.descriptor, origin: w.origin ?? null,
        origin_source: w.origin_source ?? null, source: w.source ?? null, chain: w.chain ?? null }));
      routes.unshift(["/api/config", [200, after]]);
      routes.unshift(["/config", [200, ""]]);
      BT.saveSection("lnacc", { wallets: sent, changes: 1 }); await settle();
      $("lnacc-pass").value = "pw"; $("lnacc-ok").click(); await settle();
      check(BT.S.cfg.draft.length === 4 && BT.S.cfg.draft[1].name === "Typed, no Done" && BT.S.cfg.draft[1].editing === true,
            "saving the node's wallets keeps a name typed in an open wallet editor (no Done pressed)");
      check(wHtml().includes('id="w-name-1"') && wHtml().includes('value="Typed, no Done"') && !$("w-unsaved").hidden,
            "…the open editor and its typed value are redrawn, and the not-saved line shows");
    }
