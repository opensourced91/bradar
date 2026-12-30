    // ---- 1. boot, routing, focus ----
    let BT = boot({ hash: "#overview" });
    await settle();
    sources[0].emit("state", liveState);
    await settle();
    check(document.activeElement === null, "the first route does not move focus");
    check(!$("view-overview").hidden && $("view-activity").hidden, "overview shown at boot");
    eq($("tab-overview").getAttribute("aria-current"), "page", "the current tab is marked aria-current=page");
    check($("total").innerHTML.includes("0.00 047 500") && $("total").innerHTML.includes("BTC"), "total in satcomma BTC");
    eq($("pill-text").textContent, "Live · block 140", "pill: Live");
    const pillTones = [
      BT.pillModel(null, 70, false), BT.pillModel({ phase: "connecting" }, 70, false),
      BT.pillModel({ phase: "catching_up" }, 70, false), BT.pillModel({ phase: "live", tip: 140 }, 70, false),
      BT.pillModel({ phase: "offline", retry_at: 100 }, 70, false), BT.pillModel({ phase: "failed" }, 70, false),
      BT.pillModel({ phase: "too_many_addresses", address_limit: 20000 }, 70, false),
      BT.pillModel(null, 70, true), BT.pillModel({}, 70, false)
    ].map(m => m.tone);
    eq(pillTones, ["busy", "busy", "busy", "live", "off", "fail", "off", "off", "busy"],
       "pillModel uses exactly the tones live, busy, off and fail for the radar");
    check(sources.length === 1, "one event stream for the whole app");
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    check(!$("view-activity").hidden && $("view-overview").hidden, "hashchange shows Activity");
    check(document.activeElement === $("h-activity"), "focus moves to the tab's h1");
    eq($("tab-overview").getAttribute("aria-current"), null, "the old tab loses aria-current");
    eq(document.title, "Activity · B-Radar", "the title follows the tab");
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    check(document.activeElement === $("h-coins"), "Back/Forward (another hashchange) focuses that h1");
    eq(BT.parseHash("#nonsense").tab, "overview", "an unknown hash falls back to Overview");
    eq(BT.parseHash("#activity?tx=xyz").tx, null, "a malformed txid in the hash is ignored");
    eq([BT.parseHash("#activity?source=onchain").source, BT.parseHash("#activity?source=ONCHAIN").source, BT.parseHash("#coins").source],
       ["onchain", "all", null], "D58: Activity's source in the hash — exactly a known one, else All; other tabs none");
    check(sources.length === 1, "tab changes reuse the one event stream");
    // D58: five tabs; Receive and Settings open from the top bar, still as routes.
    const TOP = readFile(`${root}/src/web/index.html`);
    const brandHTML = TOP.slice(TOP.indexOf('<div class="brand"'), TOP.indexOf('<nav class="tabs"'));
    check(/<span class="sr-label">B-Radar<\/span>/.test(brandHTML), "the top bar's accessible name is B-Radar");
    eq(tagsIn(brandHTML, (n, a) => n === "span" && a["aria-hidden"] === "true").length, 1,
       "the top bar's visual logo is aria-hidden");
    const navHTML = TOP.slice(TOP.indexOf('<nav class="tabs"'), TOP.indexOf("</nav>"));
    eq(tagsIn(navHTML, n => n === "a").map(a => a.attrs.href), ["#overview", "#activity", "#coins", "#privacy", "#lightning"],
       "the nav: Overview · Activity · Coins · Privacy · Lightning");
    const toolsHTML = TOP.slice(TOP.indexOf('<div class="tools">'), TOP.indexOf("</header>"));
    const order = ['id="pill"', 'id="top-receive"', 'id="unit-btc"', 'id="hide-toggle"', 'id="top-settings"', 'id="lock"'].map(k => toolsHTML.indexOf(k));
    check(order.every((v, i) => v >= 0 && (i === 0 || v > order[i - 1])), "the top bar's right side: pill · Receive · unit · hide · settings · Lock");
    const recvA = tagsIn(toolsHTML, (n, a) => a.id === "top-receive")[0];
    check(recvA.tagName === "A" && recvA.attrs.href === "#receive" && recvA.className === "btn-receive" &&
          /id="top-receive"[^>]*><svg[^>]*aria-hidden="true"[^>]*>[\s\S]*?<\/svg>Receive<\/a>/.test(toolsHTML), "Receive: a primary link with an icon and the word");
    const hideB = tagsIn(toolsHTML, (n, a) => a.id === "hide-toggle")[0];
    check(hideB.tagName === "BUTTON" && hideB.attrs["aria-label"] === "Hide amounts" && hideB.attrs.title === "Hide amounts" &&
          hideB.attrs["aria-pressed"] === "false" && hideB.className === "icon-btn", "Hide amounts: an eye icon button with its name, a tooltip and aria-pressed");
    const gearA = tagsIn(toolsHTML, (n, a) => a.id === "top-settings")[0];
    check(gearA.tagName === "A" && gearA.attrs.href === "#settings" && gearA.attrs["aria-label"] === "Settings" && gearA.attrs.title === "Settings",
          "Settings: a gear link with its name and a tooltip");
    check(!/<img|url\(|<use /.test(toolsHTML) && (toolsHTML.match(/<svg /g) || []).length === 3, "the icons are inline SVG (no files, no fonts)");
    const CSS1 = readFile(`${root}/src/web/app.css`);
    check(/\.icon-btn \{[^}]*width: 2\.5rem;[^}]*height: 2\.5rem/.test(CSS1) && /\.btn-receive \{[^}]*min-height: 2\.5rem/.test(CSS1) &&
          /\.seg-sm button \{[^}]*min-height: 2\.5rem/.test(CSS1), "the smaller controls keep 40 px targets");
    check(/@media \(max-width: 760px\) \{[\s\S]*\.tabs \{[^}]*overflow-x: auto/.test(CSS1), "on a phone the tabs scroll sideways");
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    check(!$("view-receive").hidden && document.activeElement === $("h-receive"), "#receive still routes, focus to its h1");
    eq([$("top-receive").getAttribute("aria-current"), $("tab-coins").getAttribute("aria-current")], ["page", null], "…the Receive button marked current");
    G.location.hash = "#settings"; fire("hashchange"); await settle();
    check(!$("view-settings").hidden && document.activeElement === $("h-settings"), "#settings still routes, focus to its h1");
    eq([$("top-settings").getAttribute("aria-current"), $("top-receive").getAttribute("aria-current")], ["page", null], "…the gear marked current, Receive no more");
    // Coins filtered to a wallet by its link (an Overview card).
    eq(BT.parseHash("#coins?wallet=3r0wrtd9").wallet, "3r0wrtd9", "#coins?wallet=<id> names the wallet");
    for (const bad of ["#coins?wallet=", "#coins?wallet=3R0WRTD9", "#coins?wallet=<b>x</b>", "#coins?wallet=3r0wrtd9&x=1", "#coins?wallet=bbbbbbbb", "#activity?wallet=3r0wrtd9"]) {
      eq(BT.parseHash(bad).wallet, null, `a malformed wallet id is ignored: ${bad}`);
    }
    G.location.hash = "#coins?wallet=3r0wrtd9"; fire("hashchange"); await settle();
    check(!$("view-coins").hidden && BT.S.coins.wallet === "3r0wrtd9" && $("coins-wallet").value === "3r0wrtd9", "the link filters Coins to that wallet");
    check(BT.coinRows(portfolio, BT.S.coins.wallet, "value").length > 0 && $("coins-table").innerHTML.includes("data-coin"), "…and lists its coins");
    G.location.hash = "#coins?wallet=zzzzzzzz"; fire("hashchange"); await settle();
    check(BT.S.coins.wallet === "" && $("coins-wallet").value === "" && !$("coins-error").textContent && $("coins-table").innerHTML.includes("data-coin"),
          "an unknown wallet: the unfiltered list, no error");
    eq(G.location.hash, "#coins", "…and the address says so");
    $("coins-wallet").value = "sg6uwpvu"; $("coins-wallet").dispatch("change"); await settle();
    eq(G.location.hash, "#coins?wallet=sg6uwpvu", "choosing a wallet puts it in the address (a reload keeps it)");
    BT = boot({ hash: "#coins?wallet=sg6uwpvu" }); await settle();
    check(BT.S.coins.wallet === "sg6uwpvu" && $("coins-wallet").value === "sg6uwpvu", "a bookmark: the filter holds once the portfolio arrives");
    BT = boot({ hash: "#coins?wallet=qqqqqqqq" }); await settle();
    check(BT.S.coins.wallet === "" && $("coins-wallet").value === "", "a bookmark of a wallet you no longer have: every coin");
    BT = boot({ hash: "#overview" }); await settle();
    sources[0].emit("state", liveState); await settle();

    // ---- 2. overview: wallet cards, labels from the server, pending callout, recent ----
    G.location.hash = "#overview"; fire("hashchange"); await settle();
    const cards = $("wallet-cards").innerHTML;
    check(cards.includes("Multisig 2-of-3 · SegWit") && cards.includes("Native SegWit") && cards.includes("Taproot"),
          "wallet cards show the server's type labels");
    check(cards.includes("Vault &lt;b&gt;2-of-3&lt;/b&gt;") && !cards.includes("<b>2-of-3"), "a wallet name is escaped");
    check(cards.includes('class="share-fg" width="'), "share bars are SVG geometry (no style attribute)");
    const callout = $("pending-callout");
    check(!callout.hidden && callout.innerHTML.includes("4 pending transactions"), "pending callout counts the pending txs");
    check(callout.innerHTML.includes("Incoming") && callout.innerHTML.includes("Outgoing") && callout.innerHTML.includes('href="#activity"'),
          "pending callout: incoming, outgoing, a link to Activity");
    check(callout.innerHTML.includes("+0.00 029 234") && callout.innerHTML.includes("−0.00 020 000"),
          "incoming in + and outgoing in − (U+2212)");
    const recent = $("recent").innerHTML;
    eq((recent.match(/<li>/g) || []).length, 5, "recent activity: five rows");
    check(recent.indexOf("Pending · first seen") < recent.indexOf("Sep "), "pending rows come first in recent activity");
    eq(BT.pendingCallout({ loaded: false }), null, "callout: absent before the list loads");
    eq(BT.pendingCallout({ loaded: true, available: true, pending: [] }), null, "callout: absent when nothing is pending");
    check(BT.pendingCallout({ loaded: true, available: false, pending: [] }, "offline").html.includes("unavailable while offline"),
          "callout: unavailable while offline when offline");
    check(["failed"].every(ph => BT.pendingCallout({ loaded: true, available: false, pending: [] }, ph).tone === "off"),
          "callout: unavailable too while sync is stopped");
    check([null, "connecting", "catching_up"].every(ph => BT.pendingCallout({ loaded: true, available: false, pending: [] }, ph) === null),
          "callout: nothing (never 'offline') while connecting or catching up");

    // The total's age and the chart's text, without a Lightning node: offline since unlock, while
    // histories are read, walking addresses, a catch-up with nothing new, an interrupted first
    // catch-up, a reconnect at a higher tip that never finished, too many addresses before a
    // check, stopped after a check, and offline after a block; with amounts shown and hidden.
    {
      const chartLabel = () => tagsIn($("chart").innerHTML, (n, a) => n === "svg")[0].attrs["aria-label"];
      eq($("h-chart").textContent, "Balance over time", "no Lightning node: the chart's heading");
      check(cards.includes("of total") && !cards.includes("of on-chain") && $("hero-split").hidden && $("hero-moving").hidden,
        "no Lightning node: the shares are of total, no Lightning lines");
      const label = chartLabel();
      check(label.startsWith("Balance over time: ") && label.includes(`${asBtc(50000)} BTC`) &&
            label.includes(`${asBtc(97500)} BTC`) && label.includes(`${asBtc(47500)} BTC`) && label.includes("highest"),
        "the chart's aria-label spells out its title and its first, highest and current balances");
      const states = [
        ["walking addresses", { ...liveState, phase: "catching_up", tip: null, checked_tip: null, progress: { stage: "walking", checked: 400 } }, "", null],
        ["catch-up with nothing new", { ...liveState, phase: "catching_up", tip: 870120, checked_tip: 140, progress: { stage: "processing", done: 0, total: 0 } }, "", null],
        ["histories being read", { ...liveState, phase: "catching_up", tip: 870120, checked_tip: 140, progress: { stage: "processing", done: 120, total: 340 } },
          "still reading your history · this total can still change", null],
        ["offline since unlock", { ...liveState, phase: "offline", tip: null, checked_tip: null, retry_at: 1, error: "could not reach the tor proxy" },
          "from the history stored here · not fully checked with your node yet", null],
        ["offline after the node answered", { ...liveState, phase: "offline", tip: 145, checked_tip: null, last_contact: 1_800_000_000, retry_at: 1, error: "x" },
          "from the history stored here · not fully checked with your node yet", "as of block"],
        ["offline after a reconnect at a higher tip", { ...liveState, phase: "offline", tip: 145, checked_tip: 140, last_contact: 1_800_000_000, retry_at: 1, error: "x" },
          "as of block 140 · last contact", "145"],
        ["offline after a block", { ...liveState, phase: "offline", tip: 140, checked_tip: 140, last_contact: 1_800_000_000, retry_at: 1, error: "x" },
          "as of block 140 · last contact", null],
        ["too many addresses before a check", { ...liveState, phase: "too_many_addresses", tip: 145, checked_tip: null, last_contact: 1_800_000_000, address_limit: 20000, error: "x" },
          "from the history stored here · not fully checked with your node yet", "as of block"],
        ["stopped after a check", { ...liveState, phase: "failed", tip: 145, checked_tip: 140, error: "x" },
          "as of block 140", "145"],
      ];
      for (const [name, st, want, absent] of states) {
        sources[0].emit("state", st); await settle();
        const asof = $("asof");
        check(want ? !asof.hidden && asof.textContent.includes(want) : asof.hidden, `total's age — ${name}`);
        if (absent) check(!asof.textContent.includes(absent), `total's age — ${name}: does not name ${absent}`);
        $("hide-toggle").click(); await settle();
        check($("total").innerHTML.includes("amount hidden") && !$("total").innerHTML.includes(asBtc(portfolio.total_confirmed)) &&
              (want ? $("asof").textContent.includes(want) : $("asof").hidden),
          `total's age — ${name}, amounts hidden`);
        $("hide-toggle").click(); await settle();
      }
      eq(BT.pillModel({ phase: "offline", tip: 145, checked_tip: 140, retry_at: 70, last_contact: 40 }, 70, false).text,
        "Offline — retrying now · last seen block 145, 30 s ago", "pill: last seen block is still the node's tip");
      $("hide-toggle").click(); await settle();
      const masked = chartLabel();
      check(masked.startsWith("Balance over time: ") && masked.includes("amount hidden") &&
            !/\d\.\d\d \d{3}/.test(masked) && !masked.includes(" BTC"),
        "Hide amounts: the chart's aria-label masks the amounts");
      $("hide-toggle").click(); await settle();
      sources[0].emit("state", liveState); await settle();
    }

    // ---- 3. activity: filters (server-side), groups, rows, details ----
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    const list = $("tx-list").innerHTML;
    check(list.indexOf(">Pending<") < list.indexOf("September 2020"), "Pending group first, then month headings");
    check(list.includes("Unconfirmed until mined — as reported by your node."), "the pending note");
    check(list.includes("replaceable"), "pending rows say replaceable");
    check(/<button type="button" class="tx-row" aria-expanded="false" aria-controls="txd-[0-9a-f]{64}"/.test(list),
          "rows are real buttons with aria-expanded/aria-controls");
    check(list.includes('class="tx-amt in"><span class="amt">+0.00 007 000'), "received: + and the green class");
    check(list.includes('class="tx-amt out"><span class="amt">−0.00 031 000'), "sent: − (never a red class)");
    check(!/class="[^"]*bad/.test(list), "no error color on amounts");
    $("act-type").value = "sent"; $("act-type").dispatch("change"); await settle();
    eq(fetchLog[fetchLog.length - 1].url, "/api/transactions?type=sent", "the type filter is a server query");
    check($("tx-list").innerHTML.includes("Sent") && !$("tx-list").innerHTML.includes(">Received<"), "only sent rows shown");
    $("act-wallet").value = "3r0wrtd9"; $("act-wallet").dispatch("change"); await settle();
    eq(fetchLog[fetchLog.length - 1].url, "/api/transactions?wallet=3r0wrtd9&type=sent", "wallet + type together");
    eq(BT.txQuery("", "received", "110:ab"), "?type=received&before=110%3Aab", "the cursor rides along with the filter");
    $("act-wallet").value = ""; $("act-type").value = ""; $("act-type").dispatch("change"); await settle();
    const sentId = fx("detail_sent").txid;
    const rowBtn = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === sentId)[0];
    $("tx-list").click(targetFor(rowBtn)); await settle();
    eq(rowBtn.getAttribute("aria-expanded"), "true", "a row expands in place");
    const region = $(`txd-${sentId}`);
    check(!region.hidden && region.innerHTML.includes("yours (Segwit, 0/0)"), "detail: yours (Wallet, chain/index)");
    check(region.innerHTML.includes(">external<") && region.innerHTML.includes(">change<"), "detail: external and change");
    check(region.innerHTML.includes("Copy transaction ID") && /size <b>\d+ vB/.test(region.innerHTML) && region.innerHTML.includes("sat/vB"),
          "detail: copy button, size and rate");
    const copyBtn = tagsIn(region.innerHTML, (n, a) => n === "button" && a["data-copy"])[0];
    $("tx-list").click(targetFor(copyBtn)); await settle();
    eq(clipboard[clipboard.length - 1], sentId, "Copy transaction ID copies the txid");
    $("tx-list").click(targetFor(rowBtn)); await settle();
    check(region.hidden && rowBtn.getAttribute("aria-expanded") === "false", "and collapses again");
    G.location.hash = `#activity?tx=${fx("detail_pending").txid}`; fire("hashchange"); await settle();
    check(!$("tx-focus").hidden && $("tx-focus").innerHTML.includes("waiting") === false && $("tx-focus").innerHTML.includes("Pending"),
          "a #activity?tx= link opens that transaction on top");

    // ---- 4. coins ----
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    const coins = $("coins-table").innerHTML;
    check(coins.includes('<th scope="col" class="n">Amount (BTC)</th>') && coins.includes('<th scope="col">Age</th>'), "a real table with scoped headers");
    eq((coins.match(/<tr data-coin="/g) || []).length, portfolio.utxos.length, "every coin across all wallets");
    check(coins.includes(">Spending<") && coins.includes(">Pending<") && coins.includes(">Change<") && coins.includes(">Confirmed<"),
          "statuses in one casing: Spending, Pending, Confirmed, Change");
    // D44: the tag is the server's change rule, not the chain: a chain-1 coin a stranger paid is no Change.
    {
      const strangers = { ...portfolio, utxos: portfolio.utxos.map(u => ({ ...u, change: false })) };
      BT = boot({ hash: "#coins", p: strangers }); await settle();
      check(portfolio.utxos[0].chain === 1 && !$("coins-table").innerHTML.includes(">Change<"),
        "a chain-1 coin the server doesn't call change has no Change tag");
      BT = boot({ hash: "#coins" }); await settle();
    }
    check(!coins.includes("<a ") && !coins.includes("<th scope=\"col\">Address</th>") && !coins.includes("<th scope=\"col\">Path</th>"),
          "no links in the rows; no Address or Path column");
    BT.S.coins.open = `${portfolio.utxos[0].txid}:${portfolio.utxos[0].vout}`; BT.renderAll(); await settle();
    check($("coins-table").innerHTML.includes(`<a class="link" id="cd-view-${portfolio.utxos[0].txid}-${portfolio.utxos[0].vout}" href="#activity?tx=${portfolio.utxos[0].txid}">View transaction</a>`),
          "the opened coin links to its transaction in Activity");
    BT.S.coins.open = null; BT.renderAll(); await settle();
    const byAge = BT.coinRows(portfolio, "", "age");
    check(byAge[0].time === Math.min(...portfolio.utxos.filter(u => u.time).map(u => u.time)) && byAge[byAge.length - 1].time === null,
          "sort by age: oldest first, pending last");
    const byValue = BT.coinRows(portfolio, "3r0wrtd9", "value");
    check(byValue.every(u => portfolio.wallets[u.wallet].id === "3r0wrtd9") && byValue[0].value === 20000, "filter by wallet, sort by value");

    // ---- 5. receive ----
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    const seg = fx("receive_seg");
    eq($("recv-address").textContent, BT.addressGroups(seg.address).join(" "), "the address in groups of four");
    check(BT.addressGroups(seg.address).every((g, i, all) => g.length === 4 || i === all.length - 1), "groups are 4 characters");
    const qrFetch = fetchLog.find(f => f.url === `/api/receive/qr?wallet=3r0wrtd9&index=${seg.index}`);
    check(qrFetch && qrFetch.headers["X-BT-Key"] === PAGE_KEY, "the QR code is fetched through api(), with the page key");
    check(/^blob:/.test($("recv-qr").src) && !$("recv-qr").hidden && $("recv-qr-failed").hidden,
          "…and shown from an object URL of the answer");
    eq(blobs.made[blobs.made.length - 1].type, "image/svg+xml", "…the server's SVG");
    const firstQr = $("recv-qr").src;
    check($("recv-multisig").hidden, "no multisig warning for a single-key wallet");
    $("recv-copy").click(); await settle();
    eq(clipboard[clipboard.length - 1], seg.address, "Copy address");
    $("recv-copy-uri").click(); await settle();
    eq(clipboard[clipboard.length - 1], `bitcoin:${seg.address}`, "Copy bitcoin: link (lowercase scheme)");
    $("recv-next").click(); await settle();
    check(fetchLog.some(f => f.url === `/api/receive?wallet=3r0wrtd9&index=${seg.index + 1}`), "Next asks for index + 1");
    eq(fetchLog[fetchLog.length - 1].url, `/api/receive/qr?wallet=3r0wrtd9&index=${seg.index + 1}`, "…then its QR code");
    check(blobs.revoked.has(firstQr) && $("recv-qr").src !== firstQr && !blobs.revoked.has($("recv-qr").src),
          "the previous QR code's object URL is revoked when it is replaced");
    const viewHTML = ["recv-wallets", "recv-address", "recv-index", "recv-label"].map(id => $(id).innerHTML).join(" ");
    check(!/BTC|sats|\d\.\d\d \d{3}/.test(viewHTML), "no amounts on the Receive view");
    const msBtn = tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "sg6uwpvu")[0];
    $("recv-wallets").click(targetFor(msBtn)); await settle();
    check(!$("recv-multisig").hidden, "a multisig wallet shows the verify-on-your-coordinator warning");
    check(readFile(`${root}/src/web/index.html`).match(/id="recv-multisig"[\s\S]*?<\/div>/)[0].includes("more than one address"),
          "the multisig warning asks to compare more than one address");
    check($("recv-wallets").innerHTML.includes('data-wallet="sg6uwpvu" aria-pressed="true"'), "the wallet selector uses aria-pressed");
    const segBtn = tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "3r0wrtd9")[0];
    $("recv-wallets").click(targetFor(segBtn)); await settle();
    BT.S.recv.data = { ...seg, index: 24 };
    $("recv-next").disabled = false;
    $("recv-next").click(); await settle();
    check($("recv-error").textContent === fxText("receive_409.txt") && BT.S.recv.data === null && $("recv-address").textContent === "",
          "at the gap limit: the server's message, as text, and the old address cleared");

    // ---- 5b. receive: reload, failures and revisits ----
    {
      const recvAt = n => ({ ...fx("receive_seg"), index: n,
        address: `bc1q${String(n).padStart(2, "0")}${"q".repeat(36)}`,
        uri: `bitcoin:bc1q${String(n).padStart(2, "0")}${"q".repeat(36)}` });
      // A reload or bookmark on #receive asks for the wallet's address, for each wallet type.
      for (const [what, id, only, body] of [
        ["single-sig", "3r0wrtd9", null, fx("receive_seg")],
        ["Taproot", "8vjeplfv", "8vjeplfv", { ...recvAt(0), wallet: "8vjeplfv" }],
        ["multisig", "sg6uwpvu", "sg6uwpvu", fx("receive_ms")],
      ]) {
        const p = only ? { ...portfolio, wallets: portfolio.wallets.filter(w => w.id === only) } : portfolio;
        BT = boot({ hash: "#receive", p });
        if (only === "8vjeplfv") routes.unshift([/^\/api\/receive\?wallet=8vjeplfv$/, [200, body]]);
        await settle();
        check(fetchLog.some(f => f.url.startsWith(`/api/receive?wallet=${id}`)) &&
              $("recv-address").textContent === BT.addressGroups(body.address).join(" ") &&
              /^blob:/.test($("recv-qr").src),
              `receive reload (${what}): asks for its address and shows it with its QR code`);
      }
      // One failed request is retried on the next visit, and its error goes.
      BT = boot({ hash: "#overview" }); await settle();
      let recvDown = true;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9$/, () => recvDown ? [500, "Load failed"] : [200, fx("receive_seg")]]);
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check($("recv-error").textContent === "Load failed" && $("recv-address").textContent === "",
            "a failed Receive request shows the error, not an address");
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      recvDown = false;
      fetchLog.length = 0;
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check(fetchLog.some(f => f.url === "/api/receive?wallet=3r0wrtd9") && $("recv-error").hidden &&
            $("recv-address").textContent === BT.addressGroups(fx("receive_seg").address).join(" "),
            "opening Receive again after a failure asks again and clears the error");
      // Every visit asks from the shown index; a payment while away gives the next unused one.
      BT = boot({ hash: "#overview" }); await settle();
      const used = new Set();
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, url => {
        const m = /index=(\d+)/.exec(url);
        let n = m ? Number(m[1]) : 2;
        while (used.has(n)) n++;
        return [200, recvAt(n)];
      }]);
      sources[0].emit("state", liveState); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-next").click(); await settle();
      eq(BT.S.recv.data.index, 3, "Next address reaches #3");
      G.location.hash = "#activity"; fire("hashchange"); await settle();
      fetchLog.length = 0;
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check(fetchLog.some(f => f.url === "/api/receive?wallet=3r0wrtd9&index=3") && BT.S.recv.data.index === 3,
            "returning to Receive asks again from the shown index; an unused advanced address stays");
      used.add(3);
      G.location.hash = "#activity"; fire("hashchange"); await settle();
      fetchLog.length = 0;
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check(fetchLog.some(f => f.url === "/api/receive?wallet=3r0wrtd9&index=3") && BT.S.recv.data.index === 4 &&
            $("recv-index").textContent.includes("#4"),
            "opening Receive again after a payment offers an unused address");
      // After Next address, pressing the shown wallet's button returns to its first unused one.
      BT = boot({ hash: "#overview" }); await settle();
      sources[0].emit("state", liveState); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-next").click(); await settle();
      eq(BT.S.recv.data.index, fx("receive_seg").index + 1, "Next address moves on");
      fetchLog.length = 0;
      const same = tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "3r0wrtd9")[0];
      $("recv-wallets").click(targetFor(same)); await settle();
      check(fetchLog.some(f => f.url === "/api/receive?wallet=3r0wrtd9") && BT.S.recv.data.index === fx("receive_seg").index &&
            $("recv-index").textContent.includes(`#${fx("receive_seg").index}`),
            "pressing the shown wallet's button goes back to its first unused address");
    }

    // ---- 5c. receive: the unchecked warning, live checks and the address paid on screen ----
    {
      const recvAt = (n, wallet = "3r0wrtd9") => {
        const address = `bc1q${String(n).padStart(2, "0")}${"q".repeat(36)}`;
        return { ...fx("receive_seg"), wallet, index: n, address, uri: `bitcoin:${address}` };
      };
      const reqs = () => fetchLog.filter(f => /^\/api\/receive\?/.test(f.url)).map(f => f.url);
      const unchecked = () => $("recv-unchecked");
      const justPaid = () => $("recv-paid");
      const INDEXR = readFile(`${root}/src/web/index.html`);
      const hasWarning = /id="recv-unchecked"/.test(INDEXR);
      const hasPaid = /id="recv-paid"/.test(INDEXR);
      check(/id="recv-unchecked"[^>]*>[\s\S]*?Not checked with your node: this address may already have been used\.[\s\S]*?Wait until the status at the top says Live before you give it out\.[\s\S]*?<\/div>/.test(INDEXR),
            "the Receive warning says the address is not checked and to wait for Live before giving it out");
      check(/id="recv-paid"[^>]*>[\s\S]*?This address was just paid\.[\s\S]*?Take a new one for the next payment\.[\s\S]*?<\/div>/.test(INDEXR),
            "the just-paid notice says to take a new one for the next payment");
      // Offline and catching up warn; Live asks again from the shown index and clears the warning.
      BT = boot({ hash: "#overview" }); await settle();
      let onlineNow = false;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, url => {
        const m = /index=(\d+)/.exec(url);
        const from = m ? Number(m[1]) : 0;
        return [200, recvAt(onlineNow ? Math.max(2, from === 0 ? 2 : from) : 0)];
      }]);
      sources[0].emit("state", { ...liveState, phase: "offline", tip: null, retry_at: 1, error: "could not reach the tor proxy" }); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check(BT.S.recv.data.index === 0 && hasWarning && !unchecked().hidden, "Receive offline: the stored address has the not-checked warning");
      sources[0].emit("state", { ...liveState, phase: "catching_up", tip: null, progress: { stage: "walking", checked: 10 } }); await settle();
      check(hasWarning && !unchecked().hidden, "catching up: the warning stays");
      fetchLog.length = 0;
      onlineNow = true;
      sources[0].emit("state", liveState); await settle();
      check(reqs().includes("/api/receive?wallet=3r0wrtd9&index=0") && BT.S.recv.data.index === 2 && hasWarning && unchecked().hidden,
            "Live: the page asks again from the shown index by itself, shows the fresh address and clears the warning");
      sources[0].emit("state", { ...liveState, phase: "offline", tip: 140, retry_at: 1, error: "x" }); await settle();
      check(hasWarning && !unchecked().hidden, "a short disconnection shows the warning again");
      sources[0].emit("state", liveState); await settle();
      check(BT.S.recv.data.index === 2 && hasWarning && unchecked().hidden, "back Live: checked again, the warning goes");
      // A payment in the mempool, then confirmed, keeps the address on screen with its notice.
      BT = boot({ hash: "#overview" }); await settle();
      let payState = "unused";
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, url => {
        const m = /index=(\d+)/.exec(url);
        const from = m ? Number(m[1]) : 0;
        return [200, recvAt(payState === "unused" ? 2 : (from <= 2 ? 4 : from))];
      }]);
      sources[0].emit("state", liveState); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      const shownAddr = $("recv-address").textContent;
      check(BT.S.recv.data.index === 2 && hasWarning && unchecked().hidden && hasPaid && justPaid().hidden,
            "Live: the shown address is checked and has no notice");
      payState = "mempool";
      fetchLog.length = 0;
      sources[0].emit("state", { ...liveState, version: liveState.version + 1, pending_version: liveState.pending_version + 1 }); await settle();
      check(reqs().includes("/api/receive?wallet=3r0wrtd9&index=2") && BT.S.recv.data.index === 2 &&
            $("recv-address").textContent === shownAddr && hasPaid && !justPaid().hidden,
            "a mempool payment to the shown address keeps it there and says it was just paid");
      payState = "confirmed";
      fetchLog.length = 0;
      sources[0].emit("state", { ...liveState, version: liveState.version + 2, store_version: liveState.store_version + 1, pending_version: liveState.pending_version + 2 }); await settle();
      check(BT.S.recv.data.index === 2 && $("recv-address").textContent === shownAddr && hasPaid && !justPaid().hidden,
            "once confirmed, the address still stays with the notice");
      $("recv-next").click(); await settle();
      check(BT.S.recv.data.index === 3 && hasPaid && justPaid().hidden, "Next address leaves the paid one and clears the notice");
      // The last address of the gap is paid: the server answers the next unused address and a
      // higher limit. The address stays with its notice, but the new limit enables Next address.
      BT = boot({ hash: "#overview" }); await settle();
      let gapPaid = false;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, () => gapPaid
        ? [200, { ...recvAt(25), max_index: 44 }] : [200, { ...recvAt(24), max_index: 24 }]]);
      sources[0].emit("state", liveState); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check(BT.S.recv.data.index === 24 && $("recv-next").disabled, "the last address before the gap limit is shown; Next is disabled");
      gapPaid = true;
      sources[0].emit("state", { ...liveState, version: liveState.version + 1, pending_version: liveState.pending_version + 1 }); await settle();
      check(BT.S.recv.data.index === 24 && !justPaid().hidden && !$("recv-next").disabled &&
            !/last one/.test($("recv-index").textContent),
            "when the last address of the gap is paid, the notice stays, Next works with the new limit and the last-one note goes");
      fetchLog.length = 0;
      $("recv-next").click(); await settle();
      check(reqs().includes("/api/receive?wallet=3r0wrtd9&index=25") && BT.S.recv.data.index === 25 &&
            $("recv-index").textContent.startsWith("Receive address #25"),
            "Next address asks from the paid index with the new limit");
      // Checks still run with a label editor open; the typed text and address stay, and the
      // warning or notice tells the truth until the editor closes.
      BT = boot({ hash: "#overview" }); await settle();
      let editOnline = false;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, url => {
        const m = /index=(\d+)/.exec(url);
        const from = m ? Number(m[1]) : 0;
        return [200, recvAt(editOnline ? Math.max(2, from === 0 ? 2 : from) : 0)];
      }]);
      sources[0].emit("state", { ...liveState, phase: "offline", tip: null, retry_at: 1, error: "x" }); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      $("recv-lbl-add").click(); await settle();
      $("recv-lbl-input").value = "half typed"; $("recv-lbl-input").dispatch("input");
      fetchLog.length = 0;
      editOnline = true;
      sources[0].emit("state", liveState); await settle();
      check(reqs().includes("/api/receive?wallet=3r0wrtd9&index=0") && $("recv-lbl-input").value === "half typed" &&
            !$("recv-lbl-edit").hidden && BT.S.recv.data.index === 0 && hasWarning && !unchecked().hidden,
            "Live arriving while a label is being typed checks without interrupting the typing or the address; the warning stays until it can replace");
      $("recv-lbl-cancel").click(); await settle();
      check(BT.S.recv.data.index === 2 && $("recv-lbl-edit").hidden && hasWarning && unchecked().hidden,
            "closing the label editor replaces the unchecked address and hides the warning");
      BT = boot({ hash: "#overview" }); await settle();
      let payEdit = false;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, url => {
        const m = /index=(\d+)/.exec(url);
        const from = m ? Number(m[1]) : 0;
        return [200, recvAt(payEdit ? Math.max(3, from + 1) : 2)];
      }]);
      sources[0].emit("state", liveState); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      const editShown = $("recv-address").textContent;
      $("recv-lbl-add").click(); await settle();
      $("recv-lbl-input").value = "draft label"; $("recv-lbl-input").dispatch("input");
      payEdit = true;
      fetchLog.length = 0;
      sources[0].emit("state", { ...liveState, version: liveState.version + 1, pending_version: liveState.pending_version + 1 }); await settle();
      check(reqs().includes("/api/receive?wallet=3r0wrtd9&index=2") && $("recv-lbl-input").value === "draft label" &&
            !$("recv-lbl-edit").hidden && $("recv-address").textContent === editShown &&
            hasWarning && unchecked().hidden && hasPaid && !justPaid().hidden,
            "a payment while a label is being typed keeps the address and the typing, and shows the just-paid notice");
      $("recv-lbl-cancel").click(); await settle();
      check($("recv-address").textContent === editShown && BT.S.recv.data.index === 2 &&
            hasPaid && !justPaid().hidden && $("recv-lbl-edit").hidden,
            "closing the editor keeps the paid address on screen and shows the just-paid notice");
    }

    // ---- 5d. receive: requests with the editor open or in flight, QR timing, paid offline ----
    {
      const at = (n, m = 40) => {
        const a = `bc1q${String(n).padStart(2, "0")}${"q".repeat(36)}`;
        return { ...fx("receive_seg"), wallet: "3r0wrtd9", index: n, address: a, uri: `bitcoin:${a}`, max_index: m };
      };
      const go = async t => { G.location.hash = `#${t}`; fire("hashchange"); await settle(); };
      const reqs = () => fetchLog.filter(f => /^\/api\/receive/.test(f.url)).map(f => f.url);
      const say = () => JSON.stringify({ index: BT.S.recv.data?.index, unchecked: !$("recv-unchecked").hidden,
        paid: !$("recv-paid").hidden, next: !$("recv-next").disabled, reqs: reqs() });
      let used, ver, gate, max;
      const start = async (first = 2, m = 40) => {
        BT = boot({ hash: "#overview" }); await settle();
        used = new Set([0, 1]); ver = 0; gate = null; max = () => m;
        for (let i = 0; i < first; i++) used.add(i);
        routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, async url => {
          const x = /index=(\d+)/.exec(url); let n = x ? Number(x[1]) : 0;
          while (used.has(n)) n++;
          const out = [200, at(n, max())];
          if (gate) await gate;
          return out;
        }]);
        sources[0].emit("state", liveState); await settle();
        await go("receive"); fetchLog.length = 0;
      };
      const change = async () => { ver++; sources[0].emit("state", { ...liveState, version: liveState.version + ver, pending_version: liveState.pending_version + ver }); await settle(); };
      const hold = () => { let open; gate = new Promise(r => { open = r; }); return () => { gate = null; open(); }; };

      await start(); $("recv-lbl-add").click(); await settle(); $("hide-toggle").click(); await settle();
      check($("recv-lbl").hidden, "hidden editor: the label editor is off the screen");
      used.add(2); await change();
      check(!$("recv-paid").hidden || !$("recv-unchecked").hidden, "hidden editor: the paid address has a notice: " + say());
      await go("activity"); await go("receive");
      check(BT.S.recv.data.index === 3, "hidden editor: reopening offers an unused address: " + say());
      const same = tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "3r0wrtd9")[0];
      $("recv-wallets").click(targetFor(same)); await settle();
      check(BT.S.recv.data.index === 3, "hidden editor: the wallet's button offers an unused address: " + say());
      $("hide-toggle").click(); await settle();

      await start(); $("recv-lbl-add").click(); await settle(); $("hide-toggle").click(); await settle();
      used.add(2); await change();
      const hiddenWallet = tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "3r0wrtd9")[0];
      $("recv-wallets").click(targetFor(hiddenWallet)); await settle();
      check(BT.S.recv.data.index === 3, "hidden editor: the wallet's button works without reopening first: " + say());
      $("hide-toggle").click(); await settle();

      const draft = async () => {
        $("recv-lbl-add").click(); await settle();
        $("recv-lbl-input").value = "draft"; $("recv-lbl-input").dispatch("input");
      };
      const kept = () => !$("recv-lbl-edit").hidden && $("recv-lbl-input").value === "draft";
      await start(); await draft(); $("hide-toggle").click(); await settle(); await change(); $("hide-toggle").click(); await settle();
      check(kept(), "hidden editor, address still unused, a live change: the typing is kept: " + say());
      await start(); await draft(); $("hide-toggle").click(); await settle(); await go("activity"); await go("receive"); $("hide-toggle").click(); await settle();
      check(kept(), "hidden editor, address still unused, leave and come back: the typing is kept: " + say());

      await start(); $("recv-lbl-add").click(); await settle();
      $("recv-lbl-input").value = "left open"; $("recv-lbl-input").dispatch("input");
      await go("activity");
      used.add(2); await change(); fetchLog.length = 0; await go("receive");
      check((BT.S.recv.data.index !== 2 || !$("recv-paid").hidden || !$("recv-unchecked").hidden) &&
            $("recv-lbl-input").value === "left open" && !$("recv-lbl-edit").hidden,
            "editor left open, paid while away: warned or replaced, typing kept: " + say());

      await start(); $("recv-lbl-add").click(); await settle();
      $("recv-lbl-input").value = "still typing"; $("recv-lbl-input").dispatch("input");
      sources[0].emit("state", { ...liveState, phase: "offline", retry_at: 1, error: "x" }); await settle();
      used.add(2); sources[0].emit("state", liveState); await settle();
      check(!$("recv-unchecked").hidden && $("recv-paid").hidden &&
            $("recv-lbl-input").value === "still typing" && !$("recv-lbl-edit").hidden,
            "editor open, back Live: checked without interrupting, the warning stays until close: " + say());

      await start(); let open = hold(); used.add(2); await change();
      $("recv-lbl-add").click(); await settle(); open(); await settle();
      $("recv-lbl-cancel").click(); await settle();
      check(!$("recv-paid").hidden || BT.S.recv.data.index !== 2,
            "Add label while the check is on its way, then Cancel: the notice or a fresh address: " + say());

      await start(); open = hold(); $("recv-next").click(); await settle();
      const o2 = open; gate = null; await change(); o2(); await settle();
      check(BT.S.recv.data.index === 3, "Next address pressed, then a live change: the press counts: " + say());

      await start(); await go("activity"); used.add(2); await change();
      open = hold(); await go("receive"); gate = null; await change(); open(); await settle();
      check(BT.S.recv.data.index === 3, "reopened after a payment, a live change meanwhile: unused address: " + say());

      await start(); await go("activity"); used.add(2); await change(); fetchLog.length = 0;
      await go("receive");
      check(!reqs().includes("/api/receive/qr?wallet=3r0wrtd9&index=2") &&
            reqs().includes("/api/receive/qr?wallet=3r0wrtd9&index=3") && BT.S.recv.data.index === 3,
            "reopened after a payment: the QR is asked only for the confirmed new address: " + say());

      await start(); await go("activity"); used.add(2); await change(); fetchLog.length = 0;
      routes.unshift([/^\/api\/receive\?wallet=3r0wrtd9/, [500, "busy"]]);
      await go("receive");
      check(!reqs().includes("/api/receive/qr?wallet=3r0wrtd9&index=2") || $("recv-qr").hidden,
            "reopened after a payment, one failed request: no QR asked for the paid index: " + say() + " qr shown: " + !$("recv-qr").hidden);

      await start(); used.add(2); await change();
      sources[0].emit("state", { ...liveState, phase: "offline", retry_at: 1, error: "x" }); await settle();
      check($("recv-unchecked").hidden, "paid then offline: only the paid notice: " + say());
    }

    // ---- 6. hide amounts: every amount on every tab masked ----
    $("hide-toggle").click(); await settle();
    eq($("hide-toggle").getAttribute("aria-pressed"), "true", "Hide amounts is a pressed toggle");
    eq(storage["bradar.hide_amounts"], "1", "hide amounts persists");
    for (const tab of ["overview", "activity", "coins"]) {
      G.location.hash = `#${tab}`; fire("hashchange"); await settle();
    }
    BT.renderAll();
    const everything = ["total", "pending-callout", "wallet-cards", "recent", "chart", "tx-list", "tx-focus", "coins-table"]
      .map(id => $(id).innerHTML).join("\n");
    const leaked = AMOUNTS.filter(a => everything.includes(asBtc(a)) || everything.includes(asSats(a)));
    eq(leaked, [], "no amount (BTC or sats form) left visible");
    check(everything.includes("•••• ••• •••") && $("chart").innerHTML.includes("•••"), "masked amounts and chart axis");
    check(!$("wallet-cards").innerHTML.includes("% of total"), "shares hidden too");
    check(!/\d\.\d sat\/vB/.test(everything) && everything.includes("••• sat/vB"), "fee rates hidden too (with the size they give the fee away)");
    $("hide-toggle").click(); await settle();

    // ---- 7. unit preference: persisted; works without localStorage ----
    $("unit-sats").click(); await settle();
    eq(storage["bradar.unit"], "sats", "the unit persists");
    BT = boot({ keepStorage: true }); await settle();
    eq(BT.S.unit, "sats", "a new page load reads the unit");
    check($("total").innerHTML.includes("47,500") && $("total").innerHTML.includes("sats"), "total in sats");
    eq($("unit-sats").getAttribute("aria-pressed"), "true", "the unit switch reflects it");
    BT = boot({ throwStorage: true }); await settle();
    eq(BT.S.unit, "btc", "storage throwing: defaults apply");
    let threw = false;
    try { $("unit-sats").click(); $("hide-toggle").click(); await settle(); } catch (_) { threw = true; }
    check(!threw && BT.S.unit === "sats" && BT.S.hide, "storage throwing: the switches still work");

    // ---- 8. D60: the storage keys moved from btc_tracker.* to bradar.* ----
    storage = { "btc_tracker.key": PAGE_KEY, "btc_tracker.unit": "sats", "btc_tracker.hide_amounts": "1" };
    BT = boot({ keepStorage: true }); await settle();
    eq([storage["bradar.key"], storage["bradar.unit"], storage["bradar.hide_amounts"]], [PAGE_KEY, "sats", "1"],
       "the old keys are copied to the new names");
    eq(["btc_tracker.key", "btc_tracker.unit", "btc_tracker.hide_amounts"].filter(k => k in storage), [],
       "…and the old keys are gone");
    eq([BT.S.unit, BT.S.hide], ["sats", true], "the copied values are in use");
    check(fetchLog.length > 0 && fetchLog.every(f => f.headers["X-BT-Key"] === PAGE_KEY),
          "the copied page key works for the page's requests");
    storage = { "btc_tracker.unit": "sats", "bradar.unit": "btc",
                "btc_tracker.hide_amounts": "1", "bradar.hide_amounts": "0" };
    BT = boot({ keepStorage: true }); await settle();
    eq([BT.S.unit, BT.S.hide, storage["bradar.unit"], storage["bradar.hide_amounts"]], ["btc", false, "btc", "0"],
       "a key that is already set is not overwritten");
    eq(["btc_tracker.unit", "btc_tracker.hide_amounts"].filter(k => k in storage), [],
       "…and the old keys are dropped all the same");


    // ---- 9. an opened transaction: its amount under a wallet filter ----
    {
      const split = JSON.parse(JSON.stringify(fx("detail_sent")));
      split.txid = "ab".repeat(32);
      split.net = -31000;
      split.nets = [{ wallet: "3r0wrtd9", net: -11000 }, { wallet: "8vjeplfv", net: -20000 }];
      BT = boot({ hash: "#activity" }); await settle();
      routes.unshift([`/api/transactions/${split.txid}`, [200, split]]);
      const amountShown = async wallet => {
        $("act-wallet").value = wallet;
        $("act-wallet").dispatch("change"); await settle();
        G.location.hash = `#activity?tx=${split.txid}`;
        fire("hashchange"); await settle();
        return $("tx-focus").innerHTML;
      };
      const share = await amountShown("8vjeplfv");
      check(share.includes("−0.00 020 000") && !share.includes("0.00 000 000"), "opened transaction: the filtered wallet's share");
      const other = await amountShown("sg6uwpvu");
      check(other.includes("−0.00 031 000") && !other.includes("0.00 000 000"), "opened transaction: a wallet with no share falls back to the transaction's own net");
      const all = await amountShown("");
      check(all.includes("−0.00 031 000"), "opened transaction: no wallet filter shows the transaction's own net");
    }

    // ---- 10. an opened transaction: its status follows a live change ----
    {
      const pid = fx("detail_pending").txid;
      const confirmed = JSON.parse(JSON.stringify(fx("detail_pending")));
      delete confirmed.pending;
      confirmed.height = 130;
      confirmed.time = 1600078000;
      const nextState = n => ({ ...liveState, version: liveState.version + n,
        store_version: liveState.store_version + n, pending_version: liveState.pending_version + n });
      const openPending = async () => {
        BT = boot({ hash: `#activity?tx=${pid}` }); await settle();
        BT.onState(liveState); await settle();
        check($("tx-focus").innerHTML.includes("Pending") && $("tx-focus").innerHTML.includes("replaceable"),
          "an opened pending transaction starts Pending · replaceable");
      };
      // Confirmed while shown: the old detail stays until the fresh one arrives.
      await openPending();
      const held = [];
      routes.unshift([`/api/transactions/${pid}`, () => new Promise(ok => held.push(ok))]);
      BT.onState(nextState(1)); await settle();
      check(held.length === 1, "a live change reads the open transaction again");
      check($("tx-focus").innerHTML.includes("Pending") && $("tx-focus").innerHTML.includes("replaceable"),
        "the old pending detail stays until the answer comes");
      if (held[0]) { held[0]([200, confirmed]); await settle(); }
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "a transaction opened as pending says Confirmed after its block");
      // Confirmed while on another tab: back on Activity, and followed from a link again.
      await openPending();
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(2)); await settle();
      G.location.hash = "#activity"; fire("hashchange"); await settle();
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "a transaction that confirmed on another tab says Confirmed back on Activity");
      await openPending();
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(3)); await settle();
      G.location.hash = `#activity?tx=${pid}`; fire("hashchange"); await settle();
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "a transaction that confirmed on another tab says Confirmed when its link is followed again");
      // Replaced while shown: the page says what opening it shows, then reads again on a change.
      await openPending();
      const detailGets = () => fetchLog.filter(f => f.url === `/api/transactions/${pid}`).length;
      const before = detailGets();
      routes.unshift([`/api/transactions/${pid}`, [404, "transaction not in your stored history, nor pending"]]);
      BT.onState(nextState(4)); await settle();
      check(detailGets() === before + 1, "a change reads the open transaction again once");
      check($("tx-focus").textContent.includes("Couldn't show this transaction: not in your history, nor pending — it may have just confirmed or left the mempool") &&
            !$("tx-focus").innerHTML.includes("replaceable") && !$("tx-focus").innerHTML.includes(">Pending<"),
        "a transaction that left the mempool while open shows the page's not-found message");
      BT.onState(nextState(5)); await settle();
      check(detailGets() === before + 2 && $("tx-focus").textContent.includes("Couldn't show this transaction:"),
        "a later change reads it once again, not in a loop, and keeps the message");
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(6)); await settle();
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "a read after that error recovers");
      // While not Live the server has no pending list: a 404 keeps the detail, and a later read
      // after reconnecting and at the block shows Confirmed.
      await openPending();
      routes.unshift([`/api/transactions/${pid}`, [404, "transaction not in your stored history, nor pending"]]);
      BT.onState({ ...nextState(1), phase: "offline" }); await settle();
      check($("tx-focus").innerHTML.includes("Pending") && $("tx-focus").innerHTML.includes("replaceable"),
        "a dropped connection keeps the pending detail on screen");
      routes.unshift([`/api/transactions/${pid}`, [200, fx("detail_pending")]]);
      BT.onState(nextState(2)); await settle();
      check($("tx-focus").innerHTML.includes("Pending") && $("tx-focus").innerHTML.includes("replaceable"),
        "live again: the pending transaction is read and still pending");
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(3)); await settle();
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "the block after a reconnect says Confirmed");
      // A failed reread leaves the old text, and a later change tries again.
      await openPending();
      routes.unshift([`/api/transactions/${pid}`, [500, "database is locked"]]);
      BT.onState(nextState(7)); await settle();
      check($("tx-focus").innerHTML.includes("Pending") && $("tx-focus").innerHTML.includes("replaceable"),
        "a failed reread leaves the old detail on screen");
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(8)); await settle();
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "…and a later change reads it again and shows the new status");
      // Reread keeps focus, typed editor text and the open editor.
      await openPending();
      const editBtn = tagsIn($("tx-focus").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
      $("tx-focus").click(targetFor(editBtn)); await settle();
      $("lbl-edit-input").value = "Typed note";
      $("lbl-edit-input").dispatch("input");
      $("lbl-edit-input").focus();
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(9)); await settle();
      check(BT.S.edit?.kind === "tx" && BT.S.edit.ref === pid, "a reread leaves an open label editor open");
      check(document.activeElement === $("lbl-edit-input") && $("lbl-edit-input").value === "Typed note",
        "…and keeps its focus and typed text");
      check($("tx-focus").innerHTML.includes(">Confirmed<") && !$("tx-focus").innerHTML.includes("replaceable"),
        "…while the status is read again");
      // A reread keeps the editor's counter, Source field and focus in line with the typed text.
      await openPending();
      const editBtn2 = tagsIn($("tx-focus").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
      $("tx-focus").click(targetFor(editBtn2)); await settle();
      $("lbl-edit-input").value = "Bought #kyc";
      $("lbl-edit-input").dispatch("input");
      await settle();
      $("lbl-edit-source").value = "exchange-a";
      $("lbl-edit-source").dispatch("input");
      $("lbl-edit-source").focus();
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(10)); await settle();
      eq([$("lbl-edit-input").value, $("lbl-edit-count").textContent, $("lbl-edit-source-field").hidden, $("lbl-edit-source").value],
        ["Bought #kyc", "11 / 255", false, "exchange-a"],
        "a reread restores the editor's text, counter and Source field");
      check(document.activeElement === $("lbl-edit-source"), "…and keeps focus in the Source field");
      // A reread keeps the editor's refused-save message with its unsaved text.
      await openPending();
      const editBtn3 = tagsIn($("tx-focus").innerHTML, (n, a) => n === "button" && a["data-label-act"] === "edit")[0];
      $("tx-focus").click(targetFor(editBtn3)); await settle();
      $("lbl-edit-input").value = "Unsaved";
      $("lbl-edit-input").dispatch("input");
      routes.unshift(["/api/labels", [500, "database is locked"]]);
      $("tx-focus").click(targetFor(tagsIn($("tx-focus").innerHTML,
        (n, a) => n === "button" && a["data-label-act"] === "save")[0])); await settle();
      check($("lbl-edit-error").textContent.includes("database is locked"),
        "a refused save shows its message in the editor");
      const errBox = $("tx-focus");
      const errDesc = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(errBox), "innerHTML");
      Object.defineProperty(errBox, "innerHTML", { configurable: true,
        get() { return errDesc.get.call(this); },
        set(v) { errDesc.set.call(this, v); $("lbl-edit-error").textContent = ""; $("lbl-edit-error").hidden = true; } });
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(11)); await settle();
      eq([$("lbl-edit-input").value, $("lbl-edit-error").textContent, $("lbl-edit-error").hidden],
        ["Unsaved", "database is locked", false], "a reread keeps the refused-save message with the editor's text");
      // Switching to another label's editor opens that label's own text.
      const other = JSON.parse(JSON.stringify(fx("detail_sent")));
      other.txid = "cd".repeat(32);
      BT = boot({ hash: "#activity" }); await settle();
      BT.onState(liveState); await settle();
      routes.unshift([`/api/transactions/${other.txid}`, [200, other]]);
      G.location.hash = `#activity?tx=${other.txid}`; fire("hashchange"); await settle();
      const labelBtn = kind => tagsIn($("tx-focus").innerHTML,
        (n, a) => n === "button" && a["data-label-act"] === "edit" && a["data-kind"] === kind)[0];
      $("tx-focus").click(targetFor(labelBtn("tx"))); await settle();
      $("lbl-edit-input").value = "Typed for the transaction";
      $("tx-focus").click(targetFor(labelBtn("output"))); await settle();
      check($("lbl-edit-input").value === "" && BT.S.edit?.kind === "output",
        "another label's editor opens with its own text");
      // Keyboard focus on a later note's Why? stays on that note across a reread.
      await openPending();
      const noteBox = $("tx-focus");
      const s1 = document.createElement("summary"), s2 = document.createElement("summary");
      s2.focus();
      noteBox.contains = () => true;
      noteBox.getElementsByTagName = tag => tag === "SUMMARY" ? [s1, s2] : [];
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(12)); await settle();
      check(document.activeElement === s2, "a reread keeps focus on the same note's Why?");
      // A reread restores the scroll position when swapping the focus box resets it.
      await openPending();
      const box = $("tx-focus");
      const desc = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(box), "innerHTML");
      Object.defineProperty(box, "innerHTML", { configurable: true,
        get() { return desc.get.call(this); },
        set(v) { desc.set.call(this, v); G.scrollX = 0; G.scrollY = 0; } });
      G.scrollX = 15; G.scrollY = 240;
      routes.unshift([`/api/transactions/${pid}`, [200, confirmed]]);
      BT.onState(nextState(11)); await settle();
      check(G.scrollX === 15 && G.scrollY === 240, "a reread restores the scroll position");
      G.scrollX = 0; G.scrollY = 0;
    }

    // ---- a reread sent before a label save answers after it ----
    {
      const d = JSON.parse(JSON.stringify(fx("detail_sent"))); d.txid = "ab".repeat(32);
      const named = t => ({ ...d, labels: { ...(d.labels || {}), tx: t,
        inputs: d.labels?.inputs ?? d.inputs.map(() => null), outputs: d.labels?.outputs ?? d.outputs.map(() => null) } });
      const url = `/api/transactions/${d.txid}`;
      const btn = act => tagsIn($("tx-focus").innerHTML,
        (n, a) => n === "button" && a["data-label-act"] === act && a["data-kind"] === "tx")[0];
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      routes.unshift([url, [200, named("Old name")]]);
      routes.unshift(["/api/labels", (u, o) => [200, { label: JSON.parse(o.body).label }]]);
      G.location.hash = `#activity?tx=${d.txid}`; fire("hashchange"); await settle();
      $("tx-focus").click(targetFor(btn("edit"))); await settle();
      const held = [];
      routes.unshift([url, () => new Promise(ok => held.push(ok))]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check(held.length === 1, "a reread is on its way when the label is saved");
      routes.unshift([url, [200, named("New name")]]);
      $("lbl-edit-input").value = "New name";
      $("tx-focus").click(targetFor(btn("save"))); await settle();
      if (held[0]) { held[0]([200, named("Old name")]); await settle(); }
      check($("tx-focus").innerHTML.includes("New name") && !$("tx-focus").innerHTML.includes("Old name"),
        "the saved label stays when an older reread answers last");
    }

    // ---- the same transaction opened from a link and expanded in the list ----
    {
      const pid = fx("detail_pending").txid, url = `/api/transactions/${pid}`;
      const st = (n, o = {}) => ({ ...liveState, version: liveState.version + n, ...o });
      const row = () => $("tx-list").innerHTML.split(`id="txd-${pid}"`)[1]?.slice(0, 80) ?? "";
      for (const [name, reply, state] of [
        ["not Live", [404, "x"], st(1, { phase: "offline" })],
        ["a failed read", [500, "database is locked"], st(1, { store_version: liveState.store_version + 1 })]]) {
        BT = boot({ hash: `#activity?tx=${pid}` }); await settle(); BT.onState(liveState); await settle();
        const b = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === pid)[0];
        $("tx-list").click(targetFor(b)); await settle();
        BT.renderAll(); await settle();
        check(row() && !row().includes("Loading"), `${name}: the open list row starts with its detail`);
        routes.unshift([url, reply]);
        BT.onState(state); await settle();
        BT.renderAll(); await settle();
        check(row() && !row().includes("Loading"), `${name}: the open list row keeps its detail`);
        check($("tx-focus").innerHTML.includes("replaceable"), `${name}: the opened transaction keeps its detail`);
      }
    }

    // ---- a change on another tab, then the list can't be loaded ----
    {
      const id = fx("detail_sent").txid;
      const row = () => $("tx-list").innerHTML.split(`id="txd-${id}"`)[1]?.slice(0, 80) ?? "";
      BT = boot({ hash: "#activity" }); await settle(); BT.onState(liveState); await settle();
      const b = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === id)[0];
      $("tx-list").click(targetFor(b)); await settle();
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      routes.unshift(["/api/transactions", [500, "database is locked"]]);
      G.location.hash = "#activity"; fire("hashchange"); await settle();
      BT.renderAll(); await settle();
      check(row() && !row().includes("Loading"), "off tab: an open list row keeps its detail when the list can't be loaded");
    }

    // ---- the portfolio answers while the opened transaction is being read again ----
    for (const [name, reply] of [["the answer comes", () => [200, fx("detail_pending")]], ["the read fails", () => [500, "database is locked"]]]) {
      const pid = fx("detail_pending").txid, held = [];
      const row = () => $("tx-list").innerHTML.split(`id="txd-${pid}"`)[1]?.slice(0, 80) ?? "";
      BT = boot({ hash: `#activity?tx=${pid}` }); await settle(); BT.onState(liveState); await settle();
      const b = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === pid)[0];
      $("tx-list").click(targetFor(b)); await settle();
      BT.renderAll(); await settle();
      check(row() && !row().includes("Loading"), `${name}: the open list row starts with its detail`);
      routes.unshift([`/api/transactions/${pid}`, () => new Promise(ok => held.push(ok))]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      check(row() && !row().includes("Loading"), `${name}: a redraw during the read keeps the open list row's detail`);
      if (held[0]) { held[0](reply()); await settle(); }
      check(row() && !row().includes("Loading"), `${name}: the open list row isn't left on Loading`);
    }

    // ---- the opened transaction's read fails after the list has loaded: its closed row reads afresh ----
    {
      const pid = fx("detail_pending").txid, url = `/api/transactions/${pid}`, held = [];
      BT = boot({ hash: `#activity?tx=${pid}` }); await settle(); BT.onState(liveState); await settle();
      routes.unshift([url, () => new Promise(ok => held.push(ok))]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle();
      if (held[0]) { held[0]([500, "database is locked"]); await settle(); }
      routes.unshift([url, [200, fx("detail_pending")]]);
      const gets = () => fetchLog.filter(f => f.url === url).length, before = gets();
      const b = tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && a["data-tx"] === pid)[0];
      $("tx-list").click(targetFor(b)); await settle();
      check(gets() === before + 1, "a row opened after a failed reread asks for its detail");
    }

    // ---- 11. Overview loads: the chart and recent list keep the newer answer ----
    {
      const stateN = n => ({ ...liveState, version: liveState.version + n, store_version: liveState.store_version + n });
      // The chart: one /api/history request at a time, one more after it when a change came.
      const hist0 = fx("history");
      const histOld = JSON.parse(JSON.stringify(hist0));
      const histNew = JSON.parse(JSON.stringify(hist0));
      histNew[histNew.length - 1][1] = 60000;
      const heldHist = [];
      BT = boot({ hash: "#overview" }); await settle();
      BT.onState(liveState); await settle();
      routes.unshift(["/api/history", () => new Promise(ok => heldHist.push(ok))]);
      BT.onState(stateN(1)); await settle();
      BT.onState(stateN(2)); await settle();
      check(heldHist.length === 1, "two chart changes while a load runs ask once, then once more after it");
      if (heldHist.length === 1) {
        heldHist[0]([200, histOld]); await settle();
        check(heldHist.length === 2, "the one more chart request starts after the first answer");
        heldHist[1]([200, histNew]); await settle();
      } else if (heldHist.length > 1) {
        heldHist[heldHist.length - 1]([200, histNew]); await settle();
        heldHist[heldHist.length - 2]([200, histOld]); await settle();
      }
      check(JSON.stringify(BT.S.history) === JSON.stringify(histNew) && $("chart").innerHTML.includes(asBtc(60000)),
        "the chart keeps the newer answer whichever order they arrive in");
      // The recent list: the same rule for /api/transactions?limit=5.
      const recent0 = JSON.parse(JSON.stringify(fx("tx_recent")));
      const recentOld = JSON.parse(JSON.stringify(recent0));
      const recentNew = JSON.parse(JSON.stringify(recent0));
      recentOld.items[0].net = -31000;
      recentNew.items[0].net = -41000;
      const heldRecent = [];
      BT = boot({ hash: "#overview" }); await settle();
      BT.onState(liveState); await settle();
      routes.unshift(["/api/transactions?limit=5", () => new Promise(ok => heldRecent.push(ok))]);
      BT.onState(stateN(3)); await settle();
      BT.onState(stateN(4)); await settle();
      check(heldRecent.length === 1, "two recent-list changes while a load runs ask once, then once more after it");
      if (heldRecent.length === 1) {
        heldRecent[0]([200, recentOld]); await settle();
        check(heldRecent.length === 2, "the one more recent request starts after the first answer");
        heldRecent[1]([200, recentNew]); await settle();
      } else if (heldRecent.length > 1) {
        heldRecent[heldRecent.length - 1]([200, recentNew]); await settle();
        heldRecent[heldRecent.length - 2]([200, recentOld]); await settle();
      }
      check(BT.S.recent.items[0].net === -41000 && $("recent").innerHTML.includes("−0.00 041 000"),
        "the recent list keeps the newer answer whichever order they arrive in");
    }

    // ---- focus on overview controls whose words change (stable ids) ----
    {
      const p0 = JSON.parse(JSON.stringify(fx("portfolio_live")));
      BT = boot({ hash: "#overview", p: p0 }); await settle(); BT.onState(liveState); await settle(); await settle();
      const wcard = $("wcard-3r0wrtd9");
      wcard.focus();
      const p1 = JSON.parse(JSON.stringify(p0));
      p1.wallets[0].confirmed = 99000; p1.total_confirmed = 100500;
      routes.unshift(["/api/portfolio/stored", [200, p1]]);
      BT.onState({ ...liveState, version: liveState.version + 1, store_version: liveState.store_version + 1 }); await settle(); await settle();
      check(document.activeElement === wcard && wcard.isConnected && $("wallet-cards").textContent.includes(asBtc(99000)),
            "a block that changes a wallet card's balance keeps the focus on that card");

      const rec0 = JSON.parse(JSON.stringify(fx("tx_recent")));
      BT = boot({ hash: "#overview", recent: rec0 }); await settle(); BT.onState(liveState); await settle(); await settle();
      const ptx = rec0.pending[0];
      const prow = $(`recent-tx-${ptx.txid}`);
      prow.focus();
      const rec1 = JSON.parse(JSON.stringify(rec0));
      const moved = rec1.pending.shift();
      rec1.items.unshift({ source: "onchain", txid: moved.txid, height: 141, time: 1793565200, type: moved.type,
        net: moved.net, fee: moved.fee, fee_shared: moved.fee_shared, vsize: moved.vsize, wallets: moved.wallets });
      routes.unshift(["/api/transactions?limit=5", [200, rec1]]);
      BT.onState({ ...liveState, version: liveState.version + 2, store_version: liveState.store_version + 1 }); await settle(); await settle();
      const confirmedRow = ($("recent").innerHTML.split(`id="recent-tx-${ptx.txid}"`)[1] || "").split("</a>")[0];
      check(document.activeElement === prow && prow.isConnected && confirmedRow.includes("Sent") &&
            confirmedRow.includes(asBtc(20000)) && !confirmedRow.includes("Pending · first seen"),
            "a pending recent row that confirms keeps the focus on the same row");

      BT = boot({ hash: "#overview", recent: rec0 }); await settle(); BT.onState(liveState); await settle(); await settle();
      const plink = $("pending-callout-link");
      plink.focus();
      const rec2 = JSON.parse(JSON.stringify(rec0));
      rec2.pending.push({ ...rec0.pending[0], txid: "ab".repeat(32), net: -5000, first_seen: 1793565200 });
      routes.unshift(["/api/transactions?limit=5", [200, rec2]]);
      BT.onState({ ...liveState, version: liveState.version + 3, store_version: liveState.store_version + 1 }); await settle(); await settle();
      check(document.activeElement === plink && plink.isConnected && $("pending-callout").textContent.includes("5 pending transactions"),
            "a pending count change keeps the focus on the pending line");
    }

    // ---- 12. the reason an offline or stopped engine gives is printed as text ----
    {
      const stopped = (phase, error, extra = {}) => ({ ...liveState, phase, tip: null, checked_tip: null, retry_at: 1, error, ...extra });
      const cases = [
        ["offline", stopped("offline", "could not reach the tor proxy at 127.0.0.1:9050: Connection refused")],
        ["stopped", stopped("failed", "internal error: <b>boom</b>")],
        ["paused", stopped("too_many_addresses", "your wallets need more watched addresses than this app supports (20,000)", { address_limit: 20000 })],
      ];
      const count = (s, what) => s.split(what).length - 1;
      BT = boot({ hash: "#overview", recent: { ...fx("tx_recent"), pending: [], pending_available: false } });
      await settle();
      for (const [name, st] of cases) {
        sources[0].emit("state", st); await settle();
        const callout = $("pending-callout");
        check(!callout.hidden && callout.textContent.includes("Pending transactions unavailable while offline.") &&
              count(callout.textContent, st.error) === 1,
              `${name}: Overview prints the reason once under the pending line`);
        check(!callout.innerHTML.includes("<b>boom</b>"), `${name}: the reason is escaped on Overview`);
      }
      G.location.hash = "#settings"; fire("hashchange"); await settle();
      $("sub-node").click(); await settle();
      for (const [name, st] of cases) {
        sources[0].emit("state", st); await settle();
        check(!$("c-reason").hidden && $("c-reason").textContent === st.error,
              `${name}: Settings → Node prints the reason`);
      }
      sources[0].emit("state", liveState); await settle();
      check($("c-reason").hidden && $("c-reason").textContent === "", "Live: the reason disappears from Settings → Node");
      G.location.hash = "#overview"; fire("hashchange"); await settle();
      check(!cases.some(([, st]) => $("pending-callout").textContent.includes(st.error)),
            "Live: the reason disappears from Overview");
      const INDEX = readFile(`${root}/src/web/index.html`);
      const summary = INDEX.slice(INDEX.indexOf('id="c-summary-box"'), INDEX.indexOf('id="c-form"'));
      check(summary.includes('id="c-change"') && summary.indexOf('id="c-reason"') > summary.indexOf('id="c-change"'),
            "Settings → Node puts the reason after Change, so the button stays on the summary line");
      const CSS = readFile(`${root}/src/web/app.css`);
      check(/\.callout-note \{[^}]*overflow-wrap: anywhere/.test(CSS) &&
            /\.summary \.hint \{[^}]*overflow-wrap: anywhere/.test(CSS),
            "long unbroken reasons wrap in the pending callout and Settings → Node");
    }

    // ---- 13. the offline status and "ago" lines change in 10-second steps under a minute ----
    {
      const view = { phase: "offline", tip: null, retry_at: 1e9, last_contact: 1000 };
      const texts = new Set();
      for (let s = 1; s < 60; s++) texts.add(BT.pillModel(view, 1000 + s, false).text);
      check(texts.size === 6, `the pill says ${texts.size} different texts in the first minute offline`);
      const at = s => BT.pillModel(view, 1000 + s, false).text;
      check(at(5).includes("last contact a few seconds ago") && at(12).includes("last contact 10 s ago") &&
            at(47).includes("last contact 40 s ago") && at(60).includes("last contact 1 min ago"),
            "the pill reads 'a few seconds ago', then 10-second steps, then minutes");
      check(BT.pillModel({ ...view, last_contact: 1000 }, 1001, false).text ===
            BT.pillModel({ ...view, last_contact: 1000 }, 1009, false).text,
            "the status text stays the same in the first ten seconds");
      const ln = BT.lnStatusModel({ state: "offline", retry_at: 1e9, last_contact: 1000 }, 1000 + 12);
      check(ln.note.includes("last contact 10 s ago"), "the Lightning line shares the same 10-second steps");
    }
