    // ---- Lightning (D45): the tab, the Overview card, the unified total, Settings ----
    const lnFx = fx("lightning");
    // No node: no card, no split, the tab invites to connect.
    BT = boot({ hash: "#overview" }); await settle();
    check($("ln-overview").hidden && $("hero-split").hidden, "no Lightning node: no Overview card and no split total");
    check(fetchLog.some(f => f.url === "/api/lightning"), "the page asks for the Lightning state at start");
    G.location.hash = "#lightning"; fire("hashchange"); await settle();
    check(!$("view-lightning").hidden && $("tab-lightning").getAttribute("aria-current") === "page", "the Lightning tab shows");
    eq(document.title, "Lightning · B-Radar", "its title");
    check($("ln-status").textContent.includes("No Lightning node connected") && $("ln-body").innerHTML.includes("Open Settings → Node"),
      "not configured: says so, with the way to Settings");
    check($("ln-body").textContent.includes("LND or Core Lightning") && $("ln-body").textContent.includes("macaroon or rune"),
      "not configured: names both node kinds and their read-only credentials");
    $("ln-body").click(targetFor(tagsIn($("ln-body").innerHTML, (n, a) => n === "button" && "data-ln-settings" in a)[0])); await settle();
    check(G.location.hash === "#settings" && !$("set-node").hidden && document.activeElement === $("ln-link"), "…which opens Settings → Node at the first step");

    // A connected node.
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    sources[0].emit("state", liveState); await settle();
    const onchain = portfolio.total_confirmed, lnOwned = lnFx.balance.owned;
    check($("total").innerHTML.includes(asBtc(onchain + lnOwned)), "the total is on-chain + Lightning");
    const split = $("hero-split").innerHTML;
    check(!$("hero-split").hidden && split.includes(`On-chain <span class="amt">${asBtc(onchain)}`) && split.includes(`Lightning <span class="amt">${asBtc(lnOwned)}`),
      "the split under the total: on-chain and Lightning");
    const card = $("ln-card").innerHTML;
    check(!$("ln-overview").hidden && card.includes("fake-node") && card.includes("Connected · block 140") &&
          card.includes(`${asSats(lnFx.balance.local)}</span> <span class="unit">sats</span>`) && card.includes(asSats(lnFx.balance.remote)) &&
          !card.includes(asBtc(lnFx.balance.local)) && card.includes("3 channels") &&
          card.includes('href="#lightning"'), "the Overview card: node, state, can send / receive in sats (the switch says BTC), channels, a link");
    check(!$("pill-text").textContent.includes("Lightning") && !card.includes('id="pill'), "no second header pill: the state is on the card");
    G.location.hash = "#lightning"; fire("hashchange"); await settle();
    const lb = $("ln-body").innerHTML;
    eq($("ln-status").textContent.startsWith("Connected · block 140"), true, "the status line: connected at the node's block");
    check(lb.includes("peer-alpha") && lb.includes("peer-bravo") && lb.includes(">inactive<") && lb.includes(">private<"),
      "channels: peers, inactive and private marked");
    check(lb.includes('class="ln-bar-local" width="') && !lb.includes("style="), "local/remote bars are SVG geometry");
    check(lb.includes("Force-closing") && lb.includes("swept in 42 blocks") && lb.includes("Opening"), "pending: opening and force-closing with its wait");
    check(lb.includes("Closed channels") && lb.includes("Closed together") && lb.includes("Force-closed by the peer"), "closed channels, in words");
    check(lb.includes("0.18.4-beta") && lb.includes("mainnet") && lb.includes("2 active · 1 inactive · 2 pending"), "the node's facts");
    // D58: every Lightning amount outside the Activity feed is in sats, whatever the switch.
    const LN_SHOWN = [lnFx.balance.local, lnFx.balance.remote, lnFx.balance.pending_open_local,
      ...lnFx.channels.flatMap(c => [c.capacity, c.local, c.remote]),
      ...lnFx.pending.channels.flatMap(c => [c.capacity, c.local, c.limbo]), lnFx.pending.total_limbo,
      ...lnFx.closed.flatMap(c => [c.capacity, c.settled])].filter(v => v > 0);
    check(LN_SHOWN.every(v => lb.includes(`<span class="amt">${asSats(v)}</span> <span class="unit">sats</span>`)) &&
          LN_SHOWN.every(v => !lb.includes(asBtc(v))) && !lb.includes('<span class="unit">BTC</span>'),
      "the Lightning tab: balance, channels, opening and closing, closed — all in sats while the switch says BTC");
    $("unit-sats").click(); await settle();
    check($("ln-body").innerHTML === lb, "…and the same with the switch on sats");
    $("unit-btc").click(); await settle();

    // Hide amounts masks every Lightning amount, and the bars (they show the split).
    const LN_AMOUNTS = [lnFx.balance.local, lnFx.balance.remote, lnFx.balance.pending_open_local, onchain + lnOwned,
      ...lnFx.channels.flatMap(c => [c.capacity, c.local, c.remote]),
      ...lnFx.pending.channels.flatMap(c => [c.capacity, c.local, c.limbo]), lnFx.pending.total_limbo,
      ...lnFx.closed.flatMap(c => [c.capacity, c.settled])].filter(v => v > 0);
    // (Toggled on Lightning; Overview, hidden meanwhile, is right once it is shown — D47.)
    const toTab = async t => { G.location.hash = `#${t}`; fire("hashchange"); await settle(); };
    $("hide-toggle").click(); await settle();
    const lnHidden = $("ln-body").innerHTML;
    await toTab("overview");
    const hiddenText = [lnHidden, $("ln-card").innerHTML, $("hero-split").innerHTML, $("total").innerHTML].join(" ");
    check(LN_AMOUNTS.every(v => !hiddenText.includes(asBtc(v))) && !hiddenText.includes("ln-bar-local"), "Hide amounts: no Lightning amount in BTC, no bar");
    $("unit-sats").click(); await settle();
    await toTab("lightning");
    const hiddenSats = [$("ln-body").innerHTML, $("ln-card").innerHTML, $("hero-split").innerHTML].join(" ");
    check(LN_AMOUNTS.every(v => !hiddenSats.includes(asSats(v))) && hiddenSats.includes("amount hidden"), "…nor in sats");
    $("hide-toggle").click(); $("unit-btc").click(); await settle();

    // The stream's `lightning` event re-reads the state.
    const lnBefore = fetchLog.filter(f => f.url === "/api/lightning").length;
    sources[0].emit("lightning", lnFx.version + 1); await settle();
    eq(fetchLog.filter(f => f.url === "/api/lightning").length, lnBefore + 1, "event: lightning → GET /api/lightning");

    // States: offline / refused / syncing are amber (warn), never the error red.
    const now = 1_800_000_000;
    const off = BT.lnStatusModel({ ...lnFx, state: "offline", retry_at: now + 30, last_contact: now - 120, error: "tor: host unreachable" }, now);
    check(off.tone === "warn" && off.text === "Offline — retrying in 30 s" && off.note.includes("last contact 2 min ago") && off.note.includes("host unreachable"),
      "offline: retrying, the last contact, the reason");
    const refused = BT.lnStatusModel({ ...lnFx, state: "refused", error: "Your node refused the macaroon: … lncli bakemacaroon …" }, now);
    check(refused.tone === "warn" && refused.text === "Macaroon refused" && refused.note.includes("bakemacaroon"), "refused: amber, with the reason");
    const refusedRune = BT.lnStatusModel({ ...lnFx, kind: "cln", state: "refused", error: "Your node refused the rune: … Create a new one: lightning-cli createrune …" }, now);
    check(refusedRune.tone === "warn" && refusedRune.text === "Rune refused" && refusedRune.note.includes("rune") && refusedRune.note.includes("lightning-cli createrune"),
      "Core Lightning refused: Rune refused, amber, with the rune reason");
    eq(BT.lnStatusModel({ ...lnFx, state: "syncing" }, now).tone, "warn", "syncing: amber");
    eq(BT.lnStatusModel({ ...lnFx, state: "connecting" }, now).text, "Connecting to your Lightning node…", "connecting");
    const css = readFile(`${root}/src/web/app.css`);
    check(/\.ln-status\.t-warn \{[^}]*var\(--pending\)/.test(css) && !/\.ln-[\w-]*[^{]*\{[^}]*var\(--bad\)/.test(css),
      "the warning tone is amber in the CSS, and no Lightning rule uses the error red");
    BT = boot({ hash: "#lightning", ln: { ...lnFx, state: "offline", retry_at: nowSecJS() + 60, error: "tor: host unreachable" } }); await settle();
    check($("ln-status").className.includes("t-warn") && !$("ln-status").className.includes("fail") && $("ln-body").innerHTML.includes("peer-alpha"),
      "offline: the status line is amber and the last data stays");
    // A feature the macaroon doesn't allow says so.
    const subset = { ...lnFx, channels: null, unavailable: [{ feature: "channels", reason: "Your macaroon doesn't allow ListChannels, so this isn't shown." }] };
    BT = boot({ hash: "#lightning", ln: subset }); await settle();
    check($("ln-body").textContent.includes("doesn't allow ListChannels"), "a call the macaroon doesn't allow: its section says so");
    const subsetCln = { ...lnFx, kind: "cln", channels: null, unavailable: [{ feature: "channels", reason: "Your rune doesn't allow listpeerchannels, so this isn't shown." }] };
    BT = boot({ hash: "#lightning", ln: subsetCln }); await settle();
    check($("ln-body").textContent.includes("Your rune doesn't allow listpeerchannels"), "a call the rune doesn't allow: its section says so in rune words");
    // Node text is escaped everywhere.
    const hostileLn = JSON.parse(JSON.stringify(lnFx));
    hostileLn.node.alias = "<img src=x onerror=alert(1)>";
    hostileLn.channels[0].peer_alias = "<b>peer</b>";
    BT = boot({ hash: "#lightning", ln: hostileLn }); await settle();
    G.location.hash = "#overview"; fire("hashchange"); await settle();
    const esc1 = $("ln-card").innerHTML;
    G.location.hash = "#lightning"; fire("hashchange"); await settle();
    const esc2 = $("ln-body").innerHTML;
    check(!esc1.includes("<img") && !esc2.includes("<img") && !esc2.includes("<b>peer") && esc2.includes("&lt;b&gt;peer"), "aliases are escaped");
    // A Core Lightning force close by us: the locked amount is approximate and marked so,
    // with when it unlocks — LND's exact amount above keeps its wording (no note).
    check(!lb.includes("approximate"), "LND's force-close amount is exact");
    const clnFx = JSON.parse(JSON.stringify(lnFx));
    const forcedCln = clnFx.pending.channels.find(c => c.kind === "force_closing");
    forcedCln.approximate = true;
    BT = boot({ hash: "#lightning", ln: clnFx }); await settle();
    const clnLb = $("ln-body").innerHTML;
    check(clnLb.includes("swept in 42 blocks") && clnLb.includes("On its way back</span>") &&
          clnLb.includes("(approximate — fees and pending HTLCs aren't counted)"),
      "CLN force close: the locked amount is marked approximate, with its wait");
    forcedCln.blocks_til_maturity = 0;
    BT = boot({ hash: "#lightning", ln: clnFx }); await settle();
    check($("ln-body").innerHTML.includes("your funds can be swept now") && !$("ln-body").innerHTML.includes("in 0 blocks"),
      "an unlock height already passed: sweepable now");
    // Core Lightning close causes are labelled as causes, an unknown height says block unknown,
    // and an unknown pending state shows its state name.
    const clnClosed = JSON.parse(JSON.stringify(lnFx));
    const closedBase = clnClosed.closed[0];
    clnClosed.closed = [
      { ...closedBase, close_type: "CLOSED_BY_YOU" },
      { ...closedBase, close_type: "CLOSED_BY_PEER" },
      { ...closedBase, close_type: "CLOSED_AFTER_PROTOCOL_ERROR", close_height: null },
      { ...closedBase, close_type: "CLOSED_ONCHAIN" },
      { ...closedBase, close_type: "CLOSED" },
    ];
    clnClosed.pending.channels.push({ ...lnFx.pending.channels[1], kind: "unknown", state: "FUTURE_STATE",
      blocks_til_maturity: null, limbo: 0, approximate: false });
    BT = boot({ hash: "#lightning", ln: clnClosed }); await settle();
    const clnState = $("ln-body").innerHTML;
    check(clnState.includes("Closed by you") && clnState.includes("Closed by the peer") &&
          clnState.includes("Closed after a protocol error") && clnState.includes("Closed on-chain while offline") &&
          clnState.includes("ln-flags\">Closed · block") && clnState.includes("block unknown") && !clnState.includes("block null"),
      "CLN closed channels: the cause's words and block unknown for an unknown height");
    check(clnState.includes("Unknown (FUTURE_STATE)"), "an unknown pending state shows its state name");

    // ---- Lightning payments (D46) in the Activity feed (D58): one home for payments ----
    const feedLn = fx("feed_lightning");
    eq([BT.lnSatsText(120500250), BT.lnSatsText(1234567), BT.lnSatsText(25000000), BT.lnSatsText(1), BT.lnSatsText(0)],
      ["120,500.250", "1,234.567", "25,000", "0.001", "0"], "msat as sats: decimals only for leftover msat");
    // Activity follows the unit switch for Lightning too: msat as three more decimals, no float.
    BT.S.unit = "btc";
    eq([BT.msatText(120500250), BT.msatText(25000000), BT.msatText(1), BT.msatText(2100000, "+")],
      ["0.00 120 500 250", "0.00 025 000", "0.00 000 000 001", "+0.00 002 100"], "msat in BTC: the leftover msat as one more group");
    BT.S.unit = "sats";
    eq([BT.msatText(120500250), BT.msatText(25000000), BT.msatText("100000000000000001")],
      ["120,500.250", "25,000", "100,000,000,000,000.001"], "…in sats: three decimals; exact past 2^53 (BigInt)");
    BT.S.unit = "btc";
    eq(BT.txQuery("", "sent", null, "", "lightning", true), "?type=sent&source=lightning&failed=1", "the feed's query: source and failed");
    eq(BT.txQuery("", "", null, "", "all", false), "", "…All is the default, left out");
    eq([BT.parseHash("#activity?source=lightning").source, BT.parseHash("#activity").source, BT.parseHash("#activity?source=x").source,
        BT.parseHash(`#activity?tx=${"ab".repeat(32)}`).source], ["lightning", "all", "all", null], "#activity?source=… names the source");

    // Overview: the card keeps balance and channels, no list of payments; Recent activity is the merged feed.
    const merged = { ...fx("tx_recent"), items: [feedLn.items[2], ...fx("tx_recent").items].slice(0, 5) };
    BT = boot({ hash: "#overview", ln: lnFx, recent: merged }); await settle();
    const card2 = $("ln-card").innerHTML;
    check(!card2.includes("ln-latest") && !card2.includes("Move to the savings channel") && card2.includes("3 channels"), "the Overview card: no payments list");
    const rec = $("recent").innerHTML;
    check(rec.includes('href="#activity?source=lightning"') && rec.includes("To yourself") && rec.includes(">Lightning<") &&
          (rec.match(/<li>/g) || []).length === 5, "Recent activity: the feed's first 5, a Lightning row opening Activity's Lightning rows");

    // The Lightning tab: no Payments list, a line to Activity.
    G.location.hash = "#lightning"; fire("hashchange"); await settle();
    const pb = $("ln-body").innerHTML;
    check(!fetchLog.some(f => f.url.startsWith("/api/lightning/payments")), "the Lightning tab reads no payments list");
    const balCard = pb.slice(pb.indexOf("<h2>Balance</h2>"), pb.indexOf("<h2>Channels</h2>"));
    check(pb.includes('href="#activity?source=lightning"') && balCard.includes("Payments and invoices → Activity") && !pb.includes("ln-pay ") &&
          !pb.includes("<h2>Payments</h2>") && (balCard.match(/<section/g) || []).length === 1,
      "no Payments card: one line under Balance, in the same card, to Activity");

    // Activity, Lightning only.
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, feedLn]]);
    G.location.hash = "#activity?source=lightning"; fire("hashchange"); await settle();
    eq(fetchLog[fetchLog.length - 1].url, "/api/transactions?source=lightning", "#activity?source=lightning asks the feed for Lightning");
    let ab = $("tx-list").innerHTML;
    check(!$("act-source").hidden && $("act-source").innerHTML.includes('data-source="lightning" aria-pressed="true"'), "the source filter, Lightning pressed");
    eq((ab.match(/<li class="tx ln-tx/g) || []).length, feedLn.items.length + feedLn.waiting.length, "every row, and the unpaid invoice");
    check(ab.indexOf("Waiting to be paid") < ab.indexOf("In flight") && ab.includes("Invoice 43 — design work") && ab.includes("expires ") &&
          ab.indexOf('<h2 class="group">Pending</h2>') < ab.indexOf("Waiting to be paid"), "Pending: the unpaid invoice with its expiry");
    check(ab.includes("+0.00 100 000<") && ab.includes("−0.00 120 500 250<") && ab.includes("+ fee 15.410 sats") && ab.includes("+ fee 3 sats"),
      "amounts follow the unit (BTC, msat as extra decimals); fees stay in sats and carry a +");
    check(ab.includes("to peer-alpha") && ab.includes(`<code title="02${"77".repeat(32)}">`), "sent: the peer's alias, else the short key");
    check(ab.includes("To yourself") && ab.includes("Move to the savings channel") && ab.includes("+ fee 12 sats") &&
          !/class="tx-amt self"><span class="ln-amt"><span class="amt">[+−]/.test(ab), "to yourself: one row, the memo, no sign");
    check(ab.includes('<span class="tag pend">In flight</span>') && !ab.includes("fee 0 sats"), "in flight: an amber tag, no fee yet");
    check(/class="tx-sub">Keysend · [A-Z][a-z]{2} \d/.test(ab), "a keysend receipt without sender text reads Keysend, then the time");
    check(ab.includes("1 failed Lightning payment · ") && ab.includes("data-ln-failed") && !ab.includes("Failed payment"), "failed: counted, hidden");
    check(!/class="[^"]*\bbad\b/.test(ab), "no error red in the list");
    // An unknown amount is blank, never 0; a real zero still shows 0.
    const lnAmountCell = (status, amount_msat) => {
      const html = BT.lnTxRowHTML({ kind: "sent", status, amount_msat, fee_msat: 0, destination: null, time: 1700000000 });
      const m = /<span class="ln-amt">([\s\S]*?)<\/span>\s*<\/span>/.exec(html);
      return m ? m[1] : "";
    };
    check(!/\d/.test(lnAmountCell("in_flight", null)) && !/\d/.test(lnAmountCell("failed", null)),
      "an unknown amount is blank, never 0");
    check(/\b0\b/.test(lnAmountCell("in_flight", 0)), "a known zero still shows 0");
    $("unit-sats").click(); await settle();
    ab = $("tx-list").innerHTML;
    check(ab.includes("+100,000<") && ab.includes("−120,500.250<") && ab.includes("+ fee 15.410 sats"), "…and in sats");
    $("unit-btc").click(); await settle();
    // Failed: shown on request, muted and unsigned; the focus stays on the switch.
    const failedRow = { source: "lightning", amount_msat: 50000000, cursor: "1:p:2", destination: null, fee_msat: 0, keysend: false, kind: "sent",
      memo: null, status: "failed", time: 1763000000 };
    routes.unshift([/^\/api\/transactions\?source=lightning&failed=1$/, [200, { ...feedLn, items: [failedRow], next_cursor: "l:1:p:2" }]]);
    const txBtn = (attr, val) => tagsIn($("tx-list").innerHTML, (n, a) => n === "button" && (val === undefined ? attr in a : a[attr] === val))[0];
    $("tx-list").click(targetFor(txBtn("data-ln-failed"))); await settle();
    eq(fetchLog[fetchLog.length - 1].url, "/api/transactions?source=lightning&failed=1", "show: failed=1");
    ab = $("tx-list").innerHTML;
    check(ab.includes('<li class="tx ln-tx ln-failed">') && ab.includes("Failed payment") && ab.includes('class="tx-amt failed"><span class="ln-amt"><span class="amt">0.00 050 000<'),
      "a failed payment: muted, no amount sign");
    check(ab.includes(">hide</button>") && document.activeElement === $("tx-failed-btn"), "…the switch says hide and keeps the focus");
    routes.unshift([/before=l%3A1%3Ap%3A2/, [200, { ...feedLn, items: [feedLn.items[5]], next_cursor: null, waiting: undefined, failed_count: undefined }]]);
    $("tx-more").click(); await settle();
    check(fetchLog[fetchLog.length - 1].url === "/api/transactions?before=l%3A1%3Ap%3A2&source=lightning&failed=1", "Load more sends the feed's cursor");
    check($("tx-list").innerHTML.includes("Failed payment") && $("tx-list").innerHTML.includes("to peer-alpha") && $("tx-more").hidden,
      "…appends the next page; no more pages, no button");
    // All: the hash follows, the source leaves the query.
    $("act-source").click(targetFor(tagsIn($("act-source").innerHTML, (n, a) => a["data-source"] === "all")[0])); await settle();
    eq(fetchLog[fetchLog.length - 1].url, "/api/transactions", "All: no source in the query");
    check(document.activeElement === $("act-src-all") && $("act-source").innerHTML.includes('data-source="all" aria-pressed="true"'), "…All pressed, focused");
    // A wallet filter: Lightning belongs to the node — said, not silently empty.
    routes.unshift([/^\/api\/transactions\?wallet=3r0wrtd9&source=lightning$/, [200, { items: [], next_cursor: null }]]);
    G.location.hash = "#activity?source=lightning"; fire("hashchange"); await settle();
    $("act-wallet").value = "3r0wrtd9"; $("act-wallet").dispatch("change"); await settle();
    check($("tx-list").innerHTML.includes("belong to your node, not to a wallet"), "a wallet chosen under Lightning: says why it is empty");
    $("act-wallet").value = ""; $("act-wallet").dispatch("change"); await settle();
    // No node: no source filter.
    BT = boot({ hash: "#activity" }); await settle();
    check($("act-source").hidden, "no Lightning node: no source filter");

    // A Core Lightning invoice deleted on the node shows its unknown final state, never canceled.
    const deletedInvoice = { source: "lightning", amount_msat: 15000000, cursor: "1763372800:i:5", destination: null,
      fee_msat: null, keysend: false, kind: "invoice", memo: "Invoice 43 — design work", status: "deleted_unknown", time: 1763372800 };
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { items: [deletedInvoice], next_cursor: null }]]);
    G.location.hash = "#activity?source=lightning"; fire("hashchange"); await settle();
    const delHTML = $("tx-list").innerHTML;
    check(delHTML.includes("Deleted on the node · final state unknown") && delHTML.includes("Invoice 43 — design work") &&
          !delHTML.includes("canceled") && !delHTML.includes("+15,000") && /tx-amt note/.test(delHTML) &&
          /tx-ico note/.test(delHTML) && !/tx-ico self/.test(delHTML) && !delHTML.includes("M3 6h9l") &&
          css.includes(".tx-ico.self, .tx-ico.note") && css.includes(".tx-amt.note"),
      "a deleted invoice shows as deleted with an unknown final state, its own neutral icon and no sign");
    // Raw sendonion entries are skipped and explained in one line on Activity and the Lightning tab.
    BT = boot({ hash: "#overview", ln: { ...lnFx, history: { ...lnFx.history, payments_inexact: true } } }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { items: [deletedInvoice], next_cursor: null }]]);
    G.location.hash = "#activity?source=lightning"; fire("hashchange"); await settle();
    check($("tx-list").innerHTML.includes("some payments have no exact amount and aren't listed"),
      "Activity explains skipped payments without an exact amount");
    G.location.hash = "#lightning"; fire("hashchange"); await settle();
    check($("ln-body").innerHTML.includes("some payments have no exact amount and aren't listed"),
      "the Lightning tab gives the same line");

    // Hide amounts: every amount and fee, and the memos (like labels).
    const toLnActivity = async () => { G.location.hash = "#activity?source=lightning"; fire("hashchange"); await settle(); };
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, feedLn]]);
    await toLnActivity();
    $("hide-toggle").click(); await settle();
    const hid = $("tx-list").innerHTML;
    const PAY = [...feedLn.items.flatMap(r => [r.amount_msat, r.fee_msat]), ...feedLn.waiting.map(w => w.amount_msat)].filter(v => v > 0);
    BT.S.hide = false;
    const shownTexts = PAY.flatMap(v => [BT.msatText(v), BT.lnSatsText(v)]);
    BT.S.hide = true;
    check(shownTexts.every(t => !hid.includes(`>${t}<`) && !hid.includes(`+${t}`) && !hid.includes(`−${t}`) && !hid.includes(`fee ${t}`)) &&
          hid.includes("+ fee") && hid.includes("amount hidden") && (hid.match(/class="tx ln-tx/g) || []).length === 7, "Hide amounts: no payment amount or fee");
    check(!hid.includes("Coffee beans") && !hid.includes("Invoice 43") && !hid.includes("savings channel") && hid.includes("label hidden"), "…and no memo");
    $("hide-toggle").click(); await settle();
    // Memos are untrusted: escaped, cut, bidi stripped.
    const evil = JSON.parse(JSON.stringify(feedLn));
    evil.items[1] = { ...evil.items[1], keysend: false, memo: `<img src=x onerror=alert(1)>‮evil ${"x".repeat(300)}` };
    evil.waiting[0].memo = "<script>alert(1)</script>";
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, evil]]);
    await toLnActivity();
    const eb = $("tx-list").innerHTML;
    check(!eb.includes("<img") && !eb.includes("<script") && eb.includes("&lt;img src=x") && !eb.includes("‮") &&
          eb.includes("x…</bdi>"), "memos are escaped, isolated, cut, and bidi controls stripped");
    // A Core Lightning keysend receipt shows Keysend and the sender's text, escaped and cleaned.
    const ks = JSON.parse(JSON.stringify(feedLn));
    ks.items[1] = { ...ks.items[1], keysend: true, memo: `thanks <img src=x onerror=alert(1)>‮ ${"y".repeat(300)}` };
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, ks]]);
    await toLnActivity();
    const ksb = $("tx-list").innerHTML;
    check(ksb.includes('Keysend · <bdi class="ln-memo"') && ksb.includes("thanks &lt;img src=x onerror=alert(1)&gt;") &&
          !ksb.includes("<img") && !ksb.includes("‮") && ksb.includes("y…</bdi>"),
      "a keysend receipt shows Keysend, then the sender's text — escaped, isolated and cut");
    $("hide-toggle").click(); await settle();
    const kh = $("tx-list").innerHTML;
    check(!kh.includes("thanks") && kh.includes('Keysend · <span class="ln-memo">') && kh.includes("label hidden"),
      "Hide amounts masks the sender's keysend text too");
    $("hide-toggle").click(); await settle();
    // A macaroon without the two calls: Activity says which, with the commands from the page.
    BT = boot({ hash: "#overview", ln: lnFx }); await settle();
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { items: [], next_cursor: null,
      ln_missing: ["/lnrpc.Lightning/ListPayments", "/lnrpc.Lightning/ListInvoices"] }]]);
    $("ln-bake").textContent = "lncli bakemacaroon --save_to bradar.macaroon uri:/lnrpc.Lightning/GetInfo …";
    $("ln-bake-umbrel").textContent = "docker exec -it lightning_lnd_1 lncli bakemacaroon …";
    await toLnActivity();
    const mb = $("tx-list").innerHTML;
    check(mb.includes("doesn't allow ListPayments and ListInvoices") && mb.includes("lncli bakemacaroon --save_to") &&
          mb.includes("docker exec -it lightning_lnd_1") && mb.includes("data-ln-settings"), "missing calls: named, the bake commands, the way to Settings");
    // A Core Lightning rune missing methods: the warning names them and gives the rune command.
    BT = boot({ hash: "#overview", ln: { ...lnFx, kind: "cln" } }); await settle();
    $("ln-rune-create").textContent = "lightning-cli createrune restrictions='[[\"method=getinfo\",\"method=decode\"]]'";
    routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { items: [], next_cursor: null,
      ln_missing: ["listsendpays", "listinvoices + decode"] }]]);
    await toLnActivity();
    const mbc = $("tx-list").innerHTML;
    check(mbc.includes("Your rune doesn't allow listsendpays and listinvoices + decode") &&
          mbc.includes("lightning-cli createrune restrictions=") &&
          !mbc.includes("macaroon") && !mbc.includes("lncli bakemacaroon") && !mbc.includes("On Umbrel") &&
          mbc.includes("data-ln-settings"), "a rune missing methods: named, the rune create command, no macaroon advice");
    // Core Lightning's grouped-payment rows and channel tabs already use the CLN wording; its
    // kind in the view drives the refused status and the rune advice.
    const clnRefused = { ...lnFx, kind: "cln", state: "refused", error: "Your node refused the rune: no" };
    BT = boot({ hash: "#lightning", ln: clnRefused }); await settle();
    check($("ln-status").textContent.includes("Rune refused") && !$("ln-status").textContent.includes("Macaroon"), "the status line says Rune refused for CLN");
    // Still loading the history: the Lightning tab says how far.
    BT = boot({ hash: "#lightning", ln: { ...lnFx, history: { payments: 1500, invoices: 20, loading: true, capped: false } } });
    await settle();
    check($("ln-body").innerHTML.includes("Loading your history from your node… 1,500 payments and 20 invoices so far"), "the first sync's progress");
    // The snapshot can arrive before the first history summary: channels and balance show,
    // and the page says the history is still loading, without invented counts.
    BT = boot({ hash: "#lightning", ln: { ...lnFx, history: null, latest: [] } });
    await settle();
    check($("ln-body").innerHTML.includes("peer-alpha") && $("ln-body").innerHTML.includes("Loading your history from your node…") &&
          !$("ln-body").innerHTML.includes("so far"), "snapshot before history: channels and balance show, history says it is loading");
    // Offline before any history: the snapshot stays, and no line claims loading is under way.
    BT = boot({ hash: "#lightning", ln: { ...lnFx, state: "offline", error: "tor: host unreachable", history: null, latest: [] } });
    await settle();
    check($("ln-body").innerHTML.includes("peer-alpha") && !$("ln-body").innerHTML.includes("Loading your history from your node…"),
      "offline with no history yet: the snapshot stays, and nothing claims to be loading");
    // A finished round whose history couldn't be stored must not keep saying it is loading.
    BT = boot({ hash: "#lightning", ln: { ...lnFx, history: null, latest: [],
      unavailable: [{ feature: "payments", reason: "Your payments couldn't be stored (disk full)." }] } });
    await settle();
    check(!$("ln-body").innerHTML.includes("Loading your history from your node…"),
      "a finished round whose history couldn't be stored doesn't claim to be loading");
    // The stream's nudge reads the feed again only when the history changed.
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    const feedReads = () => fetchLog.filter(f => /^\/api\/transactions(\?|$)/.test(f.url)).length;
    const before2 = feedReads();
    sources[0].emit("lightning", 99); await settle();
    eq(feedReads(), before2, "an unchanged history: the feed isn't read again");
    routes.unshift(["/api/lightning", [200, { ...lnFx, history: { payments: 1501, invoices: 20, loading: true, capped: false } }]]);
    sources[0].emit("lightning", 100); await settle();
    eq(feedReads(), before2 + 1, "a changed history: read again");
    routes.unshift(["/api/lightning", [200, { ...lnFx, history: { ...lnFx.history, payments_inexact: true } }]]);
    const before3 = feedReads();
    sources[0].emit("lightning", 101); await settle();
    eq(feedReads(), before3 + 1, "a changed skipped-amount note: read again");

    // The total says what it holds, what is missing and how old it is; the chart and shares
    // say on-chain with a node; opening and closing money is named. Shown and hidden.
    {
      const lnNoBal = { ...lnFx, balance: null, node: null, channels: null, pending: null };
      const knownTip = 1_795_000_000;
      const whenText = new Date(knownTip * 1000).toLocaleString("en-US",
        { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit" });
      const states = [
        { name: "connecting", ln: { ...lnNoBal, state: "connecting" }, want: "Lightning not included: its balance isn't known" },
        { name: "offline since unlock", ln: { ...lnNoBal, state: "offline", error: "x" }, want: "Lightning not included: its balance isn't known" },
        { name: "macaroon refused", ln: { ...lnNoBal, state: "refused", error: "x" }, want: "Lightning not included: its balance isn't known" },
        { name: "macaroon without the balance call", ln: { ...lnFx, balance: null }, want: "Lightning not included: its balance isn't known" },
        { name: "offline after an answer", ln: { ...lnFx, state: "offline", last_contact: knownTip, error: "x" },
          want: `Lightning ${asBtc(lnOwned)} BTC as of ${whenText}`, dated: true },
        { name: "refused after an answer", ln: { ...lnFx, state: "refused", last_contact: knownTip, error: "x" },
          want: `Lightning ${asBtc(lnOwned)} BTC as of ${whenText}`, dated: true },
        { name: "connected", ln: lnFx, want: `Lightning ${asBtc(lnOwned)} BTC` },
      ];
      for (const { name, ln, want, dated = false } of states) {
        BT = boot({ hash: "#overview", ln }); await settle();
        sources[0].emit("state", liveState); await settle();
        const split = $("hero-split");
        check(!split.hidden && split.textContent.includes(want), `the total's split — ${name}`);
        if (name === "macaroon without the balance call")
          check($("ln-card").textContent.includes("Connected"), "no balance call: the card still says Connected");
        eq(split.textContent.includes(" as of "), dated, `the Lightning balance's date — ${name}`);
        $("hide-toggle").click(); await settle();
        const masked = $("hero-split").textContent;
        check(!masked.includes(asBtc(onchain)) && !masked.includes(asBtc(lnOwned)) && masked.includes("amount hidden") &&
              (want.includes("not included") ? masked.includes("Lightning not included")
                : masked.includes(" as of ") === dated),
          `the total's split, amounts hidden — ${name}`);
        $("hide-toggle").click(); await settle();
      }

      BT = boot({ hash: "#overview", ln: lnFx }); await settle();
      sources[0].emit("state", liveState); await settle();
      const totalHTML = $("total").innerHTML;
      check(totalHTML.includes(asBtc(onchain + lnOwned)) && !totalHTML.includes(asBtc(onchain + lnOwned + 740000 + 120000)),
        "the total is on-chain plus the Lightning balance; opening and closing money is not counted");
      const moving = $("hero-moving");
      check(!moving.hidden && moving.textContent === "Not in the Lightning amount: 740,000 sats opening · 120,000 sats on their way back",
        "opening and closing money is named under the total, not called missing");
      check($("h-chart").textContent === "On-chain balance over time" && $("wallet-cards").innerHTML.includes("of on-chain") &&
        !$("wallet-cards").innerHTML.includes("of total"), "with a Lightning node: the chart and shares say on-chain");
      const label = () => tagsIn($("chart").innerHTML, (n, a) => n === "svg")[0].attrs["aria-label"];
      check(label().startsWith("On-chain balance over time: ") && label().includes(`${asBtc(97500)} BTC`) &&
        label().includes("highest") && label().includes("since"), "the chart's aria-label says its title and figures");
      $("hide-toggle").click(); await settle();
      check(!$("hero-moving").textContent.includes("740,000") && !$("hero-moving").textContent.includes("120,000") &&
        $("hero-moving").textContent.includes("amount hidden") && $("hero-moving").textContent.includes("opening") &&
        $("hero-moving").textContent.includes("on their way back"),
        "Hide amounts: the opening and closing amounts are masked, the words stay");
      const hiddenLabel = label();
      check(hiddenLabel.startsWith("On-chain balance over time: ") && hiddenLabel.includes("amount hidden") &&
        !/\d\.\d\d \d{3}/.test(hiddenLabel) && !hiddenLabel.includes(" BTC") && !hiddenLabel.includes("sats"),
        "Hide amounts: the chart's aria-label masks the amounts");
      check(!$("wallet-cards").innerHTML.includes("of on-chain") && !$("wallet-cards").innerHTML.includes("%"),
        "Hide amounts: the shares are gone");
      $("hide-toggle").click(); await settle();

      // Core Lightning: the total and its split line count what you hold (`owned`, the channel
      // reserve included), while Can send stays the node's spendable amount (`local`).
      const clnHeld = { ...lnFx, kind: "cln", balance: { ...lnFx.balance, owned: 386492, local: 363951 } };
      BT = boot({ hash: "#overview", ln: clnHeld }); await settle();
      sources[0].emit("state", liveState); await settle();
      check($("total").innerHTML.includes(asBtc(onchain + 386492)) &&
            !$("total").innerHTML.includes(asBtc(onchain + 363951)),
        "Core Lightning: the total counts owned, not Can send");
      const clnSplit = $("hero-split");
      check(!clnSplit.hidden && clnSplit.textContent.includes(`Lightning ${asBtc(386492)} BTC`) &&
            !clnSplit.textContent.includes(asBtc(363951)),
        "Core Lightning: the split line shows the owned amount");
      check($("ln-card").innerHTML.includes(asSats(363951)) && !$("ln-card").innerHTML.includes(asSats(386492)),
        "Core Lightning: the Overview card's Can send stays the node's spendable amount");
      G.location.hash = "#lightning"; fire("hashchange"); await settle();
      check($("ln-body").innerHTML.includes(asSats(363951)) && $("ln-body").innerHTML.includes("Can send") &&
            !$("ln-body").innerHTML.includes(asSats(386492)),
        "Core Lightning: the Lightning tab's Can send stays the node's spendable amount");
      // A view without `owned` still uses its local amount for the total.
      const noOwned = { ...lnFx, balance: { ...lnFx.balance, owned: undefined } };
      BT = boot({ hash: "#overview", ln: noOwned }); await settle();
      sources[0].emit("state", liveState); await settle();
      check($("total").innerHTML.includes(asBtc(onchain + lnOwned)),
        "a view without owned falls back to the local amount");

      BT = boot({ hash: "#overview" }); await settle();
      sources[0].emit("state", liveState); await settle();
      check($("hero-split").hidden && $("hero-moving").hidden && $("h-chart").textContent === "Balance over time" &&
        $("wallet-cards").innerHTML.includes("of total") && !$("wallet-cards").innerHTML.includes("of on-chain"),
        "no Lightning node: no Lightning lines, plain chart title and shares of total");
    }

    // A Lightning payment in flight in Overview's Recent says so and its date carries a year;
    // a Lightning fee is marked with a + on top of the amount; both stay masked with Hide amounts.
    {
      const feed = fx("feed_lightning").items;
      const recent = { ...fx("tx_recent"), pending: [], pending_available: false, items: [feed[0], feed[3]] };
      BT = boot({ hash: "#overview", ln: lnFx, recent }); await settle();
      sources[0].emit("state", liveState); await settle();
      const whenDay = new Date(feed[0].time * 1000).toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" });
      const recentText = $("recent").textContent;
      const tags = recentText.match(/In flight/g) || [];
      check(tags.length === 1 && recentText.includes(whenDay) && /\b20\d\d\b/.test(recentText),
        "Recent: one Lightning payment in flight says so, and its date has a year");
      const row = BT.lnTxRowHTML(feed[3]);
      check(row.includes("+ fee 15.410 sats"), `a Lightning fee is on top of the amount (${row})`);
      check(!BT.lnTxRowHTML(feed[1]).includes("ln-fee"), "a received Lightning payment has no fee");
      $("hide-toggle").click(); await settle();
      const hidRecent = $("recent").textContent;
      check((hidRecent.match(/In flight/g) || []).length === 1 && hidRecent.includes(whenDay) && !/\d\.\d\d \d{3}/.test(hidRecent) &&
        hidRecent.includes("amount hidden"), "Hide amounts: In flight and its date stay, the amount is masked");
      const hidFee = BT.lnTxRowHTML(feed[3]);
      check(hidFee.includes("+ fee") && hidFee.includes("amount hidden") && !hidFee.includes("15.410"),
        "Hide amounts: the fee keeps its words and plus sign, the figure is masked");
      $("hide-toggle").click(); await settle();
    }

    // A stopped Lightning list says its reason under the payments line, for either list, in LND
    // and Core Lightning words, with and without stored rows; both lists fine says nothing.
    {
      const reasons = {
        lnd: {
          payments: "Your macaroon doesn't allow ListPayments, so your payments aren't shown.",
          invoices: "your node's invoice list doesn't page the way this app reads it, so it isn't shown",
        },
        cln: {
          payments: "your node's payment list has an amount sum out of range, so it isn't shown",
          invoices: "Your rune doesn't allow listinvoices + decode, so your invoices aren't shown.",
        },
      };
      const histories = [["with stored rows", lnFx.history], ["without stored rows", null]];
      const sets = [["payments only", ["payments"]], ["invoices only", ["invoices"]], ["both lists", ["payments", "invoices"]], ["none", []]];
      for (const kind of ["lnd", "cln"]) {
        for (const [where, history] of histories) {
          for (const [which, features] of sets) {
            const v = { ...lnFx, kind, history,
              unavailable: features.map(f => ({ feature: f, reason: reasons[kind][f] })) };
            BT = boot({ hash: "#lightning", ln: v }); await settle();
            const text = $("ln-body").textContent;
            const others = ["payments", "invoices"].filter(f => !features.includes(f));
            check(features.every(f => text.includes(reasons[kind][f])) &&
                  others.every(f => !text.includes(reasons[kind][f])) &&
                  $("ln-status").textContent.startsWith("Connected · block 140") &&
                  $("ln-status").className.includes("t-live"),
              `the Lightning tab shows stopped list reasons (${kind}, ${where}, ${which})`);
          }
        }
      }
      // A list can carry two reasons (a missing permission or refused list, then a failed
      // write): every distinct reason shows, and the same text filed twice shows once.
      const twice = { ...lnFx, unavailable: [
        { feature: "payments", reason: "Your macaroon doesn't allow ListPayments, so your payments aren't shown." },
        { feature: "payments", reason: "Your payments couldn't be stored (disk full)." }] };
      BT = boot({ hash: "#lightning", ln: twice }); await settle();
      const twiceText = $("ln-body").textContent;
      check(twiceText.includes("doesn't allow ListPayments") &&
            twiceText.includes("couldn't be stored (disk full)"),
        "a missing permission doesn't hide a failed write");
      const duplicate = { ...lnFx, unavailable: [
        { feature: "payments", reason: "Your payments couldn't be stored (disk full)." },
        { feature: "payments", reason: "Your payments couldn't be stored (disk full)." }] };
      BT = boot({ hash: "#lightning", ln: duplicate }); await settle();
      check(($("ln-body").textContent.match(/couldn't be stored \(disk full\)/g) || []).length === 1,
        "the same storage reason filed twice is shown once");
      // A failed write says why, and node-supplied reason text is escaped.
      const failed = { ...lnFx, unavailable: [{ feature: "payments", reason: "Your payments couldn't be stored (disk full)." }] };
      BT = boot({ hash: "#lightning", ln: failed }); await settle();
      check($("ln-body").textContent.includes("Your payments couldn't be stored (disk full)."),
        "the Lightning tab shows why a write failed");
      const hostile = { ...lnFx, unavailable: [{ feature: "invoices",
        reason: "your node's invoice list has <img src=x onerror=alert(1)> for one entry, so it isn't shown" }] };
      BT = boot({ hash: "#lightning", ln: hostile }); await settle();
      const hb = $("ln-body").innerHTML;
      check(hb.includes("&lt;img src=x onerror=alert(1)&gt;") && !hb.includes("<img"),
        "a Lightning list reason is escaped");
      check(!BT.lnPaymentsLineHTML(lnFx).includes('class="msg"') &&
            !/doesn't allow|couldn't be stored|isn't shown/.test(BT.lnPaymentsLineHTML(lnFx)),
        "both Lightning lists fine: the payments line shows no reason");
    }

    // Activity says its Lightning rows may be incomplete, pointing to the Lightning tab without
    // copying the reason; a missing permission keeps its existing explanation only.
    {
      const reasonOf = f => `The ${f} list stopped for a test-only reason`;
      const stopped = features => ({ ...lnFx, unavailable: features.map(f => ({ feature: f, reason: reasonOf(f) })) });
      const line = 'Your Lightning rows may be incomplete — <a class="link" href="#lightning">the Lightning tab says why</a>.';
      for (const [where, feed] of [["with rows", feedLn], ["without rows", { items: [], next_cursor: null }]]) {
        for (const [which, features] of [["payments only", ["payments"]], ["invoices only", ["invoices"]], ["both lists", ["payments", "invoices"]], ["none", []]]) {
          BT = boot({ hash: "#overview", ln: stopped(features) }); await settle();
          routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, feed]]);
          await toLnActivity();
          const act = $("tx-list").innerHTML;
          check(features.length
            ? act.includes(line) && (act.match(/may be incomplete/g) || []).length === 1 &&
              !act.includes(reasonOf("payments")) && !act.includes(reasonOf("invoices"))
            : !act.includes("may be incomplete") && !act.includes('href="#lightning"') &&
              !act.includes(reasonOf("payments")) && !act.includes(reasonOf("invoices")),
            `Activity points to the Lightning tab without copying the reason (${where}, ${which})`);
        }
      }
      BT = boot({ hash: "#overview", ln: stopped(["payments"]) }); await settle();
      routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { ...feedLn,
        ln_missing: ["/lnrpc.Lightning/ListPayments"] }]]);
      await toLnActivity();
      const miss = $("tx-list");
      check(miss.textContent.includes("doesn't allow ListPayments") &&
            !miss.innerHTML.includes("may be incomplete") && !miss.innerHTML.includes('href="#lightning"') &&
            (miss.textContent.match(/doesn't allow ListPayments/g) || []).length === 1,
        "a missing permission: Activity explains it once, without the incomplete line");
      // One missing call plus another stopped list: the existing warning still explains the
      // missing call once, and the incomplete line points to the other reason on the tab.
      BT = boot({ hash: "#overview", ln: stopped(["payments", "invoices"]) }); await settle();
      routes.unshift([/^\/api\/transactions\?source=lightning$/, [200, { ...feedLn,
        ln_missing: ["/lnrpc.Lightning/ListPayments"] }]]);
      await toLnActivity();
      const mixed = $("tx-list");
      check(mixed.textContent.includes("doesn't allow ListPayments") &&
            (mixed.textContent.match(/doesn't allow ListPayments/g) || []).length === 1 &&
            mixed.innerHTML.includes(line) && (mixed.innerHTML.match(/may be incomplete/g) || []).length === 1 &&
            !mixed.innerHTML.includes(reasonOf("invoices")),
        "a missing permission plus a refused list: the warning explains the permission once and the line points to the tab");
    }
