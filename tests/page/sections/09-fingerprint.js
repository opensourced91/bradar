    // ---- 17. wallet fingerprint: traits per spend in Activity, a card per wallet on Privacy ----
    {
      const NO_NAMES = /sparrow|electrum|bitcoin core|wasabi|ledger|trezor|bitbox|samourai|blue ?wallet|green wallet/i;
      // The spend's Note, from the shape the server sends (the fake-node e2e: unknown low-R left out).
      const fpBase = JSON.parse(JSON.stringify(fx("detail_sent")));
      const fpNote = { kind: "wallet_fingerprint", level: "note", outputs: [], inputs: [],
        traits: { version: "v2", locktime: "at_height", rbf: true, sequence: "rbf", inputs_order: "not_applicable", outputs_order: "unsorted", low_r: true } };
      const FP = BT.privacyHTML({ ...fpBase, privacy: [fpNote] });
      const fpText = unesc(FP.replace(/<[^>]*>/g, ""));
      check(fpText.includes("This spend shows: Version 2 · locktime at the block height · RBF on · outputs not sorted · short signatures — an observer could narrow down which wallet software you use."),
            "Activity: the fingerprint Note lists the known traits (single input: no input order)");
      check(FP.includes('pv-badge pv-note">Note<') && !FP.includes("pv-at"), "…as a Note, about the whole spend (no input/output places)");
      eq(BT.traitsText({ version: "v1", locktime: "time", rbf: false, low_r: false, inputs_order: "sorted" }),
         ["Version 1", "a time-based locktime", "RBF off", "inputs sorted", "not all signatures short"], "the other trait words");
      eq(BT.traitsText({ version: "constructor", locktime: "toString" }), [], "unknown trait values are left out");
      // D44: the sequence style is shown; the bare RBF word only when the style doesn't say it.
      eq(BT.traitsText({ rbf: false, sequence: "final" }), ["every input final (RBF off)"], "sequence final: no second RBF word");
      eq(BT.traitsText({ rbf: false, sequence: "no_rbf" }), ["RBF off (locktime on)"], "sequence no_rbf");
      eq(BT.traitsText({ rbf: true, sequence: "mixed" }), ["mixed sequence numbers", "RBF on"], "mixed sequences keep the RBF word");
      const reason = BT.privacyHTML({ ...fpBase, privacy: [{ kind: "change_identifiable", reasons: ["position"], level: "caution", outputs: [1], inputs: [] }] });
      check(unesc(reason.replace(/<[^>]*>/g, "")).includes("because it sits where this wallet always puts its change."), "the change-position reason");
      // D53: the next-spend reason.
      const nextR = BT.privacyHTML({ ...fpBase, privacy: [{ kind: "change_identifiable", reasons: ["next_spend"], level: "caution", outputs: [1], inputs: [] }] });
      check(unesc(nextR.replace(/<[^>]*>/g, "")).includes("An observer could tell which output is your change") &&
            unesc(nextR.replace(/<[^>]*>/g, "")).includes("because its next spend was built like this one while the payment's wasn't (or the payment hasn't been spent)."),
            "the next-spend reason");
      check(/pv-caution/.test(nextR) && !/red|pv-exposed/.test(nextR), "…a Caution, never red");
      // The Privacy tab's card, with counts, the Caution, the switch and the advice.
      const wallets = [
        { wallet: "8vjeplfv", spends: 2, missing: 2, version: {}, locktime: {}, rbf: { yes: 0, of: 0 }, sorted: { yes: 0, of: 0 }, low_r: { yes: 0, of: 0 }, change: { last: 2 }, notes: [] },
        { wallet: "3r0wrtd9", spends: 12, missing: 0, first_time: 1600171200, last_time: 1794744000, version: { v1: 3, v2: 9 }, locktime: { at_height: 12 }, sequence: { rbf: 10, final: 2 }, rbf: { yes: 12, of: 12 },
          sorted: { yes: 0, of: 12 }, low_r: { yes: 12, of: 12 }, change: { last: 9 },
          notes: [{ kind: "change_position", position: "last", spends: 9, level: "caution" },
                  { kind: "fingerprint_changed", level: "note", txid: "ab".repeat(32), height: 120, time: 1700000000,
                    from: { version: "v1", locktime: "at_height", sequence: "rbf" }, to: { version: "v2", locktime: "at_height", sequence: "rbf" } }] },
      ];
      const fpAdvice = { kind: "change_position", wallet: "3r0wrtd9", position: "last", level: "caution" };
      const fpRep = { ...fx("privacy"), wallets, advice: [...fx("privacy").advice, fpAdvice] };
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/privacy", [200, fpRep]]);
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      const PB = $("privacy-body").innerHTML;
      const pbText = unesc(PB.replace(/<[^>]*>/g, ""));
      check(PB.includes('<h2 id="h-pv-fp">Evidence — your wallets\' fingerprint</h2>') && PB.indexOf("h-pv-adv") < PB.indexOf("h-pv-groups") && PB.indexOf("h-pv-groups") < PB.indexOf("h-pv-fp"),
            "Privacy: an \"Evidence — your wallets' fingerprint\" section after What you can do and the groups");
      check(PB.indexOf(">Segwit</h3>") > 0 && PB.indexOf(">Segwit</h3>") < PB.indexOf(">Taproot</h3>"), "one card per wallet, in config order");
      for (const t of ["Version 1 3 of 12", "Version 2 9 of 12", "locktime at the block height 12 of 12", "RBF on 12 of 12",
                       "short signatures 12 of 12", "change last 9 of 9"]) {
        check(pbText.includes(t), `the card counts: "${t}"`);
      }
      check(!pbText.includes("sorted (BIP69)"), "a trait counted 0 of N isn't shown");
      // The card's header says over what time its spends were made.
      check(pbText.includes("12 spends · Sep 2020 – Nov 2026"), "the card header: the count, then the months its spends span");
      const cardHeader = w => {
        const m = unesc(BT.fingerprintsHTML([w])).match(/<span class="gmeta">([\s\S]*?)<\/span>/);
        return m ? m[1] : "";
      };
      eq(cardHeader({ wallet: "a", spends: 16, first_time: 1600171200, last_time: 1794744000 }),
         "16 spends · Sep 2020 – Nov 2026", "the header: the months over which the spends were made");
      eq(cardHeader({ wallet: "a", spends: 16, first_time: 1600171200, last_time: 1600300000 }),
         "16 spends · Sep 2020", "both in one month: said once");
      eq(cardHeader({ wallet: "a", spends: 16 }), "16 spends", "no times: the count alone");
      eq(cardHeader({ wallet: "a", spends: 1, first_time: 1600171200, last_time: 1600300000 }),
         "1 spend · Sep 2020", "one spend, singular");
      // D53: the Privacy tab's quiet line on the next-spend checks.
      check(!PB.includes('id="pv-next"'), "no next-spend line when the report has none to say");
      eq([BT.nextSpendLineHTML({ checking: true, unchecked: 0 }), BT.nextSpendLineHTML(null)], ["", ""], "every payment checked: no line");
      check(BT.nextSpendLineHTML({ checking: true, unchecked: 3 }).includes(">3 of your payments haven't been checked yet for how they were spent next.<") &&
            BT.nextSpendLineHTML({ checking: true, unchecked: 1 }).includes(">1 of your payments hasn't been checked yet for how it was spent next.<"),
            "N of your payments not checked yet");
      check(BT.nextSpendLineHTML({ checking: false, unchecked: 3 }).includes("Checking how your payments were spent next is off (Settings → Privacy)."), "…or that checking is off");
      check(!/progress|pill|red/.test(BT.nextSpendLineHTML({ checking: true, unchecked: 3 })) && /class="hint"/.test(BT.nextSpendLineHTML({ checking: true, unchecked: 3 })),
            "…a quiet hint, no progress bar, no red");
      check(pbText.includes("every input final (RBF off) 2 of 12") && !pbText.includes("RBF on 10 of 12"),
            "the card counts the sequence style (its RBF-on share is the RBF line)");
      check(!pbText.includes("Your change is always the last output — in all 9") && pbText.includes("In all 9 of this wallet's spends with change.") &&
            PB.includes('data-fp-go="3r0wrtd9">Fingerprint: Segwit</button>') && /id="fp-3r0wrtd9"[\s\S]*Advice: <button type="button" class="gref" data-adv-go="3">/.test(PB),
            "the change habit is said once, in the advice (with its count), which points to the card; the card points back");
      check(pbText.includes("From Nov 14, 2023 (block 120), this wallet's spends are built differently: Version 1 · locktime at the block height · RBF on before, Version 2 · locktime at the block height · RBF on since"),
            "the switch Note, with its date and block");
      check(pbText.includes("2 of these spends have no details yet. Rescan from scratch (Settings → Data) fetches them."), "missing details: how to fetch them");
      check(pbText.includes("Your change is always the last output in Segwit") && pbText.includes("The order of outputs is set by your signing wallet"),
            "the advice item, with what to do in the signing wallet");
      check(!NO_NAMES.test(pbText + fpText) && !/epic|roadmap|coming soon|\bphase\b|\bD\d+\b/i.test(pbText.slice(pbText.indexOf("Your wallets' fingerprint"))),
            "no wallet software names, no roadmap words");
      const FP_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* your wallets' fingerprint[\s\S]*?\.fpcard \.note[^\n]*\n/) || [""])[0];
      check(FP_CSS && !FP_CSS.includes("--bad") && !/class="[^"]*\b(error|bad|danger)\b/.test(PB), "no red in the fingerprint card");
      // Hide amounts: the card shows counts, not amounts — unchanged, nothing to leak.
      $("hide-toggle").click(); await settle();
      const PH = unesc($("privacy-body").innerHTML.replace(/<[^>]*>/g, ""));
      check(PH.includes("RBF on 12 of 12") && PH.includes("change last 9 of 9"), "hidden: the counts stay (they are not amounts)");
      check(PH.includes("12 spends · Sep 2020 – Nov 2026"), "hidden: the months stay (dates are not amounts)");
      $("hide-toggle").click(); await settle();
      check(BT.fingerprintsHTML([]).includes("None of your wallets has spent yet"), "no spends: says so");
      const hostile = BT.fingerprintsHTML([{ wallet: "x<img src=x>", spends: "<b>", notes: [{ kind: "constructor", level: "note" }] }]);
      check(!hostile.includes("<img") && !hostile.includes("<b>"), "hostile data in the card is escaped or dropped");

      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/privacy", [200, { ...fpRep, next_spend: { checking: true, unchecked: 2 } }]]);
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      check($("privacy-body").innerHTML.includes("2 of your payments haven't been checked yet"), "…shown in the Summary from /api/privacy");
      $("hide-toggle").click(); await settle();
      check($("privacy-body").innerHTML.includes("2 of your payments haven't been checked yet"), "…and with amounts hidden (a count, not an amount)");
      $("hide-toggle").click(); await settle();
    }

    // ---- 18. published chain-analysis rules: close in time, whole fee rates, payouts, oldest first ----
    {
      const NO_NAMES = /sparrow|electrum|bitcoin core|wasabi|ledger|trezor|bitbox|samourai|blue ?wallet|green wallet|mempool/i;
      const ROADMAP = /epic|roadmap|coming soon|\bphase\b|\bD\d+\b/i;
      const textOf = h => unesc(String(h).replace(/<[^>]*>/g, ""));
      // The whole-number fee rate in a spend's Note, masked with the amounts.
      eq(BT.traitsText({ version: "v2", whole_fee_rate: true, fee_rate: 7 }), ["Version 2", "whole-number fee rate (7 sat/vB)"],
         "the whole-number fee rate trait, with its rate");
      eq(BT.traitsText({ whole_fee_rate: false }), [], "a rate that isn't whole says nothing");
      eq(BT.traitsText({ whole_fee_rate: true }), [], "…nor one without its number");
      const pvBase = fx("privacy");
      const payRef = `${pvBase.coins[3].txid}:${pvBase.coins[3].vout}`; // origin unknown
      const payNote = { kind: "exchange_payout", payees: 23, types: 2, level: "note" };
      const closeA = { group: 1, txid: "ab".repeat(32), other_txid: "cd".repeat(32), blocks: 2, times: 3, level: "caution" };
      const closeB = { ...closeA, group: 0, txid: "cd".repeat(32), other_txid: "ab".repeat(32) };
      const rep = {
        ...pvBase,
        coins: pvBase.coins.map((c, i) => i === 3 ? { ...c, level: "note", notes: [payNote] }
          : i === 0 ? { ...c, notes: [...c.notes, payNote] } : c),
        groups: pvBase.groups.map((g, i) => i === 0 ? { ...g, close_in_time: [closeA] } : i === 1 ? { ...g, close_in_time: [closeB] } : g),
        close_in_time_truncated: true,
        advice: [...pvBase.advice, { kind: "close_in_time", pairs: [[0, 1]], kyc: true, level: "caution" }],
        wallets: [{ wallet: "3r0wrtd9", spends: 5, missing: 0, version: { v2: 5 }, locktime: { zero: 5 }, sequence: { final: 5 },
          rbf: { yes: 0, of: 5 }, sorted: { yes: 0, of: 5 }, low_r: { yes: 5, of: 5 }, whole_fee_rate: { yes: 5, of: 5 }, same_fee_rate: 12,
          oldest_first: { yes: 2, of: 3 }, change: {}, notes: [] }],
      };
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      // The payout's transaction, as its detail comes back (no label yet).
      const payTx = pvBase.coins[3].txid;
      routes.unshift([`/api/transactions/${payTx}`, [200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle();
      const badgeOf = ref => tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-coin-open"] === ref)[0];
      $("coins-table").click(targetFor(badgeOf(payRef))); await settle();
      let CP = $("coins-table").innerHTML;
      check(textOf(CP).includes("This payment came in a transaction with 23 outputs to 2 address types — it looks like a payout from an exchange or a service, which would know it paid you."),
            "the payout note on the coin");
      const action = tagsIn(CP, (n, a) => n === "button" && "data-set-origin" in a)[0];
      check(action && action.dataset.setOrigin === payTx && textOf(CP).includes("Set origin: KYC"),
            "…with the action Set origin: KYC, for its transaction");
      // Coins filter: the payout notes.
      const pvCount = async v => { $("coins-pv").value = v; $("coins-pv").dispatch("change"); await settle();
        return ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length; };
      eq(await pvCount("payout"), 2, "the Privacy filter finds the coins that look like an exchange payout");
      check($("coins-pv").innerHTML.includes('<option value="payout">Looks like an exchange payout</option>'), "…its option");
      await pvCount("");
      // Not offered when the origin is already set (a tag, or a wallet default).
      const known = BT.coinDetailHTML({ txid: pvBase.coins[0].txid, vout: 1, value: 19000, address: "x", chain: 1, index: 0 }, rep.coins[0]);
      check(textOf(known).includes("looks like a payout") && !known.includes("data-set-origin"), "an origin already set: no action");
      check(!BT.coinDetailHTML({ txid: payTx, vout: 0, value: 1, address: "x", chain: 0, index: 0 }, { ...rep.coins[3], origin_default: true, origin: "kyc" }).includes("data-set-origin"),
            "a wallet default set: no action");
      // The action: the transaction's label editor in Activity, Origin preset to KYC — nothing saved.
      const posts = () => fetchLog.filter(f => f.method === "POST").length;
      const before = posts();
      $("coins-table").click(targetFor(action)); await settle();
      fire("hashchange"); await settle();
      check(G.location.hash === `#activity?tx=${payTx}` && !$("view-activity").hidden, "the action opens the transaction in Activity");
      check($("lbl-edit-input").value === "#kyc" && $("lbl-edit-origin").value === "kyc", "…its label editor, Origin preset to KYC (the tag in the field)");
      check(document.activeElement === $("lbl-edit-input"), "…the field focused");
      eq(posts(), before, "nothing is saved by itself");
      const focusHTML = $("tx-focus").innerHTML;
      check(focusHTML.includes('data-label-act="save"') && !focusHTML.includes('data-label-act="remove"'),
            "Save is the user's to press; no Remove for a label that doesn't exist yet");
      // Cancel drops it.
      $("tx-focus").click(targetFor(tagsIn(focusHTML, (n, a) => n === "button" && a["data-label-act"] === "cancel")[0])); await settle();
      check(!$("tx-focus").innerHTML.includes("lbl-edit-input") && BT.S.edit === null && posts() === before, "Cancel closes it, still nothing saved");
      // An existing label keeps its words; the tag is added.
      BT.S.edit = { kind: "tx", ref: payTx, preset: "kyc" };
      check(BT.editorHTML("tx", payTx, "Exchange <b> #nokyc", "transaction").includes('value="Exchange &lt;b&gt; #kyc"'),
            "an existing label keeps its words (escaped), its other tag replaced");
      BT.S.edit = null;
      // Hidden amounts: labels can't be edited, so the action isn't offered.
      check(BT.setOriginButton(payTx, { origin: "unknown" }).includes("data-set-origin"), "offered while shown");
      BT.S.hide = true;
      check(BT.setOriginButton(payTx, { origin: "unknown" }) === "" && BT.setOriginButton("<x>", { origin: "unknown" }) === "", "not while hidden, never for a bad txid");
      BT.S.hide = false;

      // Set origin: KYC opens its editor when Activity was stale and is drawn before the
      // transaction is selected.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      routes.unshift([`/api/transactions/${payTx}`, [200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      $("unit-sats").click(); await settle();
      $("coins-table").click(targetFor(badgeOf(payRef))); await settle();
      const actionStale = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-set-origin" in a)[0];
      $("coins-table").click(targetFor(actionStale)); fire("hashchange"); await settle(); await settle();
      check(BT.S.edit?.kind === "tx" && BT.S.edit.ref === payTx && !!$("lbl-edit-input") &&
            $("lbl-edit-input").value === "#kyc" && document.activeElement === $("lbl-edit-input"),
            "Set origin: KYC opens its editor after a stale Activity draw");

      // A failed transaction read drops the requested editor; a later plain visit does not open it.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      routes.unshift([`/api/transactions/${payTx}`, [500, "database is locked"]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      $("coins-table").click(targetFor(badgeOf(payRef))); await settle();
      const actionFail = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-set-origin" in a)[0];
      $("coins-table").click(targetFor(actionFail)); fire("hashchange"); await settle(); await settle();
      check(BT.S.edit === null && !$("tx-focus").innerHTML.includes('id="lbl-edit-input"'),
            "a failed transaction read drops the Set origin: KYC editor");
      routes.unshift([`/api/transactions/${payTx}`, [200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle();
      G.location.hash = `#activity?tx=${payTx}`; fire("hashchange"); await settle(); await settle();
      check(BT.S.edit === null && !$("tx-focus").innerHTML.includes('id="lbl-edit-input"'),
            "a later plain visit does not open the editor that failed to load");

      // The failed read is still in the box: asking again opens the editor once the read works.
      routes.unshift([`/api/transactions/${payTx}`, [500, "database is locked"]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle();
      G.location.hash = `#activity?tx=${payTx}`; fire("hashchange"); await settle(); await settle();
      routes.shift();
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      const actionRetry = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-set-origin" in a)[0];
      $("coins-table").click(targetFor(actionRetry)); fire("hashchange"); await settle(); await settle();
      check(BT.S.edit?.ref === payTx && $("tx-focus").innerHTML.includes('id="lbl-edit-input"') &&
            $("lbl-edit-input").value === "#kyc",
            "Set origin: KYC asked again after a failed read opens its editor");

      // A control without an id, one of two alike, whose words change: its place finds it again.
      {
        G.location.hash = "#privacy"; fire("hashchange"); await settle();
        const twin = words => { const el = new El(undefined, "button"); el.dataset.coinGo = "a:0"; el.textContent = words; return el; };
        let nodes = [twin("1 BTC"), twin("1 BTC")];
        const box = $("privacy-body"), html = Object.getOwnPropertyDescriptor(El.prototype, "innerHTML");
        document.body.querySelectorAll = sel => sel === 'button[data-coin-go="a:0"]' ? nodes : [];
        Object.defineProperty(box, "innerHTML", { configurable: true, get() { return html.get.call(this); },
          set(v) { html.set.call(this, v); nodes = [twin("100 sats"), twin("100 sats")]; document.activeElement = document.body; } });
        nodes[1].focus();
        $("unit-btc").click(); await settle();
        check(nodes[1].textContent === "100 sats" && document.activeElement === nodes[1],
              "a control without an id keeps the focus when its words change, by its place among those alike");
        delete box.innerHTML; delete document.body.querySelectorAll;
      }

      // Set origin: KYC closed while loading drops the request.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      const heldClose = [];
      routes.unshift([`/api/transactions/${payTx}`, () => new Promise(ok => heldClose.push(ok))]);
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      $("coins-table").click(targetFor(badgeOf(payRef))); await settle();
      const actionClose = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-set-origin" in a)[0];
      $("coins-table").click(targetFor(actionClose)); fire("hashchange"); await settle(); await settle();
      check(BT.S.edit?.scope === "focus" && $("tx-focus").innerHTML.includes("Loading…"),
            "Set origin: KYC waits for the transaction to load");
      const closeWhileLoading = tagsIn($("tx-focus").innerHTML, (n, a) => n === "button" && a["data-act"] === "close-focus")[0];
      $("tx-focus").click(targetFor(closeWhileLoading)); await settle();
      check(BT.S.edit === null, "closing the selected transaction while Set origin: KYC loads drops the request");
      if (heldClose.length) heldClose[heldClose.length - 1]([200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]);
      await settle(); await settle();
      routes.unshift([`/api/transactions/${payTx}`, [200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle();
      G.location.hash = `#activity?tx=${payTx}`; fire("hashchange"); await settle(); await settle();
      check(BT.S.edit === null && !$("tx-focus").innerHTML.includes('id="lbl-edit-input"'),
            "a later plain visit does not open the editor closed while loading");

      // Opening another transaction while Set origin: KYC loads drops the request.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      const heldOther = [];
      routes.unshift([`/api/transactions/${payTx}`, () => new Promise(ok => heldOther.push(ok))]);
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      $("coins-table").click(targetFor(badgeOf(payRef))); await settle();
      const actionOther = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-set-origin" in a)[0];
      $("coins-table").click(targetFor(actionOther)); fire("hashchange"); await settle(); await settle();
      const otherTx = fx("detail_sent").txid;
      routes.unshift([`/api/transactions/${otherTx}`, [200, { ...fx("detail_sent"), txid: otherTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = `#activity?tx=${otherTx}`; fire("hashchange"); await settle();
      check(BT.S.edit === null && BT.S.tx.focus?.txid === otherTx,
            "opening another transaction while Set origin: KYC loads drops the request");
      if (heldOther.length) heldOther[heldOther.length - 1]([200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]);
      await settle(); await settle();
      routes.unshift([`/api/transactions/${payTx}`, [200, { ...fx("detail_sent"), txid: payTx, labels: { tx: null, inputs: [], outputs: [] }, privacy: [] }]]);
      G.location.hash = "#coins"; fire("hashchange"); await settle();
      G.location.hash = `#activity?tx=${payTx}`; fire("hashchange"); await settle(); await settle();
      check(BT.S.edit === null && !$("tx-focus").innerHTML.includes('id="lbl-edit-input"'),
            "a later plain visit to the first transaction does not open its editor");

      // Reload the privacy report for the tab checks below.
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);

      // Privacy tab: the close-in-time lines on both cards, the advice, the wallet card's traits.
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      const PB = $("privacy-body").innerHTML;
      const pbText = textOf(PB);
      check(pbText.includes("Group A and group B were spent close in time: 2 blocks apart (abab…abab and cdcd…cdcd) — 3 times within 6 blocks. An observer who knows the KYC coins are yours could tie the non-KYC ones to you too."),
            "the advice: the pair close in time, the two transactions, how many times");
      check(!pbText.includes("Group B and group A were spent close in time") && (pbText.match(/were spent close in time/g) || []).length === 1,
            "…said once (the cards no longer repeat it)");
      check(/<li class="adv-pair"><span><button type="button" class="gref" data-gref="A">Group A<\/button> and/.test(PB) && /pv-badge pv-caution">Caution<\/span>(?:(?!adv-pair).)*Don't spend separated groups/s.test(PB),
            "…as a Caution (KYC against non-KYC) on the item's chip — the one pair line doesn't repeat it; group A a button to its card");
      check(PB.includes(`href="#activity?tx=${"ab".repeat(32)}"`), "the transactions link to Activity");
      check(pbText.includes("Don't spend separated groups close together") && pbText.includes("Timing alone can link groups that share no transaction — here a group tied to a coin known to a KYC source"),
            "the advice's title and sentence");
      check((pbText.match(/Close-in-time analysis reached its limit, so the pairs and counts shown may be incomplete\./g) || []).length === 1,
            "a bounded close-in-time analysis says once that its pairs and counts may be incomplete");
      check(pbText.includes("whole-number fee rate 5 of 5") && pbText.includes("the same whole number each time: 12 sat/vB") &&
            pbText.includes("oldest coins first 2 of 3 spends with 3+ inputs"), "the wallet card counts the new traits");
      const loneClose = BT.closeHTML({ group: 9, txid: "x", other_txid: "y", blocks: 0, times: 1, level: "note" }, "Group A", [], new Map());
      check(textOf(loneClose).includes("Group A and a coin linked to no other were spent close in time: in the same block. An observer could conclude both are one person's."),
            "the same block, a Note, and a group the page doesn't know");
      check(!loneClose.includes('href="#activity?tx=x"'), "a malformed txid is never a link");
      check(BT.closeHTML({ level: "constructor" }, "x", [], new Map()) === "", "an unknown level is dropped");
      check(!NO_NAMES.test(pbText + textOf(CP)) && !ROADMAP.test(pbText.slice(pbText.indexOf("What you can do"))),
            "no software names, no roadmap words");
      check(!/class="[^"]*\b(error|bad|danger)\b/.test(PB + CP), "no red");
      // Hide amounts: the same fee rate is masked like every fee rate.
      $("hide-toggle").click(); await settle();
      const PH = textOf($("privacy-body").innerHTML);
      check(PH.includes(`the same whole number each time: ${BT.MASK} sat/vB`) && !PH.includes("12 sat/vB"), "hidden: the fee rate is masked");
      eq(BT.traitsText({ whole_fee_rate: true, fee_rate: 7 }), [`whole-number fee rate (${BT.MASK} sat/vB)`], "…in a spend's Note too");
      $("hide-toggle").click(); await settle();
      // Peel chain with whole fee rates.
      const peel = BT.privacyHTML({ ...fx("detail_sent"), privacy: [{ kind: "peel_chain", length: 4, whole_fee_rates: true, level: "caution", outputs: [], inputs: [] }] });
      check(textOf(peel).includes("An observer can follow 4 of your payments in a row up to this coin, each time through your change. Every one of them paid a whole-number fee rate — an observer could read that as software paying automatically."),
            "a peel chain at whole-number fee rates says so");
      const hostile = BT.closeHTML({ group: 0, txid: "ab".repeat(32), other_txid: "cd".repeat(32), blocks: "<b>", times: 1, level: "note" },
                                   "Group A", [{ letter: "<img src=x>", coins: [] }], new Map());
      check(!hostile.includes("<img") && !hostile.split("<details")[0].includes("<b>"), "hostile data in a close-in-time line is escaped");
    }

    // Two masks only — amounts (fees, rates, chart ticks and tooltip too) and labels.
    eq([BT.MASK, BT.LABEL_MASK_TEXT], ["•••• ••• •••", "••••"], "the two masks");
    BT = boot({ hash: "#overview" }); await settle();
    $("hide-toggle").click(); await settle();
    check(BT.fmtAxis(40000, 20000) === BT.MASK && BT.feeText(1000) === BT.MASK, "chart ticks and fees use the amount mask");
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    const rates = $("tx-list").innerHTML.split("sat/vB").length - 1;
    check(rates > 0 && $("tx-list").innerHTML.split(`${BT.MASK} sat/vB`).length - 1 === rates, "fee rates use the amount mask");
    check($("chart").innerHTML.includes(`>${BT.MASK}<`), "the chart axis uses the amount mask");

    // D44: a refused rescan shows the server's own reason (a rescan, or a restart after a save).
    BT = boot({ hash: "#settings" }); await settle();
    const BUSY_409 = "A rescan is already running, or the connection is restarting after a save — watch the status at the top.";
    routes.unshift(["/rescan", [409, BUSY_409]]);
    $("rescan-ask").click(); $("rescan-yes").click(); await settle();
    eq($("rescan-error").textContent, BUSY_409, "a 409 on Rescan shows the server's text");

