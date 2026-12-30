    // ---- 13. privacy findings (D37): words written here from kind + data; amber, never red ----
    BT = boot({ hash: "#activity" }); await settle();
    {
      const sentId = fx("detail_sent").txid;
      const btn = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === sentId)[0];
      $("tx-list").click(targetFor(btn)); await settle();
      const R = $(`txd-${sentId}`).innerHTML;
      check(R.includes("<h3>Privacy</h3>") && R.includes('<span class="pv-badge pv-caution">Caution</span>'), "detail: a Privacy section with a Caution badge");
      check(unesc(R.replace(/<[^>]*>/g, "")).includes("An observer could tell which output is your change (0.00 019 000 BTC), because the payment is a round amount while the change isn't."),
            "the real fixture's finding: the change, its amount, the reason");
      check(R.includes('<span class="pv-at">output #2</span>') && R.includes('<li class="pv-mark"><span class="pv-ref">#2</span>'),
            "the finding points at output #2, and that output is marked");
      check(/<details class="pv-why" id="detail-[^"]+"><summary id="detail-[^"]+-sum">Why\? · What you can do<\/summary>/.test(R) && R.includes("<b>What you can do:</b>"), "a collapsible Why? · What you can do");
    }
    const pvBase = JSON.parse(JSON.stringify(fx("detail_sent")));
    const pvAll = [
      { kind: "address_reuse", address: pvBase.outputs[1].address, times: 3, level: "exposed", outputs: [1], inputs: [] },
      { kind: "merged_coins", count: 2, wallets: ["3r0wrtd9", "8vjeplfv"], level: "exposed", outputs: [], inputs: [0] },
      { kind: "merged_coins", count: 2, wallets: ["3r0wrtd9"], level: "caution", outputs: [], inputs: [0] },
      { kind: "consolidation", count: 3, level: "caution", outputs: [0], inputs: [0] },
      { kind: "change_identifiable", reasons: ["script_type", "round_payment", "unnecessary_input", "reused_address"], level: "caution", outputs: [1], inputs: [] },
      { kind: "dust", value: 546, level: "caution", outputs: [1], inputs: [] },
      { kind: "toxic_change", coinjoin: "generic", level: "caution", outputs: [1], inputs: [] },
      { kind: "coinjoin_mixed", coinjoin: "whirlpool", equal_outputs: 5, level: "note", outputs: [0], inputs: [] },
      { kind: "script_fingerprint", script: "multisig", level: "note", outputs: [], inputs: [0] },
      { kind: "script_fingerprint", script: "nested_segwit", level: "note", outputs: [], inputs: [0] },
    ];
    let PV = BT.privacyHTML({ ...pvBase, privacy: pvAll });
    const SENTENCES = [
      "This address received 3 times — an observer can link all those payments to the same owner.",
      "2 coins from Segwit and Taproot are spent together — an observer could link these wallets to the same owner.",
      "2 of your coins are spent together — an observer could conclude they have one owner and link their histories.",
      "3 of your coins are merged into one — an observer can link all of them to the same owner.",
      "because it has the script type of the coins spent while the payment doesn't, the payment is a round amount while the change isn't, it is smaller than every coin spent (to pay that little, a wallet wouldn't have added a coin it didn't need) and it goes to an address that was used before.",
      "A tiny coin (0.00 000 546 BTC) arrived from someone else — possibly a dusting attack. Never spend it together with your other coins.",
      "This coinjoin change isn't mixed and stays linked to the coins you put in.",
      "Your coin is one of 5 identical outputs of a Whirlpool coinjoin — an observer can't tell which is yours.",
      "These coins are spent from a multisig wallet — an observer can tell this spend apart from common single-key ones.",
      "These coins are spent from a nested SegWit wallet — a script type few wallets use, so this spend stands out.",
    ];
    const pvText = unesc(PV.replace(/<[^>]*>/g, ""));
    eq(SENTENCES.filter(t => !pvText.includes(t)), [], "every kind renders its sentence");
    eq((PV.match(/<details class="pv-why" id="detail-[^"]+"><summary id="detail-[^"]+-sum">/g) || []).length, pvAll.length, "each finding has its Why? · What you can do");
    eq([(PV.match(/pv-badge pv-exposed">Exposed</g) || []).length, (PV.match(/pv-badge pv-caution">Caution</g) || []).length,
        (PV.match(/pv-badge pv-note">Note</g) || []).length], [2, 5, 3], "levels map to their badge classes");
    const PV_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* Privacy findings[\s\S]*?li\.pv-mark[^\n]*\n/) || [""])[0];
    check(PV_CSS.includes(".pv-exposed { color: var(--bg); background: var(--pending)") && PV_CSS.includes(".pv-caution { color: var(--pending)") &&
          !PV_CSS.includes("--bad"), "Exposed is amber filled, Caution amber outlined — no red in the privacy styles");
    check(!/class="[^"]*\b(error|bad|danger|btn-danger)\b/.test(PV), "no error or danger classes in the findings");
    eq(BT.findingPlaces({ inputs: [0], outputs: [1] }, pvBase), "input #1 · output #2", "places: from 1, inputs then outputs");
    check(!/epic|roadmap|coming soon|arrive with|\bphase\b|\bD\d+\b/i.test(PV), "no roadmap words or decision numbers in the findings");
    // Empty, missing, unknown, hostile.
    const EMPTY = "No privacy notes for this transaction.";
    check(BT.privacyHTML({ ...pvBase, privacy: [] }).includes(EMPTY) && BT.privacyHTML({ ...pvBase, privacy: undefined }).includes(EMPTY),
          "no findings: the empty state");
    check(BT.privacyHTML({ ...pvBase, privacy: [{ kind: "constructor", level: "note" }, { kind: "dust", value: 1, level: "toString" }] }).includes(EMPTY),
          "an unknown kind or level renders nothing");
    const realName = BT.S.p.wallets[0].name;
    BT.S.p.wallets[0].name = "<img src=x onerror=alert(1)>";
    const hostilePv = BT.privacyHTML({ ...pvBase, privacy: [pvAll[1]] });
    BT.S.p.wallets[0].name = realName;
    check(!hostilePv.includes("<img") && hostilePv.includes("&lt;img src=x"), "a hostile wallet name in a finding is escaped");
    // Hide amounts masks the amounts inside findings.
    $("hide-toggle").click(); await settle();
    PV = BT.privacyHTML({ ...pvBase, privacy: pvAll });
    check(PV.includes(`A tiny coin (<span class="amt masked"><span aria-hidden="true">${BT.MASK}</span>`) &&
          PV.includes(`your change (<span class="amt masked">`), "hidden: the dust and change amounts are masked");
    check(!PV.includes("546") && !PV.includes("019 000") && !PV.includes("19,000"), "hidden: no amount leaks from a finding");
    $("hide-toggle").click(); await settle();

    // D67 §5: the KYC findings name the source when it is known, read as before when it is not,
    // escape hostile names, and fold a long list of names with the shared helper.
    const d67Pv = (f, extra = {}) => BT.privacyHTML({ ...pvBase, privacy: [f], ...extra });
    const d67Text = (f, extra = {}) => unesc(d67Pv(f, extra).replace(/<[^>]*>/g, ""));
    const d67Merge = sources => ({ kind: "kyc_merge", kyc: 2, non_kyc: 1, level: "exposed", outputs: [], inputs: [0], ...(sources ? { sources } : {}) });
    check(d67Text(d67Merge()).includes("2 coins you marked KYC and 1 coin you marked non-KYC are spent together — an observer who knows the KYC coins are yours can now tie the others to you too.") &&
          !d67Text(d67Merge()).includes("known to"), "kyc_merge without a named source reads exactly as before");
    check(d67Text(d67Merge(["exchange-a"])).includes("2 coins you marked KYC (known to exchange-a) and 1 coin you marked non-KYC are spent together — an observer who knows the KYC coins are yours can now tie the others to you too."),
          "kyc_merge names the source when it is known, at the same Exposed level");
    const D67_ESC = "<img src=x onerror=alert(1)>";
    const d67HostileMerge = d67Pv(d67Merge([D67_ESC]));
    check(!d67HostileMerge.includes("<img") && d67HostileMerge.includes("&lt;img src=x onerror=alert(1)&gt;"), "a hostile source name in kyc_merge is escaped");
    const d67Link = (sources, origin = "non_kyc") => ({ kind: "kyc_link", kyc_coins: 2, level: origin === "non_kyc" ? "exposed" : "caution", outputs: [1], inputs: [], ...(sources ? { sources } : {}) });
    check(d67Text(d67Link(), { origin: "non_kyc" }).includes("This coin, marked non-KYC, is linked to 2 coins known to a KYC source — an observer who knows those are yours can tie this one to you too."),
          "kyc_link without names reads as before");
    check(d67Text(d67Link(["exchange-a"]), { origin: "non_kyc" }).includes("This coin, marked non-KYC, is linked to 2 coins known to exchange-a — an observer who knows those are yours can tie this one to you too."),
          "kyc_link names the source when it is known");
    check(d67Text(d67Link(["exchange-a"], "unknown"), { origin: "unknown" }).includes("This coin is linked to 2 coins known to exchange-a — an observer who knows those are yours could conclude this one is too."),
          "kyc_link names the source for a coin of unknown origin too");
    check(d67Pv(d67Link([D67_ESC]), { origin: "unknown" }).includes("&lt;img src=x"), "a hostile source name in kyc_link is escaped");
    const d67Together = sources => ({ kind: "sources_together", sources, level: "caution", outputs: [], inputs: [0, 1] });
    check(d67Text(d67Together(["exchange-a", "exchange-b"])).includes("Coins known to exchange-a and exchange-b are spent together — a source that knows one of them can now link the coins only another knew."),
          "two sources together: Caution, naming both");
    check(d67Pv(d67Together(["exchange-a", "exchange-b"])).includes('<span class="pv-badge pv-caution">Caution</span>'), "two sources together is Caution");
    check(d67Text(d67Together(["a", "b", "c", "d"])).includes("known to a, b, c and d"), "a short list of source names reads inline");
    const d67ManyNames = ["a", "b", "c", "d", "e", "f"];
    const d67Folded = d67Pv(d67Together(d67ManyNames));
    const d67FoldId = /data-fold="([^"]+)"/.exec(d67Folded)?.[1];
    check(d67Folded.includes(">Show 3 more sources</button>") && d67Folded.includes('aria-expanded="false"') &&
          (d67Folded.match(/hidden class="fold-inline"/g) || []).length === 3,
          "a long list of source names folds with Show 3 more sources");
    BT.S.fold.add(d67FoldId);
    const d67OpenNames = d67Pv(d67Together(d67ManyNames));
    BT.S.fold.delete(d67FoldId);
    check(d67OpenNames.includes(">Show fewer sources</button>") && unesc(d67OpenNames.replace(/<[^>]*>/g, "")).includes("known to a, b, c, d, e and f"),
          "opened: every name reads inline");
    const d67Dep = sources => ({ kind: "non_kyc_deposit", sources, non_kyc: 2, level: "exposed", outputs: [], inputs: [0, 1] });
    check(d67Text(d67Dep(["exchange-a"])).includes("This deposit to exchange-a spends 2 coins you marked non-KYC — a source that knows the deposit can now tie those coins to your identity.") &&
          d67Pv(d67Dep(["exchange-a"])).includes('<span class="pv-badge pv-exposed">Exposed</span>'),
          "a non-KYC deposit is Exposed and names the source");
    check(d67Text(d67Dep(["exchange-a", "exchange-b"])).includes("This deposit to exchange-a and exchange-b spends 2 coins"), "a deposit label naming two sources reads as a short list");
    const d67HostileDep = d67Pv(d67Dep([D67_ESC]));
    check(!d67HostileDep.includes("<img") && d67HostileDep.includes("&lt;img src=x onerror=alert(1)&gt;"), "a hostile source name in a non-KYC deposit is escaped");
    check(d67Text(d67Together([D67_ESC])).includes("<img src=x onerror=alert(1)>"), "…and in two sources together (unescaped only by the test)");

    // Settings in five sections (D58); Privacy prefilled, saving only its fields.
    const INDEX3 = readFile(`${root}/src/web/index.html`);
    const subnav = INDEX3.slice(INDEX3.indexOf('<div class="subnav"'), INDEX3.indexOf('id="cfg-load-error"'));
    eq(tagsIn(subnav, n => n === "button").map(b => b.id), ["sub-wallets", "sub-node", "sub-privacy", "sub-security", "sub-data"],
       "Settings: Wallets · Node · Privacy · Security · Data");
    check(INDEX3.includes("Treat incoming coins below this as possible dust (sats)") && INDEX3.includes(">Save privacy settings<") &&
          /id="p-dust" min="1" max="100000"/.test(INDEX3), "the dust field, its range and the save button");
    BT = boot({ hash: "#settings" }); await settle();
    BT.showSection("privacy"); await settle();
    check(!$("set-privacy").hidden && $("set-data").hidden && $("set-node").hidden && $("sub-privacy").getAttribute("aria-pressed") === "true", "the Privacy section shows alone");
    eq($("p-dust").value, 1000, "prefilled from the config");
    check($("p-next").checked === true, "the next-spend setting: on by default");
    check(INDEX3.includes("<b>Check how the payments you made were spent next</b>") && INDEX3.includes("it already sees them in your own transactions") &&
          INDEX3.includes('id="p-next" aria-describedby="p-next-hint"') && !INDEX3.includes("nothing is sent anywhere"),
          "the next-spend checkbox, its sentence on what your server is asked");
    $("p-next").checked = false;
    routes.unshift(["/config", (url, opts) => [200, ""]]);
    $("p-save").textContent = "Save privacy settings"; // as index.html has it
    $("p-dust").value = "2500"; $("p-save").click(); await settle();
    eq($("p-ask-text").textContent, "Save privacy settings: possible dust below 2,500 sats; checking how your payments were spent next off. Enter your passphrase to confirm.",
       "Save asks for the passphrase, saying what it saves");
    $("p-ok").click(); await settle();
    check(fetchLog.every(c => c.url !== "/config") && $("p-ask-error").textContent === "Enter your passphrase.", "no passphrase: nothing sent");
    $("p-pass").value = "correct horse battery staple"; $("p-ok").click(); await settle();
    const ppost = JSON.parse(fetchLog.find(c => c.url === "/config").body);
    eq([ppost.dust_threshold_sats, ppost.auto_lock_minutes, ppost.gap_limit, ppost.wallets.length],
       [2500, config.auto_lock_minutes, config.gap_limit, config.wallets.length], "saved: the threshold changes, nothing else");
    eq(ppost.check_next_spends, false, "saved: the next-spend setting as ticked");
    eq([$("toast").textContent, $("p-pass").value], ["", ""], "saved: passphrase cleared, no toast (the confirmation sits by the button)");
    routes.unshift(["/config", [400, "dust threshold must be between 1 and 100,000 sats"]]);
    $("p-dust").value = "0"; await saveWith("p-save", "p", "pw");
    eq($("p-ask-error").textContent, "dust threshold must be between 1 and 100,000 sats", "out of range: the server's reason");
    eq([$("p-saved").textContent, $("p-ok").textContent, $("p-ok").disabled], ["", "Save", false],
       "a failed save: no confirmation, the button back as it was");
    $("p-dust").value = "1000"; $("p-dust").dispatch("input"); await settle();
    check($("p-ask").hidden, "editing the form closes the confirm (it said the old values)");

    // Every section's save: "Saving…" while it runs, then a confirmation that stays by the button.
    const INDEX5 = readFile(`${root}/src/web/index.html`);
    const SAVE_SECTIONS = [["wallets", "w", "Save wallets", "w-list", "reconnecting to your node with your wallets as saved."],
      ["connection", "c", "Save connection", "c-onion", "reconnecting to your node with the new settings."],
      ["security", "s", "Save auto-lock", "s-autolock", "reconnecting to your node."],
      ["privacy", "p", "Save privacy settings", "p-dust", "reconnecting to your node."]];
    for (const [section, k, label, field, next] of SAVE_SECTIONS) {
      check(INDEX5.includes(`<span class="saved" id="${k}-saved" role="status" aria-live="polite"></span>`),
            `${section}: a polite status next to the Save button`);
      BT = boot({ hash: "#settings" }); await settle();
      BT.showSection(section === "connection" ? "node" : section); await settle();
      $(`${k}-ok`).textContent = "Save"; // as index.html has it
      let during = null;
      routes.unshift(["/config", () => { during = [$(`${k}-ok`).textContent, $(`${k}-ok`).disabled]; return [200, ""]; }]);
      await saveWith(`${k}-save`, k, "pw");
      eq(during, ["Saving…", true], `${section}: the confirm's button reads "Saving…" (disabled) while the save runs`);
      const said = $(`${k}-saved`).textContent;
      check(new RegExp(`^✓ Saved at \\d\\d:\\d\\d — ${next.replace(/\./g, "\\.")}$`).test(said) && $(`${k}-saved`).innerHTML.startsWith('<span aria-hidden="true">✓</span>'),
            `${section}: "${said}" after the save`);
      eq([$(`${k}-ok`).textContent, $(`${k}-ok`).disabled, $(`${k}-ask`).hidden, $("toast").textContent], ["Save", false, true, ""], `${section}: the confirm closed; no competing toast`);
      BT.renderAll(); await settle();
      check($(`${k}-saved`).textContent === said, `${section}: the confirmation stays`);
      $(field).dispatch("input"); await settle();
      eq($(`${k}-saved`).textContent, "", `${section}: editing the section again clears it`);
      if (section === "connection") $("c-change").click();
      await saveWith(`${k}-save`, k, "pw");
      check($(`${k}-saved`).textContent.startsWith("✓ Saved at"), `${section}: saved again`);
      routes.unshift(["/config", [401, "locked"]]);
      routes.unshift(["/config", [400, "something is wrong"]]);
      if (section === "connection") $("c-change").click();
      await saveWith(`${k}-save`, k, "pw");
      eq([$(`${k}-ask-error`).textContent, $(`${k}-saved`).textContent], ["something is wrong", ""], `${section}: an error shows in the confirm; the old confirmation goes`);
    }
    eq(BT.savedText("privacy", new Date(2026, 0, 2, 9, 5)), "Saved at 09:05 — reconnecting to your node.", "the time reads HH:MM");

