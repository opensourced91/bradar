    // ---- D58: long lists: the important lines always, the rest behind one click ----
    {
      const txHex = k => k.toString(16).padStart(64, "0");
      const textOf = h => unesc(String(h).replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
      // A payout-like transaction: 10 outputs — #4 yours, #8 pointed at by a note, #10 the largest.
      const H = "ab".repeat(32);
      const base = JSON.parse(JSON.stringify(fx("detail_sent")));
      const outs = Array.from({ length: 10 }, (_, k) => ({ vout: k, value: 1000 * (k + 1), address: `bc1qexternal${k}`, owner: null, change: false, path: null }));
      outs[3] = { ...outs[3], owner: "3r0wrtd9", path: [0, 5] };
      const big = { ...base, txid: H, outputs: outs, labels: undefined,
        privacy: [{ kind: "dust", value: 8000, level: "caution", outputs: [7], inputs: [] }] };
      BT = boot({ hash: "#activity" }); await settle();
      let D = BT.detailHTML(big);
      const outsHTML = () => (D.split("<h3>Outputs")[1] || "").split("</ul>")[0];
      check(outsHTML().startsWith(" · 10</h3>"), "a long list says how many rows it has");
      eq((outsHTML().match(/class="io-gap"/g) || []).length, 2, "outputs: two gaps — #1–#3 and #5–#7; the lone #9 isn't worth a gap");
      check(textOf(outsHTML()).includes("3 more outputs · #1–#3 · not yours · 0.00 006 000 BTC") &&
            textOf(outsHTML()).includes("3 more outputs · #5–#7 · not yours · 0.00 018 000 BTC"),
            "each gap: how many, their places, their total");
      const shownOuts = tagsIn(outsHTML(), (n, a) => n === "li" && !("hidden" in a) && a.class !== "fold-gap").length;
      eq(shownOuts, 4, "shown: yours (#4), the one a note points at (#8), #9 between them, the largest (#10)");
      check(outsHTML().indexOf("bc1qexternal3") < outsHTML().indexOf("#5–#7") && outsHTML().indexOf("#5–#7") < outsHTML().indexOf("bc1qexternal7"),
            "the on-chain order is kept: each gap sits where its rows are");
      const gapBtn = () => tagsIn(D, (n, a) => n === "button" && a["data-fold"] === `txd-${H}-out-g0`)[0];
      check(gapBtn().attrs["aria-expanded"] === "false" && gapBtn().attrs["aria-controls"] === `txd-${H}-out-g0-0 txd-${H}-out-g0-1 txd-${H}-out-g0-2` &&
            D.includes(`<li id="txd-${H}-out-g0-0" hidden>`), "a gap is a real button (aria-expanded, aria-controls) over its hidden rows");
      check(!BT.detailHTML(base).includes("io-gap") && !BT.detailHTML(base).includes("<h3>Outputs ·"), "6 rows or fewer: everything shown, no count");
      check(BT.detailHTML(big, "focus").includes(`data-fold="focus-${H}-out-g0"`), "a transaction shown on top keeps its own fold ids");
      BT.S.hide = true;
      D = BT.detailHTML(big);
      check(!textOf(outsHTML()).includes("006 000") && textOf(outsHTML()).includes("amount hidden"), "Hide amounts masks a gap's total too");
      BT.S.hide = false; BT.S.unit = "sats";
      D = BT.detailHTML(big);
      check(textOf(outsHTML()).includes("· 6,000 sats"), "…and it follows the unit switch");
      BT.S.unit = "btc";
      // Open a gap from the list: in place, focus kept on its button, the state kept.
      BT.S.tx.items.unshift({ ...fx("tx_all").items[0], txid: H });
      routes.unshift([`/api/transactions/${H}`, [200, big]]);
      BT.renderAll(); await settle();
      const rowBtn = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === H)[0];
      $("tx-list").click(targetFor(rowBtn)); await settle();
      D = $(`txd-${H}`).innerHTML;
      check(!!gapBtn(), "the detail opens with its gaps");
      $("tx-list").click(targetFor(gapBtn())); await settle();
      D = $("tx-list").innerHTML;
      check(gapBtn().attrs["aria-expanded"] === "true" && D.includes(`<li id="txd-${H}-out-g0-0">`) && textOf(gapBtn().outerHTML + D).includes("Hide outputs #1–#3") &&
            document.activeElement === $(`txd-${H}-out-g0-btn`), "opened in place: its rows shown, the gap says Hide, the focus stays on it");
      const gapBtns = () => tagsIn(D, (n, a) => n === "button" && a["data-fold"] === `txd-${H}-out-g0`);
      const endBtn = () => gapBtns().find(b => b.attrs.id === `txd-${H}-out-g0-end-btn`);
      const endRow = () => {
        const tail = D.slice(D.indexOf(`id="txd-${H}-out-g0-end-btn"`));
        return tail.slice(0, tail.indexOf("</li>"));
      };
      check(gapBtns().length === 2 && !!endBtn() && endBtn().attrs["aria-expanded"] === "true" &&
            endBtn().attrs["aria-controls"] === gapBtn().attrs["aria-controls"] &&
            D.indexOf(`id="txd-${H}-out-g0-end-btn"`) > D.indexOf(`id="txd-${H}-out-g0-2">`) &&
            textOf(endRow()).includes("Hide outputs #1–#3"),
            "open: a second Hide row after the run's last item, the same controls, its own id");
      $("tx-list").click(targetFor(endBtn())); await settle();
      D = $("tx-list").innerHTML;
      check(gapBtns().length === 1 && gapBtn().attrs["aria-expanded"] === "false" && D.includes(`<li id="txd-${H}-out-g0-0" hidden>`) &&
            document.activeElement === $(`txd-${H}-out-g0-btn`), "the bottom Hide closes the run; focus returns to the top row");
      $("tx-list").click(targetFor(gapBtn())); await settle();
      D = $("tx-list").innerHTML;
      BT.renderAll(); await settle();
      D = $("tx-list").innerHTML;
      check(gapBtn().attrs["aria-expanded"] === "true", "a re-render (live update, unit switch) keeps it open");
      $("tx-list").click(targetFor(gapBtn())); await settle();
      D = $("tx-list").innerHTML;
      check(gapBtn().attrs["aria-expanded"] === "false" && D.includes(`<li id="txd-${H}-out-g0-0" hidden>`), "…and folds again");

      // Privacy notes: the 3 most serious, the rest behind "Show 2 more notes".
      const notes = [
        { kind: "script_fingerprint", script: "multisig", level: "note", outputs: [], inputs: [0] },
        { kind: "consolidation", count: 3, level: "caution", outputs: [0], inputs: [0] },
        { kind: "address_reuse", times: 3, level: "exposed", outputs: [1], inputs: [] },
        { kind: "dust", value: 546, level: "caution", outputs: [1], inputs: [] },
        { kind: "toxic_change", coinjoin: "generic", level: "caution", outputs: [1], inputs: [] },
      ];
      const PV = BT.privacyHTML({ ...base, privacy: notes });
      const badges = [...PV.matchAll(/class="pv-badge pv-(\w+)"/g)].map(m => m[1]);
      eq(badges, ["exposed", "caution", "caution", "caution", "note"], "notes ordered by level (a stable sort)");
      const pvMore = tagsIn(PV, (n, a) => n === "button" && a["data-fold"] === `txd-${base.txid}-pv`)[0];
      check(!!pvMore && pvMore.attrs["aria-expanded"] === "false" && PV.includes(">Show 2 more notes</button>") &&
            (PV.match(/<li id="txd-[^"]*-pv-\d" hidden class="pv-item">/g) || []).length === 2, "the 3 most serious shown, \"Show 2 more notes\" over the 2 others");
      check(!BT.privacyHTML({ ...base, privacy: notes.slice(0, 4) }).includes("fold-more"), "4 notes: all shown (folding one would save nothing)");
      // A coin's notes on Coins: the same rule.
      const cn = BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { notes: notes.map(n => ({ ...n, outputs: undefined, inputs: undefined })), linked: [], origin: "unknown" });
      check(cn.includes(">Show 2 more notes</button>") && cn.indexOf("pv-exposed") < cn.indexOf("pv-note"), "a coin's notes: top 3 by level, then Show 2 more notes");

      // Coins: 25 rows in the chosen order, then "Show N more coins" (client side).
      const many = { ...portfolio, utxos: Array.from({ length: 30 }, (_, k) => ({ ...portfolio.utxos[0], txid: txHex(k + 1), vout: 0, value: 1000 + k })) };
      BT = boot({ hash: "#coins", p: many }); await settle();
      let CT = $("coins-table").innerHTML;
      eq([(CT.match(/<tbody>/g) || []).length, (CT.match(/<tbody id="coins-more-\d+" hidden>/g) || []).length], [25, 5], "Coins: 25 coins shown, 5 folded");
      check(CT.indexOf(`data-coin="${txHex(30)}:0"`) < CT.indexOf(`data-coin="${txHex(1)}:0"`) && CT.includes(">Show 5 more coins</button>"),
            "…in the chosen sort (largest first), with Show 5 more coins");
      check(!fetchLog.some(c => /\/api\/portfolio\/stored\?/.test(c.url)), "…no server paging");
      const coinsMore = () => tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-fold"] === "coins-more")[0];
      $("coins-table").click(targetFor(coinsMore())); await settle();
      CT = $("coins-table").innerHTML;
      check(!CT.includes(" hidden>") && coinsMore().attrs["aria-expanded"] === "true" && CT.includes(">Show fewer coins</button>") &&
            document.activeElement === $("coins-more-btn"), "Show more reveals them in place; Show fewer; focus stays on the button");

      // Lightning: 5 channels, inactive first, then by capacity.
      const ch = (k, cap, active) => ({ active, remote_pubkey: `02${String(k).repeat(64)}`.slice(0, 66), channel_point: `${txHex(k)}:0`, capacity: cap,
        local: 1, remote: 1, private: false, peer_alias: `peer-${k}` });
      const LNH = BT.lightningHTML({ ...LN_NONE, state: "connected", channels: [ch(1, 100, true), ch(2, 900, true), ch(3, 50, false), ch(4, 300, true),
        ch(5, 200, true), ch(6, 800, true), ch(7, 700, true)] });
      const order = [...LNH.matchAll(/peer-(\d)/g)].map(m => m[1]);
      eq([...new Set(order)], ["3", "2", "6", "7", "4", "5", "1"], "channels: the inactive one first, then by capacity");
      check(LNH.includes(">Show 2 more channels</button>"), "…5 shown, Show 2 more channels");

      // The Privacy tab: 7 linked coins, 7 loose ones, 7 pieces of advice, a fingerprint.
      const refs = Array.from({ length: 14 }, (_, k) => `${txHex(k + 100)}:0`);
      const coin = (r, level, k) => ({ txid: r.split(":")[0], vout: 0, level, notes: level ? [{ kind: "dust", value: 546, level }] : [], linked: [], origin: "unknown" });
      const levels = [null, null, "caution", null, null, null, "note", null, "exposed", null, null, null, "note", null];
      const pvp = { ...portfolio, utxos: refs.map((r, k) => ({ ...portfolio.utxos[0], txid: r.split(":")[0], vout: 0, value: 1000 * (k + 1), address: `bc1qcoin${k}` })) };
      const rep = {
        coins: refs.map((r, k) => coin(r, levels[k], k)),
        groups: [{ letter: "A", coins: refs.slice(0, 7), links: refs.slice(0, 6).map(() => [{ kind: "same_address" }]), kyc: false, non_kyc: false },
          ...refs.slice(7).map(r => ({ letter: null, coins: [r], links: [], kyc: false, non_kyc: false }))],
        advice: Array.from({ length: 7 }, () => ({ kind: "same_address", group: 0, coins: refs.slice(0, 2), level: "note" })),
        wallets: [{ wallet: "3r0wrtd9", spends: 9, version: { v2: 8, v1: 1 }, locktime: { zero: 8, at_height: 1 }, rbf: { yes: 9, of: 9 }, sorted: { yes: 0, of: 9 }, low_r: { yes: 9, of: 9 },
          whole_fee_rate: { yes: 3, of: 9 }, change: { last: 9 }, notes: [{ kind: "change_position", position: "last", spends: 9, level: "caution" }] }],
      };
      BT = boot({ hash: "#overview", p: pvp }); await settle();
      routes.unshift(["/api/privacy", [200, rep]]);
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      let PT = $("privacy-body").innerHTML;
      const cardA = () => (PT.split('<h3 id="gc-A"')[1] || "").split("</section>")[0];
      const shownRows = h => tagsIn(h, (n, a) => n === "button" && "data-pvc" in a).filter(b => {
        const li = h.slice(0, h.indexOf(`data-pvc="${b.dataset.pvc}"`)).lastIndexOf("<li");
        return !/^<li id="[^"]*" hidden/.test(h.slice(li));
      }).map(b => refs.indexOf(b.dataset.pvc));
      eq(shownRows(cardA()), [2, 3, 4, 5, 6], "a group card: its 5 most important coins (by level, then value), in the card's order");
      check((cardA().match(/class="io-gap"/g) || []).length === 1 && textOf(cardA()).includes("2 more coins · 0.00 003 000 BTC"),
            "…the others (and the lines between them) fold in place into a gap: how many, their total");
      const gkA = (`C${refs[0]}`).replace(/[^A-Za-z0-9_-]/g, c => `.${c.codePointAt(0).toString(16)}.`);
      const chainId = `gcf-${gkA}-g0`;
      const cardNow = () => ($("privacy-body").innerHTML.split('<h3 id="gc-A"')[1] || "").split("</section>")[0];
      const cardGaps = () => tagsIn(cardNow(), (n, a) => n === "button" && a["data-fold"] === chainId);
      const cardEnd = () => tagsIn(cardNow(), (n, a) => n === "button" && a.id === `${chainId}-end-btn`)[0];
      $("privacy-body").click(targetFor(cardGaps()[0])); await settle();
      const openCard = cardNow();
      check(cardGaps().length === 2 && !!cardEnd() && cardEnd().attrs["aria-expanded"] === "true" &&
            cardEnd().attrs["aria-controls"] === cardGaps()[0].attrs["aria-controls"] &&
            openCard.indexOf(`id="${chainId}-end-btn"`) > openCard.indexOf(`id="${chainId}-1"`) &&
            textOf(openCard.slice(openCard.indexOf(`id="${chainId}-end-btn"`))).includes("Hide 2 coins"),
            "a group card's chain: an open gap also gets a Hide row after its last coin");
      $("privacy-body").click(targetFor(cardEnd())); await settle();
      check(cardGaps().length === 1 && cardGaps()[0].attrs["aria-expanded"] === "false" &&
            document.activeElement === $(`${chainId}-btn`), "…the bottom one closes it, focus on the top row");
      const looseCard = () => (PT.split('<h3 id="gc-none">Not linked</h3>')[1] || "").split("</section>")[0];
      eq(shownRows(looseCard()), [8, 12, 13, 11, 10], "Not linked: coins with notes first (most serious first), then the largest — 5");
      check(looseCard().includes(">Show 2 more coins</button>"), "…then Show 2 more coins");
      const adv = (PT.split('id="h-pv-adv"')[1] || "");
      check((adv.match(/<li class="pv-item adv">/g) || []).length === 5 && (adv.match(/<li id="adv-more-\d" hidden class="pv-item adv">/g) || []).length === 2 &&
            adv.includes(">Show 2 more</button>"), "What you can do: the first 5, Show 2 more");
      const fp = (PT.split('class="gcard fpcard"')[1] || "").split("</section>")[0];
      check(fp.indexOf("change last") < fp.indexOf("Version 2") && fp.includes('<li id="fp-3r0wrtd9-more-0" hidden>') && fp.includes(">Show 5 more traits</button>") &&
            !/<li id="[^"]*" hidden><span class="fp-k">change last/.test(fp), "a fingerprint of 8 traits: the one a finding is about first, 3 shown, the others folded");
      check(!/\sstyle="/.test(PT), "no style attribute (CSP)");

      // ---- polish (step 3–4 review) ----
      // A short list never folds; a fingerprint card is never only a "Show…" button.
      check(!BT.privacyHTML({ ...base, privacy: notes.slice(0, 4) }).includes("Show 1 more"), "never \"Show 1 more\"");
      const fpOf = w => (BT.fingerprintsHTML([w]).split('class="gcard fpcard"')[1] || "").split("</section>")[0];
      const fewTraits = fpOf({ wallet: "3r0wrtd9", spends: 1, version: { v2: 1 }, locktime: { zero: 1 }, low_r: { yes: 1, of: 1 }, notes: [] });
      check(!fewTraits.includes("fold-more") && !fewTraits.includes(" hidden>") && fewTraits.includes("Version 2"), "3 traits, none a finding is about: all shown, no button");
      const sixTraits = fpOf({ wallet: "3r0wrtd9", spends: 9, version: { v2: 8, v1: 1 }, locktime: { zero: 8, at_height: 1 }, rbf: { yes: 9, of: 9 }, change: { last: 9 },
        notes: [{ kind: "change_position", position: "last", spends: 9, level: "caution" }] });
      check(!sixTraits.includes("fold-more"), "6 traits: all shown");
      const manyUntagged = fpOf({ wallet: "3r0wrtd9", spends: 9, version: { v2: 8, v1: 1 }, locktime: { zero: 8, at_height: 1 }, rbf: { yes: 9, of: 9 },
        low_r: { yes: 9, of: 9 }, whole_fee_rate: { yes: 3, of: 9 }, notes: [] });
      check((manyUntagged.match(/<li>/g) || []).length === 3 && manyUntagged.includes(">Show 4 more traits</button>"), "7 traits, none a finding is about: 3 shown, the card isn't only a button");

      // A consolidation: 9 inputs, all yours — "yours" picks nothing out; the noted and the largest stay.
      const cins = Array.from({ length: 9 }, (_, k) => ({ vin: k, prev_txid: txHex(k + 500), prev_vout: 0, value: 1000 * (k + 1), address: `bc1qmine${k}`,
        owner: "3r0wrtd9", change: false, path: [0, k] }));
      const cons = { ...base, txid: "cd".repeat(32), inputs: cins, outputs: [{ vout: 0, value: 44000, address: "bc1qmine99", owner: "3r0wrtd9", change: false, path: [0, 99] }],
        labels: undefined, privacy: [{ kind: "address_reuse", times: 2, level: "exposed", inputs: [2], outputs: [] }] };
      D = BT.detailHTML(cons);
      const insHTML = (D.split("<h3>Inputs")[1] || "").split("</ul>")[0];
      const shownIns = tagsIn(insHTML, (n, a) => n === "li" && !("hidden" in a) && a.class !== "fold-gap").length;
      eq(shownIns, 2, "consolidation: shown only the input a note points at (#3) and the largest (#9)");
      check(textOf(insHTML).includes("2 more inputs · #1–#2 · yours") && textOf(insHTML).includes("5 more inputs · #4–#8 · yours"), "…the others fold in place, said to be yours");
      const consAll = { ...cons, privacy: [...cons.privacy, { kind: "consolidation", count: 9, level: "caution", inputs: cins.map(x => x.vin), outputs: [0] }] };
      const allIns = (BT.detailHTML(consAll).split("<h3>Inputs")[1] || "").split("</ul>")[0];
      eq(tagsIn(allIns, (n, a) => n === "li" && !("hidden" in a) && a.class !== "fold-gap").length, 2, "…a note naming every input picks none out (still 2 shown)");
      eq((BT.detailHTML(big).split("<h3>Outputs")[1] || "").split("</ul>")[0].includes("bc1qexternal3"), true, "a mixed list still keeps yours");

      // never_mix with a mixed group's headline: the generic sentence goes.
      const gMix = { letter: "A", coins: [], links: [], kyc: true, non_kyc: true, kyc_spent_only: true };
      const gLoose = { letter: null, coins: [], links: [], kyc: false, non_kyc: true };
      const NM = textOf(BT.adviceItemHTML({ kind: "never_mix", kyc: [0], non_kyc: [1], level: "exposed" }, [gMix, gLoose], new Map(), 1));
      check(NM.includes("Group A links non-KYC coins") && !NM.includes("On one side"), "never mix: the headline says it, the generic sentence goes");
      const NM2 = textOf(BT.adviceItemHTML({ kind: "never_mix", kyc: [1], non_kyc: [2], level: "exposed" }, [gMix, { ...gLoose, kyc: true, non_kyc: false }, gLoose], new Map(), 1));
      check(NM2.includes("On one side, coins tied to a coin known to a KYC source"), "…without a headline it stays");

      // Close in time: one level for every pair → no chip on the lines; different levels → chips.
      const gA = { letter: "A", coins: [], links: [], close_in_time: [{ group: 1, blocks: 2, times: 1, level: "note" }, { group: 2, blocks: 1, times: 1, level: "note" }] };
      const gB = { letter: "B", coins: [], links: [] }, gC = { letter: "C", coins: [], links: [] };
      const CI = BT.adviceItemHTML({ kind: "close_in_time", pairs: [[0, 1], [0, 2]], level: "note" }, [gA, gB, gC], new Map(), 1);
      check((CI.match(/class="pv-badge/g) || []).length === 1 && (CI.match(/class="adv-pair"/g) || []).length === 2, "close in time, one level: only the item's chip");
      gA.close_in_time[1].level = "caution";
      const CI2 = BT.adviceItemHTML({ kind: "close_in_time", pairs: [[0, 1], [0, 2]], level: "caution" }, [gA, gB, gC], new Map(), 1);
      check((CI2.match(/class="pv-badge/g) || []).length === 3, "…different levels: each line keeps its chip");
      // Many pairs: three in view (the most serious, then the closest first, wherever the server
      // lists them), the rest folded, and past 200 a line says how many there are.
      const letterOf = k => {
        let n = k + 1, out = "";
        while (n > 0) { n -= 1; out = String.fromCharCode(65 + n % 26) + out; n = Math.floor(n / 26); }
        return out;
      };
      const pairsOf = (n, serious = -1) => {
        const g0 = { letter: "A", coins: [], links: [], close_in_time: Array.from({ length: n }, (_, k) => ({ group: k + 1, blocks: k % 7, times: 1, level: k === serious ? "caution" : "note" })) };
        const gs = [g0, ...Array.from({ length: n }, (_, k) => ({ letter: letterOf(k + 1), coins: [], links: [] }))];
        return BT.adviceItemHTML({ kind: "close_in_time", pairs: gs.slice(1).map((_, k) => [0, k + 1]), level: serious >= 0 ? "caution" : "note", kyc: serious >= 0 }, gs, new Map(), 1);
      };
      const pairItems = h => h.match(/<li[^>]* class="adv-pair"[^>]*>[\s\S]*?<\/li>/g) || [];
      const pairLinesLength = h => (h.match(/<li[^>]* class="adv-pair"[^>]*>/g) || []).length;
      const inView = h => pairItems(h).filter(l => !/^<li[^>]*\shidden[ >]/.test(l)).length;
      const P3 = pairsOf(3);
      eq(pairLinesLength(P3), 3, "3 close pairs: every one is in the page");
      eq(inView(P3), 3, "…all three in view");
      check(!P3.includes("fold-more") && !textOf(P3).includes("pairs in all"), "…no fold and no line about more");
      const P20 = pairsOf(20, 19);
      eq(pairLinesLength(P20), 20, "20 close pairs: every one is in the page");
      eq(inView(P20), 3, "…three in view");
      check(textOf(P20).includes("Show 17 more pairs"), "…the rest behind one click");
      const items20 = pairItems(P20);
      check((items20[0] || "").includes(`group ${letterOf(20)}`), "…the KYC pair first, though the server lists it last");
      check((items20[1] || "").includes(`group ${letterOf(1)}`) && (items20[2] || "").includes(`group ${letterOf(8)}`),
            "…then the closest pairs (stable inside one distance)");
      check(!textOf(P20).includes("pairs in all"), "…all of them listed: no line about more");
      const P900 = pairsOf(900, 899);
      eq(pairLinesLength(P900), 200, "900 close pairs: 200 are listed");
      eq(inView(P900), 3, "…three in view");
      check(textOf(P900).includes("Show 197 more pairs"), "…the rest behind one click");
      check(textOf(P900).includes("900 pairs in all; the 200 most serious and closest are listed."), "…and a line says how many there are");
      check((pairItems(P900)[0] || "").includes(`group ${letterOf(900)}`), "…the KYC pair among them, first");
      BT.S.fold.add("adv-close_in_time-pairs");
      const P900open = pairsOf(900, 899);
      eq(pairLinesLength(P900open), 200, "…opened: still 200 lines in the page");
      eq(inView(P900open), 200, "…all 200 laid out, no more");
      check(textOf(P900open).includes("Show fewer pairs") && textOf(P900open).includes("900 pairs in all; the 200 most serious and closest are listed."),
            "…the button folds them again and the total stays said");
      BT.S.fold.delete("adv-close_in_time-pairs");
    }
