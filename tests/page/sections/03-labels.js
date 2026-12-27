    // ---- 12. labels (D34): titles, inheritance, masking, editors, search, Receive, Settings ----
    const HOSTILE = "<img src=x onerror=alert(1)>\u202Eexe.txt";
    const labelled = JSON.parse(JSON.stringify(fx("tx_all")));
    labelled.items[0].label = { text: "Rent split with flatmates — October", inherited: false };
    labelled.items[1].label = { text: "Salary — October", inherited: true };
    labelled.items[2].label = { text: HOSTILE, inherited: false };
    const sentDetail = JSON.parse(JSON.stringify(fx("detail_sent")));
    const mineIn = sentDetail.inputs.findIndex(i => i.owner);
    const mineOut = sentDetail.outputs.findIndex(o => o.owner);
    sentDetail.labels = { tx: "Rent", inputs: sentDetail.inputs.map((_, i) => i === mineIn ? { text: "Withdrawal from exchange", from: "coin" } : null),
                          outputs: sentDetail.outputs.map(() => null) };
    const lp = JSON.parse(JSON.stringify(portfolio));
    lp.utxos[0].label = { text: "Cold storage — 2026 DCA", from: "coin" };
    lp.utxos[1].label = { text: "Salary — October", from: "address" };
    lp.utxos[2].label = { text: HOSTILE, from: "transaction" };
    BT = boot({ hash: "#activity", p: lp });
    routes.unshift([/^\/api\/transactions(\?|$)/, url => [200, /q=/.test(url) ? { ...labelled, items: labelled.items.slice(0, 1), match_count: 1, pending: [] } : labelled]]);
    routes.unshift([`/api/transactions/${sentDetail.txid}`, [200, sentDetail]]);
    let labelPosts = [];
    routes.unshift(["/api/labels", (url, opts) => {
      if (opts.method === "POST") { const b = JSON.parse(opts.body); labelPosts.push(b); return [200, { label: b.label.trim() || null }]; }
      return [200, { total: 142, transactions: 96, coins: 31, addresses: 15 }];
    }]);
    routes.unshift([/^\/api\/labels\/coins\?q=/, [200, { matches: [`${lp.utxos[0].txid}:${lp.utxos[0].vout}`] }]]);
    G.location.hash = "#overview"; fire("hashchange"); await settle();
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    BT.S.stale.tx = true; await BT.route(false); await settle();
    let L = $("tx-list").innerHTML;
    const t0 = labelled.items[0], t3 = labelled.items[3];
    check(L.includes('<bdi class="tx-label" title="Rent split with flatmates — October">Rent split with flatmates — October</bdi>'),
          "a labelled row: the label is its title");
    check(new RegExp(`data-tx="${t0.txid}"[\\s\\S]*?<span class="tx-sub">${{ sent: "Sent", received: "Received" }[t0.type] ?? ""}`).test(L) || L.includes(`<span class="tx-sub">${t0.type === "sent" ? "Sent" : "Received"} · `),
          "…and its type moves to the second line");
    check(L.includes('<bdi class="tx-label inherited" title="Salary — October">'), "an inherited label is muted");
    check(L.includes("a muted label comes from the address"), "the inheritance note");
    check(new RegExp(`data-tx="${t3.txid}"[^]*?<span class="tx-type">`).test(L), "a row without a label looks as before (type as title)");
    check(!L.includes("<img") && L.includes("&lt;img src=x onerror=alert(1)&gt;") && !L.includes("\u202E"),
          "a hostile label is escaped, its bidi override dropped");
    eq(BT.cleanLabel("a\u202Eb\u2066c"), "abc", "bidi controls never reach the page");
    // The detail: label box, coin labels, the editor with its counter, save and remove.
    const rb = tagsIn(L, (n, a) => n === "button" && a["data-tx"] === sentDetail.txid)[0];
    $("tx-list").click(targetFor(rb)); await settle();
    let R = $(`txd-${sentDetail.txid}`).innerHTML;
    check(R.includes('<bdi class="label-text" title="Rent">Rent</bdi>') && R.includes(">Edit label<"), "detail: the tx label and Edit label");
    check(R.includes('<bdi class="io-lbl inherited" title="Withdrawal from exchange">') && R.includes('<span class="src">coin label</span>'),
          "detail: an input shows its coin's label");
    check(R.includes('<span class="muted">No label</span>') && R.includes(">Add label<"), "detail: an unlabelled coin of yours offers Add label");
    const editTx = tagsIn(R, (n, a) => n === "button" && a["data-label-act"] === "edit" && a["data-kind"] === "tx")[0];
    $("tx-list").click(targetFor(editTx)); await settle();
    R = $("tx-list").innerHTML; // re-rendered whole (the stand-in doesn't update child regions)
    check(R.includes('id="lbl-edit-input" autocomplete="off"') && !/id="lbl-edit-input"[^>]*maxlength/.test(R) && $("lbl-edit-input").value === "Rent",
          "the editor opens prefilled, without an HTML maxlength (it counts UTF-16 units)");
    check(R.includes(">4 / 255<") && R.includes(">Save label<") && R.includes(">Cancel<") && R.includes(">Remove label<"), "counter, Save, Cancel, Remove");
    $("lbl-edit-input").value = "Rent split with flatmates — October";
    $("tx-list").dispatch("input", { target: $("lbl-edit-input") });
    eq($("lbl-edit-count").textContent, "35 / 255", "the counter follows the typing (characters, not bytes)");
    // D44: one rule for the limit — 255 characters as the server counts them, emoji included.
    $("lbl-edit-input").value = "😀".repeat(300);
    $("tx-list").dispatch("input", { target: $("lbl-edit-input") });
    eq([[...$("lbl-edit-input").value].length, $("lbl-edit-count").textContent], [255, "255 / 255"], "emoji: kept to 255 characters, as counted");
    $("lbl-edit-input").value = "😀".repeat(200);
    $("tx-list").dispatch("input", { target: $("lbl-edit-input") });
    eq([[...$("lbl-edit-input").value].length, $("lbl-edit-count").textContent], [200, "200 / 255"], "200 emoji fit (an HTML maxlength would stop at 127)");
    $("lbl-edit-input").value = "Rent split with flatmates — October";
    const saveBtn = tagsIn(R, (n, a) => n === "button" && a["data-label-act"] === "save")[0];
    $("tx-list").click(targetFor(saveBtn)); await settle();
    eq(labelPosts[labelPosts.length - 1], { type: "tx", ref: sentDetail.txid, label: "Rent split with flatmates — October" }, "Save posts type, ref and label");
    eq($("toast").textContent, "Label saved", "toast: Label saved");
    check(!$("tx-list").innerHTML.includes('id="lbl-edit-input"'), "the editor closes after saving");
    const removeAgain = () => tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit" && a["data-kind"] === "tx")[0];
    $("tx-list").click(targetFor(removeAgain())); await settle();
    const rm = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "remove")[0];
    $("tx-list").click(targetFor(rm)); await settle();
    eq([labelPosts[labelPosts.length - 1].label, $("toast").textContent], ["", "Label removed"], "Remove label posts an empty label");
    // Search (server-side, debounced) with its count.
    $("act-q").value = "rent"; $("act-q").dispatch("input"); timers[timers.length - 1](); await settle();
    check(/\/api\/transactions\?q=rent$/.test(fetchLog[fetchLog.length - 1].url), "the label search is a server query (q=)");
    eq($("act-count").textContent, "1 transaction match “rent”", "N transactions match “q”");
    // Hidden: labels masked, the type stays, no editors.
    $("hide-toggle").click(); await settle();
    L = $("tx-list").innerHTML;
    check(L.includes('<span class="tx-label inherited"><span aria-hidden="true">••••</span><span class="sr">label hidden</span></span>') &&
          !L.includes("Rent split with flatmates"), "hide amounts masks labels (sr: label hidden)");
    check(/<span class="tx-sub">(Sent|Received) · /.test(L), "…while the type stays visible");
    G.location.hash = `#activity?tx=${sentDetail.txid}`; fire("hashchange"); await settle();
    const F = $("tx-focus").innerHTML;
    check(F.includes("Copy transaction ID") && !F.includes("data-label-act") && !F.includes("Withdrawal") && F.includes("label hidden"),
          "an open detail: no editors and no label text while hidden");
    // Coins: the label column (own / from address / from transaction), masked when hidden.
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    let C = $("coins-table").innerHTML;
    check(!C.includes("Cold storage") && C.includes("label hidden") && !C.includes("Edit label"), "Coins: labels masked and no Edit label while hidden");
    $("hide-toggle").click(); await settle();
    C = $("coins-table").innerHTML;
    check(C.includes('<th scope="col">Label</th>') && C.indexOf(">Label<") < C.indexOf(">Wallet<"), "Coins: a Label column after Amount");
    check(C.includes('<bdi class="lbl-text" title="Cold storage — 2026 DCA">') && C.includes('<span class="src">from address</span>') &&
          C.includes('<span class="src">from transaction</span>'), "Coins: own, from address, from transaction");
    check(!C.includes("<img") && C.includes("&lt;img"), "Coins: a hostile label is escaped");
    // Add/Edit label is in the opened coin.
    $("coins-table").click(targetFor(tagsIn(C, (n, a) => n === "button" && "data-coin-open" in a)[0])); await settle();
    const coinEdit = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
    $("coins-table").click(targetFor(coinEdit)); await settle();
    check($("coins-table").innerHTML.includes('<tr class="editing">') && $("coins-table").innerHTML.includes("Label for this coin"), "Edit label opens an inline editor row");
    $("coins-q").value = "cold"; $("coins-q").dispatch("input"); timers[timers.length - 1](); await settle();
    check(/\/api\/labels\/coins\?q=cold$/.test(fetchLog[fetchLog.length - 1].url), "the Coins search is a server query");
    eq(($("coins-table").innerHTML.match(/<tr( class="editing"| data-coin="[^"]*" class="coin-row[^"]*")>/g) || []).length, 1, "only the matching coin is listed");
    // Receive: the label hides behind "Add label".
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    check(!$("recv-lbl").hidden && !$("recv-lbl-add").hidden && $("recv-lbl-edit").hidden, "Receive: only an Add label button at first");
    $("recv-lbl-add").click(); await settle();
    check(!$("recv-lbl-edit").hidden && $("recv-lbl-add").hidden, "Add label reveals the field");
    $("recv-lbl-input").value = "Alice — invoice 12"; $("recv-lbl-save").click(); await settle();
    eq(labelPosts[labelPosts.length - 1], { type: "addr", ref: fx("receive_seg").address, label: "Alice — invoice 12" }, "it labels the shown address");
    check($("recv-lbl-edit").hidden && $("recv-lbl-add").textContent === "Edit label", "saved: the field closes, Edit label remains");
    $("hide-toggle").click(); await settle();
    check($("recv-lbl").hidden, "hidden: no label controls on Receive");
    $("hide-toggle").click(); await settle();
    // Settings → Data → Labels: counts, export choice + warning, import preview, confirm.
    G.location.hash = "#settings"; fire("hashchange"); await settle();
    $("sub-data").click(); await settle();
    check(!$("set-data").hidden && $("sub-data").getAttribute("aria-pressed") === "true", "a Data section in Settings");
    const INDEX2 = readFile(`${root}/src/web/index.html`);
    const dataHTML = INDEX2.slice(INDEX2.indexOf('id="set-data"'));
    check(dataHTML.indexOf('id="h-labels"') < dataHTML.indexOf('id="lbl-export"') && dataHTML.indexOf('id="lbl-export"') < dataHTML.indexOf('id="lbl-choose"') &&
          dataHTML.indexOf('id="lbl-choose"') < dataHTML.indexOf('id="rescan-ask"'), "…holding the labels (export, import) and Rescan from scratch");
    eq($("lbl-stats").textContent, "142 labels on this device · 96 transactions · 31 coins · 15 addresses", "the counts line");
    check($("lbl-plain-warn").hidden && $("lbl-export").textContent === "Export labels…" && $("lbl-export-warn").hidden, "encrypted export by default, no warning");
    check(dataHTML.includes("names of your sources") && dataHTML.indexOf("names of your sources") < dataHTML.indexOf('id="lbl-export"'),
          "the plain-text export warning says the file contains the names of your sources");
    check(dataHTML.includes('class="warn t-plain" id="lbl-export-warn"'),
          "the over-limit export warning has the section's warning spacing");
    $("lbl-fmt-plain").dispatch("change"); await settle();
    check(!$("lbl-plain-warn").hidden && $("lbl-export").textContent === "Export plain-text labels…" && $("lbl-fmt-plain-l").className === "on",
          "plain text: the warning and the button say so");
    routes.unshift(["/api/labels/export", (url, opts) => [200, "{}"]]);
    $("lbl-export").click(); await settle();
    check(fetchLog.every(c => c.url !== "/api/labels/export") && !$("lbl-ask").hidden && document.activeElement === $("lbl-pass") &&
          $("lbl-ask-text").textContent.startsWith("Export your labels as plain text (BIP329)"), "export asks for the passphrase first, saying what it exports");
    $("lbl-pass").value = "correct horse battery staple"; $("lbl-ok").click(); await settle();
    eq(JSON.parse(fetchLog.find(c => c.url === "/api/labels/export").body), { passphrase: "correct horse battery staple", format: "jsonl" }, "export posts the format");
    eq([$("toast").textContent, $("lbl-pass").value, $("lbl-ask").hidden], ["Labels exported", "", true], "exported: toast, passphrase cleared, confirm closed");
    check($("lbl-export-warn").hidden, "a within-limit export shows no over-limit warning");
    routes.unshift(["/api/labels/export", [200, "{}", { "x-labels-export-warning": "1" }]]);
    $("lbl-export").click(); await settle();
    $("lbl-pass").value = "correct horse battery staple"; $("lbl-ok").click(); await settle();
    check(!$("lbl-export-warn").hidden && $("lbl-export-warn").textContent.includes("64 MB or 500,000 lines") &&
          $("lbl-export-warn").textContent.includes("split it into smaller files") &&
          $("toast").textContent === "Labels exported", "an export over the import limit still downloads, with a warning saying what to do");
    const ageBytes = [..."age-encryption.org/v1\n-> scrypt"].map(c => c.charCodeAt(0));
    check(BT.isAge(new Uint8Array(ageBytes).buffer) && !BT.isAge(new Uint8Array([123, 34]).buffer), "an .age file is told by its header");
    const preview = { token: "t".repeat(64), history_complete: true, new: 38, replace: 3, details: 0, unchanged: 0, ignored: 117, shortened: 1,
      replacements: [{ type: "tx", old: "Rent", new: "Rent split with flatmates — October" }, { type: "addr", old: "salary", new: HOSTILE }],
      more_replacements: 0 };
    routes.unshift(["/api/labels/import", [200, preview]]);
    routes.unshift(["/api/labels/import/confirm", [200, { imported: 41 }]]);
    const plainFile = new Uint8Array([...'{"type":"tx"}'].map(c => c.charCodeAt(0))).buffer;
    const importCalls = () => fetchLog.filter(c => c.url === "/api/labels/import").length;
    const importsBefore = importCalls();
    $("lbl-file").files = [{ name: "too-big.jsonl", size: 64 * 1024 * 1024 + 1, arrayBuffer: async () => plainFile }];
    $("lbl-file").dispatch("change"); await settle();
    check($("lbl-import-error").textContent === "This file is larger than 64 MB." && importCalls() === importsBefore,
          "the page refuses an import over 64 MB before reading it");
    $("lbl-file").files = [{ name: "sparrow-labels.jsonl", size: 13, arrayBuffer: async () => plainFile }];
    $("lbl-file").dispatch("change"); await settle();
    const P = $("lbl-preview").innerHTML;
    check(!$("lbl-preview").hidden && P.includes(">38<") && P.includes("replace a label you have") && P.includes("ignored — not in your wallets") &&
          P.includes("shortened to 255 characters"), "the preview: new · replace · ignored · shortened");
    check(P.includes('<bdi class="old">Rent</bdi> → <bdi class="new">Rent split with flatmates — October</bdi>') && P.includes(">transaction<"), "the replacements, old → new");
    check(!P.includes("Some labels may be yours"), "no early-import sentence when the history is complete");
    const early = BT.previewHTML({ ...preview, history_complete: false });
    check(early.includes("Some labels may be yours: the app hasn't finished syncing, so import this file again once the app is live."),
          "an early import says some ignored labels may be yours and to import again when live");
    check(!BT.previewHTML({ ...preview, history_complete: false, ignored: 0 }).includes("Some labels may be yours"),
          "no early-import sentence when nothing was ignored");
    // D44: Hide amounts hides the preview's labels too — both sides, re-rendered at once.
    $("hide-toggle").click(); await settle();
    const PH1 = $("lbl-preview").innerHTML;
    check(!PH1.includes("Rent") && /<span class="old inherited">.*label hidden.*<\/span> → <span class="new inherited">.*label hidden/.test(PH1),
          "hidden: the preview masks the old and the new label");
    $("hide-toggle").click(); await settle();
    check($("lbl-preview").innerHTML.includes('<bdi class="old">Rent</bdi>'), "shown again when Hide amounts is off");
    check(!P.includes("<img") && P.includes("&lt;img"), "a hostile label in the preview is escaped");
    check(P.includes(">Import 41 labels<"), "Import N labels");
    $("lbl-preview").click(targetFor(tagsIn(P, (n, a) => n === "button" && a["data-import"] === "yes")[0])); await settle();
    eq(JSON.parse(fetchLog.find(c => c.url === "/api/labels/import/confirm").body), { token: preview.token }, "confirm sends the token");
    eq([$("toast").textContent, $("lbl-preview").hidden], ["Imported 41 labels", true], "imported: toast, preview closed");
    // Removing a wallet: history and labels, with counts.
    check(INDEX2.includes("Delete stored history and labels?") && INDEX2.includes("Export your labels first if you might add this wallet back (Settings → Data)"),
          "the removal confirmation names labels");
    check(BT.forgetLine({ name: "Vault", changed: false }, { transactions: 212, labels: 9 }).includes("(212 transactions, 9 labels)"), "…with what it deletes");
    const labelsText = ["set-data", "lbl-preview", "recv-lbl", "act-count"].map(id => $(id).textContent).join("\n");
    check(!/epic|roadmap|coming soon|\bD\d+\b/i.test(labelsText + INDEX2.replace(/<!--[\s\S]*?-->/g, "")), "no roadmap words in the label UI");

