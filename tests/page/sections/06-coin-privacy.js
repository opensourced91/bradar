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
    check(notesText.includes("This coin, marked non-KYC, is linked to 1 coin you marked KYC — an observer who knows those are yours can tie this one to you too."),
          "the KYC link, worded for a non-KYC coin");
    const u1 = portfolio.utxos.find(u => refOfC(u) === exposedRef);
    check(CP.includes(`<dt>Address</dt><dd><code class="cd-addr">${u1.address}</code></dd>`) && CP.includes(`<dt>Path</dt><dd><code>${u1.chain}/${u1.index}</code>`) &&
          CP.includes("<dt>Origin</dt><dd><b>non-KYC</b>") && CP.includes("<dt>Received</dt>") && CP.includes(">Group A · linked with 1 other coin<") &&
          CP.includes("<summary>Why? · What you can do</summary>") && !CP.includes("pv-at"),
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
          trDetail.includes('<details class="pv-why key-why"><summary>Why?</summary>') && trDetail.includes("tweaked public key"),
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
      .includes("This coin is linked to 1 coin you marked KYC — an observer who knows those are yours could conclude this one is too."),
          "the KYC link, worded for a coin of unknown origin");
    check(BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { notes: [], linked: [], origin: "constructor" }).includes("No privacy notes for this coin.") &&
          BT.coinNotesHTML({ txid: "a", vout: 0, value: 1 }, { notes: [], linked: [], origin: "constructor" }).includes("Origin: <b>Unknown</b>"),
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
    // The Privacy filter.
    const pvCount = async v => { $("coins-pv").value = v; $("coins-pv").dispatch("change"); await settle();
      return ($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length; };
    eq([await pvCount("caution"), await pvCount("exposed"), await pvCount("kyc"), await pvCount("")], [4, 1, 3, portfolio.utxos.length],
       "Privacy filter: Caution or worse · Exposed · Linked to KYC · All");
    check(readFile(`${root}/src/web/index.html`).includes('<option value="caution">Caution or worse</option>'), "the filter's options");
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

