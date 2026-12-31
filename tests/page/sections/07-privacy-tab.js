    // ---- 15. the Privacy tab (D41): summary, group cards, advice — data from the server, words here ----
    const INDEX4 = readFile(`${root}/src/web/index.html`);
    check(INDEX4.indexOf('id="tab-coins"') < INDEX4.indexOf('id="tab-privacy"') && INDEX4.indexOf('id="tab-privacy"') < INDEX4.indexOf('id="tab-lightning"') &&
          INDEX4.includes('<a id="tab-privacy" href="#privacy">Privacy</a>'), "a Privacy tab between Coins and Lightning");
    const pvRep = fx("privacy");
    const sentTx = fx("detail_sent").txid;
    // A labelled coin (escaped, masked when hidden) on the portfolio.
    const pvPortfolio = { ...portfolio, utxos: portfolio.utxos.map((u, i) => i === 1 ? { ...u, label: { text: "Meetup <b>#nokyc</b>", from: "coin" } } : u) };
    BT = boot({ hash: "#overview", p: pvPortfolio }); await settle();
    check(!fetchLog.some(c => c.url === "/api/privacy"), "the privacy report isn't fetched outside Coins and Privacy");
    G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check(!$("view-privacy").hidden && $("view-coins").hidden && document.activeElement === $("h-privacy") &&
          $("tab-privacy").getAttribute("aria-current") === "page" && document.title === "Privacy · B-Radar",
          "#privacy shows the tab, focus on its h1, aria-current, the title");
    eq(fetchLog.filter(c => c.url === "/api/privacy").length, 1, "one request for the whole tab");
    let PT = $("privacy-body").innerHTML;
    let PTX = unesc(PT.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
    check(PTX.includes("1 of your 7 coins is Exposed and 3 need caution. The other 3 have none."), "summary: coins per level, in a sentence");
    check(PTX.includes("Your coins form 2 groups an observer could link. 3 coins aren't linked to any other."), "summary: groups and loose coins");
    check(PTX.includes("2 coins (0.00 020 500 BTC) have their public key visible on the blockchain.") && PT.includes('id="pv-key"'),
          "summary: how many coins have their public key visible, and their total");
    check(!PTX.includes("027 500") && !PTX.includes("27,500"),
          "the total counts visible keys only: revealed_by_next_spend is on Coins, not in it");
    {
      const saved = BT.S.privacy.coins;
      BT.S.privacy.coins = new Map([...saved].map(([ref, c]) => [ref, {
        ...c, key_visible: c.key_visible === "revealed_by_next_spend" ? "revealed_by_next_spend" : null,
      }]));
      const none = BT.privacyTabHTML();
      check(none.includes("1 of your 7 coins is Exposed") && !none.includes('id="pv-key"') &&
            !none.includes("public key visible on the blockchain"),
            "no coin with a visible key: the total sentence is absent");
      BT.S.privacy.coins = saved;
    }
    check(!PT.includes('class="alert-line"'), "the summary has no Exposed line for group A: the advice that names it says it");
    const adv0 = (PT.split('<li class="pv-item adv">')[1] || "");
    check(adv0.includes("<b>Group A links non-KYC coins to a coin known to exchange-a and already spent.</b> An observer who knows those coins are yours can tie the others to you as well."),
          "…its KYC + non-KYC sentence (its KYC coin spent) opens the never-mix advice, naming the source");
    check(PT.indexOf('id="h-pv-sum"') < PT.indexOf('id="h-pv-adv"') && PT.indexOf('id="h-pv-adv"') < PT.indexOf('id="h-pv-groups"'),
          "order: Summary → What you can do → the evidence");
    // D67 §4: Who knows what — after What you can do, one row per source plus the total.
    {
      const pvDay = u => new Date(u * 1000).toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });
      const whoHTML = () => (PT.split('<section aria-labelledby="h-pv-who">')[1] || "").split("</section>")[0];
      const whoRows = html => html.split('<li class="who-row').slice(1).map(r => r.split("</li>")[0]);
      const rowOf = (html, name) => whoRows(html).find(r => r.includes(`<span class="who-name">${name}</span>`)) || "";
      const rowText = r => unesc(r.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ").trim();
      check(PT.indexOf('id="h-pv-adv"') < PT.indexOf('id="h-pv-who"') && PT.indexOf('id="h-pv-who"') < PT.indexOf('id="h-pv-groups"'),
            "Who knows what sits after What you can do, before the evidence");
      const WH = whoHTML();
      check(WH.includes('<h2 id="h-pv-who">Who knows what</h2>') && PT.includes('aria-labelledby="h-pv-who"'),
            "the section has its heading");
      const names = whoRows(WH).map(r => (/<span class="who-name">([^<]*)<\/span>/.exec(r) || [])[1]);
      eq(names, ["All sources together", "exchange-a", "Source not named"],
         "rows: All sources together, then one per source (largest amount first), Source not named included");
      const all = rowOf(WH, "All sources together"), ex = rowOf(WH, "exchange-a"), un = rowOf(WH, "Source not named");
      check(all.includes("If all your sources shared their data.") && all.includes(">3 coins<") &&
            all.includes("0.00 028 500") && all.includes("37% of your balance") &&
            all.includes(`data-show-coins="kyc"`) && all.includes(`Tagged ${pvDay(1600072000)}`),
            "All sources together: the worst-case wording, the union counted once, amount, share, dates, Show coins");
      check(ex.includes(">2 coins<") && ex.includes("0.00 027 000") && ex.includes("35% of your balance") &&
            ex.includes(`data-show-coins="source:exchange-a"`) && ex.includes(`Tagged ${pvDay(1600072000)}`),
            "one source row: coins, amount, share, dates, Show coins filtered to the source");
      check(un.includes(">1 coin<") && un.includes("0.00 001 500") && un.includes("2% of your balance") &&
            un.includes(`data-show-coins="source:*"`) && !un.includes("Tagged "),
            "Source not named: a wallet default gives no date; its Show coins filter is source:*");
      check(!WH.includes("pv-who-shared"), "no shared-coin line when no coin has two sources");
      check(rowText(all).includes("3 coins") && rowText(ex).includes("2 coins") && rowText(un).includes("1 coin"),
            "counts say coins");
      check(!/\sstyle="/.test(WH), "no style attribute in Who knows what (CSP)");
    }
    // A mix no advice names keeps its line in the summary (said once, never lost).
    {
      const saved = BT.S.privacy.advice; BT.S.privacy.advice = [];
      const T = BT.privacyTabHTML();
      check(T.includes('<p class="alert-line"><span class="pv-badge pv-exposed">Exposed</span><span><b>Group A links non-KYC coins to a coin known to exchange-a and already spent.</b> An observer who knows those coins are yours can tie the others to you as well.</span></p>') &&
            (T.match(/class="alert-line"/g) || []).length === 1, "…with no advice naming it, the summary keeps the Exposed line — only that one");
      BT.S.privacy.advice = saved;
    }
    check(PT.includes("Your balance by level") && PT.includes('Exposed <b>26%</b>') && PT.includes('Caution <b>66%</b>') &&
          PT.includes('No notes <b>7%</b>') && /<svg class="lvbar"[^>]*role="img" aria-label="Balance by privacy level: Exposed 26%, Caution 66%, Note 0%, No notes 7%"/.test(PT) &&
          /<rect x="0.00" width="25.66" height="8" class="lv lv-exposed"\/>/.test(PT), "the bar weighs your balance by level (SVG geometry, a text alternative)");
    check(!/\sstyle="/.test(PT), "no style attribute anywhere on the tab (CSP)");
    check(PT.includes('<h2 id="h-pv-groups">Evidence — coins an observer could link</h2>') && PT.includes("Letters follow the oldest coin of each group.") &&
          PT.includes("A coin's dot is its origin: K (KYC), N (non-KYC), ? (unknown)."),
          "the groups' heading, and what the letters follow");
    const cardOf = letter => (PT.split(`<h3 id="gc-${letter}"`)[1] || "").split("</section>")[0];
    check(cardOf("A").includes("2 coins linked") && cardOf("A").includes('<span class="mixtag">KYC + non-KYC</span>') &&
          !cardOf("B").includes("mixtag"), "group cards: Group A, Group B; the KYC + non-KYC tag only where both meet");
    check(cardOf("A").includes(`<span class="clink-k">linked:</span> spent together <span class="clink-tx">(<a href="#activity?tx=${sentTx}" class="txlink" title="${sentTx}">2c39…523e</a>)</span>, then change of a payment <span class="clink-tx">(<a href="#activity?tx=${pvRep.groups[0].links[0][1].txid}"`) &&
          !cardOf("A").includes("clink-more"), "the line between two coins says why, each tx a link to its Activity detail; nothing to open");
    check(!cardOf("A").includes("gspent") && !cardOf("B").includes("gspent"), "group A's spent KYC coin is said in the advice, not again on the card");
    const looseOf = () => (PT.split('<h3 id="gc-none">Not linked</h3>')[1] || "").split("</section>")[0];
    check(cardOf("A").includes('<p class="why-link">Advice: <button type="button" class="gref" data-adv-go="1">') && !cardOf("A").includes('data-adv-go="2"') &&
          !cardOf("B").includes("why-link") && looseOf().includes('data-adv-go="1"') && looseOf().includes('data-adv-go="2"'),
          "each card ends with Advice: ↑ k — the items about it (none for a group no advice is about)");
    check(!PT.includes("close in time") && !PT.includes("gclose"), "no close-in-time lines on the cards");
    eq(BT.spentOriginText({ kyc: true, non_kyc: false, kyc_spent_only: true }), "Linked to a coin known to a KYC source and already spent.",
       "a KYC group not mixed still says its spent KYC coin on its card");
    // Group B: a long way (a sweep, four coinjoins — one step twice — then spent together with its change).
    const longLine = unesc(cardOf("B").split('<span class="clink-k">linked:</span>')[1].split("<button")[0].replace(/<[^>]*>/g, "")).trim();
    eq(longLine, "spent into one coin (1111…1111), then coinjoin change through 4 coinjoins, then spent together with its change (6666…6666)",
       "a long way, made short: runs of one kind, steps in one tx merged, a step twice dropped");
    const idSafeT = s => String(s).replace(/[^A-Za-z0-9_-]/g, c => `.${c.codePointAt(0).toString(16)}.`);
    const clkId = `clk-${idSafeT(`${pvRep.groups[1].coins[0]}|${pvRep.groups[1].coins[1]}`)}`;
    const moreBtn = () => tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-clk"] === clkId)[0];
    const fullList = () => ($("privacy-body").innerHTML.split(`<ol class="clink-all" id="${clkId}"`)[1] || "").split("</ol>")[0];
    check(moreBtn().attrs["aria-expanded"] === "false" && moreBtn().attrs["aria-controls"] === clkId &&
          cardOf("B").includes(">Show all 6 transactions</button>") && fullList().startsWith(" hidden>"),
          "a button opens the full list of 6 transactions (aria-expanded, aria-controls); the list starts hidden");
    check(PT.indexOf('id="gc-A"') < PT.indexOf('id="gc-B"'), "cards in the server's order (A, B)");
    $("privacy-body").click(targetFor(moreBtn())); await settle();
    const allTx = [...new Set(pvRep.groups[1].links[0].map(st => st.txid))];
    check(moreBtn().attrs["aria-expanded"] === "true" && fullList().startsWith(">") && $("privacy-body").innerHTML.includes(`aria-controls="${clkId}">Hide the transactions</button>`) &&
          allTx.every(t => fullList().includes(`<a href="#activity?tx=${t}" class="txlink"`)) && (fullList().match(/<li>/g) || []).length === 6 &&
          document.activeElement === $(`${clkId}-btn`), "opened: every transaction a link, once each; focus stays on the button");
    check(fullList().includes("spent together with its change in tx <a") && fullList().includes("coinjoin change of tx <a"), "…each with its own words");
    $("privacy-body").click(targetFor(moreBtn())); await settle();
    check(moreBtn().attrs["aria-expanded"] === "false" && fullList().startsWith(" hidden>"), "…and closes again");
    PT = $("privacy-body").innerHTML;
    const loose = (PT.split('<h3 id="gc-none">Not linked</h3>')[1] || "").split("</section>")[0];
    eq((loose.match(/data-pvc="/g) || []).length, 3, "the Not linked card holds the three loose coins");
    check(loose.includes("None of these is linked to another coin you hold."), "…and says what that means");
    check(PT.includes('class="o-kyc"/><text x="13" y="13" class="mark mark-kyc">K</text>') && !PT.includes("ring-") && !PT.includes('class="legend"') &&
          PT.includes('class="mark mark-non_kyc">N</text>') && PT.includes('class="mark mark-unknown">?</text>'),
          "origin dots carry a letter (K / N / ?), never colour alone");
    check(PT.includes("Meetup &lt;b&gt;#nokyc&lt;/b&gt;") && !PT.includes("<b>#nokyc"), "a coin's label, escaped");
    check(PT.includes(`<code>${portfolio.utxos[0].address.slice(0, 10)}…${portfolio.utxos[0].address.slice(-6)}</code>`) && PT.includes("non-KYC · <code>"),
          "each row: origin word and short address");
    check(/<span class="cval"><span class="amt">0.00 020 000<\/span><svg class="vbar"[^>]*><rect width="100" height="3" rx="1.5" class="vbg"\/><rect width="80.0"/.test(PT),
          "amount with a thin value bar (relative to the largest coin)");
    // Advice: ordered by level, a badge, the collapsible.
    const advItems = PT.split('<li class="pv-item adv">').slice(1);
    eq(advItems.length, 2, "what you can do: the server's two items");
    check(unesc(advItems[0].replace(/<[^>]*>/g, "")).startsWith("1.ExposedNever spend group A (known to exchange-a) with your unlinked non-KYC coin") &&
          advItems[0].includes('<p class="adv-title" id="adv-1" tabindex="-1">') && advItems[1].includes('id="adv-2"') &&
          advItems[0].includes('data-gref="A"') && unesc(advItems[1].replace(/<[^>]*>/g, "")).includes("Never spend your unlinked KYC coin with your unlinked non-KYC coin"),
          "never mix: group A with the loose non-KYC coin; the loose KYC coin with it");
    check(advItems.every(a => /<details class="pv-why" id="detail-adv-[^"]+"><summary id="detail-adv-[^"]+-sum">Why\? · What you can do<\/summary>/.test(a) && a.includes("<b>What you can do:</b>")),
          "each piece of advice has its Why? · What you can do");
    {
      // A detail's key is what the item is about, not its place: adding or removing an item
      // above an opened one keeps it opened, and opens nothing else.
      const advSaved = BT.S.privacy.advice;
      const advItemOf = (html, needle) => html.split('<li class="pv-item adv">').slice(1).find(x => x.includes(needle)) || "";
      const secondNeedle = "Never spend your unlinked KYC coin";
      const detInfo = (html, id) => {
        const m = new RegExp(`<details class="pv-why" id="${id}"([^>]*)>`).exec(html);
        return m ? m[1] : null;
      };
      const advSecondItem = advItemOf(PT, secondNeedle);
      const advSecondWhy = /<details class="pv-why" id="(detail-[^"]+)"/.exec(advSecondItem)[1];
      BT.S.fold.add(advSecondWhy);
      BT.S.privacy.advice = [{ kind: "freeze_dust", coins: [], level: "note" }, ...advSaved];
      const advShifted = BT.privacyTabHTML();
      const shiftedItem = advItemOf(advShifted, secondNeedle);
      const advFirstNew = /<details class="pv-why" id="(detail-[^"]+)"/.exec(advShifted)[1];
      check(advFirstNew !== advSecondWhy && shiftedItem.includes(`id="${advSecondWhy}"`) &&
            !/\bopen\b/.test(detInfo(advShifted, advFirstNew) || "") &&
            /\bopen\b/.test(detInfo(shiftedItem, advSecondWhy) || ""),
            "a new advice item above leaves the opened one opened and the new one closed");
      BT.S.privacy.advice = advSaved;
      check(/\bopen\b/.test(detInfo(advItemOf(BT.privacyTabHTML(), secondNeedle), advSecondWhy) || ""),
            "removing the item above keeps the opened advice item opened");
      BT.S.fold.delete(advSecondWhy);
      // A group is named by its oldest coin, not its letter: when A is spent and B becomes A,
      // the opened Why? stays with the same group.
      const gSaved = BT.S.privacy.groups, aSaved = advSaved;
      const gOrig = JSON.parse(JSON.stringify(gSaved));
      const itemOfAdv = (html, needle) => html.split('<li class="pv-item adv">').slice(1).find(x => x.includes(needle)) || "";
      BT.S.privacy.advice = [{ kind: "keep_apart", group: 0, level: "caution" }, { kind: "keep_apart", group: 1, level: "caution" }];
      const gHtml = BT.privacyTabHTML();
      const bItem = itemOfAdv(gHtml, 'data-gref="B"');
      const bWhy = /<details class="pv-why" id="(detail-[^"]+)"/.exec(bItem)[1];
      const cardOfHtml = (html, letter) => (html.split(`<h3 id="gc-${letter}"`)[1] || "").split("</section>")[0];
      const bClk = /data-clk="([^"]+)"/.exec(cardOfHtml(gHtml, "B"))[1];
      BT.S.fold.add(bWhy);
      const gMoved = JSON.parse(JSON.stringify(gOrig.slice(1)));
      gMoved[0].letter = "A";
      BT.S.privacy.groups = gMoved;
      BT.S.privacy.advice = [{ kind: "keep_apart", group: 0, level: "caution" }];
      const movedHtml = BT.privacyTabHTML();
      const movedItem = itemOfAdv(movedHtml, 'data-gref="A"');
      check(movedItem.includes(`id="${bWhy}"`) && /\bopen\b/.test(detInfo(movedItem, bWhy) || "") &&
            cardOfHtml(movedHtml, "A").includes(`data-clk="${bClk}"`),
            "when group A is spent and group B becomes A, its opened Why? and its link fold stay with it");
      BT.S.fold.delete(bWhy);
      // A new non-KYC coin joins never_mix's side without changing its key.
      BT.S.privacy.groups = gOrig;
      const nm0 = { kind: "never_mix", kyc: [0], non_kyc: [3], sources: ["exchange-a"], level: "exposed" };
      BT.S.privacy.advice = [nm0];
      const nmHtml = BT.privacyTabHTML();
      const nmItem = itemOfAdv(nmHtml, 'data-gref="A"');
      const nmWhy = /<details class="pv-why" id="(detail-[^"]+)"/.exec(nmItem)[1];
      BT.S.fold.add(nmWhy);
      const gMore = JSON.parse(JSON.stringify(gOrig));
      gMore[4] = { ...gMore[4], non_kyc: true };
      BT.S.privacy.groups = gMore;
      BT.S.privacy.advice = [{ ...nm0, non_kyc: [3, 4] }];
      const nmMore = BT.privacyTabHTML();
      const nmMoreItem = itemOfAdv(nmMore, 'data-gref="A"');
      check(nmMoreItem.includes(`id="${nmWhy}"`) &&
            /\bopen\b/.test(detInfo(nmMoreItem, nmWhy) || ""),
            "a coin joining the non-KYC side leaves the opened never-mix Why? open");
      // The fold inside an advice item also follows its identity, not its number.
      const longSources = { ...nm0, sources: ["a", "b", "c", "d", "e"] };
      BT.S.privacy.groups = gOrig;
      BT.S.privacy.advice = [longSources];
      const foldOld = /data-fold="([^"]+)"/.exec(itemOfAdv(BT.privacyTabHTML(), 'data-gref="A"'))[1];
      BT.S.privacy.advice = [{ kind: "freeze_dust", coins: [], level: "note" }, longSources];
      const foldNew = /data-fold="([^"]+)"/.exec(itemOfAdv(BT.privacyTabHTML(), 'data-gref="A"'))[1];
      check(foldOld === foldNew, "an advice item's fold id does not change when an item is added above it");
      BT.S.fold.delete(nmWhy);
      BT.S.privacy.groups = gSaved;
      BT.S.privacy.advice = aSaved;
      // Two same-address items in one group keep their own Why? when the first goes away.
      {
        const gSa = JSON.parse(JSON.stringify(gOrig));
        gSa[0] = { ...gSa[0], coins: [...gOrig[0].coins, ...gOrig[1].coins] };
        BT.S.privacy.groups = gSa;
        const saX = { kind: "same_address", group: 0, coins: gOrig[0].coins, level: "note" };
        const saY = { kind: "same_address", group: 0, coins: gOrig[1].coins, level: "note" };
        BT.S.privacy.advice = [saX, saY];
        const saHtml = BT.privacyTabHTML();
        const xItem = itemOfAdv(saHtml, `data-coin-go="${saX.coins[0]}"`);
        const yItem = itemOfAdv(saHtml, `data-coin-go="${saY.coins[0]}"`);
        const xWhy = /<details class="pv-why" id="(detail-[^"]+)"/.exec(xItem)[1];
        const yWhy = /<details class="pv-why" id="(detail-[^"]+)"/.exec(yItem)[1];
        BT.S.fold.add(xWhy);
        BT.S.privacy.advice = [saY];
        const saAfter = BT.privacyTabHTML();
        const yAfter = itemOfAdv(saAfter, `data-coin-go="${saY.coins[0]}"`);
        check(xWhy !== yWhy && yAfter.includes(`id="${yWhy}"`) && !/\bopen\b/.test(detInfo(saAfter, yWhy) || ""),
              "two same-address items in one group keep their own Why? when the first goes away");
        BT.S.fold.delete(xWhy);
        BT.S.privacy.groups = gSaved;
        BT.S.privacy.advice = aSaved;
      }
      // A link list is named by its two coins, not its place in the group.
      {
        const c0 = gOrig[1].coins[0], c1 = gOrig[1].coins[1], cNew = gOrig[0].coins[0];
        const longSteps = gOrig[1].links[0];
        BT.S.privacy.groups = [{ ...gOrig[1], letter: "B", coins: [c0, c1], links: [longSteps] }];
        BT.S.privacy.advice = [];
        const clkBefore = /data-clk="([^"]+)"/.exec(BT.privacyTabHTML())[1];
        BT.S.privacy.links.add(clkBefore);
        BT.S.privacy.groups = [{ ...gOrig[1], letter: "B", coins: [c0, cNew, c1], links: [longSteps, longSteps] }];
        const cardClk = (BT.privacyTabHTML().split('<h3 id="gc-B"')[1] || "").split("</section>")[0];
        const clkAfter = /data-clk="([^"]+)"/.exec(cardClk)[1];
        check(clkBefore !== clkAfter && !BT.S.privacy.links.has(clkAfter) && !/aria-expanded="true"/.test(cardClk),
              "a coin joining a group between two coins does not open another link's transaction list");
        BT.S.privacy.links.delete(clkBefore);
        BT.S.privacy.groups = gSaved;
        BT.S.privacy.advice = aSaved;
      }
      // A source's group list is named by the source, not its place in the advice item.
      {
        const srcGs = ["A", "B", "C", "D", "E"].map(letter => ({ letter, coins: [] }));
        const bankAdvice = { kind: "keep_sources_apart", by_source: [{ source: "bank", groups: [0, 1, 2, 3, 4] }], level: "caution" };
        const bankFold = /data-fold="([^"]+)"/.exec(BT.adviceItemHTML(bankAdvice, srcGs, new Map(), 1))[1];
        BT.S.fold.add(bankFold);
        const bothItem = BT.adviceItemHTML({ ...bankAdvice, by_source: [{ source: "agora", groups: [0, 1, 2, 3, 4] }, { source: "bank", groups: [0, 1, 2, 3, 4] }] },
          srcGs, new Map(), 1);
        const bankRow = bothItem.split("<li>").find(x => x.includes("<b>bank</b>")) || "";
        const agoraRow = bothItem.split("<li>").find(x => x.includes("<b>agora</b>")) || "";
        check(bankRow.includes(`data-fold="${bankFold}"`) && bankRow.includes('aria-expanded="true"') &&
              agoraRow.includes('aria-expanded="false"'),
              "inserting a source above keeps the same source's group list open and the new one closed");
        BT.S.fold.delete(bankFold);
      }
      // The same identity rule applies to a finding's Why?.
      const fBase = fx("detail_sent");
      const fA = { kind: "merged_coins", count: 2, level: "caution", inputs: [0, 1], outputs: [] };
      const fB = { kind: "dust", value: 546, level: "caution", inputs: [], outputs: [1] };
      const fItemOf = (html, needle) => html.split('<li class="pv-item">').slice(1).find(x => x.includes(needle)) || "";
      const fOrig = BT.privacyHTML({ ...fBase, privacy: [fA, fB] });
      const fBItem = fItemOf(fOrig, "A tiny coin");
      const fId = /<details class="pv-why" id="(detail-[^"]+)"/.exec(fBItem)[1];
      BT.S.fold.add(fId);
      const fNew = BT.privacyHTML({ ...fBase, privacy: [{ kind: "address_reuse", times: 2, level: "caution", inputs: [], outputs: [0] }, fA, fB] });
      const fFirst = tagsIn(fNew, n => n === "details")[0].attrs.id;
      check(fFirst !== fId && fItemOf(fNew, "A tiny coin").includes(`id="${fId}"`) &&
            !("open" in tagsIn(fNew, n => n === "details")[0].attrs) && /\bopen\b/.test(detInfo(fNew, fId) || ""),
            "a new finding above leaves the opened one opened and the new one closed");
      BT.S.fold.delete(fId);
    }
    check(advItems[0].includes('<button type="button" class="chip" data-coin-go="'), "a loose coin shows as a chip, a button to its row (the groups have their letters)");
    {
      const goRef = /data-coin-go="([^"]+)"/.exec(advItems[0])[1];
      $("privacy-body").click(targetFor(tagsIn(PT, (n, a) => n === "button" && a["data-coin-go"] === goRef)[0])); await settle();
      check(document.activeElement === $(`pvb-${goRef.replace(":", "-")}`), "the chip moves focus to the coin's row");
      $("privacy-body").click(targetFor(tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-adv-go"] === "2")[0])); await settle();
      check(document.activeElement === $("adv-2"), "\"↑ 2\" on a card moves focus to item 2");
    }
    $("privacy-body").click(targetFor(tagsIn(PT, (n, a) => n === "button" && a["data-gref"] === "A")[0])); await settle();
    check(document.activeElement === $("gc-A"), "\"group A\" moves focus to its card");
    // A coin's notes, from its row.
    const rowRef = refOfC(pvFx.coins[1]);
    const rowBtn2 = () => tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-pvc"] === rowRef)[0];
    check(rowBtn2().attrs["aria-expanded"] === "false" && rowBtn2().attrs["aria-controls"] === `pvc-${rowRef.replace(":", "-")}`,
          "a coin's row is a button controlling its notes");
    $("privacy-body").click(targetFor(rowBtn2())); await settle();
    PT = $("privacy-body").innerHTML;
    check(rowBtn2().attrs["aria-expanded"] === "true" && PT.includes(`id="pvc-${rowRef.replace(":", "-")}"`) &&
          PT.includes("This coin, marked non-KYC, is linked to 1 coin known to a KYC source") && PT.includes(`id="pvn-view-${pvFx.coins[1].txid}-${pvFx.coins[1].vout}" href="#activity?tx=${pvFx.coins[1].txid}">View transaction</a>`) &&
          !PT.includes("data-pv-group"), "clicking it opens the coin's notes (the Coins renderer), with a link to its tx");
    $("privacy-body").click(targetFor(rowBtn2())); await settle();
    check(!$("privacy-body").innerHTML.includes(`id="pvc-`), "…and closes them again");
    // Hide amounts: amounts, bars and labels masked; addresses and origins stay; the bar counts coins.
    $("hide-toggle").click(); await settle();
    PT = $("privacy-body").innerHTML;
    check(AMOUNTS.every(v => !PT.includes(asBtc(v)) && !PT.includes(asSats(v))), "hidden: no amount on the tab");
    check(!PT.includes('class="vbar"') && !PT.includes("Meetup") && PT.includes('<span class="sr">label hidden</span>') &&
          PT.includes(`<code>${portfolio.utxos[0].address.slice(0, 10)}…`) && PT.includes('class="mark mark-kyc">K</text>'),
          "hidden: no value bars, labels masked; each coin keeps its address and origin dot");
    check(PT.includes("Your coins by level <span class=\"muted\">(counted, not weighed — amounts are hidden)</span>") &&
          PT.includes("Exposed <b>1 coin</b>") && PT.includes("Caution <b>3 coins</b>") && PT.includes('aria-label="Coins by privacy level: Exposed 1 coin, Caution 3 coins, Note 0 coins, No notes 3 coins"') &&
          !/\d+%/.test(PT.split('class="lvwrap"')[1].split("</div>")[0] + PT.split('class="lvkeys"')[1].split("</ul>")[0]),
          "hidden: the bar counts coins, and says so — no share of the balance");
    check(PT.includes('id="pv-key"') && PT.includes("2 coins (") && PT.includes("have their public key visible on the blockchain.") &&
          PT.includes('class="amt masked"') && !PT.includes("020 500") && !PT.includes("20,500"),
          "hidden: the visible-key total stays, its amount masked");
    {
      const WHH = (PT.split('<section aria-labelledby="h-pv-who">')[1] || "").split("</section>")[0];
      check(WHH.includes("who-row") && !WHH.includes("who-amt") && !WHH.includes("who-share") &&
            !WHH.includes("% of your balance") && !WHH.includes("0.00 027 000") && !WHH.includes("0.00 028 500") &&
            WHH.includes("Tagged ") && WHH.includes("Show coins"),
            "hidden: Who knows what drops amounts and shares, keeps counts, dates and Show coins");
    }
    $("hide-toggle").click(); await settle();
    $("unit-sats").click(); await settle();
    check(unesc($("privacy-body").innerHTML.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ")
      .includes("2 coins (20,500 sats) have their public key visible on the blockchain."),
      "the visible-key total follows the sats unit");
    $("unit-btc").click(); await settle();
    // The portfolio reloads (a live change): the report follows while the tab is shown.
    const beforeReload = fetchLog.filter(c => c.url === "/api/privacy").length;
    sources[0].emit("state", { ...liveState, rev: 99, height: 141, stored_txs: 99 }); await settle();
    BT.S.stale.pv = true; G.location.hash = "#coins"; fire("hashchange"); await settle();
    check(fetchLog.filter(c => c.url === "/api/privacy").length > beforeReload, "Coins and Privacy share one report, fetched again when stale");
    check($("coins-table").innerHTML.length > 0 && BT.coinDetailHTML(portfolio.utxos[0], pvFx.coins[0]).includes("Not linked with your other coins"),
          "Coins: a loose coin is not linked");
    // Every advice kind, worded; unknown kinds and levels are dropped.
    const R2 = { coins: pvRep.coins, groups: pvRep.groups, advice: [
      { kind: "keep_apart", group: 0, level: "caution" },
      { kind: "freeze_dust", coins: [pvRep.groups[1].coins[0]], level: "caution" },
      { kind: "change_with_mixed", change: [pvRep.groups[4].coins[0]], mixed: [pvRep.groups[3].coins[0]], level: "caution" },
      { kind: "mixed_together", coins: [pvRep.groups[3].coins[0], pvRep.groups[4].coins[0]], level: "caution" },
      { kind: "same_address", group: 1, coins: pvRep.groups[1].coins, level: "note" },
      { kind: "constructor", level: "note" }, { kind: "freeze_dust", coins: [], level: "toString" },
    ] };
    BT = boot({ hash: "#privacy" });
    routes.unshift(["/api/privacy", [200, R2]]);
    await settle(); BT.S.stale.pv = true; G.location.hash = "#coins"; fire("hashchange"); G.location.hash = "#privacy"; fire("hashchange"); await settle();
    PT = $("privacy-body").innerHTML;
    const advText = PT.split('<li class="pv-item adv">').slice(1).map(a => unesc(a.replace(/<[^>]*>/g, "")).replace(/\s+/g, " "));
    eq(advText.map(t => t.slice(2, 18)), ["CautionKeep grou", "CautionKeep the ", "CautionDon't spe", "CautionDon't mer", "NoteCoins at the"],
       "every advice kind, in the server's order; unknown kinds and levels dropped");
    check(advText[0].includes("Keep group A apart from your other coins") && advText[0].includes("It holds a coin known to a KYC source, or is linked to one."), "keep apart: group A, why it matters");
    check(advText[1].includes("Keep the dust frozen") && advText[1].includes("A tiny coin arrived from someone else — possibly a dusting attack."), "freeze the dust: the coin");
    check(advText[2].includes("Don't spend coinjoin change with mixed coins") && advText[3].includes("Don't merge mixed coins together"), "coinjoin change; mixed coins");
    check(advText[4].includes("Coins at the same address are already linked — spending them together costs no extra privacy") &&
          advText[4].includes("These coins of group B sit at one address"), "same address: a note");
    // D67 §5: the advice names its source when there is one; keep_sources_apart lists the
    // groups by source; long lists of names and sources fold; hostile names are escaped.
    eq(BT.mixSentence({ letter: "A", kyc: true, non_kyc: true, kyc_spent_only: true }, "Group A"),
       "Group A links non-KYC coins to a coin known to a KYC source and already spent.", "mix sentence without a name reads as before");
    eq(BT.mixSentence({ letter: "A", kyc: true, non_kyc: true, kyc_spent_only: true }, "Group A", ["exchange-a"], "m1"),
       "Group A links non-KYC coins to a coin known to exchange-a and already spent.", "mix sentence names the source");
    eq(BT.spentOriginText({ kyc: true, non_kyc: false, kyc_spent_only: true }, [], "s1"), "Linked to a coin known to a KYC source and already spent.");
    eq(BT.spentOriginText({ kyc: true, non_kyc: false, kyc_spent_only: true }, ["exchange-a"], "s2"), "Linked to a coin known to exchange-a and already spent.");
    eq([BT.sourceListHTML(["a", "b"], "t1"), BT.sourceListHTML(["<x>"], "t2"), BT.sourceListHTML([], "t3")],
       ["a and b", "&lt;x&gt;", ""], "source lists: short inline, escaped, empty silent");
    check(BT.sourceListHTML(["a", "b", "c", "d", "e"], "t4").includes(">Show 2 more sources</button>"), "source lists: a long list folds");
    const d67G1 = { letter: "A", coins: ["a:0"], links: [], kyc: true, non_kyc: false };
    const d67G2 = { letter: "B", coins: ["b:0"], links: [], kyc: true, non_kyc: false };
    const d67G3 = { letter: null, coins: ["c:0"], links: [], kyc: true, non_kyc: false };
    const d67Gs = [d67G1, d67G2, d67G3];
    const d67Ks = BT.adviceItemHTML({ kind: "keep_sources_apart", by_source: [
      { source: "exchange-a", groups: [0, 2] },
      { source: "exchange-b", groups: [1] },
      { source: "<img src=x>", groups: [2] },
    ], level: "caution" }, d67Gs, new Map(), 1);
    const d67KsText = unesc(d67Ks.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
    check(d67Ks.includes("Keep each source's coins apart") && d67Ks.includes('<span class="pv-badge pv-caution">Caution</span>') &&
          d67KsText.includes("exchange-a is linked to group A and 1 unlinked coin.") && d67KsText.includes("exchange-b is linked to group B."),
          "keep each source's coins apart: one item, groups listed by source, unlinked coins grouped");
    check(d67Ks.includes('data-gref="A"') && d67Ks.includes('data-gref="B"') && !d67Ks.includes("<img src=x>") && d67Ks.includes("&lt;img src=x&gt;"),
          "keep sources apart: group buttons and escaped source names");
    const d67KsMany = BT.adviceItemHTML({ kind: "keep_sources_apart", by_source: ["a", "b", "c", "d", "e"].map(s => ({ source: s, groups: [0] })), level: "caution" }, [d67G1], new Map(), 1);
    check(d67KsMany.includes(">Show 2 more sources</button>") && d67KsMany.includes('aria-expanded="false"') && /<li id="adv-keep_sources_apart-sources-\d" hidden>/.test(d67KsMany),
          "keep sources apart: a long list of sources folds");
    const d67KsIdx = BT.adviceIndex([{ kind: "keep_sources_apart", by_source: [{ source: "a", groups: [0, 1] }, { source: "b", groups: [2] }], level: "caution" }], d67Gs, new Map());
    eq([...d67KsIdx.byGroup.entries()].sort((a, b) => a[0] - b[0]), [[0, [1]], [1, [1]], [2, [1]]],
       "advice index: every group listed by source points back to the item");
    const d67SavedSources = BT.S.privacy.sources;
    const d67Coin = (ref, origin, srcIdx) => ({ ref, c: { origin, level: null, sources: srcIdx }, u: { address: `bc1q${ref.replace(/[^a-z0-9]/g, "")}`, value: 1000, label: null } });
    const d67NmGs = [{ letter: "A", coins: ["a:0"], links: [], kyc: true, non_kyc: true, kyc_spent_only: true }, { letter: null, coins: ["c:0"], links: [], kyc: false, non_kyc: true }];
    BT.S.privacy.sources = ["exchange-a", null];
    const d67NamedAll = new Map([["a:0", d67Coin("a:0", "kyc", [0])], ["c:0", d67Coin("c:0", "non_kyc", [])]]);
    const d67NmNamed = unesc(BT.adviceItemHTML({ kind: "never_mix", kyc: [0], non_kyc: [1], sources: ["exchange-a"], level: "exposed" }, d67NmGs, d67NamedAll, 1).replace(/<[^>]*>/g, ""));
    check(d67NmNamed.includes("Never spend group A (known to exchange-a) with") && d67NmNamed.includes("Group A links non-KYC coins to a coin known to exchange-a and already spent."),
          "never mix names the source in title and text");
    const d67OldAll = new Map([["a:0", d67Coin("a:0", "kyc", [1])], ["c:0", d67Coin("c:0", "non_kyc", [])]]);
    const d67NmOld = unesc(BT.adviceItemHTML({ kind: "never_mix", kyc: [0], non_kyc: [1], level: "exposed" }, d67NmGs, d67OldAll, 1).replace(/<[^>]*>/g, ""));
    check(d67NmOld.includes("Never spend group A with") && !d67NmOld.includes("known to exchange") &&
          d67NmOld.includes("Group A links non-KYC coins to a coin known to a KYC source and already spent."), "never mix without a name reads as before");
    BT.S.privacy.sources = ["<b>x</b>"];
    const d67HostileAll = new Map([["a:0", d67Coin("a:0", "kyc", [0])], ["c:0", d67Coin("c:0", "non_kyc", [])]]);
    const d67NmHostile = BT.adviceItemHTML({ kind: "never_mix", kyc: [0], non_kyc: [1], sources: ["<b>x</b>"], level: "exposed" }, d67NmGs, d67HostileAll, 1);
    check(!d67NmHostile.includes("<b>x</b>") && d67NmHostile.includes("&lt;b&gt;x&lt;/b&gt;"), "a hostile source name in advice is escaped");
    // Two loose mixed coins of different sources: each sentence names only its own source; the
    // item title keeps the union.
    BT.S.privacy.sources = ["alpha", "beta"];
    const d67LooseAll = new Map([
      ["a:0", d67Coin("a:0", "kyc", [0])],
      ["b:0", d67Coin("b:0", "kyc", [1])],
      ["c:0", d67Coin("c:0", "non_kyc", [])],
    ]);
    const d67LooseGs = [
      { letter: null, coins: ["a:0"], links: [], kyc: true, non_kyc: true, kyc_spent_only: false, non_kyc_spent_only: false },
      { letter: null, coins: ["b:0"], links: [], kyc: true, non_kyc: true, kyc_spent_only: false, non_kyc_spent_only: false },
      { letter: null, coins: ["c:0"], links: [], kyc: false, non_kyc: true, kyc_spent_only: false, non_kyc_spent_only: false },
    ];
    const d67LooseText = unesc(BT.adviceItemHTML({ kind: "never_mix", kyc: [0, 1], non_kyc: [2], sources: ["alpha", "beta"], level: "exposed" }, d67LooseGs, d67LooseAll, 1).replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
    check(d67LooseText.includes("The coin at bc1qa0 is linked to coins known to alpha and to coins marked non-KYC.") &&
          d67LooseText.includes("The coin at bc1qb0 is linked to coins known to beta and to coins marked non-KYC.") &&
          d67LooseText.includes("Never spend your 2 unlinked KYC coins (known to alpha and beta) with"),
          "never mix: each loose mixed coin's sentence names only its own source; the title keeps the union");
    BT.S.privacy.sources = d67SavedSources;
    const d67KaGs = [{ letter: "C", coins: [], links: [], kyc: true, non_kyc: false }];
    const d67KaNamed = unesc(BT.adviceItemHTML({ kind: "keep_apart", group: 0, sources: ["beta"], level: "caution" }, d67KaGs, new Map(), 1).replace(/<[^>]*>/g, ""));
    check(d67KaNamed.includes("It holds a coin known to beta, or is linked to one."), "keep apart names the source when known");
    const d67KaOld = unesc(BT.adviceItemHTML({ kind: "keep_apart", group: 0, level: "caution" }, d67KaGs, new Map(), 1).replace(/<[^>]*>/g, ""));
    check(d67KaOld.includes("It holds a coin known to a KYC source, or is linked to one."), "keep apart without a name reads as before");
    check(!/class="[^"]*\b(error|bad|danger|btn-danger)\b/.test(PT), "no error or danger classes on the Privacy tab");
    const PV_TAB_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* ---- Privacy \(D41\)[\s\S]*?\/\* ---- Receive ---- \*\//) || [""])[0];
    check(PV_TAB_CSS.includes(".gcard") && !PV_TAB_CSS.includes("--bad") && !/#e2735f/i.test(PV_TAB_CSS), "no red in the Privacy tab's styles");
    check(PV_TAB_CSS.includes(".who-row") && /\.who-fig\s*\{[^}]*text-align:\s*right/.test(PV_TAB_CSS) &&
          readFile(`${root}/src/web/app.css`).includes(".who-row { grid-template-columns: minmax(0, 1fr) auto; }"),
          "Who knows what: amounts right-aligned, a phone-width layout");
    check(/--origin-kyc:\s+#[0-9a-f]{6}/.test(readFile(`${root}/src/web/app.css`)) && /--gain:\s+#[0-9a-f]{6}/.test(readFile(`${root}/src/web/app.css`)),
          "colour tokens for the origins and for what is gained");
    // Empty states.
    BT = boot({ hash: "#privacy", p: { ...portfolio, utxos: [] } });
    routes.unshift(["/api/privacy", [200, { coins: [], groups: [], advice: [] }]]);
    await settle(); BT.S.stale.pv = true; G.location.hash = "#coins"; fire("hashchange"); G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check($("privacy-body").innerHTML.includes("You hold no coins yet."), "no coins: says so");
    BT = boot({ hash: "#privacy" });
    routes.unshift(["/api/privacy", [200, { ...pvRep, advice: [] }]]);
    await settle(); BT.S.stale.pv = true; G.location.hash = "#coins"; fire("hashchange"); G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check($("privacy-body").innerHTML.includes("Nothing to advise right now."), "nothing to advise: says so");
    BT = boot({ hash: "#overview" });
    routes.unshift(["/api/privacy", [500, "database is locked"]]);
    await settle(); G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check($("privacy-error").textContent === "Couldn't work out your coins' privacy: database is locked" && $("privacy-body").innerHTML === "",
          "a failed report: the error, nothing made up");
    // Pure wording.
    eq(BT.summaryText({ total: 4, exposed: 0, caution: 0, note: 0, none: 4 }, 0, 4),
       { levels: "None of your 4 coins have a privacy note.", groups: "This app found no link on the blockchain between any two of your coins." }, "summary: nothing to note, nothing linked");
    eq(BT.summaryText({ total: 4, exposed: 0, caution: 0, note: 0, none: 4 }, 0, 4, true),
       { levels: "None of your 4 coins have a privacy note.", groups: "This app found no link on the blockchain between any two of your coins. Some were spent close in time, though: see below." },
       "summary: nothing linked, with coins spent close in time");
    eq(BT.summaryText({ total: 3, exposed: 0, caution: 1, note: 1, none: 1 }, 1, 0).levels,
       "None of your 3 coins is Exposed, but 1 needs caution. 1 has a note; the other 1 has none.", "summary: no Exposed, some caution");
    // No named group, but two coins spent close in time: the summary says what the app found
    // and points to the close-in-time advice below.
    {
      const loose = pvRep.groups.filter(g => !g.letter).slice(-2);
      const refs = loose.flatMap(g => g.coins);
      const closePair = { kind: "close_in_time", pairs: [[0, 1]], kyc: false, level: "note" };
      const closeRep = {
        ...pvRep,
        coins: pvRep.coins.filter(c => refs.includes(`${c.txid}:${c.vout}`)),
        groups: loose.map((g, i) => ({ ...g, close_in_time: [{ group: 1 - i, txid: "ab".repeat(32), other_txid: "cd".repeat(32), blocks: 2, times: 1, level: "note" }] })),
        advice: [closePair],
        wallets: [],
      };
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/privacy", [200, closeRep]]);
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      const closeText = unesc($("privacy-body").innerHTML.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
      check(closeText.includes("This app found no link on the blockchain between any two of your coins. Some were spent close in time, though: see below.") &&
            !closeText.includes("An observer couldn't link any two of your coins."),
            "summary with no link but a close-in-time pair: what the app found, and points below");
    }
    check(BT.levelBarHTML([{ c: { level: "exposed" }, u: { value: 1 } }, { c: { level: null }, u: { value: 100000 } }]).includes("Exposed <b>&lt;1%</b>"),
          "a share that rounds to 0 but isn't nothing reads <1%");
    eq(BT.linkStepsHTML([{ kind: "same_address" }]), "same address", "link: same address");
    eq(BT.linkStepsHTML([{ kind: "change", txid: "<script>" }, { kind: "nope", txid: sentTx }]), "linked through your history",
       "link: an unknown kind or a malformed txid is never printed");
    check(BT.linkStepsHTML([{ kind: "single_output", txid: sentTx }]).startsWith("spent into one coin <span class=\"clink-tx\">(<a href=\"#activity?tx=") &&
          BT.linkStepsHTML([{ kind: "toxic_change", txid: sentTx }]).startsWith("coinjoin change <span class=\"clink-tx\">(<a"), "link: single-output spend, toxic change");
    const tx = c => c.repeat(64);
    const txt = h => unesc(h.split("<button")[0].replace(/<[^>]*>/g, "")).trim();
    eq(txt(BT.linkStepsHTML([{ kind: "change", txid: tx("a") }, { kind: "spent_together", txid: tx("a") }])), "spent together with its change (aaaa…aaaa)",
       "two steps in one tx: one phrase, whatever their order");
    eq(txt(BT.linkStepsHTML([{ kind: "spent_together", txid: tx("a") }, { kind: "toxic_change", txid: tx("a") }])), "spent together with its coinjoin change (aaaa…aaaa)",
       "…coinjoin change spent with others");
    eq(txt(BT.linkStepsHTML([{ kind: "change", txid: tx("a") }, { kind: "change", txid: tx("b") }, { kind: "change", txid: tx("c") }])), "change of 3 payments",
       "a run of change: one phrase");
    eq(txt(BT.linkStepsHTML([{ kind: "change", txid: tx("a") }, { kind: "change", txid: tx("a") }])), "change of a payment (aaaa…aaaa)", "the same step twice: once");
    const four = [{ kind: "change", txid: tx("a") }, { kind: "spent_together", txid: tx("b") }, { kind: "single_output", txid: tx("c") },
      { kind: "toxic_change", txid: tx("d") }, { kind: "spent_together", txid: tx("e") }];
    eq(txt(BT.linkStepsHTML(four)), "change of a payment (aaaa…aaaa), then via 3 more transactions, then spent together (eeee…eeee)",
       "more than three phrases: the first, via N more transactions, the last");
    check(BT.linkStepsHTML(four).includes(">Show all 5 transactions</button>") && BT.linkStepsHTML(four, "x", true).includes('aria-expanded="true"'),
          "…and the full list behind a button");
    eq(BT.spentOriginText({ kyc: true, non_kyc: true, kyc_spent_only: false, non_kyc_spent_only: true }), "Linked to a coin marked non-KYC and already spent.",
       "spent non-KYC: said on a KYC + non-KYC card");
    eq(BT.spentOriginText({ kyc: false, non_kyc: true, kyc_spent_only: false, non_kyc_spent_only: true }), "", "…not on a card without KYC");
    eq(BT.spentOriginText({ kyc: true, non_kyc: false, kyc_spent_only: false, non_kyc_spent_only: false }), "", "KYC held: nothing to add");
    eq(BT.mixSentence({ letter: "C", kyc: true, non_kyc: true }, "Group C"), "Group C links coins known to a KYC source with coins marked non-KYC.",
       "the Exposed line when both sides are held");
    const tabText = [PT, INDEX4.replace(/<!--[\s\S]*?-->/g, "")].join("\n");
    check(!/epic|roadmap|coming soon|coming later|arrive with|\bphase\b|\bD\d+\b|score/i.test(tabText), "no roadmap words, decision numbers or score on the tab");

    // ---- D67 §4: Who knows what — totals, order, fold, Hide amounts, no tag, no coins left,
    // escaping, and Show coins opening Coins filtered to the source ----
    BT = boot({ hash: "#overview" }); await settle();
    {
      const wItem = (sources, value) => ({ c: { sources }, u: { value } });
      const wState = (entries, spent = []) => ({
        sources: entries.map(e => e.source),
        sourceInfo: entries.map(e => ({ source: e.source, first: e.first ?? null, last: e.last ?? null })),
        spentSources: spent.map(e => ({ source: e.source, first: e.first ?? null, last: e.last ?? null })),
      });
      const wRows = html => html.split("<li ").slice(1).map(r => r.split("</li>")[0]).filter(r => r.includes('class="who-row'));
      const wNames = html => wRows(html).map(r => (/<span class="who-name">([^<]*)<\/span>/.exec(r) || [])[1]);
      const wRow = (html, name) => wRows(html).find(r => r.includes(`<span class="who-name">${name}</span>`)) || "";
      const wText = r => unesc(r.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ").trim();
      const day = u => new Date(u * 1000).toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });
      // A coin linked to two sources counts once in All sources together; the shared line appears.
      const sharedList = [wItem([0, 1], 10_000), wItem([0], 5_000), wItem([1], 2_000), wItem([], 3_000)];
      let W = BT.whoKnowsHTML(sharedList, wState([{ source: "alpha" }, { source: "beta" }]));
      check(W.includes('id="pv-who-shared">A coin can be linked to more than one source.</p>'),
            "a coin with two sources: the one line about shared coins appears");
      eq(wNames(W), ["All sources together", "alpha", "beta"], "All sources together, then the rows largest amount first");
      const allS = wRow(W, "All sources together"), alphaS = wRow(W, "alpha"), betaS = wRow(W, "beta");
      check(wText(allS).includes("3 coins") && wText(allS).includes("0.00 017 000") && wText(allS).includes("85% of your balance"),
            "the total counts the shared coin once: 3 coins, 17,000 sats, 85% of the 20,000 balance");
      check(wText(alphaS).includes("2 coins") && wText(alphaS).includes("0.00 015 000") && wText(alphaS).includes("75% of your balance") &&
            wText(betaS).includes("2 coins") && wText(betaS).includes("0.00 012 000") && wText(betaS).includes("60% of your balance"),
            "each source row: its coins, amount and share; the rows add up past the total");
      // Order: largest amount first, then by name.
      W = BT.whoKnowsHTML(
        [wItem([0], 10_000), wItem([1], 20_000), wItem([2], 10_000)],
        wState([{ source: "beta" }, { source: "gamma" }, { source: "alpha" }]));
      eq(wNames(W), ["All sources together", "gamma", "alpha", "beta"], "order: largest amount first, then by name");
      // A source with no coins left keeps its row, last by name, with its dates and no Show coins.
      const spentOnly = wState(
        [{ source: "live", first: 1600000000, last: 1600100000 }],
        [{ source: "old-b", first: 1500000000, last: 1500200000 },
         { source: null, first: 1400000000, last: 1400300000 },
         { source: "old-a", first: 1450000000, last: 1450100000 }]);
      W = BT.whoKnowsHTML([wItem([0], 1000)], spentOnly);
      eq(wNames(W), ["All sources together", "live", "old-a", "old-b", "Source not named"],
         "sources with no coins left come last, by name (Source not named last)");
      for (const n of ["old-a", "old-b", "Source not named"]) {
        const r = wRow(W, n);
        check(r.includes("no coins left") && r.includes("Tagged ") && !r.includes("data-show-coins") && !r.includes("who-amt"),
              `${n}: no coins left, its dates, no amount and no Show coins`);
      }
      check(wRow(W, "old-a").includes(`Tagged ${day(1450000000)} – ${day(1450100000)}`) &&
            wRow(W, "live").includes(`Tagged ${day(1600000000)} – ${day(1600100000)}`) &&
            wRow(W, "Source not named").includes(`Tagged ${day(1400000000)} – ${day(1400300000)}`),
            "the first and last dates of a tagged withdrawal or deposit");
      check(wRow(W, "live").includes('data-show-coins="source:live"') &&
            wRow(W, "All sources together").includes('data-show-coins="kyc"'),
            "Show coins on the total (Linked to KYC) and on a source with coins");
      // Only Source not named.
      W = BT.whoKnowsHTML([wItem([0], 5000)], wState([{ source: null }]));
      check(wNames(W).join("|") === "All sources together|Source not named" &&
            wRow(W, "Source not named").includes('data-show-coins="source:*"') &&
            wText(wRow(W, "Source not named")).includes("0.00 005 000"),
            "only Source not named: the row says so and filters to source:*");
      // With Hide amounts on: no amounts or shares; sorted by name; dates stay.
      const savedHide = BT.S.hide;
      BT.S.hide = true;
      W = BT.whoKnowsHTML(
        [wItem([0], 1000), wItem([1], 50_000)],
        wState([{ source: "alpha", first: 1600000000, last: 1600000000 }, { source: "zeta", first: 1600001000, last: 1600001000 }]));
      check(!W.includes("who-amt") && !W.includes("who-share") && !W.includes("of your balance") &&
            !W.includes("0.00 050 000") && !W.includes("50,000") && !W.includes("98%"),
            "hidden: no amounts or shares in Who knows what");
      eq(wNames(W), ["All sources together", "alpha", "zeta"], "hidden: rows sorted by name, not by the largest amount");
      check(W.includes(`Tagged ${day(1600000000)}`) && W.includes(`Tagged ${day(1600001000)}`) && W.includes("Show coins"),
            "hidden: counts, dates and Show coins stay");
      BT.S.hide = savedHide;
      // Many sources fold with the shared helper; hidden, the largest (alphabetically last) is not shown.
      const foldList = Array.from({ length: 8 }, (_, i) => wItem([i], (i + 1) * 10_000));
      const foldSrc = "abcdefgh".split("").map((source, i) => ({ source, first: 1600000000 + i, last: 1600000000 + i }));
      W = BT.whoKnowsHTML(foldList, wState(foldSrc));
      const hiddenRows = html => wRows(html).filter(r => r.includes(" hidden"));
      check(W.includes('id="who-more-btn"') && W.includes(">Show 4 more sources</button>"),
            "many sources: the rest folded with the shared Show N more sources");
      eq(wNames(W).slice(0, 3), ["All sources together", "h", "g"], "many sources: largest first");
      check(!wRow(W, "h").includes(" hidden"), "the largest source shows");
      check(wRow(W, "a").includes(" hidden"), "the smallest source is hidden");
      eq(hiddenRows(W).length, 4, "four smaller sources are hidden");
      BT.S.hide = true;
      const WHidden = BT.whoKnowsHTML(foldList, wState(foldSrc));
      BT.S.hide = savedHide;
      check(wNames(WHidden).slice(0, 3).join("|") === "All sources together|a|b",
            "hidden fold: rows sorted by name before folding");
      check(!wRow(WHidden, "a").includes(" hidden") && wRow(WHidden, "h").includes(" hidden") &&
            wRow(WHidden, "e").includes(" hidden") && hiddenRows(WHidden).length === 4,
            "hidden fold: the largest source is hidden, not revealed");
      // No KYC origin at all: one sentence on how to tag.
      const emptyW = BT.whoKnowsHTML([], { sources: [], sourceInfo: [], spentSources: [] });
      const emptyTxt = unesc(emptyW.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ").trim();
      const sentence = "Tag a coin's label or a payment you made to a source with #kyc or #kyc:name to see who can link your coins.";
      check(emptyW.includes('<h2 id="h-pv-who">Who knows what</h2>') && emptyW.includes('id="pv-who-empty"') &&
            emptyTxt.endsWith(sentence) && emptyTxt.split(".").length === 2 && !emptyW.includes("who-list"),
            "no KYC origin: one sentence on how to tag a coin or a deposit");
      // Names are user text: escaped in the row, the button's accessible name and its data value.
      const bad = "<img src=x onerror=alert(1)>";
      const escW = BT.whoKnowsHTML([wItem([0], 1000)], wState([{ source: bad }]));
      check(escW.includes("&lt;img src=x onerror=alert(1)&gt;") && !escW.includes("<img") &&
            escW.includes('data-show-coins="source:&lt;img src=x onerror=alert(1)&gt;"'),
            "a source name with HTML characters is escaped in the row and the button");
      // A zero or unknown balance: no division by zero.
      const zeroW = BT.whoKnowsHTML([wItem([0], null), wItem([], 0)], wState([{ source: "x" }]));
      check(!zeroW.includes("NaN") && wText(wRow(zeroW, "x")).includes("0% of your balance") &&
            wRow(zeroW, "x").includes("1 coin"),
            "a zero or unknown balance gives 0%, never a division by zero; the coin is still counted");
      // "Show coins": the source filter, the other Coins filters cleared, focus on the Coins heading.
      BT = boot({ hash: "#coins" }); await settle();
      const wc = BT.S.coins;
      $("coins-wallet").value = portfolio.wallets[0].id; $("coins-wallet").dispatch("change"); await settle();
      $("coins-pv").value = "exposed"; $("coins-pv").dispatch("change"); await settle();
      $("coins-q").value = "rent";
      wc.q = "rent"; wc.matches = new Set();
      wc.group = { ref: `${portfolio.utxos[0].txid}:${portfolio.utxos[0].vout}`, refs: new Set([`${portfolio.utxos[0].txid}:${portfolio.utxos[0].vout}`]) };
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      const showBtn = value => tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-show-coins"] === value)[0];
      $("privacy-body").click(targetFor(showBtn("source:exchange-a")));
      fire("hashchange"); await settle();
      const coinsHtml = $("coins-table").innerHTML;
      check(G.location.hash === "#coins" && document.activeElement === $("h-coins"),
            "Show coins opens Coins and moves the focus to its heading");
      check(wc.pvFilter === "source:exchange-a" && $("coins-pv").value === "source:exchange-a" &&
            wc.wallet === "" && $("coins-wallet").value === "" && wc.q === "" && $("coins-q").value === "" &&
            wc.matches === null && wc.group === null && $("coins-group").hidden,
            "Show coins sets the source filter and clears wallet, search, matches and group filters");
      check((coinsHtml.match(/<tr data-coin="/g) || []).length === 2 &&
            coinsHtml.includes(`data-coin="${pvFx.coins[1].txid}:${pvFx.coins[1].vout}"`) &&
            coinsHtml.includes(`data-coin="${pvFx.coins[2].txid}:${pvFx.coins[2].vout}"`),
            "…showing only the coins linked to exchange-a");
      // Source not named and All sources together use their filters too.
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      $("privacy-body").click(targetFor(tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-show-coins"] === "source:*")[0]));
      fire("hashchange"); await settle();
      check(wc.pvFilter === "source:*" && $("coins-pv").value === "source:*" &&
            (($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length === 1) &&
            $("coins-table").innerHTML.includes(`data-coin="${pvFx.coins[5].txid}:${pvFx.coins[5].vout}"`),
            "Show coins on Source not named filters to source:* (one coin)");
      G.location.hash = "#privacy"; fire("hashchange"); await settle();
      $("privacy-body").click(targetFor(tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-show-coins"] === "kyc")[0]));
      fire("hashchange"); await settle();
      check(wc.pvFilter === "kyc" && $("coins-pv").value === "kyc" &&
            (($("coins-table").innerHTML.match(/<tr data-coin="/g) || []).length === 3),
            "Show coins on All sources together uses Linked to KYC (three coins)");
    }

