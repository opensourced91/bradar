    // ---- D48: the node's on-chain wallet — the import dialog; channel txs in Activity and history ----
    const XK = "xpub6CatWdiZiodmUeTDp8LT5or8nmbKNcuyvz7WyksVFkKB4RHwCD3XyuvPEbvqAQY3rAPshWcMLoP2fMFMKHPJ4ZeZXYVUhLv1VMrjPC7PW6V";
    const proposal = { missing: null, proposal: { gap_limit: 20, gap_needed: 35, accounts: [
      { name: "default", kind: "Nested SegWit + Native SegWit change", path: "m/49'/0'/0'", receive: 35, change: 1, watch_only: false, skipped: null,
        wallets: [{ name: "Node · Nested SegWit · receive", descriptor: `sh(wpkh(${XK}/0/*))`, id: "aaaaaaaa", chains: "receive", watched_by: null },
                  { name: "Node · Native SegWit · change", descriptor: `wpkh(${XK}/1/*)`, id: "bbbbbbbb", chains: "change", watched_by: null }],
        gap: [{ chain: "receive", derived: 35, needed: 35 }] },
      { name: "default", kind: "Native SegWit", path: "m/84'/0'/0'", receive: 3, change: 2, watch_only: false, skipped: null,
        wallets: [{ name: "Node · Native SegWit", descriptor: `wpkh(${XK}/<0;1>/*)`, id: "cccccccc", chains: "both", watched_by: "Segwit" }], gap: [] },
      { name: "<b>cold</b>", kind: "Taproot", path: "m/86'/0'/0'", receive: 0, change: 0, watch_only: true, skipped: null,
        wallets: [{ name: "Node · <b>cold</b> · Taproot", descriptor: `tr(${XK}/<0;1>/*)`, id: "dddddddd", chains: "both", watched_by: null }], gap: [] },
      { name: "imported", kind: "Native SegWit", path: "", receive: 0, change: 0, watch_only: false, skipped: "Single imported keys, not an account: nothing to watch from here.", wallets: [], gap: [] },
    ] } };
    BT = boot({ hash: "#settings" }); await settle();
    check($("ln-acc-body").innerHTML === "" && $("ln-acc-save-box").hidden, "the import: nothing is asked before the button");
    check(!fetchLog.some(f => f.url === "/api/lightning/accounts"), "…and nothing is read from the node");
    routes.unshift(["/api/lightning/accounts", [200, proposal]]);
    $("ln-acc-read").click(); await settle();
    const acc = $("ln-acc-body").innerHTML;
    check(fetchLog.filter(f => f.url === "/api/lightning/accounts").length === 1, "the button reads the accounts once");
    check(acc.includes("Node · Nested SegWit · receive") && acc.includes("Node · Native SegWit · change") && acc.includes("sh(wpkh("),
      "the hybrid account: its two wallets and their descriptors");
    check(/id="ln-acc-w-2" data-ln-acc="2" disabled/.test(acc) && acc.includes("already watched as <bdi>Segwit</bdi>"), "an account already watched: shown, not tickable");
    check(/id="ln-acc-w-0" data-ln-acc="0" checked/.test(acc) && !/id="ln-acc-w-3"[^>]*checked/.test(acc), "ticked at first: the used, unwatched ones (not an unused account)");
    check(acc.includes("Your node derived 35 receive addresses; set the gap limit to at least 35.") && acc.includes("data-ln-gap"), "the gap warning, with a way to the setting");
    check(acc.includes("&lt;b&gt;cold&lt;/b&gt;") && !acc.includes("<b>cold</b>") && acc.includes("watch-only on your node"), "a name from the node is escaped; watch-only said");
    check(acc.includes("Single imported keys"), "a skipped account says why");
    check(!$("ln-acc-save-box").hidden, "the save box shows");
    $("ln-acc-body").dispatch("change", { target: { dataset: { lnAcc: "3" }, checked: true } });
    $("ln-acc-body").dispatch("change", { target: { dataset: { lnAcc: "1" }, checked: false } });
    eq(BT.accountsPreset(config, proposal, new Set([2])).wallets.length, config.wallets.length, "an already watched wallet is never added");
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    $("ln-acc-save").click(); await settle();
    eq($("lnacc-ask-text").textContent, "Save 2 changes to your wallets: the node's wallets you ticked. Enter your passphrase to confirm.", "the confirm says what will be saved");
    $("lnacc-pass").value = "pw"; $("lnacc-ok").click(); await settle();
    const apost = JSON.parse(fetchLog.find(f => f.url === "/config").body);
    eq(apost.wallets.slice(config.wallets.length).map(w => w.name), ["Node · Nested SegWit · receive", "Node · <b>cold</b> · Taproot"],
      "the save adds the ticked wallets after the ones in force — through the normal config save");
    eq([apost.passphrase, apost.wallets.length, "lightning" in apost], ["pw", config.wallets.length + 2, false], "…with the passphrase, the node untouched");
    check($("ln-acc-saved").textContent.includes("watching your node's wallet") && $("lnacc-pass").value === "", "the saved line, the passphrase cleared");
    // The gap link opens the Electrum form of Settings → Node.
    routes.unshift(["/api/lightning/accounts", [200, proposal]]);
    $("ln-acc-read").click(); await settle();
    const gapBtn = tagsIn($("ln-acc-body").innerHTML, (n, a) => n === "button" && "data-ln-gap" in a)[0];
    $("ln-acc-body").click(targetFor(gapBtn)); await settle();
    check(!$("set-node").hidden && !$("c-form").hidden && document.activeElement === $("c-gap"), "the gap link focuses the gap limit");
    BT.showSection("wallets"); await settle();
    // A seven-call macaroon: the missing call and the new bake commands; nothing to save.
    $("ln-bake").textContent = "lncli bakemacaroon --save_to bradar.macaroon … uri:/walletrpc.WalletKit/ListAccounts";
    $("ln-bake-umbrel").textContent = "docker exec -it lightning_lnd_1 lncli bakemacaroon …";
    routes.unshift(["/api/lightning/accounts", [200, { missing: "/walletrpc.WalletKit/ListAccounts", proposal: null }]]);
    $("ln-acc-read").click(); await settle();
    check($("ln-acc-body").innerHTML.includes("doesn't allow ListAccounts") && $("ln-acc-body").innerHTML.includes("uri:/walletrpc.WalletKit/ListAccounts") &&
          $("ln-acc-body").innerHTML.includes("docker exec") && $("ln-acc-save-box").hidden, "missing call: named, the bake commands, no save");
    // The node unreachable: amber, never the error red.
    routes.unshift(["/api/lightning/accounts", [502, "tor: host <i>unreachable</i>"]]);
    $("ln-acc-read").click(); await settle();
    check($("ln-acc-body").innerHTML.includes("t-warn") && !$("ln-acc-body").innerHTML.includes('class="error') &&
          $("ln-acc-body").innerHTML.includes("&lt;i&gt;unreachable") && $("ln-acc-save-box").hidden, "unreachable: an amber note, the reason escaped");

    // Core Lightning's on-chain wallet is unavailable (D62 §7): the reason once as plain
    // information, with the read button hidden, never a missing macaroon permission, a bake
    // command or a guessed descriptor. The route's missing answer (set directly below) repeats
    // nothing; the Rust route test pins that answer.
    const clnWalletCfg = JSON.parse(JSON.stringify(config));
    clnWalletCfg.lightning = { kind: "cln", onion: ONION_LN, port: 3010,
      calls: ["getinfo", "listpeerchannels", "listclosedchannels + listchainmoves", "listsendpays", "listinvoices + decode"],
      missing: ["unavailable on Core Lightning"], cert_pinned: false };
    BT = boot({ hash: "#settings" });
    routes.unshift(["/api/config", [200, clnWalletCfg]]);
    await settle();
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#settings"; fire("hashchange"); await settle();
    $("sub-wallets").click(); await settle();
    const clnMarkup = readFile(`${root}/src/web/index.html`).match(/<div id="ln-acc-box"[\s\S]*?<\/section>/)[0];
    check(!$("ln-acc-box").hidden && $("ln-acc-intro-lnd").hidden && $("ln-acc-read").hidden && $("ln-acc-read-box").hidden &&
          !clnMarkup.includes("unavailable on Core Lightning"),
      "CLN: the wallet section says Core Lightning's case once and hides the read button");
    check($("ln-acc-body").textContent.includes("The node's on-chain wallet is unavailable on Core Lightning") &&
          $("ln-acc-body").innerHTML.split("unavailable on Core Lightning").length === 2 &&
          !$("ln-acc-body").innerHTML.includes("macaroon") && !$("ln-acc-body").innerHTML.includes("doesn't allow") &&
          $("ln-acc-save-box").hidden, "CLN wallet state: unavailable on Core Lightning once, plain and no macaroon warning");
    check(!fetchLog.some(f => f.url === "/api/lightning/accounts"), "…and nothing is read from the node");
    fetchLog.length = 0;
    BT.S.ln.acc = { loading: false, data: { missing: "unavailable on Core Lightning", proposal: null }, error: "", ticked: new Set() };
    BT.showSection("wallets"); await settle();
    const clnAcc = $("ln-acc-body").innerHTML;
    check(fetchLog.length === 0 &&
          clnAcc.includes("The node's on-chain wallet is unavailable on Core Lightning") &&
          clnAcc.split("unavailable on Core Lightning").length === 2 &&
          clnAcc.includes("watch-only descriptor or xpub") &&
          !clnAcc.includes("macaroon") && !clnAcc.includes("doesn't allow") && !clnAcc.includes("lncli") &&
          !clnAcc.includes("On Umbrel") && !/wpkh\(|sh\(wpkh|tr\(/.test(clnAcc) && $("ln-acc-save-box").hidden,
      "CLN wallet state with the route's missing answer: the reason once as plain information, no macaroon command, no guessed wallet, no save box");

    // Activity: channel rows read as what they did, with the peer and the capacity.
    const lnView = { ...fx("lightning"), channels: [{ ...fx("lightning").channels[0], peer_alias: "<img src=x onerror=alert(1)>" }] };
    const peerKey = lnView.channels[0].remote_pubkey;
    const txs = fx("tx_all");
    const tagged = { ...txs,
      items: txs.items.map((t, i) => i === 0 ? { ...t, channel: { role: "close", channel_point: `${"ab".repeat(32)}:0`, peer: peerKey, capacity: 2000000 } }
        : i === 1 ? { ...t, channel: { role: "sweep", channel_point: `${"cd".repeat(32)}:1`, peer: "02" + "77".repeat(32), capacity: 300000 } } : t),
      pending: txs.pending.map((t, i) => i === 0 ? { ...t, channel: { role: "open", channel_point: `${t.txid}:0`, peer: peerKey, capacity: 750000 } } : t) };
    BT = boot({ hash: "#activity", ln: lnView });
    routes.unshift([/^\/api\/transactions(\?|$)/, [200, tagged]]);
    await settle();
    BT.S.ln.view = lnView; G.location.hash = "#overview"; fire("hashchange"); await settle();
    $("act-type").value = ""; $("act-type").dispatch("change"); G.location.hash = "#activity"; fire("hashchange"); await settle();
    const al = $("tx-list").innerHTML;
    check(al.includes(">Channel close<") && al.includes(">Channel close · swept<") && al.includes(">Channel open<"), "Activity: Channel open / close / close · swept");
    check(al.includes("&lt;img src=x onerror=alert(1)&gt;") && !al.includes("<img src=x"), "a peer alias is escaped");
    check(al.includes(`with <bdi>${"02" + "77".repeat(5)}`) || al.includes("with <bdi>0277777777"), "an unknown peer: its short key");
    check(al.includes("capacity <span class=\"amt\">0.02 000 000"), "the capacity, as an amount");
    check(!/class="[^"]*bad/.test(al), "no error color on channel rows");
    const det = BT.detailHTML({ ...fx("detail_sent"), channel: { role: "open", channel_point: `${"ef".repeat(32)}:1`, peer: peerKey, capacity: 2000000 } });
    check(det.includes("Channel open") && det.includes(`<code>${"ef".repeat(32)}:1</code>`) && det.includes("channel point"), "the detail shows the channel point");
    $("hide-toggle").click(); await settle();
    check(!$("tx-list").innerHTML.includes("0.02 000 000") && $("tx-list").innerHTML.includes("capacity"), "Hide amounts masks the capacity");
    $("hide-toggle").click(); await settle();

    // A coin's history: from a channel (the walk stops), a channel open.
    const chH = { coin: { txid: "ab".repeat(32), vout: 0, value: 400000, address: "bc1qx", wallet: "w", origin: "unknown", origin_default: false, label: null, spent: false, pending: false },
      steps: [
        { txid: "ab".repeat(32), pending: false, height: 120, time: 1700000000, fee: 500, vsize: 150, kind: "from_channel", peer: peerKey, capacity: 2000000, channel_point: `${"cd".repeat(32)}:0`,
          label: null, coin: `${"ab".repeat(32)}:0`, inputs: [{ n: 0, value: 2000000, address: null, role: "external", coin: null, origin: null, label: null }],
          outputs: [{ n: 0, value: 400000, address: "bc1qx", role: "followed", coin: `${"ab".repeat(32)}:0`, origin: "unknown", label: null }],
          added: [], gained: null, held_change: [], parents: [], end: "channel" }] };
    const hh = BT.historyHTML(chH, "coins");
    check(hh.includes("From a channel") && hh.includes("From a Lightning channel") && hh.includes("isn't on the chain"), "history: from a channel, and where it stops");
    check(hh.includes("&lt;img src=x") && !hh.includes("<img src=x"), "history: the peer alias escaped");
    check(hh.includes("back from a channel of") && hh.includes("0.02 000 000"), "history: the capacity");
    const openStep = { ...chH.steps[0], kind: "channel_open", outputs: [{ n: 0, value: 2000000, address: "bc1qf", role: "external" }, { n: 1, value: 400000, address: "bc1qx", role: "followed" }] };
    check(BT.stepAmounts(openStep).startsWith("into the channel ") && BT.stepAmounts(openStep).includes("change"), "history: a channel open says what went in and the change");
    check(BT.historyHTML({ ...chH, steps: [openStep], end: "outside" }, "coins").includes("Channel open") && BT.historyHTML({ ...chH, steps: [openStep], end: "outside" }, "coins").includes("the channel"),
      "history: a channel open step, its funding output 'the channel'");
    BT.S.hide = true;
    check(!BT.historyHTML(chH, "coins").includes("0.02 000 000"), "history: Hide amounts masks the capacity");
    BT.S.hide = false;

    // ---- D49: node wallets — left out of Receive, tagged in Settings, marked from the import ----
    const [SEG, TAP] = ["3r0wrtd9", "8vjeplfv"];
    const flagged = (node, receive) => ({ ...portfolio, wallets: portfolio.wallets.map((w, i) => ({ ...w, node: node(i), receive: receive(i) })) });
    const toReceive = async p => {
      BT = boot({ hash: "#overview", p }); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
    };
    await toReceive(flagged(i => i === 1, i => i !== 1));
    const rw = $("recv-wallets").innerHTML;
    check(!rw.includes(`data-wallet="${TAP}"`) && rw.includes(`data-wallet="${SEG}"`) && !$("recv-wallets").hidden, "Receive: the node's wallet is not in the picker");
    check(!$("recv-node").hidden && $("recv-none").hidden && !$("recv-card").hidden, "…one line says where its addresses come from; the others still work");
    check(readFile(`${root}/src/web/index.html`).match(/id="recv-node"[\s\S]*?<\/p>/)[0].includes("Take addresses for your node's wallet from your node") &&
          readFile(`${root}/src/web/index.html`).match(/id="recv-node"[\s\S]*?<\/p>/)[0].includes("lncli newaddress p2tr"), "…in the words of the guide, with the command");
    check(!fetchLog.some(f => f.url.includes(`wallet=${TAP}`)), "no address is asked for the node's wallet");
    eq(BT.receiveWallets(flagged(() => false, i => i !== 2)).map(w => w.id), [SEG, TAP], "a change-only wallet of yours is left out too");
    eq(BT.receiveWallets(portfolio).length, portfolio.wallets.length, "a portfolio without the flags: every wallet offered");
    await toReceive(flagged(() => true, () => false));
    check($("recv-wallets").hidden && $("recv-card").hidden && !$("recv-node").hidden && $("recv-none").hidden,
          "only node wallets: the line instead of a picker");
    check(!fetchLog.some(f => f.url.startsWith("/api/receive")), "…and nothing is asked");
    await toReceive(flagged(() => false, () => false));
    check($("recv-card").hidden && $("recv-node").hidden && !$("recv-none").hidden, "only change-only wallets: a plain note, no node line");
    check(!/class="[^"]*(error|bad)/.test(readFile(`${root}/src/web/index.html`).match(/id="recv-node"[\s\S]*?<\/p>/)[0]), "the node line is a hint, not an error");

    // Settings → Wallets: the tag; the markers kept by every save, dropped with a new descriptor.
    const cNode = JSON.parse(JSON.stringify(config));
    cNode.wallets[1] = { ...cNode.wallets[1], name: "Node <i>x</i>", source: "node" };
    cNode.wallets.push({ name: "Node · change", descriptor: `wpkh(${XK}/1/*)`, id: "cccccccc", kind: "Native SegWit", multisig: false,
      first_address: "bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el", source: "node", chain: "change" });
    BT = boot({ hash: "#settings" });
    routes.unshift(["/api/config", [200, cNode]]);
    await settle();
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#settings"; fire("hashchange"); await settle();
    const nwl = $("w-list").innerHTML;
    eq((nwl.match(/<span class="tag">Lightning node<\/span>/g) || []).length, 2, "Settings: a 'Lightning node' tag on each node wallet");
    check(nwl.includes("Node &lt;i&gt;x&lt;/i&gt;") && !nwl.includes("<i>x</i>"), "…the name still escaped");
    check(!/class="tag (warn|bad|pend)/.test(nwl), "…a neutral tag, not a warning");
    check(nwl.includes('<span class="muted">First change address</span> <code>bc1q8c6fshw2dlwun7ekn9qwf37cu2rn755upcp6el</code>'), "a change wallet's first address is called a change address");
    eq(BT.sectionPayload(cNode, "connection", { tor_proxy: "", electrum_onion: "", electrum_port: 1, gap_limit: 20 }, "pw").wallets.map(w => [w.source, w.chain]),
       [[null, null], ["node", null], [null, null], ["node", "change"]], "saving another section keeps the markers");
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    await saveWith("w-save", "w", "pw");
    eq(JSON.parse(fetchLog.find(f => f.url === "/config").body).wallets.map(w => [w.source, w.chain]),
       [[null, null], ["node", null], [null, null], ["node", "change"]], "Save wallets keeps them too");
    BT.S.cfg.draft[3].descriptor = `wpkh(${XK}/7/*)`;
    eq(BT.S.cfg.draft.length && (() => { const r = BT.S.cfg.draft[3]; return [r.source, r.chain]; })(), ["node", "change"], "(the draft holds them)");
    routes.unshift(["/api/wallet-id", [200, { id: "zzzzzzzz" }]]);
    $("w-save").click(); await settle();
    check(!$("w-forget").hidden && $("w-confirm-list").textContent.includes("Changing the descriptor of"), "a new descriptor asks first (another wallet)");
    $("w-pass").value = "pw"; $("w-ok").click(); await settle();
    const last = JSON.parse(fetchLog.filter(f => f.url === "/config").pop().body).wallets[3];
    eq([last.descriptor, last.source, last.chain], [`wpkh(${XK}/7/*)`, null, null], "…and the new wallet carries no markers");

    // The import: proposed wallets carry the markers; an unmarked watched wallet can be marked.
    const markProp = JSON.parse(JSON.stringify(proposal));
    markProp.proposal.accounts[0].wallets.forEach(w => { w.source = "node"; w.chain = w.chains === "change" ? "change" : null; w.mark = []; });
    markProp.proposal.accounts[1].wallets[0] = { ...markProp.proposal.accounts[1].wallets[0], source: "node", chain: null,
      watched_by: "Segwit", mark: [{ id: SEG, source: "node", chain: null }] };
    markProp.proposal.accounts[2].wallets[0] = { ...markProp.proposal.accounts[2].wallets[0], source: "node", chain: null,
      watched_by: "Taproot", mark: [] };
    BT = boot({ hash: "#settings" }); await settle();
    routes.unshift(["/api/lightning/accounts", [200, markProp]]);
    $("ln-acc-read").click(); await settle();
    const mk = $("ln-acc-body").innerHTML;
    check(/id="ln-acc-w-2" data-ln-acc="2" checked/.test(mk) && mk.includes("already watched as <bdi>Segwit</bdi> — mark as the node's wallet"),
          "an unmarked watched wallet: 'mark as the node's wallet', with a tick");
    check(/id="ln-acc-w-3" data-ln-acc="3" disabled/.test(mk) && mk.includes("already watched as <bdi>Taproot</bdi></span>"), "an already marked one: no tick");
    check(!mk.includes("may be one your node doesn't watch yet") && mk.includes("so Receive leaves them out"), "the note says Receive leaves them out");
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    await saveWith("ln-acc-save", "lnacc", "pw");
    const mpost = JSON.parse(fetchLog.find(f => f.url === "/config").body).wallets;
    eq(mpost.slice(0, 3).map(w => [w.name, w.descriptor === config.wallets.find(c => c.name === w.name).descriptor, w.source, w.chain]),
       [["Segwit", true, "node", null], ["Taproot", true, null, null], ["Vault <b>2-of-3</b>", true, null, null]],
       "saving marks the watched wallet (its descriptor unchanged), nothing else");
    eq(mpost.slice(3).map(w => [w.name, w.source, w.chain]),
       [["Node · Nested SegWit · receive", "node", null], ["Node · Native SegWit · change", "node", "change"]],
       "the added wallets carry the markers; the hybrid change wallet says change");
    const onlyMark = BT.accountsPreset(config, markProp, new Set([2]));
    eq([onlyMark.changes, onlyMark.wallets.length, onlyMark.wallets[0].source], [1, 3, "node"], "a mark alone is a change to save");
    eq(BT.accountsPreset(config, markProp, new Set()).changes, 0, "nothing ticked: nothing to save");

