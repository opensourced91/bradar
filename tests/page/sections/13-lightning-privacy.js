    // ---- 18. your Lightning node (D50): a section on Privacy, coin notes, a line on Lightning ----
    const lnPv0 = fx("privacy");
    const lnPeerKey = lnFx.channels[0].remote_pubkey;
    const lnCoinX = { ...lnPv0.coins[0], level: "caution", notes: [
      { kind: "ln_public_funding", from: "funding", known: true, channel_point: lnFx.channels[0].channel_point, peer: lnPeerKey, level: "caution" },
      { kind: "ln_channel_close", channel_point: lnFx.channels[0].channel_point, peer: lnPeerKey, level: "note" },
      { kind: "constructor", level: "note" }] };
    const lnPartX = {
      announced: { onion: 1, ipv4: 1, ipv6: 0, other: 0 }, channels: { public: 2, private: 1, taproot: 1 }, invoices_unchecked: 4,
      findings: [
        { kind: "ln_clearnet_address", ipv4: 1, ipv6: 0, level: "exposed" },
        { kind: "ln_hybrid", onion: 1, clearnet: 1, level: "caution" },
        { kind: "ln_leaf_node", channels: 1, private: 1, level: "caution" },
        { kind: "ln_invoice_hints", invoices: 2, latest: 1763000000, level: "caution" },
        { kind: "ln_kyc_link", channels: 1, maybe_public: 1, level: "caution" },
        { kind: "toString", level: "caution" }, { kind: "ln_hybrid", onion: 1, clearnet: 1, level: "red" }],
      advice: [
        { kind: "ln_onion_only", level: "exposed" }, { kind: "ln_fund_non_kyc", level: "caution" },
        { kind: "ln_private_or_taproot", public: true, classic: true, level: "caution" },
        { kind: "ln_fund_one_group", txids: ["aa".repeat(32)], level: "caution" },
        { kind: "ln_keep_change_apart", coins: [refOfC(lnPv0.coins[0])], level: "caution" },
        { kind: "constructor", level: "note" }],
    };
    const lnPvRep = { ...lnPv0, coins: [lnCoinX, ...lnPv0.coins.slice(1)], lightning: lnPartX };
    const lnHostile = { ...lnFx, channels: [{ ...lnFx.channels[0], peer_alias: "<b>evil</b>" }, ...lnFx.channels.slice(1)] };
    BT = boot({ hash: "#overview", ln: lnHostile });
    routes.unshift(["/api/privacy", [200, lnPvRep]]);
    await settle(); G.location.hash = "#privacy"; fire("hashchange"); await settle();
    let LP = $("privacy-body").innerHTML;
    const lnSec = (LP.split('<section aria-labelledby="h-pv-ln">')[1] || "").split("</section>")[0];
    const lnText = unesc(lnSec.replace(/<[^>]*>/g, "")).replace(/\s+/g, " ");
    check(lnSec.includes('<h2 id="h-pv-ln">Your Lightning node</h2>') && LP.indexOf('id="h-pv-fp"') < LP.indexOf('id="h-pv-ln"') &&
          LP.indexOf('id="h-pv-groups"') < LP.indexOf('id="h-pv-ln"'), "a Your Lightning node section, last — after the evidence");
    eq((lnSec.match(/<li class="pv-item">/g) || []).length, 5, "the five finding kinds; unknown kinds and levels dropped");
    check(lnText.includes("Your node announces 1 IPv4 address to the Lightning network.") && lnText.includes("Your node announces both an onion address and a clearnet one.") &&
          lnText.includes("Your node has a single open channel, a private one.") && lnText.includes("2 invoices you issued carried route hints — the newest on") &&
          lnText.includes("1 public channel and 1 channel that may have been public of your node were funded with coins you marked KYC."),
          "each finding in a sentence");
    eq((lnSec.match(/<p class="ln-sees">What an observer sees: /g) || []).length, 5, "a line of what an observer sees per finding");
    check(/\ban observer (can|could|who)\b/i.test(lnText) && !/\b(is|are) (exposed|linked) to\b/i.test(lnText) && !/\bscore\b/i.test(lnText), "observer wording, no score");
    check(lnText.includes("tor.active and tor.v3") && lnText.includes("externalip or externalhosts") &&
          lnText.includes("no public announce-addr") && lnText.includes("bind-addr on the loopback address") &&
          lnText.includes("Tor proxy (proxy)") && lnText.includes("always-use-proxy=true"),
          "clearnet advice: the LND and Core Lightning settings");
    check(lnText.includes("Open channels: 2 public · 1 private · 1 Taproot.") && lnText.includes("4 older invoices haven't been checked for route hints yet."),
          "the channel counts; the invoices not checked yet, with the way to fetch them");
    const lnAdv = lnSec.split('<li class="pv-item adv">').slice(1).map(a => unesc(a.replace(/<[^>]*>/g, "")));
    eq(lnAdv.map(a => a.slice(0, 12)), ["ExposedAnnou", "CautionFund ", "CautionPrefe", "CautionDon't", "CautionKeep "], "the advice, in the server's order; unknown dropped");
    check(lnAdv[4].includes("Keep the change of a public channel's funding apart") && lnSec.split('<li class="pv-item adv">')[5].includes('<span class="chip">'),
          "keep the funding change apart: the coin as a chip");
    check(!/\b\d{1,3}(\.\d{1,3}){3}\b/.test(lnSec) && !lnSec.includes(".onion"), "no address in the section: only kinds and counts");
    check(!/class="[^"]*\b(error|bad|danger)\b/.test(lnSec) && !lnSec.includes("pv-red"), "amber badges only — no red");
    check(!/epic|roadmap|coming soon|\bphase\b|\bD\d+\b/i.test(lnText), "no roadmap words or decision numbers");
    // The coin's notes: the Lightning ones like any other, the peer's alias escaped.
    const lnNotes = BT.coinNotesHTML(portfolio.utxos.find(u => refOfC(u) === refOfC(lnCoinX)) || { txid: lnCoinX.txid, vout: lnCoinX.vout, value: 1 }, lnCoinX);
    check(lnNotes.includes("is the change of opening your Lightning channel with <bdi>&lt;b&gt;evil&lt;/b&gt;</bdi>, a public channel") && !lnNotes.includes("<b>evil"),
          "a coin's Lightning note, the peer's alias escaped");
    check(lnNotes.includes("the close shows the channel's two-key script") && (lnNotes.match(/class="pv-item"/g) || []).length === 2,
          "the classic close note; an unknown kind dropped");
    const lnMaybe = BT.coinNotesHTML({ txid: lnCoinX.txid, vout: lnCoinX.vout, value: 1 },
      { ...lnCoinX, notes: [{ kind: "ln_public_funding", from: "close", known: false, channel_point: "x:0", peer: "02" + "cd".repeat(32), level: "caution" }] });
    check(lnMaybe.includes("came out of your Lightning channel with <bdi>02cdcdcdcd…cdcdcd</bdi>, which may have been public"), "a channel that may have been public, said so; an unknown peer as its short key");
    check(BT.pvKeeps({ map: new Map([[refOfC(lnCoinX), lnCoinX]]), filter: "caution" }, refOfC(lnCoinX)), "the Caution filter keeps a coin with a Lightning note");
    // Hide amounts: still no amount, the chip masked.
    $("hide-toggle").click(); await settle();
    LP = $("privacy-body").innerHTML;
    const lnSecH = (LP.split('<section aria-labelledby="h-pv-ln">')[1] || "").split("</section>")[0];
    check(lnSecH.includes("Your Lightning node") && AMOUNTS.every(v => !lnSecH.includes(asBtc(v)) && !lnSecH.includes(asSats(v))), "hidden: the section shows no amount");
    $("hide-toggle").click(); await settle();
    // Without a node: no section.
    BT = boot({ hash: "#privacy" }); await settle();
    check(!$("privacy-body").innerHTML.includes("Your Lightning node"), "no node: no Lightning section");
    eq(BT.lnFactsText({ announced: { onion: 2, ipv4: 0, ipv6: 0, other: 0 } }),
       ["Your node announces only an onion address — an observer can reach it without learning where it runs."], "only an onion: said to be fine");
    eq(BT.lnFactsText({ announced: { onion: 1, ipv4: 0, ipv6: 0, other: 1 } }),
       ["Your node announces an onion address and 1 other address this app can't classify. A name can lead to where it runs."],
       "an onion and one unclassified address: not only an onion");
    eq(BT.lnFactsText({ announced: { onion: 1, ipv4: 0, ipv6: 0, other: 3 } }),
       ["Your node announces an onion address and 3 other addresses this app can't classify. A name can lead to where it runs."],
       "an onion and several unclassified addresses");
    eq(BT.lnFactsText({ announced: { onion: 0, ipv4: 0, ipv6: 0, other: 1 } }),
       ["Your node announces 1 address this app can't classify. A name can lead to where it runs."],
       "one unclassified address alone: said, never nothing");
    eq(BT.lnFactsText({ announced: { onion: 0, ipv4: 0, ipv6: 0, other: 2 } }),
       ["Your node announces 2 addresses this app can't classify. A name can lead to where it runs."],
       "several unclassified addresses alone");
    eq(BT.lnFactsText({ announced: { onion: 0, ipv4: 1, ipv6: 1, other: 0 } }), [],
       "clear-net addresses: the findings speak, not the facts line");
    eq(BT.lnFactsText({ announced: { onion: 0, ipv4: 1, ipv6: 0, other: 1 } }),
       ["Your node announces 1 address this app can't classify. A name can lead to where it runs."],
       "a clear-net address does not hide an unclassified one");
    eq(BT.lnFactsText({ announced: { onion: 0, ipv4: 0, ipv6: 0, other: 0 } }), ["Your node announces no address."], "nothing announced: said");
    check(BT.lnPrivacyHTML({ findings: [], advice: [] }, new Map()).includes("Nothing an observer could learn about your node stands out."), "no findings: says so");
    const lnNameOnly = unesc(BT.lnPrivacyHTML({ announced: { onion: 0, ipv4: 0, ipv6: 0, other: 1 }, findings: [], advice: [] }, new Map()));
    check(lnNameOnly.includes("Your node announces 1 address this app can't classify.") &&
          !lnNameOnly.includes("Nothing an observer could learn about your node stands out."),
          "an unclassified address only: not shown as nothing stands out");
    const lnOnionName = unesc(BT.lnPrivacyHTML({ announced: { onion: 1, ipv4: 0, ipv6: 0, other: 1 }, findings: [], advice: [] }, new Map()));
    check(lnOnionName.includes("Your node announces an onion address and 1 other address this app can't classify.") &&
          !lnOnionName.includes("only an onion") &&
          !lnOnionName.includes("Nothing an observer could learn about your node stands out."),
          "an onion and an unclassified address: not only an onion, not nothing stands out");
    const lnHostileOther = BT.lnPrivacyHTML({ announced: { onion: 0, ipv4: 0, ipv6: 0, other: "<img src=x>" }, findings: [], advice: [] }, new Map());
    check(!lnHostileOther.includes("<img") && !lnHostileOther.includes("classify"), "a non-numeric count from the node is ignored, never printed");
    // Core Lightning: no Taproot marker — not reported, never "0 Taproot"; a finding with no
    // source is named as not checked (escaped), never shown as "nothing stands out".
    const lnUnknown = BT.lnPrivacyHTML({
      channels: { public: 2, private: 1, taproot: null }, findings: [], advice: [],
      unavailable: [{ kind: "ln_clearnet_address", reason: "Your Lightning node did not answer yet." },
        { kind: "ln_hybrid", reason: "Your Lightning node did not answer yet." },
        { kind: "ln_invoice_hints", reason: "Missing source." },
        { kind: "ln_kyc_link", reason: "<b>hostile</b>" }] }, new Map());
    check(lnUnknown.includes("Open channels: 2 public · 1 private. Your node does not report whether its channels are Taproot.") &&
          !lnUnknown.includes("0 Taproot"), "Taproot unknown: said so, never zero classic");
    check(lnUnknown.includes("Not checked: announced addresses — Your Lightning node did not answer yet.; invoice route hints — Missing source.; KYC-funded public channels — &lt;b&gt;hostile&lt;/b&gt;") &&
          lnUnknown.split("announced addresses").length === 2 &&
          !lnUnknown.includes("<b>hostile</b>") &&
          !lnUnknown.includes("Nothing an observer could learn about your node stands out."),
          "unavailable findings: one per name, separated, escaped, never shown as fine");
    eq(BT.lnPrivacyHTML(null, new Map()), "", "no lightning part: nothing");
    // Activity: a channel funding's merge says where it happened.
    const lnOpenMerge = BT.privacyHTML({ ...pvBase, channel: { role: "open" }, privacy: [{ kind: "merged_coins", count: 2, wallets: [], level: "caution", outputs: [], inputs: [0, 1] }] });
    check(lnOpenMerge.includes("2 of your coins are spent together to open a Lightning channel — an observer could conclude"), "a funding's merge: to open a Lightning channel");
    check(!BT.privacyHTML({ ...pvBase, privacy: [{ kind: "merged_coins", count: 2, wallets: [], level: "caution", outputs: [], inputs: [0, 1] }] }).includes("Lightning channel"),
          "…not for another transaction");
    // The Lightning tab: one line, a link to Privacy.
    BT = boot({ hash: "#lightning", ln: lnFx }); await settle();
    check($("ln-body").innerHTML.includes('<p class="ln-pv"><a class="link" href="#privacy">3 privacy findings · see Privacy</a></p>'), "Lightning: N privacy findings · see Privacy");
    BT = boot({ hash: "#lightning", ln: { ...lnFx, privacy_findings: 0 } }); await settle();
    check($("ln-body").innerHTML.includes(">No privacy findings · see Privacy</a>"), "…none: says so, still a link");
    BT = boot({ hash: "#lightning", ln: { ...lnFx, privacy_findings: undefined } }); await settle();
    check(!$("ln-body").innerHTML.includes("ln-pv"), "…no count: no line");
    const LN_PV_CSS = (readFile(`${root}/src/web/app.css`).match(/\/\* Your Lightning node \(D50\)[^\n]*\n[^\n]*\n/) || [""])[0];
    check(LN_PV_CSS.includes(".ln-sees") && !LN_PV_CSS.includes("--bad"), "no red in the Lightning section's styles");

    // D44: the page key — every request carries it, the stream in its query; a 401, the
    // stream's `locked` and Lock forget it; no key → the unlock page, no request sent.
    BT = boot({ hash: "#overview" }); await settle();
    G.location.hash = "#activity"; fire("hashchange"); await settle();
    check(fetchLog.length > 3 && fetchLog.every(f => f.headers["X-BT-Key"] === PAGE_KEY),
      "every request sends the page key");
    eq(sources[0].url, `/api/events?k=${PAGE_KEY}`, "the event stream sends the key in its query");
    routes.unshift(["/api/portfolio/stored", [401, "locked"]]);
    sources[0].emit("state", { ...liveState, version: liveState.version + 1 }); await settle();
    check(!("bradar.key" in storage) && G.location.href === "/", "a 401 forgets the key and goes to the start page");
    BT = boot({ hash: "#overview" }); await settle();
    sources[0].emit("locked", {}); await settle();
    check(!("bradar.key" in storage) && G.location.href === "/", "the stream's locked forgets the key");
    BT = boot({ hash: "#overview" }); await settle();
    routes.unshift(["/logout", [303, ""]]);
    $("lock").click(); await settle();
    check(fetchLog.some(f => f.url === "/logout" && f.headers["X-BT-Key"] === PAGE_KEY) &&
          !("bradar.key" in storage) && G.location.href === "/", "Lock sends the key, then forgets it");
    storage = {};
    BT = boot({ hash: "#overview", keepStorage: true }); await settle();
    check(G.location.href === "/unlock" && fetchLog.length === 0 && sources.length === 0,
      "no page key: the unlock page, and nothing is requested");

