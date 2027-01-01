    // ---- 14. coin privacy (D40): a column, notes, filters, linked coins, origin tags ----
    BT = boot({ hash: "#overview" }); await settle();
    check(!fetchLog.some(c => c.url === "/api/privacy"), "the coins' privacy isn't fetched outside Coins");
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    eq(fetchLog.filter(c => c.url === "/api/privacy").length, 1, "…and fetched once when Coins opens");
    const pvFx = fx("privacy");
    const refOfC = c => `${c.txid}:${c.vout}`;
    let CP = $("coins-table").innerHTML;
    check(CP.indexOf('<th scope="col">Status</th>') < CP.indexOf('<th scope="col">Privacy</th>') &&
          CP.indexOf('<th scope="col">Privacy</th>') < CP.indexOf('<span class="sr">Open</span>'), "columns: … Status · Privacy · the chevron");
    eq([(CP.match(/pv-badge pv-exposed">Exposed</g) || []).length, (CP.match(/pv-badge pv-caution">Caution</g) || []).length,
        (CP.match(/pv-badge pv-note">/g) || []).length, (CP.match(/class="nolvl">No notes</g) || []).length], [1, 3, 0, 3],
       "Privacy: the coin's highest level as a chip; No notes (muted) where it has none");
    check(!/class="[^"]*\b(error|bad|danger|btn-danger)\b/.test(CP), "no error or danger classes in the Coins table");
    const keyMarks = tagsIn(CP, (n, a) => n === "span" && "data-key-visible" in a);
    eq(keyMarks.map(m => m.dataset.keyVisible).sort(), ["revealed_by_next_spend", "spent_from", "taproot"],
       "a neutral key marker on the row: Taproot, spent from, and the next-spend case");
    check((CP.match(/>Key visible</g) || []).length === 2 && (CP.match(/>Key not yet visible</g) || []).length === 1,
          "the marker words: Key visible, Key not yet visible");
    const COIN_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* coins \(D40, D58\)[\s\S]*?\.active-filter[^}]*\}/) || [""])[0];
    check(COIN_CSS.includes(".coin-open") && !COIN_CSS.includes("--bad"), "no red in the coins' styles");
    check(COIN_CSS.includes(".key-mark") && /\.key-mark \{[^}]*color: var\(--muted\)/.test(COIN_CSS) &&
          !/\.key-mark[^}]*--(bad|pending|lv-)/.test(COIN_CSS),
          "the key marker is neutral: muted, not red or a privacy-level colour");
    const exposedRef = refOfC(pvFx.coins[1]);
    const openBtn = ref => tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-coin-open"] === ref)[0];
    const cdOf = ref => `cd-${ref.replace(":", "-")}`;
    let ob = openBtn(exposedRef);
    check(ob && ob.attrs["aria-expanded"] === "false" && ob.attrs["aria-controls"] === cdOf(exposedRef) && ob.attrs.id === `co-${exposedRef.replace(":", "-")}`,
          "each row ends with a real button (aria-expanded, aria-controls): Enter and Space open the coin");
    $("coins-table").click(targetFor(ob)); await settle();
    CP = $("coins-table").innerHTML;
    const notesText = unesc(CP.replace(/<[^>]*>/g, ""));
    check(openBtn(exposedRef).attrs["aria-expanded"] === "true" && CP.includes(`id="${cdOf(exposedRef)}"`) && document.activeElement === $(`co-${exposedRef.replace(":", "-")}`),
          "the button opens the coin (aria-expanded=true, the controlled row); the focus stays on it");
    check(notesText.includes("This coin, marked non-KYC, is linked to 1 coin known to a KYC source — an observer who knows those are yours can tie this one to you too."),
          "the KYC link, worded for a non-KYC coin");
    const u1 = portfolio.utxos.find(u => refOfC(u) === exposedRef);
    check(CP.includes(`<dt>Address</dt><dd><code class="cd-addr">${u1.address}</code></dd>`) && CP.includes(`<dt>Path</dt><dd><code>${u1.chain}/${u1.index}</code>`) &&
          CP.includes("<dt>Origin</dt><dd><b>non-KYC</b>") && CP.includes("<dt>Received</dt>") && CP.includes(">Group A · linked with 1 other coin<") &&
          /<details class="pv-why" id="detail-[^"]+"><summary id="detail-[^"]+-sum">Why\? · What you can do<\/summary>/.test(CP) && !CP.includes("pv-at"),
          "opened: the whole address, the path, origin, received, its group, the notes with Why? — and no input/output places");
    check(CP.includes('data-label-act="edit" data-kind="output"') && CP.includes(`>View transaction</a>`) && CP.includes(`>Show history</a>`),
          "…and Add label (a button) · View transaction · Show history");
    // A click elsewhere on another row opens that coin instead (one open at a time).
    const changeRef = refOfC(pvFx.coins[0]);
    const rowOf = ref => tagsIn($("coins-table").innerHTML, (n, a) => n === "tr" && a["data-coin"] === ref)[0];
    $("coins-table").click(targetFor(rowOf(changeRef))); await settle();
    CP = $("coins-table").innerHTML;
    check(CP.includes(`id="${cdOf(changeRef)}"`) && !CP.includes(`id="${cdOf(exposedRef)}"`), "clicking a coin's row opens it, and closes the other");
    check(unesc(CP.replace(/<[^>]*>/g, "")).includes("An observer could tell which output is your change (0.00 019 000 BTC)"),
          "a coin's change note shows its amount");
    $("hide-toggle").click(); await settle();
    CP = $("coins-table").innerHTML;
    check(CP.includes(`your change (<span class="amt masked">`) && !CP.includes("019 000") && !CP.includes("19,000") && !CP.includes('data-label-act="edit"'),
          "hidden: the amount in a coin's note is masked, and no label button");
    $("hide-toggle").click(); await settle();
    $("coins-table").click(targetFor(rowOf(changeRef))); await settle();
    check(!$("coins-table").innerHTML.includes('class="coin-detail"'), "clicking the open row closes it");
    // A coin without notes says so.
    const noneRef = refOfC(pvFx.coins.find(c => !c.level));
    check(BT.coinDetailHTML(portfolio.utxos.find(u => refOfC(u) === noneRef) || { txid: "a", vout: 0, address: "x", chain: 0, index: 0 }, pvFx.coins.find(c => !c.level))
      .includes('<p class="nolvl">No notes</p>'), "an opened coin with no notes says No notes");
    check(BT.coinDetailHTML({ txid: "a", vout: 0, address: "x", chain: 1, index: 3, confirmations: 0 }, undefined).includes("Working out this coin's privacy…") &&
          BT.coinDetailHTML({ txid: "a", vout: 0, address: "x", chain: 1, index: 3, confirmations: 0 }, undefined).includes("Not confirmed yet") &&
          BT.coinDetailHTML({ txid: "a", vout: 0, address: "x", chain: 1, index: 3, confirmations: 0 }, undefined).includes("· change"),
          "a coin opens before its privacy is known: the facts, a pending coin not confirmed yet");
    // The key-visibility fact on a coin's detail: the reason in one line, the explanation behind Why?.
    const keyIdx = k => pvFx.coins.findIndex(c => c.key_visible === k);
    const keyNone = pvFx.coins.findIndex(c => !c.key_visible);
    const uOfIdx = i => portfolio.utxos.find(u => refOfC(u) === refOfC(pvFx.coins[i]));
    const trDetail = BT.coinDetailHTML(uOfIdx(keyIdx("taproot")), pvFx.coins[keyIdx("taproot")]);
    check(unesc(trDetail.replace(/<[^>]*>/g, "")).includes("Public key: visible on the blockchain — a Taproot output carries its output key itself.") &&
          /<details class="pv-why key-why" id="detail-key-why-[0-9a-f]+-[0-9]+"><summary id="detail-key-why-[0-9a-f]+-[0-9]+-sum">Why\?<\/summary>/.test(trDetail) &&
          trDetail.includes("tweaked public key"),
          "coin detail: a Taproot coin's key is visible, with its explanation behind Why?");
    const spentDetail = BT.coinDetailHTML(uOfIdx(keyIdx("spent_from")), pvFx.coins[keyIdx("spent_from")]);
    check(unesc(spentDetail.replace(/<[^>]*>/g, "")).includes("Public key: visible on the blockchain — a spend from this address has already shown it.") &&
          spentDetail.includes("reveals the public key"), "coin detail: an address spent from shows the key is visible");
    const nextDetail = BT.coinDetailHTML(uOfIdx(keyIdx("revealed_by_next_spend")), pvFx.coins[keyIdx("revealed_by_next_spend")]);
    check(unesc(nextDetail.replace(/<[^>]*>/g, "")).includes("Public key: not visible yet — 2 or more of your unspent coins are at this address; the first spend from it shows the key for the coins left there, unless they are spent together.") &&
          nextDetail.includes("Only a hash of the key is on the blockchain so far."), "coin detail: the next-spend case says the key is not visible yet");
    const noneDetail = BT.coinDetailHTML(uOfIdx(keyNone), pvFx.coins[keyNone]);
    check(!noneDetail.includes("Public key:") && !noneDetail.includes("key-why") &&
          !BT.coinDetailHTML(uOfIdx(keyNone), { ...pvFx.coins[keyNone], key_visible: "constructor" }).includes("Public key:"),
          "coin detail: no key line when the key isn't visible, and an unknown reason is ignored");
    // The peel chain: its sentence, in a coin's notes.
    const peelHTML = BT.coinNotesHTML({ txid: pvFx.coins[6].txid, vout: pvFx.coins[6].vout, value: 25000 }, pvFx.coins[6]);
    check(unesc(peelHTML.replace(/<[^>]*>/g, "")).includes("An observer can follow 3 of your payments in a row up to this coin, each time through your change."),
          "the peel chain's sentence");
    check(unesc(BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, pvFx.coins[2]).replace(/<[^>]*>/g, ""))
      .includes("This coin is linked to 1 coin known to a KYC source — an observer who knows those are yours could conclude this one is too."),
          "the KYC link, worded for a coin of unknown origin");
    check(BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { notes: [], origin: "constructor" }).includes("No privacy notes for this coin.") &&
          BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { notes: [], origin: "constructor" }).includes("Origin: <b>Unknown</b>"),
          "no notes: the empty state; an unknown origin value reads Unknown");
    // Where the origin came from, when it is the wallet's default.
    check(BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, pvFx.coins[5]).includes("Origin: <b>KYC</b> (wallet default)"),
          "a coin whose origin is its wallet's default says so");
    check(!BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, pvFx.coins[1]).includes("wallet default") &&
          !BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { ...pvFx.coins[5], origin_default: "yes" }).includes("wallet default"),
          "a label's origin doesn't (and only a true flag counts)");
    check(BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, pvFx.coins[3]).includes("or for a whole wallet in Settings → Wallets."),
          "the notes say where the origin is set");
    // Linked with N other coins → only that group, as a visible, clearable filter.
    $("coins-table").click(targetFor(openBtn(exposedRef))); await settle();
    const groupBtn = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-pv-group"] === exposedRef)[0];
    $("coins-table").click(targetFor(groupBtn)); await settle();
    CP = $("coins-table").innerHTML;
    eq((CP.match(/<tr data-coin="/g) || []).length, 2, "the linked filter shows the coin and its group");
    check(!$("coins-group").hidden && $("coins-group-text").textContent === "Showing a coin and the 1 coin linked with it" &&
          document.activeElement === $("coins-group-clear"), "…as an active filter, focus on its Show all coins button");
    $("coins-group-clear").click(); await settle();
    check($("coins-group").hidden && (($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length === portfolio.utxos.length),
          "Show all coins clears it");
    // The count and the filter read the report's groups; no coin carries a linked list.
    check(!("linked" in pvFx.coins[1]) &&
          BT.coinDetailHTML(u1, pvFx.coins[1]).includes(">Group A · linked with 1 other coin<"),
          "the linked count comes from the report's group");
    $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-pv-group"] === exposedRef)[0])); await settle();
    const gIdx = BT.S.privacy.groupOf.get(exposedRef);
    eq([...BT.S.coins.group.refs].sort(), pvFx.groups[gIdx].coins.slice().sort(),
       "the linked filter holds the group's coins");
    $("coins-group-clear").click(); await settle();
    // A coin in a larger group counts the other coins of its group.
    const trioRefs = ["aa", "bb", "cc"].map(h => `${h.repeat(32)}:0`);
    const savedPvGroups = BT.S.privacy.groups;
    const savedPvGroupOf = BT.S.privacy.groupOf;
    BT.S.privacy.groups = [{ letter: "T", coins: trioRefs, links: [], kyc: false, non_kyc: false }];
    BT.S.privacy.groupOf = new Map(trioRefs.map(r => [r, 0]));
    const trioCoin = { txid: "aa".repeat(32), vout: 0, level: null, notes: [], origin: "unknown", origin_default: false, kyc_linked: false, sources: [], key_visible: null };
    const trioHTML = BT.coinDetailHTML({ txid: "aa".repeat(32), vout: 0, address: "x", chain: 0, index: 0, confirmations: 1, time: 1600000000 }, trioCoin);
    BT.S.privacy.groups = savedPvGroups;
    BT.S.privacy.groupOf = savedPvGroupOf;
    check(trioHTML.includes(">Group T · linked with 2 other coins<"),
          "the count is the group's coins minus the coin itself");
    // A coin alone (its own unnamed group) says it is not linked, and offers no group filter.
    const aloneRef = refOfC(pvFx.coins[0]);
    const aloneHTML = BT.coinDetailHTML(portfolio.utxos.find(u => refOfC(u) === aloneRef), pvFx.coins[0]);
    check(aloneHTML.includes("Not linked with your other coins") && !aloneHTML.includes("data-pv-group"),
          "a coin alone says it is not linked and offers no group filter");
    // A coin without an address is a group of its own in the report (one coin, no letter):
    // it says it is not linked, has no filter button, and doesn't crash.
    const noAddr = { txid: "ef".repeat(32), vout: 0, level: null, notes: [], origin: "unknown", origin_default: false, kyc_linked: false, sources: [], key_visible: null };
    const noAddrRef = `${noAddr.txid}:0`;
    const savedGroupsNoAddr = BT.S.privacy.groups;
    const savedGroupOfNoAddr = BT.S.privacy.groupOf;
    BT.S.privacy.groups = [{ letter: null, coins: [noAddrRef], links: [], kyc: false, non_kyc: false }];
    BT.S.privacy.groupOf = new Map([[noAddrRef, 0]]);
    const noAddrHTML = BT.coinDetailHTML({ txid: noAddr.txid, vout: 0, address: null, chain: 0, index: 0, confirmations: 1, time: 1600000000 }, noAddr);
    const noAddrGrouped = BT.S.privacy.groupOf.get(noAddrRef) === 0;
    BT.S.privacy.groups = savedGroupsNoAddr;
    BT.S.privacy.groupOf = savedGroupOfNoAddr;
    check(noAddrGrouped && noAddrHTML.includes("Not linked with your other coins") &&
          !noAddrHTML.includes("data-pv-group") && noAddrHTML.includes("cd-acts"),
          "a coin without an address (a one-coin group) is alone and doesn't crash");
    // Fallback: a coin missing from the report's groups is alone and doesn't crash either.
    const orphanCoin = { ...noAddr, txid: "ee".repeat(32) };
    const orphanRef = `${orphanCoin.txid}:0`;
    const orphanHTML = BT.coinDetailHTML({ txid: orphanCoin.txid, vout: 0, address: "x", chain: 0, index: 0, confirmations: 1, time: 1600000000 }, orphanCoin);
    check(!BT.S.privacy.groupOf.has(orphanRef) && orphanHTML.includes("Not linked with your other coins") &&
          !orphanHTML.includes("data-pv-group") && orphanHTML.includes("cd-acts"),
          "fallback: a coin missing from the report's groups is alone and doesn't crash");
    // The Privacy filter.
    const pvCount = async v => { $("coins-pv").value = v; $("coins-pv").dispatch("change"); await settle();
      return ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length; };
    eq([await pvCount("caution"), await pvCount("exposed"), await pvCount("kyc"), await pvCount("")], [4, 1, 3, portfolio.utxos.length],
       "Privacy filter: Caution or worse · Exposed · Linked to KYC · All");
    check($("coins-pv").innerHTML.includes('<option value="caution">Caution or worse</option>') &&
          readFile(`${root}/src/web/index.html`).includes('<select id="coins-pv"></select>'),
          "the filter's fixed options are built once by the page (the markup select is empty)");
    eq([BT.pvKeeps({ map: null, filter: "exposed" }, "x"), BT.pvKeeps({ map: null, filter: "" }, "x")], [false, true],
       "without privacy data a filter keeps nothing, no filter keeps everything");
    // Empty states and a failed fetch.
    BT = boot({ hash: "#coins" });
    routes.unshift(["/api/privacy", [200, { coins: pvFx.coins.map(c => ({ ...c, level: null, notes: [] })) }]]);
    await settle(); BT.S.stale.pv = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#coins"; fire("hashchange"); await settle();
    $("coins-pv").value = "exposed"; $("coins-pv").dispatch("change"); await settle();
    check($("coins-table").innerHTML.includes("No coins match this privacy filter."), "a filter nothing matches says so");
    BT = boot({ hash: "#overview" });
    routes.unshift(["/api/privacy", [500, "database is locked"]]);
    await settle(); G.location.hash = "#coins"; fire("hashchange"); await settle();
    check($("coins-pv-error").textContent === "Couldn't work out the coins' privacy: database is locked" &&
          ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length === portfolio.utxos.length &&
          !$("coins-table").innerHTML.includes("pv-badge") && !$("coins-table").innerHTML.includes("key-mark"),
          "a failed privacy fetch: the error, the coins still listed, no badges or key markers");
    $("coins-pv").value = "kyc"; $("coins-pv").dispatch("change"); await settle();
    check($("coins-table").innerHTML.includes("Privacy notes aren't available right now."), "…and a filter then says privacy isn't available");

    // Origin tags: the pure rules, as the server reads them.
    eq([BT.originOf("Bitstamp #kyc"), BT.originOf("cash #NoKyc"), BT.originOf("#kyc #nokyc"), BT.originOf("#kycx x#kyc"), BT.originOf("")],
       ["kyc", "nokyc", "", "", ""], "originOf: a whole word, any case; both = unknown");
    eq([BT.withOrigin("Salary #KYC", "nokyc"), BT.withOrigin("  Salary   #kyc ", ""), BT.withOrigin("", "kyc"), BT.withOrigin("a #kycx", "kyc")],
       ["Salary #nokyc", "Salary", "#kyc", "a #kycx #kyc"], "withOrigin: replaces, removes, adds — never touches other words");
    eq([BT.originOf("Bitstamp #kyc:exchange-a"), BT.originOf("#KYC:Exchange-A"), BT.originOf("#kyc:"),
        BT.originOf("#kyc:" + "x".repeat(33)), BT.originOf("#kyc:" + "a".repeat(32)), BT.originOf("#kyc:bad!"),
        BT.originOf("#kyc:ok #kyc:two"), BT.originOf("#kyc #kyc:ok"), BT.originOf("#kycx"), BT.originOf("#nokyc:x"),
        BT.originOf("#kyc:ok #nokyc"), BT.originOf("#\u212Ayc")],
       ["kyc", "kyc", "kyc", "kyc", "kyc", "kyc", "kyc", "kyc", "", "", "", ""],
       "originOf: #kyc or #kyc:<name> any case; an invalid name is plain KYC; #kycx and #nokyc:x are not tags; both = unknown");
    eq([BT.withOrigin("Salary #kyc:exchange-a", ""), BT.withOrigin("Salary #kyc:exchange-a", "nokyc"),
        BT.withOrigin("Salary #kyc:exchange-a #nokyc", "kyc"), BT.withOrigin("Salary #kyc:exchange-a", "kyc"),
        BT.withOrigin("a #kyc:one #kyc:two", "kyc"), BT.withOrigin("a #kyc:one #kyc:two", "nokyc"),
        BT.withOrigin("#kyc:a #nokyc", "")],
       ["Salary", "Salary #nokyc", "Salary #kyc:exchange-a", "Salary #kyc:exchange-a", "a #kyc:one #kyc:two", "a #nokyc", ""],
       "withOrigin: Unknown and non-KYC remove every KYC tag; KYC never drops a name");
    // The selector in the coin label editor: a round trip through the label text.
    BT = boot({ hash: "#coins" }); await settle();
    let oPosts = [];
    routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); oPosts.push(b); return [200, { label: b.label || null }]; }]);
    $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0])); await settle();
    const coinEditBtn = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
    $("coins-table").click(targetFor(coinEditBtn)); await settle();
    const ED = $("coins-table").innerHTML;
    check(ED.includes('<label for="lbl-edit-origin">Origin</label>') && ED.includes('<option value="" selected>Unknown</option>') &&
          ED.includes('<option value="kyc">KYC</option>') && ED.includes('<option value="nokyc">non-KYC</option>') &&
          /aria-describedby="lbl-edit-origin-hint( lbl-edit-effective)?"/.test(ED), "the editor has an Origin selector: Unknown · KYC · non-KYC");
    // D44: next to it, the coin's effective origin and where it comes from.
    eq(BT.effectiveOriginText({ origin: "kyc", origin_default: false, origin_from: "transaction" }),
       "Effective origin: <b>KYC</b> — from its transaction&#39;s label", "effective origin from the transaction's label");
    eq(BT.effectiveOriginText({ origin: "kyc", origin_default: true }), "Effective origin: <b>KYC</b> — the wallet&#39;s default", "…or the wallet's default");
    eq(BT.effectiveOriginText({ origin: "unknown", origin_default: false }), "Effective origin: <b>Unknown</b>", "…or nothing decides");
    eq(BT.effectiveOriginText(null), "", "no privacy data: no line");
    {
      const ref = coinEditBtn.dataset.ref;
      check(S_hasCoin(ref) && (ED.includes('id="lbl-edit-effective"') && ED.includes("Effective origin: <b>")),
            "the coin editor shows the effective origin line when the coin's privacy data is loaded");
    }
    $("lbl-edit-input").value = "Bitstamp";
    $("lbl-edit-origin").value = "kyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq([$("lbl-edit-input").value, $("lbl-edit-count").textContent], ["Bitstamp #kyc", "13 / 255"], "choosing KYC adds #kyc to the label");
    $("lbl-edit-input").value = "Bitstamp #NOKYC"; $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq($("lbl-edit-origin").value, "nokyc", "a typed tag shows in the selector");
    $("lbl-edit-origin").value = ""; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq($("lbl-edit-input").value, "Bitstamp", "Unknown removes the tag");
    $("lbl-edit-input").value = "x".repeat(252);
    $("lbl-edit-origin").value = "nokyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    check($("lbl-edit-input").value === "x".repeat(252) && $("lbl-edit-origin").value === "" &&
          $("lbl-edit-error").textContent.startsWith("No room for the tag"), "no room for the tag: nothing cut, the selector goes back, it says why");
    $("lbl-edit-input").value = "Bitstamp"; $("lbl-edit-origin").value = "kyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    const saveBtnO = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "save")[0];
    $("coins-table").click(targetFor(saveBtnO)); await settle();
    eq(oPosts[oPosts.length - 1].label, "Bitstamp #kyc", "the tag is saved as part of the label");
    // …and on Receive.
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    $("recv-lbl-add").click(); await settle();
    check(readFile(`${root}/src/web/index.html`).includes('<select id="recv-lbl-origin" aria-describedby="recv-lbl-origin-hint">'), "Receive's editor has the selector too");
    $("recv-lbl-input").value = "Meetup"; $("recv-lbl-origin").value = "nokyc"; $("recv-lbl-origin").dispatch("change");
    eq($("recv-lbl-input").value, "Meetup #nokyc", "Receive: choosing non-KYC adds #nokyc");
    $("recv-lbl-input").value = "Meetup #kyc"; $("recv-lbl-input").dispatch("input");
    eq($("recv-lbl-origin").value, "kyc", "Receive: a typed tag shows in the selector");
    // The tx-level finding, and no roadmap words anywhere in the new text.
    const merge = BT.privacyHTML({ ...pvBase, privacy: [{ kind: "kyc_merge", kyc: 1, non_kyc: 2, level: "exposed", outputs: [], inputs: [0] }] });
    check(unesc(merge.replace(/<[^>]*>/g, "")).includes("1 coin you marked KYC and 2 coins you marked non-KYC are spent together — an observer who knows the KYC coins are yours can now tie the others to you too.") &&
          merge.includes('pv-badge pv-exposed">Exposed<'), "Activity: KYC and non-KYC coins spent together — Exposed");
    const pvUiText = [CP, ED, peelHTML, merge, readFile(`${root}/src/web/index.html`).replace(/<!--[\s\S]*?-->/g, "")].join("\n");
    check(!/epic|roadmap|coming soon|arrive with|\bphase\b|\bD\d+\b/i.test(pvUiText), "no roadmap words or decision numbers in the coins' privacy");

    // D67: KYC source names — pure rules, the Source field in both editors, suggestions, refusals.
    eq([BT.sourceName("Exchange-A"), BT.sourceName("a".repeat(32)), BT.sourceName("a".repeat(33)),
        BT.sourceName("bad!"), BT.sourceName(""), BT.sourceName("bad name")],
       ["exchange-a", "a".repeat(32), null, null, null, null], "sourceName: 1–32 ASCII letters, digits, - or _, lower-cased");
    eq([BT.sourceNames("#KYC:Exchange-A #kyc:exchange-a #kyc:beta"), BT.sourceNames("#kyc:" + "a".repeat(32)),
        BT.sourceNames("#kyc:" + "a".repeat(33)), BT.sourceNames("#kyc:bad! #kyc"), BT.sourceNames("#kycx #nokyc:x")],
       [["exchange-a", "beta"], ["a".repeat(32)], [], [], []], "sourceNames: lower-cased, no duplicates, valid names only");
    eq([BT.withSource("Bitstamp #kyc", "exchange-a"), BT.withSource("Bitstamp #kyc:old", "new"),
        BT.withSource("A #kyc:x B", ""), BT.withSource("A #kyc:x B", "y")],
       ["Bitstamp #kyc:exchange-a", "Bitstamp #kyc:new", "A #kyc B", "A #kyc:y B"], "withSource: rewrites the one KYC tag, other words keep order");
    eq([BT.sourceFieldState("Bitstamp #kyc").visible, BT.sourceFieldState("Bitstamp #nokyc").visible,
        BT.sourceFieldState("Bitstamp #kyc:alpha").value, BT.sourceFieldState("Bitstamp #kyc:alpha").readonly,
        BT.sourceFieldState("Bitstamp #kyc:alpha #kyc:beta").value, BT.sourceFieldState("Bitstamp #kyc:alpha #kyc:beta").readonly],
       [true, false, "alpha", false, "alpha, beta", true], "sourceFieldState: shown only with KYC; read-only with two names");

    // Helpers for both editors: key-by-key typing (input events only), a committed field change.
    const typeSource = (el, s, box) => {
      for (let i = 1; i <= s.length; i++) {
        el.value = s.slice(0, i);
        if (box) box.dispatch("input", { target: el }); else el.dispatch("input");
      }
    };
    const setSource = (prefix, v, box) => {
      const el = $(`${prefix}-source`);
      el.value = v;
      if (box) { box.dispatch("input", { target: el }); box.dispatch("change", { target: el }); }
      else { el.dispatch("input"); el.dispatch("change"); }
    };
    const openCoinEditor = async () => {
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0])); await settle();
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0])); await settle();
    };
    const saveButton = box => tagsIn($(box).innerHTML, (n, a) => n === "button" && a["data-label-act"] === "save")[0];

    // Saving without editing Source leaves the label text exactly as written; a typed label
    // (invalid name, case, spacing, a plain tag beside a named one) is not rewritten.
    const saveUntouched = async (stored, typed) => {
      const pf = JSON.parse(JSON.stringify(portfolio));
      pf.utxos.forEach(u => { u.label = stored ? { text: stored, from: "coin" } : null; });
      BT = boot({ hash: "#coins", p: pf }); await settle();
      const posts = [];
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); posts.push(b.label); return [200, { label: b.label || null }]; }]);
      await openCoinEditor();
      if (typed !== undefined) { $("lbl-edit-input").value = typed; $("coins-table").dispatch("input", { target: $("lbl-edit-input") }); }
      $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
      return posts;
    };
    eq(await saveUntouched("Kiosk #kyc:coin.base"), ["Kiosk #kyc:coin.base"], "an untouched invalid name is saved as written");
    eq(await saveUntouched("", "Kiosk #kyc:acme.eu"), ["Kiosk #kyc:acme.eu"], "an invalid name typed in the label is saved as written");
    eq(await saveUntouched("Two  spaces #KYC:Alpha", "Two  spaces #KYC:Alpha more"), ["Two  spaces #KYC:Alpha more"], "spacing and case are saved as written");
    eq(await saveUntouched("a #kyc b #kyc:alpha"), ["a #kyc b #kyc:alpha"], "a plain tag beside a named one is saved as written");
    // A change event on an untouched Source field rewrites nothing either.
    {
      const pf = JSON.parse(JSON.stringify(portfolio));
      pf.utxos.forEach(u => { u.label = { text: "Two  spaces #KYC:Alpha", from: "coin" }; });
      BT = boot({ hash: "#coins", p: pf }); await settle();
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      await openCoinEditor();
      $("coins-table").dispatch("change", { target: $("lbl-edit-source") });
      eq($("lbl-edit-input").value, "Two  spaces #KYC:Alpha",
         "change with an untouched Source field leaves the label as written");
    }
    // An edited draft still applies on Save, and a refused one keeps Save open over the label.
    {
      const pf = JSON.parse(JSON.stringify(portfolio));
      pf.utxos.forEach(u => { u.label = { text: "Kiosk #kyc:coin.base", from: "coin" }; });
      BT = boot({ hash: "#coins", p: pf }); await settle();
      const posts = [];
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); posts.push(b.label); return [200, { label: b.label || null }]; }]);
      await openCoinEditor();
      eq($("lbl-edit-source").value, "", "an invalid name leaves the Source field empty");
      setSource("lbl-edit", "bad!", $("coins-table"));
      $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
      check(posts.length === 0 && !$("lbl-edit-source").hidden && $("lbl-edit-input").value === "Kiosk #kyc:coin.base" &&
            !$("lbl-edit-source-error").hidden,
            "Save refuses an edited invalid name and leaves the label as written");
      setSource("lbl-edit", "alpha", $("coins-table"));
      $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
      eq([posts.length, posts.length === 1 ? posts[0] : null], [1, "Kiosk #kyc:alpha"],
         "Save applies an edited valid name to the unchanged invalid tag");
    }

    // Inline editor: shows, follows, writes, clears, refuses; suggestions from the route; read-only with two names.
    BT = boot({ hash: "#coins" }); await settle();
    let sourceFetches = [];
    routes.unshift(["/api/labels/sources", url => { sourceFetches.push(url); return [200, { sources: ["alpha", "exchange-b", "<img src=x>"] }]; }]);
    await openCoinEditor();
    $("lbl-edit-input").value = "Bitstamp #kyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq([$("lbl-edit-origin").value, $("lbl-edit-source-field").hidden, $("lbl-edit-source").value],
       ["kyc", false, ""], "a KYC tag shows an empty, editable Source field");
    await settle();
    eq(sourceFetches.length, 1, "opening KYC asks /api/labels/sources once");
    const sourceList = $("lbl-edit-source-list").innerHTML;
    check(sourceList.includes('<option value="alpha"></option>') && sourceList.includes('<option value="exchange-b"></option>'),
          "the Source field suggests the names already used");
    check(!sourceList.includes("<img") && sourceList.includes("&lt;img src=x&gt;"), "suggestions are escaped");
    setSource("lbl-edit", "Exchange-A", $("coins-table"));
    eq([$("lbl-edit-input").value, $("lbl-edit-count").textContent, $("lbl-edit-source-error").textContent],
       ["Bitstamp #kyc:exchange-a", "24 / 255", ""], "a name typed in Source lands in the label as #kyc:<name>, lower-cased");
    setSource("lbl-edit", "bad!", $("coins-table"));
    check($("lbl-edit-input").value === "Bitstamp #kyc:exchange-a" && !$("lbl-edit-source-error").hidden &&
          $("lbl-edit-source-error").textContent.includes("1 to 32"),
          "a refused name shows a message by the field and isn't written to the label");
    setSource("lbl-edit", "x".repeat(33), $("coins-table"));
    check($("lbl-edit-input").value === "Bitstamp #kyc:exchange-a" && $("lbl-edit-source-error").textContent.includes("1 to 32"),
          "a 33-character name is refused too");
    $("lbl-edit-input").value = "x".repeat(250) + " #kyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    setSource("lbl-edit", "alpha", $("coins-table"));
    check($("lbl-edit-input").value === "x".repeat(250) + " #kyc" && !$("lbl-edit-source-error").hidden &&
          $("lbl-edit-source-error").textContent.startsWith("No room for the tag"),
          "no room for the longer tag: nothing cut, the label unchanged, it says why");
    $("lbl-edit-input").value = "Bitstamp #kyc:exchange-a";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq([$("lbl-edit-source").value, $("lbl-edit-source").readOnly], ["exchange-a", false], "the field follows a typed tag");
    setSource("lbl-edit", "", $("coins-table"));
    eq($("lbl-edit-input").value, "Bitstamp #kyc", "clearing Source leaves plain #kyc");
    $("lbl-edit-input").value = "Bitstamp #KYC:Exchange-A";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq([$("lbl-edit-source").value, $("lbl-edit-source-field").hidden], ["exchange-a", false], "a typed tag in another case shows lower-cased in the field");
    $("lbl-edit-input").value = "Bitstamp #kyc:alpha #kyc:beta";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq([$("lbl-edit-source").value, $("lbl-edit-source").readOnly, $("lbl-edit-source-hint").textContent],
       ["alpha, beta", true, "This label names more than one source — edit them in the label text."],
       "two names: the field is read-only, lists them and says to edit the label text");
    $("lbl-edit-source").value = "other";
    $("coins-table").dispatch("input", { target: $("lbl-edit-source") });
    $("coins-table").dispatch("change", { target: $("lbl-edit-source") });
    eq($("lbl-edit-input").value, "Bitstamp #kyc:alpha #kyc:beta", "the read-only field writes nothing");
    // Origin changes: Unknown and non-KYC remove named KYC tags; KYC keeps the name.
    $("lbl-edit-input").value = "Bitstamp #kyc:alpha #nokyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    eq([$("lbl-edit-origin").value, $("lbl-edit-source-field").hidden], ["", true], "named KYC with #nokyc is Unknown and hides Source");
    $("lbl-edit-origin").value = "kyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq([$("lbl-edit-input").value, $("lbl-edit-source-field").hidden, $("lbl-edit-source").value],
       ["Bitstamp #kyc:alpha", false, "alpha"], "choosing KYC keeps the name and shows it");
    $("lbl-edit-origin").value = "nokyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq([$("lbl-edit-input").value, $("lbl-edit-source-field").hidden], ["Bitstamp #nokyc", true],
       "choosing non-KYC removes the named KYC tag and hides Source");
    $("lbl-edit-origin").value = ""; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq([$("lbl-edit-input").value, $("lbl-edit-source-field").hidden], ["Bitstamp", true], "choosing Unknown removes the KYC tag");
    // Not on every live update: after the first answer, a redraw and typing ask nothing more.
    const sourcesAsked = sourceFetches.length;
    BT.renderAll(); await settle();
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    BT.S.stale.pv = true; await settle();
    eq(sourceFetches.length, sourcesAsked, "suggestions are asked once, not on every live update");
    // The redrawn editor HTML carries the escaped suggestions.
    check($("coins-table").innerHTML.includes('id="lbl-edit-source-list"') && !$("coins-table").innerHTML.includes("<img") &&
          $("coins-table").innerHTML.includes("&lt;img src=x&gt;"), "the redrawn editor escapes suggestions in its HTML");

    // Refused names typed key by key never leave a prefix in the label, and Save keeps the
    // editor open with the message instead of posting without the name.
    BT = boot({ hash: "#coins" }); await settle();
    routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
    const sourcePosts = [];
    routes.unshift(["/api/labels", (url, opts) => {
      const b = JSON.parse(opts.body);
      sourcePosts.push(b);
      return [200, { label: b.label || null }];
    }]);
    await openCoinEditor();
    $("lbl-edit-input").value = "Pay #kyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    typeSource($("lbl-edit-source"), "acme.eu", $("coins-table"));
    check($("lbl-edit-input").value === "Pay #kyc" && !$("lbl-edit-source-error").hidden &&
          $("lbl-edit-source-error").textContent.includes("1 to 32"),
          "key by key: a refused character leaves no part of the name in the label");
    $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
    check(sourcePosts.length === 0 && !$("lbl-edit-source").hidden && document.activeElement === $("lbl-edit-source") &&
          !$("lbl-edit-source-error").hidden,
          "Save after a refused name doesn't post or close the editor over it");
    typeSource($("lbl-edit-source"), "b".repeat(33), $("coins-table"));
    check($("lbl-edit-input").value === "Pay #kyc" && !$("lbl-edit-source-error").hidden &&
          $("lbl-edit-source-error").textContent.includes("1 to 32"),
          "key by key: 33 characters are refused with no 32-character prefix left in the label");
    $("lbl-edit-input").value = "x".repeat(247) + " #kyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    typeSource($("lbl-edit-source"), "exchange-", $("coins-table"));
    check($("lbl-edit-input").value === "x".repeat(247) + " #kyc" && !$("lbl-edit-source-error").hidden &&
          $("lbl-edit-source-error").textContent.startsWith("No room for the tag"),
          "key by key: when the room runs out, the label keeps no part of the tag");
    $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
    check(sourcePosts.length === 0 && !$("lbl-edit-source-error").hidden,
          "Save after no room doesn't post; the message stays visible");
    $("lbl-edit-input").value = "Pay #kyc";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    typeSource($("lbl-edit-source"), "Exchange-A", $("coins-table"));
    eq($("lbl-edit-input").value, "Pay #kyc", "a valid name is applied on change or Save, not rewritten on each keystroke");
    $("coins-table").click(targetFor(saveButton("coins-table"))); await settle();
    eq([sourcePosts.length, sourcePosts[sourcePosts.length - 1].label], [1, "Pay #kyc:exchange-a"],
       "Save writes the typed source name to the label before posting");

    // A failed suggestions request: the field still works without suggestions, and the next
    // editor opening with KYC asks again (not on each keystroke or live update).
    const withKyc = JSON.parse(JSON.stringify(portfolio));
    withKyc.utxos.forEach(u => { u.label = { text: "Bitstamp #kyc", from: "coin" }; });
    BT = boot({ hash: "#coins", p: withKyc }); await settle();
    sourceFetches = [];
    routes.unshift(["/api/labels/sources", url => {
      sourceFetches.push(url);
      return sourceFetches.length === 1 ? [500, "database is locked"] : [200, { sources: ["fresh"] }];
    }]);
    await openCoinEditor();
    eq(sourceFetches.length, 1, "opening an editor with KYC asks /api/labels/sources once (a failure)");
    check(!$("lbl-edit-source-field").hidden && $("lbl-edit-source-error").textContent === "" && $("lbl-edit-source-list").innerHTML === "",
          "a failed suggestions request leaves the Source field working without suggestions");
    $("lbl-edit-input").value = "Bitstamp #kyc x";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    BT.renderAll(); await settle();
    eq(sourceFetches.length, 1, "a failed request is not retried on each keystroke or live update");
    $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "cancel")[0])); await settle();
    $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0])); await settle();
    eq(sourceFetches.length, 2, "reopening an editor with KYC asks /api/labels/sources again after a failure");
    check($("lbl-edit-source-list").innerHTML.includes('<option value="fresh"></option>'), "…and fills the suggestions");
    setSource("lbl-edit", "alpha", $("coins-table"));
    eq($("lbl-edit-input").value, "Bitstamp #kyc:alpha", "…and a name typed there still lands in the label");

    // Choosing KYC after a failure asks again too.
    BT = boot({ hash: "#coins" }); await settle();
    sourceFetches = [];
    routes.unshift(["/api/labels/sources", url => { sourceFetches.push(url); return [500, "database is locked"]; }]);
    await openCoinEditor();
    $("lbl-edit-input").value = "Bitstamp";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    $("lbl-edit-origin").value = "nokyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    eq(sourceFetches.length, 0, "non-KYC asks no suggestions");
    $("lbl-edit-origin").value = "kyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    await settle();
    eq(sourceFetches.length, 1, "choosing KYC asks once (a failure)");
    $("lbl-edit-input").value = "Bitstamp #kyc x";
    $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
    await settle();
    eq(sourceFetches.length, 1, "typing in the label after a failure doesn't retry");
    $("lbl-edit-origin").value = "nokyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    $("lbl-edit-origin").value = "kyc"; $("coins-table").dispatch("change", { target: $("lbl-edit-origin") });
    await settle();
    eq(sourceFetches.length, 2, "choosing KYC again after a failure asks again");

    // Receive's editor: the same Source field and route.
    BT = boot({ hash: "#overview" }); await settle();
    routes.unshift(["/api/labels/sources", [200, { sources: ["exchange-a"] }]]);
    const receivePosts = [];
    routes.unshift(["/api/labels", (url, opts) => {
      const b = JSON.parse(opts.body);
      receivePosts.push(b);
      return [200, { label: b.label || null }];
    }]);
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    $("recv-lbl-add").click(); await settle();
    eq([$("recv-lbl-origin").value, $("recv-lbl-source-field").hidden], ["", true], "Receive: Source is hidden with Unknown");
    $("recv-lbl-input").value = "Meetup #kyc";
    $("recv-lbl-input").dispatch("input");
    eq([$("recv-lbl-origin").value, $("recv-lbl-source-field").hidden, $("recv-lbl-source").value], ["kyc", false, ""],
       "Receive: KYC shows the Source field");
    await settle();
    check($("recv-lbl-source-list").innerHTML.includes('<option value="exchange-a"></option>'), "Receive: suggestions come from the same route");
    setSource("recv-lbl", "Exchange-B");
    eq([$("recv-lbl-input").value, $("recv-lbl-count").textContent], ["Meetup #kyc:exchange-b", "22 / 255"],
       "Receive: a name typed in Source lands in the label");
    setSource("recv-lbl", "bad!");
    check($("recv-lbl-input").value === "Meetup #kyc:exchange-b" && !$("recv-lbl-source-error").hidden,
          "Receive: a refused name shows a message by the field and isn't written");
    setSource("recv-lbl", "");
    eq($("recv-lbl-input").value, "Meetup #kyc", "Receive: clearing Source leaves plain #kyc");
    $("recv-lbl-input").value = "Meetup #kyc:a #kyc:b";
    $("recv-lbl-input").dispatch("input");
    eq([$("recv-lbl-source").value, $("recv-lbl-source").readOnly, $("recv-lbl-source-hint").textContent],
       ["a, b", true, "This label names more than one source — edit them in the label text."],
       "Receive: two names make the Source field read-only and point to the label text");
    $("recv-lbl-origin").value = "nokyc"; $("recv-lbl-origin").dispatch("change");
    eq([$("recv-lbl-input").value, $("recv-lbl-source-field").hidden], ["Meetup #nokyc", true],
       "Receive: choosing non-KYC removes the named KYC tags");
    $("recv-lbl-origin").value = "kyc"; $("recv-lbl-origin").dispatch("change");
    eq([$("recv-lbl-input").value, $("recv-lbl-source-field").hidden], ["Meetup #kyc", false], "Receive: choosing KYC shows Source");
    // Receive key by key: refusals stay out of the label and Save keeps the editor open.
    $("recv-lbl-input").value = "Pay #kyc";
    $("recv-lbl-input").dispatch("input");
    typeSource($("recv-lbl-source"), "acme.eu");
    check($("recv-lbl-input").value === "Pay #kyc" && !$("recv-lbl-source-error").hidden &&
          $("recv-lbl-source-error").textContent.includes("1 to 32"),
          "Receive key by key: a refused character leaves no part of the name in the label");
    $("recv-lbl-save").click(); await settle();
    check(receivePosts.length === 0 && !$("recv-lbl-edit").hidden && document.activeElement === $("recv-lbl-source") &&
          !$("recv-lbl-source-error").hidden,
          "Receive: Save after a refused name doesn't post or close the editor over it");
    typeSource($("recv-lbl-source"), "b".repeat(33));
    check($("recv-lbl-input").value === "Pay #kyc" && $("recv-lbl-source-error").textContent.includes("1 to 32"),
          "Receive key by key: 33 characters are refused with no prefix in the label");
    $("recv-lbl-input").value = "x".repeat(247) + " #kyc";
    $("recv-lbl-input").dispatch("input");
    typeSource($("recv-lbl-source"), "exchange-");
    check($("recv-lbl-input").value === "x".repeat(247) + " #kyc" && !$("recv-lbl-source-error").hidden &&
          $("recv-lbl-source-error").textContent.startsWith("No room for the tag"),
          "Receive key by key: no room leaves no part of the tag in the label");
    $("recv-lbl-save").click(); await settle();
    check(receivePosts.length === 0 && !$("recv-lbl-edit").hidden && !$("recv-lbl-source-error").hidden,
          "Receive: Save after no room doesn't post; the message stays visible");
    $("recv-lbl-input").value = "Pay #kyc";
    $("recv-lbl-input").dispatch("input");
    typeSource($("recv-lbl-source"), "Exchange-A");
    eq($("recv-lbl-input").value, "Pay #kyc", "Receive: a valid name is applied on change or Save, not on each keystroke");
    $("recv-lbl-save").click(); await settle();
    eq([receivePosts.length, receivePosts[receivePosts.length - 1].label], [1, "Pay #kyc:exchange-a"],
       "Receive: Save writes the typed source name to the label before posting");
    const receiveMarkup = readFile(`${root}/src/web/index.html`);
    check(receiveMarkup.includes('id="recv-lbl-source"') && receiveMarkup.includes('id="recv-lbl-source-list"'), "Receive's markup has the Source field");

    // Receive: saving without editing Source saves the label as written; a change on an untouched
    // field rewrites nothing; an edited draft still applies or is refused.
    const saveReceiveUntouched = async (stored, typed) => {
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9$/, [200, { ...fx("receive_seg"), label: stored }]]);
      const posts = [];
      routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); posts.push(b.label); return [200, { label: b.label || null }]; }]);
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-lbl-add").click(); await settle();
      if (typed !== undefined) { $("recv-lbl-input").value = typed; $("recv-lbl-input").dispatch("input"); }
      $("recv-lbl-save").click(); await settle();
      return posts;
    };
    eq(await saveReceiveUntouched("Kiosk #kyc:coin.base"), ["Kiosk #kyc:coin.base"],
       "Receive: an untouched invalid name is saved as written");
    eq(await saveReceiveUntouched("", "Kiosk #kyc:acme.eu"), ["Kiosk #kyc:acme.eu"],
       "Receive: an invalid name typed in the label is saved as written");
    eq(await saveReceiveUntouched("Two  spaces #KYC:Alpha"), ["Two  spaces #KYC:Alpha"],
       "Receive: stored spelling and case are saved as written");
    eq(await saveReceiveUntouched("a #kyc b #kyc:alpha"), ["a #kyc b #kyc:alpha"],
       "Receive: a plain tag beside a named one is saved as written");
    {
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9$/, [200, { ...fx("receive_seg"), label: "Two  spaces #KYC:Alpha" }]]);
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-lbl-add").click(); await settle();
      $("recv-lbl-source").dispatch("change");
      eq($("recv-lbl-input").value, "Two  spaces #KYC:Alpha",
         "Receive: change with an untouched Source field leaves the label as written");
    }
    {
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/labels/sources", [200, { sources: [] }]]);
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9$/, [200, { ...fx("receive_seg"), label: "Kiosk #kyc:coin.base" }]]);
      const posts = [];
      routes.unshift(["/api/labels", (url, opts) => { const b = JSON.parse(opts.body); posts.push(b.label); return [200, { label: b.label || null }]; }]);
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-lbl-add").click(); await settle();
      setSource("recv-lbl", "bad!");
      $("recv-lbl-save").click(); await settle();
      check(posts.length === 0 && !$("recv-lbl-edit").hidden && $("recv-lbl-input").value === "Kiosk #kyc:coin.base" &&
            !$("recv-lbl-source-error").hidden,
            "Receive: Save refuses an edited invalid name and leaves the label as written");
      setSource("recv-lbl", "alpha");
      $("recv-lbl-save").click(); await settle();
      eq([posts.length, posts.length === 1 ? posts[0] : null], [1, "Kiosk #kyc:alpha"],
         "Receive: Save applies an edited valid name to the unchanged invalid tag");
    }


    // D67 §3: each coin shows the KYC sources linked to it and why; Coins filters by a source.
    {
      BT = boot({ hash: "#coins" }); await settle();
      const srcFx = fx("privacy");
      eq(BT.S.privacy.sources, ["exchange-a", null], "the report's sources are listed once: named, then Source not named");
      const pvOptions = () => ($("coins-pv").innerHTML.match(/<option value="[^"]*">[^<]*<\/option>/g) || []);
      check(pvOptions().includes('<option value="source:exchange-a">Linked to exchange-a</option>') &&
            pvOptions().includes('<option value="source:*">Linked to Source not named</option>'),
            "the Privacy filter offers Linked to <source> for each source linked to a coin you hold");
      const srcCount = async v => {
        $("coins-pv").value = v; $("coins-pv").dispatch("change"); await settle();
        return ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length;
      };
      eq([await srcCount("source:exchange-a"), await srcCount("source:*"), await srcCount("kyc"), await srcCount("")],
         [2, 1, 3, portfolio.utxos.length],
         "filtering by a source keeps only its coins; Linked to KYC stays");
      // An opened coin shows Linked to: with the reason for each source; a path reads like the Privacy tab.
      const srcBtn = ref => tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-coin-open"] === ref)[0];
      const expRef = `${srcFx.coins[1].txid}:${srcFx.coins[1].vout}`;
      $("coins-table").click(targetFor(srcBtn(expRef))); await settle();
      let CD = $("coins-table").innerHTML;
      check(CD.includes("<dt>Linked to:</dt>") && CD.includes("<b>exchange-a</b> — spent together") &&
            unesc(CD.replace(/<[^>]*>/g, " ")).includes("with a coin it paid you") &&
            fetchLog.some(c => c.url === `/api/privacy/sources?coin=${encodeURIComponent(expRef)}`),
            "an opened coin shows Linked to: with the source, the shared link steps and how the source knows the nearest coin");
      // A direct source: paid you this coin. A wallet default: Source not named.
      const directRef = `${srcFx.coins[2].txid}:${srcFx.coins[2].vout}`;
      $("coins-table").click(targetFor(srcBtn(directRef))); await settle();
      CD = $("coins-table").innerHTML;
      check(CD.includes("<b>exchange-a</b> — paid you this coin") && !CD.includes("with a coin it paid you"),
            "a source that directly knows the coin says paid you this coin");
      const defaultRef = `${srcFx.coins[5].txid}:${srcFx.coins[5].vout}`;
      $("coins-table").click(targetFor(srcBtn(defaultRef))); await settle();
      CD = $("coins-table").innerHTML;
      check(CD.includes("<b>Source not named</b> — your wallet's default"),
            "a wallet's default is Source not named, with the reason");
      // Hide amounts hides labels, never a source or its reason.
      $("coins-table").click(targetFor(srcBtn(expRef))); await settle();
      BT.S.hide = true; BT.renderAll(); await settle();
      CD = $("coins-table").innerHTML;
      check(CD.includes("<dt>Linked to:</dt>") && CD.includes("<b>exchange-a</b>") &&
            CD.includes("with a coin it paid you") && !CD.includes('data-label-act="edit"'),
            "Hide amounts hides labels; every source and reason stays");
      BT = boot({ hash: "#coins" }); await settle();
      // Long lists: the source list and the path's steps fold with the shared helpers.
      const savedSources = BT.S.privacy.sources;
      const savedReasons = BT.S.coins.reasons;
      BT.S.privacy.sources = ["alpha", "beta", "gamma", "delta", null];
      const fiveTx = [1, 2, 3, 4, 5].map(n => ({ kind: "change", txid: n.toString(16).padStart(64, "0") }));
      const longRef = `${"ab".repeat(32)}:0`;
      const farRef = `${"cd".repeat(32)}:0`;
      BT.S.coins.reasons = {
        ref: longRef, error: "", gen: 0,
        data: { sources: BT.S.privacy.sources.map((s, i) => ({
          source: s, nearest: farRef, how: "paid_you", links: i === 0 ? fiveTx : [],
        })) },
      };
      const longHTML = BT.coinSourcesHTML({ txid: "ab".repeat(32), vout: 0 }, { sources: [0, 1, 2, 3, 4] });
      check(longHTML.includes(">Show 2 more sources</button>") && longHTML.includes(">Show all 5 transactions</button>") &&
            (longHTML.match(/<li id="csrc-[^"]*-\d" hidden>/g) || []).length === 2,
            "a long source list folds with Show 2 more sources; a long path reuses linkStepsHTML's Show all 5 transactions");
      // A source's transaction list is named by the source, not its place in the list.
      const alphaLi = longHTML.split("<li>").find(x => x.includes("<b>alpha</b>")) || "";
      const alphaClk = /data-clk="([^"]+)"/.exec(alphaLi)[1];
      BT.S.privacy.links.add(alphaClk);
      const shiftedReasons = JSON.parse(JSON.stringify(BT.S.coins.reasons));
      shiftedReasons.data.sources.unshift({ source: "aardvark", nearest: farRef, how: "paid_you", links: [] });
      BT.S.coins.reasons = shiftedReasons;
      const shiftedHTML = BT.coinSourcesHTML({ txid: "ab".repeat(32), vout: 0 }, { sources: [0, 1, 2, 3, 4] });
      const alphaLi2 = shiftedHTML.split("<li>").find(x => x.includes("<b>alpha</b>")) || "";
      check(alphaLi2.includes(`data-clk="${alphaClk}"`) && alphaLi2.includes('aria-expanded="true"'),
            "a source inserted above keeps the same source's transaction list open");
      BT.S.privacy.links.delete(alphaClk);
      BT.S.privacy.sources = savedSources;
      BT.S.coins.reasons = savedReasons;
      // The filter keeps its choice on a live update, and goes back to All when its source disappears.
      BT = boot({ hash: "#coins" }); await settle();
      $("coins-pv").value = "source:exchange-a"; $("coins-pv").dispatch("change"); await settle();
      eq([BT.S.coins.pvFilter, ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length], ["source:exchange-a", 2],
         "a source filter keeps its choice");
      const livePv = pvRep => {
        BT.S.stale.pv = true;
        G.location.hash = "#overview"; fire("hashchange");
        G.location.hash = "#coins"; fire("hashchange");
        return settle();
      };
      const px = fx("privacy");
      const sameSources = {
        ...px, sources: [{ source: "exchange-a" }, { source: null }],
        coins: px.coins.map(c => ({ ...c, sources: (c.sources || []).filter(i => i === 0) })),
      };
      routes.unshift(["/api/privacy", [200, sameSources]]);
      await livePv();
      eq([$("coins-pv").value, BT.S.coins.pvFilter], ["source:exchange-a", "source:exchange-a"],
         "the source filter keeps its choice on a live update");
      const sourceGone = {
        ...px, sources: [{ source: null }],
        coins: px.coins.map(c => ({ ...c, sources: (c.sources || []).some(i => i === 1) ? [0] : [] })),
      };
      routes.unshift(["/api/privacy", [200, sourceGone]]);
      await livePv();
      check(BT.S.coins.pvFilter === "" && $("coins-pv").value === "" &&
            (($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length === portfolio.utxos.length) &&
            $("coins-pv").innerHTML.includes('<option value="source:*">Linked to Source not named</option>') &&
            !$("coins-pv").innerHTML.includes("exchange-a"),
            "a choice whose source disappeared goes back to All and the options follow the new report");
      // Names are user text: the tag rule refuses HTML characters, labels stay escaped, and any
      // source text the page receives is escaped in the line and the <option> values.
      eq([BT.sourceName("<img src=x>"), BT.sourceNames("ok #kyc:<img src=x>"), BT.originOf("ok #kyc:<img src=x>")],
         [null, [], "kyc"], "a name with HTML characters is refused by the tag rule (the tag counts as plain KYC)");
      const pfHtml = JSON.parse(JSON.stringify(portfolio));
      pfHtml.utxos.forEach(u => { u.label = { text: "Kiosk <img src=x> #kyc:bad!", from: "coin" }; });
      BT = boot({ hash: "#coins", p: pfHtml }); await settle();
      const escapedLabel = $("coins-table").innerHTML;
      check(escapedLabel.includes("Kiosk &lt;img src=x&gt; #kyc:bad!") && !escapedLabel.includes("<img src=x>"),
            "a label with HTML characters stays escaped text");
      BT = boot({ hash: "#coins" }); await settle();
      const badName = "<img src=x onerror=alert(1)>";
      const badPv = {
        ...px, sources: [{ source: badName }, { source: null }],
        coins: px.coins.map((c, i) => ({ ...c, sources: i === 1 ? [0] : [] })),
      };
      routes.unshift(["/api/privacy", [200, badPv]]);
      routes.unshift([/^\/api\/privacy\/sources\?coin=/, [200, { sources: [
        { source: badName, nearest: expRef, how: "paid_you", links: [] },
      ] }]]);
      await livePv();
      const badOpts = $("coins-pv").innerHTML;
      check(badOpts.includes('value="source:&lt;img src=x onerror=alert(1)&gt;"') &&
            badOpts.includes("Linked to &lt;img src=x onerror=alert(1)&gt;") && !badOpts.includes("<img"),
            "a source name with HTML characters is escaped in the filter's option value and text");
      $("coins-table").click(targetFor(srcBtn(expRef))); await settle();
      CD = $("coins-table").innerHTML;
      check(CD.includes("<b>&lt;img src=x onerror=alert(1)&gt;</b> — paid you this coin") && !CD.includes("<img"),
            "a source name with HTML characters is escaped in the opened coin's Linked to line");
    }

    // ---- redraws in Coins/Privacy/Lightning: drafts, focus, open details, coin names ----
    {
      const drOpenCoinEditor = async (p = portfolio) => {
        BT = boot({ hash: "#coins", p }); await settle();
        $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0]));
        await settle();
        const edit = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
        $("coins-table").click(targetFor(edit)); await settle();
        return edit;
      };
      const drEdit = await drOpenCoinEditor();
      const drCoinRef = drEdit.dataset.ref;
      const drCoinsBtn = drEdit.attrs.id;
      check(!!drCoinsBtn && drCoinsBtn.includes(drCoinRef) && !drCoinsBtn.includes("lbl-btn-output"),
            "Coins' label button has its own id, apart from Activity's");
      $("lbl-edit-input").value = "Half coin";
      $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
      $("lbl-edit-input").selectionStart = 4; $("lbl-edit-input").selectionEnd = 4;
      $("lbl-edit-input").focus();
      // A block change redraws Coins (store change -> portfolio -> privacy -> draw).
      sources[0].emit("state", { ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 });
      await settle(); await settle();
      check($("lbl-edit-input").value === "Half coin" && document.activeElement === $("lbl-edit-input") &&
            $("lbl-edit-input").selectionStart === 4 && $("lbl-edit-input").selectionEnd === 4 && $("lbl-edit-input").isConnected,
            "a block keeps the half-typed coin label, its caret and focus");
      // A pending change redraws it too.
      sources[0].emit("state", { ...liveState, version: liveState.version + 2, pending_version: liveState.pending_version + 1,
        pending: [...liveState.pending, { wallet: "3r0wrtd9", sats: -1 }] });
      await settle(); await settle();
      check($("lbl-edit-input").value === "Half coin" && document.activeElement === $("lbl-edit-input") &&
            $("lbl-edit-input").selectionStart === 4 && $("lbl-edit-input").isConnected,
            "a pending change keeps the half-typed coin label, its caret and focus");
      // Cancel returns the focus to its opener.
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "cancel")[0]));
      await settle();
      check(document.activeElement === $(drCoinsBtn) && document.activeElement.isConnected,
            "Coins Cancel returns focus to the button that opened the editor");
      // Save too.
      await drOpenCoinEditor();
      routes.unshift(["/api/labels", (url, opts) => [200, { label: JSON.parse(opts.body).label || null }]]);
      $("lbl-edit-input").value = "Saved coin"; $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "save")[0]));
      await settle(); await settle();
      check(document.activeElement === $(drCoinsBtn) && document.activeElement.isConnected,
            "Coins Save returns focus to the button that opened the editor");
      // A coin that disappears while edited drops the editor, without moving the focus elsewhere.
      await drOpenCoinEditor();
      $("lbl-edit-input").value = "Gone soon"; $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
      const drGone = JSON.parse(JSON.stringify(portfolio));
      drGone.utxos = drGone.utxos.filter(u => `${u.txid}:${u.vout}` !== drCoinRef);
      routes.unshift(["/api/portfolio/stored", [200, drGone]]);
      sources[0].emit("state", { ...liveState, version: liveState.version + 3, store_version: liveState.store_version + 1 });
      await settle(); await settle();
      check(BT.S.edit === null && !$("lbl-edit-input").isConnected && document.activeElement === document.body,
            "a coin gone while edited drops its editor and leaves the focus nowhere else");
      // An editor left open in hidden Activity is cleared when Coins' editor opens, and a
      // block keeps the coin's own typed label.
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      const drATx = fx("detail_sent").txid;
      routes.unshift([`/api/transactions/${drATx}`, [200, fx("detail_sent")]]);
      const drARow = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === drATx)[0];
      $("tx-list").click(targetFor(drARow)); await settle();
      const drAEdit = tagsIn($(`txd-${drATx}`).innerHTML,
        (n, a) => n === "button" && a["data-label-act"] === "edit" && a["data-kind"] === "tx")[0];
      $("tx-list").click(targetFor(drAEdit)); await settle();
      $("lbl-edit-input").value = "ACTIVITY TEXT"; $("tx-list").dispatch("input", { target: $("lbl-edit-input") });
      G.location.hash = "#coins"; fire("hashchange"); await settle(); await settle();
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0]));
      await settle();
      const drCoinEdit = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
      $("coins-table").click(targetFor(drCoinEdit)); await settle();
      check(!$("tx-list").innerHTML.includes('id="lbl-edit-input"') && !$("tx-focus").innerHTML.includes('id="lbl-edit-input"'),
            "opening Coins' editor leaves only one label editor in the document");
      $("lbl-edit-input").value = "COIN TEXT"; $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
      $("lbl-edit-input").focus();
      sources[0].emit("state", { ...liveState, version: liveState.version + 7, store_version: liveState.store_version + 2 });
      await settle(); await settle();
      check($("lbl-edit-input").value === "COIN TEXT" && document.activeElement === $("lbl-edit-input"),
            "a block keeps the coin's own typed label, not the hidden Activity editor's");

      // Saving with a Coins search on goes through draw and keeps the focus on its opener.
      BT = boot({ hash: "#coins" }); await settle(); await settle(); await settle();
      const drSrchOpen = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0];
      const drSrchRef = drSrchOpen.dataset.coinOpen;
      routes.unshift([/^\/api\/labels\/coins\?q=/, [200, { matches: [drSrchRef] }]]);
      $("coins-table").click(targetFor(drSrchOpen));
      await settle();
      const drSrchEdit = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
      const drSrchId = drSrchEdit.attrs.id;
      $("coins-table").click(targetFor(drSrchEdit)); await settle();
      $("coins-q").value = "x"; $("coins-q").dispatch("input"); timers[timers.length - 1](); await settle();
      $("lbl-edit-input").value = "Found label"; $("coins-table").dispatch("input", { target: $("lbl-edit-input") });
      routes.unshift(["/api/labels", (url, opts) => [200, { label: JSON.parse(opts.body).label || null }]]);
      const drSrchSave = tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "save")[0];
      $("coins-table").click(targetFor(drSrchSave));
      for (let k = 0; k < 6; k++) await settle();
      check(document.activeElement === $(drSrchId) && document.activeElement.isConnected,
            "with a search on, Save in Coins leaves the focus on the opener");

      // Open details stay open across redraws in Coins, Privacy and Lightning, with the focus
      // on their summary.
      BT = boot({ hash: "#coins" }); await settle();
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0]));
      await settle();
      const drCDet = tagsIn($("coins-table").innerHTML, (n, a) => n === "details" && (a.class || "").includes("pv-why"))[0];
      check(!!drCDet && !!drCDet.attrs.id, "Coins' details have stable ids");
      const drCDetIds = tagsIn($("coins-table").innerHTML, n => n === "details").map(x => x.attrs.id);
      check(drCDetIds.every(Boolean) && new Set(drCDetIds).size === drCDetIds.length,
            "Coins' details all have distinct ids");
      if (drCDet && drCDet.attrs.id) {
        drCDet.open = true;
        $("coins-table").dispatch("toggle", { target: drCDet });
        const sumId = drCDet.attrs.id + "-sum";
        $(sumId).focus();
        $("unit-sats").click(); await settle();
        const again = tagsIn($("coins-table").innerHTML, (n, a) => n === "details" && a.id === drCDet.attrs.id)[0];
        check(!!again && "open" in again.attrs && document.activeElement === $(sumId) && document.activeElement.isConnected,
              "an opened Coins detail stays open across a redraw and keeps the focus on its summary");
        $("unit-btc").click(); await settle();
      }
      BT = boot({ hash: "#overview" }); await settle();
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      const drPDet = tagsIn($("privacy-body").innerHTML, (n, a) => n === "details" && (a.class || "").includes("pv-why"))[0];
      check(!!drPDet && !!drPDet.attrs.id, "Privacy's details have stable ids");
      const drPDetIds = tagsIn($("privacy-body").innerHTML, n => n === "details").map(x => x.attrs.id);
      check(drPDetIds.every(Boolean) && new Set(drPDetIds).size === drPDetIds.length,
            "Privacy's details all have distinct ids");
      if (drPDet && drPDet.attrs.id) {
        drPDet.open = true;
        $("privacy-body").dispatch("toggle", { target: drPDet });
        const sumId = drPDet.attrs.id + "-sum";
        $(sumId).focus();
        sources[0].emit("state", { ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 });
        await settle(); await settle();
        const again = tagsIn($("privacy-body").innerHTML, (n, a) => n === "details" && a.id === drPDet.attrs.id)[0];
        check(!!again && "open" in again.attrs && document.activeElement === $(sumId) && document.activeElement.isConnected,
              "an opened Privacy detail stays open across a redraw and keeps the focus on its summary");
      }
      BT = boot({ hash: "#overview", ln: fx("lightning") }); await settle();
      G.location.hash = "#lightning"; fire("hashchange"); await settle();
      const drLDet = tagsIn($("ln-body").innerHTML, (n, a) => n === "details")[0];
      check(!!drLDet && !!drLDet.attrs.id, "Lightning's details have stable ids");
      const drLDetIds = tagsIn($("ln-body").innerHTML, n => n === "details").map(x => x.attrs.id);
      check(drLDetIds.every(Boolean) && new Set(drLDetIds).size === drLDetIds.length,
            "Lightning's details all have distinct ids");
      if (drLDet && drLDet.attrs.id) {
        drLDet.open = true;
        $("ln-body").dispatch("toggle", { target: drLDet });
        const sumId = drLDet.attrs.id + "-sum";
        $(sumId).focus();
        sources[0].emit("lightning"); await settle();
        const again = tagsIn($("ln-body").innerHTML, (n, a) => n === "details" && a.id === drLDet.attrs.id)[0];
        check(!!again && "open" in again.attrs && document.activeElement === $(sumId) && document.activeElement.isConnected,
              "the opened Closed channels detail stays open across a redraw and keeps the focus on its summary");
      }
      // Each coin's Open button has its own accessible name: with its amount and outpoint;
      // without the amount when amounts are hidden.
      BT = boot({ hash: "#coins" }); await settle();
      const drNames = () => [...$("coins-table").innerHTML.matchAll(/<button[^>]*data-coin-open="([^"]*)"[^>]*>([\s\S]*?)<\/button>/g)]
        .map(m => [unesc(m[1]), unesc(m[2].replace(/<[^>]*>/g, ""))]);
      const drShown = drNames();
      const drByRef = new Map(portfolio.utxos.map(u => [`${u.txid}:${u.vout}`, u]));
      check(drShown.length === portfolio.utxos.length && new Set(drShown.map(x => x[1])).size === drShown.length,
            "each coin's Open button has its own name");
      check(drShown.every(([ref, name]) => name.includes(`${ref.slice(0, 8)}…:${ref.split(":")[1]}`) &&
              name.includes(asBtc(drByRef.get(ref).value))),
            "the name says the coin's amount and outpoint");
      $("hide-toggle").click(); await settle();
      const drHidden = drNames();
      check(drHidden.length === portfolio.utxos.length && new Set(drHidden.map(x => x[1])).size === drHidden.length &&
            drHidden.every(([, name]) => !name.includes("BTC") && !name.includes("sats") &&
              !portfolio.utxos.some(u => name.includes(asBtc(u.value)) || name.includes(asSats(u.value)))),
            "hide amounts keeps the coin names distinct and leaves the amount out");
      $("hide-toggle").click(); await settle();
      $("coins-table").click(targetFor(tagsIn($("coins-table").innerHTML, (n, a) => n === "button" && "data-coin-open" in a)[0]));
      await settle();
      const drOpenName = drNames()[0][1];
      check(drOpenName.startsWith("Close this coin, ") && drOpenName.slice("Close".length) === drShown[0][1].slice("Open".length),
            "an opened coin's button says Close this coin with the same name");
    }
