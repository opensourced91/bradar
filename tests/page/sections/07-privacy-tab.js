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
    check(adv0.includes("<b>Group A links non-KYC coins to a coin known to a KYC source and already spent.</b> An observer who knows a KYC coin is yours can tie the others to you as well."),
          "…its KYC + non-KYC sentence (its KYC coin spent) opens the never-mix advice");
    check(PT.indexOf('id="h-pv-sum"') < PT.indexOf('id="h-pv-adv"') && PT.indexOf('id="h-pv-adv"') < PT.indexOf('id="h-pv-groups"'),
          "order: Summary → What you can do → the evidence");
    // A mix no advice names keeps its line in the summary (said once, never lost).
    {
      const saved = BT.S.privacy.advice; BT.S.privacy.advice = [];
      const T = BT.privacyTabHTML();
      check(T.includes('<p class="alert-line"><span class="pv-badge pv-exposed">Exposed</span><span><b>Group A links non-KYC coins to a coin known to a KYC source and already spent.</b>') &&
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
    const moreBtn = () => tagsIn($("privacy-body").innerHTML, (n, a) => n === "button" && a["data-clk"] === "clk-B-0")[0];
    const fullList = () => ($("privacy-body").innerHTML.split('<ol class="clink-all" id="clk-B-0"')[1] || "").split("</ol>")[0];
    check(moreBtn().attrs["aria-expanded"] === "false" && moreBtn().attrs["aria-controls"] === "clk-B-0" &&
          cardOf("B").includes(">Show all 6 transactions</button>") && fullList().startsWith(" hidden>"),
          "a button opens the full list of 6 transactions (aria-expanded, aria-controls); the list starts hidden");
    check(PT.indexOf('id="gc-A"') < PT.indexOf('id="gc-B"'), "cards in the server's order (A, B)");
    $("privacy-body").click(targetFor(moreBtn())); await settle();
    const allTx = [...new Set(pvRep.groups[1].links[0].map(st => st.txid))];
    check(moreBtn().attrs["aria-expanded"] === "true" && fullList().startsWith(">") && $("privacy-body").innerHTML.includes('aria-controls="clk-B-0">Hide the transactions</button>') &&
          allTx.every(t => fullList().includes(`<a href="#activity?tx=${t}" class="txlink"`)) && (fullList().match(/<li>/g) || []).length === 6 &&
          document.activeElement === $("clk-B-0-btn"), "opened: every transaction a link, once each; focus stays on the button");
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
    check(unesc(advItems[0].replace(/<[^>]*>/g, "")).startsWith("1.ExposedNever spend group A with your unlinked non-KYC coin") &&
          advItems[0].includes('<p class="adv-title" id="adv-1" tabindex="-1">') && advItems[1].includes('id="adv-2"') &&
          advItems[0].includes('data-gref="A"') && unesc(advItems[1].replace(/<[^>]*>/g, "")).includes("Never spend your unlinked KYC coin with your unlinked non-KYC coin"),
          "never mix: group A with the loose non-KYC coin; the loose KYC coin with it");
    check(advItems.every(a => a.includes("<summary>Why? · What you can do</summary>") && a.includes("<b>What you can do:</b>")),
          "each piece of advice has its Why? · What you can do");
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
          PT.includes("This coin, marked non-KYC, is linked to 1 coin known to a KYC source") && PT.includes(`href="#activity?tx=${pvFx.coins[1].txid}">View transaction</a>`) &&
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
    check(!/class="[^"]*\b(error|bad|danger|btn-danger)\b/.test(PT), "no error or danger classes on the Privacy tab");
    const PV_TAB_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* ---- Privacy \(D41\)[\s\S]*?\/\* ---- Receive ---- \*\//) || [""])[0];
    check(PV_TAB_CSS.includes(".gcard") && !PV_TAB_CSS.includes("--bad") && !/#e2735f/i.test(PV_TAB_CSS), "no red in the Privacy tab's styles");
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
       { levels: "None of your 4 coins have a privacy note.", groups: "An observer couldn't link any two of your coins." }, "summary: nothing to note, nothing linked");
    eq(BT.summaryText({ total: 3, exposed: 0, caution: 1, note: 1, none: 1 }, 1, 0).levels,
       "None of your 3 coins is Exposed, but 1 needs caution. 1 has a note; the other 1 has none.", "summary: no Exposed, some caution");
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

