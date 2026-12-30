    // ---- 16. a coin's history: opened from Coins or Privacy, a staircase newest first ----
    const HX = fx("coin_history");
    const HREF = `${HX.coin.txid}:0`;
    eq(BT.parseHash(`#coins/history/${HREF}`), { tab: "coins", tx: null, wallet: null, history: true, coin: HREF, source: null }, "#coins/history/<txid>:<vout> parses");
    check([`#privacy/history/xyz`, `#coins/history/${HREF}1x`, `#coins/history/${HX.coin.txid}:01`, `#coins/history/${HX.coin.txid}:4294967296`,
           `#coins/history/${HX.coin.txid.toUpperCase()}:0`].every(h => BT.parseHash(h).history && BT.parseHash(h).coin === null),
          "a malformed reference in the hash is refused (hex, leading zero, beyond u32)");
    eq(BT.coinRef(`${HX.coin.txid}:4294967295`), `${HX.coin.txid}:4294967295`, "the largest output index is fine");
    const pvC = pvFx.coins.find(c => `${c.txid}:${c.vout}` === HREF);
    check(BT.coinDetailHTML(portfolio.utxos[1], pvC).includes(`id="cd-hist-${HREF.replace(":", "-")}" href="#coins/history/${HREF}">Show history</a>`) &&
          BT.coinNotesHTML(portfolio.utxos[1], pvC).includes(`id="pvn-hist-${HREF.replace(":", "-")}" href="#privacy/history/${HREF}">Show history</a>`),
          "Show history: in an opened coin on Coins and in a Privacy card's row");
    BT = boot({ hash: "#coins" });
    routes.unshift([/^\/api\/privacy\/history\?coin=/, url => decodeURIComponent(url.split("coin=")[1]) === HREF ? [200, HX] : [404, "not a coin of yours in your history"]]);
    await settle();
    G.location.hash = `#coins/history/${HREF}`; fire("hashchange"); await settle();
    check(!$("view-history").hidden && $("view-coins").hidden && $("tab-coins").getAttribute("aria-current") === "page" &&
          document.title === "History of a coin · B-Radar" && document.activeElement === $("h-history"),
          "the history view: Coins stays the current tab, focus on its h1, its title");
    eq(fetchLog.filter(c => c.url.startsWith("/api/privacy/history")).map(c => c.url), [`/api/privacy/history?coin=${encodeURIComponent(HREF)}`],
       "one request, the reference encoded");
    eq([$("history-back").getAttribute("href"), $("history-back").textContent], ["#coins", "← Coins"], "a back link to Coins");
    let HB = $("history-body").innerHTML;
    const HT = () => unesc($("history-body").innerHTML.replace(/<[^>]*>/g, " ")).replace(/\s+/g, " ");
    const at = s => HB.indexOf(s);
    // A tree (D58): the coin's own line, then step 1 forks into its two coins — the larger (Rent,
    // then Kraken) on the left, the meetup coin on the right.
    check(at('id="st-h-coin"') < at('id="st-h-0"') && at('id="st-h-0"') < at('id="st-h-1"') && at('id="st-h-1"') < at('class="fork"') &&
          at('class="fork"') < at('id="st-h-3"') && at('id="st-h-3"') < at('id="st-h-4"') && at('id="st-h-4"') < at('id="st-h-2"'),
          "newest first: the coin, steps 0 and 1, then the fork — Rent and Kraken in the first column, the meetup in the second");
    eq((HB.match(/<div class="branch[^"]*">/g) || []).length, 2, "two columns: one per coin of yours spent together");
    check(HB.includes('<li class="t-gain"><span class="rail" aria-hidden="true"></span><article class="st-card" id="st-c-0"') &&
          HB.includes('<li class="t-loss forks">') && HB.includes('<li class="t-this">'),
          "the dots: teal gained (the coinjoin), amber lost (the fork, which continues into the bar), orange this coin");
    check(HB.includes(`<span class="br-tag">Coin 1 of 2 · <b><span class="amt">${asBtc(15000)}</span></b> · the largest</span>`) &&
          HB.includes(`<span class="br-tag">Coin 2 of 2 · <b><span class="amt">${asBtc(9000)}</span></b></span>`),
          "each branch's first card: which coin of how many, its amount, the largest");
    check(HB.includes('<div class="tree-scroll" id="tree-scroll"><div class="tree" id="hist-tree">'), "the tree inside the sideways-scrolling steps area");
    check(HB.includes('data-zoom="out" aria-label="Zoom out"') && HB.includes('<span class="mono z-val" id="z-val" aria-live="polite">100%</span>') &&
          HB.includes('data-zoom="in" aria-label="Zoom in" disabled') && HB.includes('data-zoom="fit">Fit the whole tree</button>'),
          "the zoom bar: −, 100 %, + (disabled at 100 %), Fit the whole tree — all buttons");
    check(!/\sstyle="/.test(HB), "no style attribute (CSP)");
    check(HT().includes("This coin went through 5 transactions you know of in 2 branches. It lost privacy twice and gained it back once, in a coinjoin."), "the summary sentence");
    check(HT().includes("Newest at the top · 2 branches, the largest coin on the left.") && HT().includes("lost privacy") && HT().includes("gained privacy"), "the read order and the legend");
    check(HT().includes("Coinjoin Whirlpool · mixed · 5 equal outputs") && HT().includes("Spent together 2 of your coins") &&
          HT().includes("Payment with change") && (HT().match(/ Received /g) || []).length >= 2, "kinds: coinjoin with its detail, spent together, payment with change, received");
    check(HB.includes('class="pv-badge pv-exposed">Exposed</span><span class="pv-text">1 coin you marked KYC and 1 coin you marked non-KYC are spent together') &&
          HB.includes('class="pv-badge pv-caution">Caution</span><span class="pv-text">An observer could tell which output is your change'), "Added: amber badges with the findings' sentences");
    check(HB.includes('<span class="st-lvl"><span class="pv-badge pv-exposed">Exposed</span></span>') && !HB.includes("st-lvl\"><span class=\"pv-badge pv-caution\">Caution</span></span><span class=\"st-date\">Nov"),
          "each step's level chip: the worst level it added (shown in the overview)");
    check(HB.includes('<span class="gain-pill"><span aria-hidden="true">✓ </span>Gained</span><span>Mixed — linked to nothing before. Everything below stays behind the mix.</span>'),
          "the coinjoin's teal Gained line");
    check(HB.includes(`You also hold this coinjoin's change: it isn't mixed and stays linked to the coins you put in. <a class="link" href="#coins/history/${"c".repeat(64)}:4">Show its history</a>`),
          "the coinjoin change you hold: a Caution and its history");
    check(HB.includes("Car &lt;b&gt;deposit&lt;/b&gt;") && !HB.includes("<b>deposit"), "a step's label, escaped");
    check(HT().includes("paid 0.00 003 000 BTC · change 0.00 020 500 BTC") && HT().includes("0.00 030 000 BTC received"), "amounts: paid and change; received");
    check(HB.includes(`<a href="#activity?tx=${"b".repeat(64)}" class="txlink" title="${"b".repeat(64)}"><span aria-hidden="true">▸ </span>bbbb…bbbb</a>`), "a short tx link per step");
    check(HB.includes('<span class="end-pill">From outside (Kraken withdrawal)</span>') && HB.includes('<span class="end-pill">From outside — nothing known before</span>'),
          "each branch ends on its own: from outside, with the sender (no origin tag)");
    check(HB.includes("Mixed &lt;i&gt;coin&lt;/i&gt;") && HB.includes('st-kind k-this">This coin') && HB.includes("This coin, marked non-KYC, is linked to"),
          "this coin: its label, and its notes now (from the Coins/Privacy report)");
    // Details: open and close in place.
    const stBtn = () => tagsIn($("history-body").innerHTML, (n, a) => n === "button" && a["data-st"] === "1")[0];
    const stDetail = () => ($("history-body").innerHTML.split('id="st-d-1"')[1] || "").split("</article>")[0];
    check(stBtn().attrs["aria-expanded"] === "false" && stBtn().attrs["aria-controls"] === "st-d-1" && stDetail().startsWith(" hidden>"), "a step's details start closed (aria-expanded, aria-controls)");
    $("history-body").click(targetFor(stBtn())); await settle();
    check(stBtn().attrs["aria-expanded"] === "true" && !stDetail().startsWith(" hidden") && document.activeElement === $("st-b-1"), "…open in place, focus stays on the button");
    check(stDetail().includes("yours — the largest") && stDetail().includes(">yours<") && stDetail().includes("change → next step") &&
          stDetail().includes(">payment<") && stDetail().includes("Fee <b>1,000 sats</b>") && stDetail().includes("7.1 sat/vB") &&
          stDetail().includes(`<a class="link" href="#activity?tx=${"b".repeat(64)}">View in Activity</a>`), "…coins in and out with their parts, fee and rate, View in Activity");
    $("history-body").click(targetFor(stBtn())); await settle();
    check(stBtn().attrs["aria-expanded"] === "false" && stDetail().startsWith(" hidden>"), "…and close again");
    // A history read that answers later redraws through draw and keeps the focus.
    BT.onState(liveState); await settle(); await settle();
    $("z-fit").focus();
    sources[0].emit("state", { ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 });
    await settle(); await settle(); await settle();
    check(document.activeElement === $("z-fit") && document.activeElement.isConnected,
          "a coin-history redraw from data keeps the focus on its button");
    // Hide amounts: every amount and label masked; the layout stays.
    $("hide-toggle").click(); await settle();
    HB = $("history-body").innerHTML;
    check([20000, 3000, 20500, 15000, 9000, 30000, 1800].every(v => !HB.includes(asBtc(v))) && !HB.includes("sat/vB\"") && !HB.includes("Meetup") &&
          !HB.includes("Kraken") && !HB.includes("Car &lt;b") && HB.includes('<span class="sr">label hidden</span>') && HB.includes(BT.MASK),
          "hidden: every amount and label masked (the senders and the branch tags too)");
    check(HB.includes('<li class="t-loss forks">') && (HB.match(/<div class="branch[^"]*">/g) || []).length === 2 && HB.includes("From outside — nothing known before"), "hidden: the same tree");
    $("hide-toggle").click(); await settle();
    check(!/class="[^"]*\b(error|bad|danger|btn-danger)\b/.test($("history-body").innerHTML), "no error or danger classes on the history");
    const HIST_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* ---- History of a coin[\s\S]*?\/\* ---- Receive ---- \*\//) || [""])[0];
    const gainRules = HIST_CSS.split("}").filter(r => r.includes("var(--gain)"));
    check(HIST_CSS.includes(".st-card") && !HIST_CSS.includes("--bad") && !/#e2735f/i.test(HIST_CSS) && gainRules.length > 0 &&
          gainRules.every(r => /^\s*(\.(gain-pill|st-gain)\b|\.tree \.tl \.t-gain|\.lg-dot\.t-gain)/.test(r.replace(/\/\*[\s\S]*?\*\//g, ""))),
          "no red in the history's styles; teal (--gain) only for the gain");
    const CSS_ALL = readFile(`${root}/src/web/app.css`);
    const layout = HIST_CSS.split("\n").filter(l => /^\.tree (\.tl|\.fork|\.branch)/.test(l));
    check(!/\.stair\b|\.o[0-8] \{|br-left|br-right/.test(CSS_ALL) && HIST_CSS.includes(".tree .branch > .tl { width: 19em; }") &&
          layout.length > 10 && layout.every(l => !/\d(\.\d+)?rem\b/.test(l)) &&
          HIST_CSS.includes(".tree-scroll.at-end {") && HIST_CSS.includes(".tree.overview .st-lvl { display: inline-block; }") &&
          /@media \(max-width: 760px\)[\s\S]*\.tree > \.tl \{ width: calc\(100vw - 3\.5rem\); \}/.test(CSS_ALL),
          "layout: the staircase is gone; fixed-width columns and every connector in em (they follow the zoom), the fading edge, the overview's chip, the phone");
    check(!/epic|roadmap|coming soon|coming later|\bphase\b|\bD\d+\b|score|lightning/i.test(HT() + $("history-back").textContent), "no roadmap words, decision numbers or score");
    // Opened from Privacy: that tab stays current, the back link and every link go there.
    G.location.hash = `#privacy/history/${HREF}`; fire("hashchange"); await settle();
    check($("tab-privacy").getAttribute("aria-current") === "page" && $("history-back").textContent === "← Privacy" && $("history-back").getAttribute("href") === "#privacy" &&
          $("history-body").innerHTML.includes(`href="#privacy/history/${"c".repeat(64)}:4"`) && !$("view-history").hidden && $("view-privacy").hidden,
          "from Privacy: Privacy stays current, ← Privacy, links stay on Privacy");
    G.location.hash = "#privacy"; fire("hashchange"); await settle();
    check($("view-history").hidden && !$("view-privacy").hidden && document.activeElement === $("h-privacy"), "the back link's hash shows the tab again");
    // Errors, the cap, an empty answer.
    const before = fetchLog.length;
    G.location.hash = "#coins/history/nonsense"; fire("hashchange"); await settle();
    check($("history-error").textContent.startsWith("That isn't a coin reference") && $("history-body").innerHTML === "" &&
          !fetchLog.slice(before).some(c => c.url.startsWith("/api/privacy/history")), "a malformed reference: says so, asks nothing");
    G.location.hash = `#coins/history/${"e".repeat(64)}:3`; fire("hashchange"); await settle();
    check($("history-error").textContent.startsWith("This coin isn't in your history") && $("history-body").innerHTML === "", "404: not in your history");
    routes.unshift([/^\/api\/privacy\/history/, [500, "database is locked"]]);
    G.location.hash = `#coins/history/${HREF}`; fire("hashchange"); await settle();
    eq($("history-error").textContent, "Couldn't work out this coin's history: database is locked", "a server error: said, nothing made up");
    routes.shift();
    const cut = JSON.parse(JSON.stringify(HX));
    cut.steps[4].end = "older_not_shown";
    routes.unshift([/^\/api\/privacy\/history/, [200, cut]]);
    BT.S.hist.ref = null; G.location.hash = `#coins/history/${HREF}1`; fire("hashchange"); await settle();
    G.location.hash = `#coins/history/${HREF}`; fire("hashchange"); await settle();
    check(HT().includes("Older steps not shown") && HT().includes("Only the 50 newest steps are shown.") &&
          HT().includes("This coin went through more than 5 transactions you know of in 2 branches; the 5 newest are shown."), "capped: older steps not shown, on that branch");
    routes.unshift([/^\/api\/privacy\/history/, [200, { ...HX, steps: [] }]]);
    BT.S.hist.ref = null; G.location.hash = `#coins/history/${HREF}1`; fire("hashchange"); await settle();
    G.location.hash = `#coins/history/${HREF}`; fire("hashchange"); await settle();
    check(HT().includes("No transactions of yours are known for this coin."), "no steps: says so");
    eq(BT.historyReach({ steps: [{ parents: [1] }, { parents: [0, 0, 7, -1, "x"] }] }).length, 2, "a looping or malformed list of steps is walked once");
    eq([BT.fitZoom(2000, 1000), BT.fitZoom(500, 1000), BT.fitZoom(10000, 1000), BT.fitZoom(undefined, 1000), BT.fitZoom(1000, 0)],
       [0.5, 1, 0.3, null, null], "fitting: the area over the tree's width, never above 100 % or below 30 %; unknown widths, no fit");
    eq([BT.branchName("", 0, 1), BT.branchName("2", 1, 2), BT.branchName("2b", 0, 3), BT.branchName("2b1", 2, 4)], ["1", "2b", "2b1", "2b1c"],
       "branch names: 1, 2 … then 2a, 2b … then 2b1 …");
    {
      // A wide tree, hand-built: the coin's step spent 4 coins; coin 2 was itself made from two,
      // one of which (step 7) is also the start of coin 1's branch — drawn once, pointed to.
      const id = n => n.toString(16).padStart(64, "0");
      const out = v => [{ n: 0, role: "followed", value: v }];
      const mine = (tx, v, role = "also_spent") => ({ n: 0, role, value: v, coin: `${id(tx)}:0` });
      const step = (n, kind, extra) => ({ kind, txid: id(n), time: 1600000000 - n * 1000, added: [], inputs: [], outputs: out(1000), parents: [], end: null, ...extra });
      const notes = [["exposed", "kyc_merge"], ["caution", "merged_coins"], ["caution", "change_identifiable"], ["note", "address_reuse"]]
        .map(([level, kind]) => ({ kind, level, kyc: 1, non_kyc: 1, count: 4, reasons: ["round_payment"], times: 2 }));
      const steps = [
        step(1, "spent_together", { count: 4, parents: [1, 2, 3, 4], added: notes,
          inputs: [mine(2, 5000, "history"), mine(3, 4000), mine(4, 3000), mine(5, 2000)] }),
        step(2, "payment_with_change", { parents: [7], inputs: [mine(8, 6000, "history")] }),
        step(3, "spent_together", { count: 2, parents: [5, 6], inputs: [mine(6, 3000, "history"), mine(7, 2500)] }),
        step(4, "received", { end: "outside", label: "Salary" }),
        step(5, "received", { end: "outside" }),
        step(6, "payment_with_change", { parents: [7], inputs: [mine(8, 3500, "history")] }),
        step(7, "received", { end: "outside" }),
        step(8, "received", { end: "outside", label: "Kraken #kyc" }),
      ];
      const wide = { coin: { txid: id(1), vout: 1, value: 1000 }, steps };
      routes.unshift([/^\/api\/privacy\/history/, [200, wide]]);
      BT.S.hist.ref = null; G.location.hash = `#coins/history/${HREF}1`; fire("hashchange"); await settle();
      G.location.hash = `#coins/history/${HREF}`; fire("hashchange"); await settle();
      HB = $("history-body").innerHTML;
      eq((HB.match(/id="st-c-\d+"/g) || []).length, 8, "every step drawn once");
      eq((HB.match(/<div class="branch[^"]*">/g) || []).length, 6, "four columns under the coin's step, two under coin 2");
      check(HB.includes('<span class="br-tag">Coin 4 of 4') && HB.includes('<span class="br-tag">Coin 2a · ') && HB.includes('<span class="br-tag">Coin 2b · '),
            "tags: Coin k of n at the first fork, 2a / 2b at the nested one");
      check(HB.includes('<button type="button" class="st-card st-same" data-goto="7">') && /Same step as in Coin 1: <b><bdi class="st-label"[^>]*>Kraken #kyc<\/bdi><\/b>/.test(HB),
            "a step reached twice: drawn in coin 1's branch, a small card in coin 2b's that points to it");
      check(HB.indexOf('id="st-c-7"') < HB.indexOf('data-goto="7"'), "…the full card first (the left column), the pointer after");
      $("history-body").click(targetFor(tagsIn(HB, (n, a) => n === "button" && a["data-goto"] === "7")[0])); await settle();
      check(document.activeElement === $("st-c-7"), "…which takes you to it");
      check(HB.includes('data-fold="hist-n-0"') && HB.includes("Show 2 more notes"), "a step's notes: the top 2 by level, the rest folded");
      $("history-body").click(targetFor(tagsIn(HB, (n, a) => n === "button" && a["data-fold"] === "hist-n-0")[0])); await settle();
      check($("history-body").innerHTML.includes("Show fewer notes"), "…opened in place");
      // Zoom: the buttons step it, through CSSOM; below 75 % the overview.
      $("history-body").click(targetFor(tagsIn($("history-body").innerHTML, (n, a) => n === "button" && a["data-zoom"] === "out")[0])); await settle();
      check($("history-body").innerHTML.includes(">90%<") && $("hist-tree").style.zoom === "0.9" && document.activeElement === $("z-out"), "− : 90 %, set as style.zoom (CSSOM), focus stays");
      for (let k = 0; k < 3; k++) { $("history-body").click(targetFor(tagsIn($("history-body").innerHTML, (n, a) => n === "button" && a["data-zoom"] === "out")[0])); await settle(); }
      HB = $("history-body").innerHTML;
      check(HB.includes(">50%<") && HB.includes('<div class="tree overview" id="hist-tree">') && HB.includes('id="st-c-3" aria-labelledby="st-h-3" tabindex="0" data-zoomin="3"') &&
            HB.includes("Click a step to zoom in on it.") && !/\sstyle="/.test(HB), "50 %: the overview — cards focusable, a way back in; still no style attribute");
      $("history-body").click(targetFor(tagsIn(HB, (n, a) => n === "article" && a["data-zoomin"] === "3")[0])); await settle();
      check($("history-body").innerHTML.includes(">100%<") && !$("history-body").innerHTML.includes("tree overview") && document.activeElement === $("st-c-3"),
            "clicking a card in the overview: back to 100 %, that card in focus");
      BT.S.hist.zoom = 0.5; BT.renderHistory();
      $("history-body").dispatch("keydown", { key: "Enter", target: targetFor(tagsIn($("history-body").innerHTML, (n, a) => n === "article" && a["data-zoomin"] === "5")[0]) }); await settle();
      check($("history-body").innerHTML.includes(">100%<") && document.activeElement === $("st-c-5"), "…Enter does the same");
      routes.shift();
    }
