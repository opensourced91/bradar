    // ---- Settings → Node → Lightning (D45, D58) ----
    for (const sec of ["connection", "security", "wallets", "privacy", "none"]) {
      check(!("lightning" in BT.sectionPayload(config, sec, { wallets: [], tor_proxy: "", electrum_onion: "", electrum_port: 1, gap_limit: 1, auto_lock_minutes: 1, dust_threshold_sats: 1 }, "pw")),
        `a ${sec} save sends no lightning field (the server keeps the node)`);
    }
    // lndconnect: host, port and cert kept; the macaroon never read.
    const ONION_LN = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion";
    const ONION_LN2 = "x" + ONION_LN.slice(1);
    const STORED_ROWS = "the stored payments, invoices and channel transactions";
    const DIFFERENT_NODE = "If this is a different node, the stored payments, invoices and channel transactions copied from the old one are deleted.";
    const certB64url = "MIIBkTCCATeg-_AwIBAgIUZm9v";
    const link = `lndconnect://${ONION_LN.toUpperCase()}:8080?cert=${certB64url}&macaroon=AgEDbG5kAdminMacaroonSecret`;
    const parsed = BT.parseLndconnect(link);
    check(parsed.host === ONION_LN && parsed.port === 8080 && parsed.macaroon === true && !JSON.stringify(parsed).includes("AdminMacaroonSecret"),
      "lndconnect: host (lowercased) and port, the macaroon only noticed");
    check(parsed.cert.startsWith("-----BEGIN CERTIFICATE-----\nMIIBkTCCATeg+/AwIBAgIUZm9v==\n") && parsed.cert.trim().endsWith("-----END CERTIFICATE-----"),
      "lndconnect: the base64url certificate becomes PEM");
    eq(BT.parseLndconnect(`lndconnect://${ONION_LN}`).port, 8080, "lndconnect without a port: 8080");
    eq(BT.parseLndconnect(`lndconnect://${ONION_LN}`).cert, "", "…and without a certificate: none");
    for (const bad of ["https://x.onion:8080", `lndconnect://${ONION_LN}:70000`, `lndconnect://${ONION_LN}:8080?cert=<script>`, ""]) {
      eq(BT.parseLndconnect(bad), null, `not an lndconnect link: ${bad || "(empty)"}`);
    }
    BT = boot({ hash: "#settings" }); await settle();
    $("sub-node").click(); await settle();
    check(!$("set-node").hidden && $("ln-summary-box").hidden && !$("ln-form").hidden && $("ln-cancel").hidden && $("ln-remove-box").hidden,
      "Settings → Node, no node yet: the three steps at once, no summary, no Remove");
    check($("ln-acc-box").hidden, "…and no 'Watch the node's on-chain wallet' in Wallets");
    const page = readFile(`${root}/src/web/index.html`);
    const CALLS8 = "uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts";
    const BAKE = `lncli bakemacaroon --save_to bradar.macaroon ${CALLS8}`;
    check(page.includes(`<pre class="cmd" id="ln-bake">${BAKE}</pre>`) &&
          page.includes(`<pre class="cmd" id="ln-bake-umbrel">docker exec -it lightning_lnd_1 lncli bakemacaroon ${CALLS8}</pre>`),
      "the exact bake command, and the Umbrel one, are on the page");
    const steps = page.slice(page.indexOf('<ol class="steps">'), page.indexOf("</ol>"));
    check(["Where your node is", "Bake a macaroon that can only read", "Give the app the macaroon"].every((h, i, all) =>
            steps.includes(`<h4>${h}</h4>`) && (i === 0 || steps.indexOf(h) > steps.indexOf(all[i - 1]))), "three numbered steps, in order");
    check(steps.indexOf('id="ln-link"') < steps.indexOf("An lndconnect link from Umbrel carries your admin macaroon") &&
          steps.indexOf("admin macaroon") < steps.indexOf('id="ln-onion"'), "the admin-macaroon warning sits next to the lndconnect field");
    check(/<details class="ln-cert-box">\s*<summary>TLS certificate \(optional\)<\/summary>[\s\S]*id="ln-cert"[\s\S]*<\/details>/.test(steps), "the certificate behind a disclosure");
    eq([(steps.match(/id="ln-copy-bake"/g) || []).length, (steps.match(/id="ln-copy-rune"/g) || []).length], [1, 1], "one Copy button per node kind");
    $("ln-bake").textContent = BAKE;
    $("ln-bake-umbrel").textContent = `docker exec -it lightning_lnd_1 lncli bakemacaroon ${CALLS8}`;
    check(!$("ln-bake-box").hidden && $("ln-bake-umbrel-box").hidden && $("ln-bake-lncli").getAttribute("aria-pressed") === "true", "lncli shown at first");
    $("ln-copy-bake").click(); await settle();
    eq(clipboard[clipboard.length - 1], BAKE, "Copy command copies it");
    $("ln-bake-umb").click(); await settle();
    check($("ln-bake-box").hidden && !$("ln-bake-umbrel-box").hidden && $("ln-bake-umb").getAttribute("aria-pressed") === "true", "the switch shows the Umbrel one");
    $("ln-copy-bake").click(); await settle();
    eq(clipboard[clipboard.length - 1], `docker exec -it lightning_lnd_1 lncli bakemacaroon ${CALLS8}`, "…and the same Copy button copies it");
    $("ln-bake-lncli").click(); await settle();
    $("ln-link").value = link; $("ln-link-use").click(); await settle();
    check($("ln-onion").value === ONION_LN && $("ln-port").value === "8080" && $("ln-cert").value.startsWith("-----BEGIN CERTIFICATE-----"),
      "Fill in from the link: address, port, certificate");
    check($("ln-link").value === "" && $("ln-link-note").textContent.includes("macaroon was ignored"), "the link is cleared at once; its macaroon was ignored");
    // No macaroon yet: refused on the page, nothing posted.
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    $("ln-save").click(); await settle();
    check($("ln-error").textContent.includes("Add the macaroon") && BT.S.cfg.ask === null && fetchLog.every(f => f.url !== "/config"), "no macaroon: asked for, nothing sent");
    // A macaroon file: read as bytes, sent as hex.
    $("ln-mac-file").files = [{ name: "bradar.macaroon", size: 3, arrayBuffer: async () => new Uint8Array([2, 1, 0xab]).buffer }];
    $("ln-mac-file").dispatch("change"); await settle();
    eq($("ln-mac-name").textContent, "bradar.macaroon", "the chosen file's name shows");
    $("ln-save").click(); await settle();
    check($("ln-ask-text").textContent.startsWith(`Save your Lightning node: ${ONION_LN.slice(0, 10)}…${ONION_LN.slice(-12)}:8080, a new macaroon, a pinned certificate.`) &&
          !$("ln-ask-text").textContent.includes("different node"),
      "the confirm says what will be saved, with no warning about an old node");
    $("ln-pass").value = "pw"; $("ln-ok").click(); await settle();
    const lpost = JSON.parse(fetchLog.find(f => f.url === "/config").body);
    eq(lpost.lightning, { onion: ONION_LN, port: 8080, macaroon: "0201ab", cert: parsed.cert.trim() }, "Save posts address, port, the macaroon hex and the certificate");
    check(fetchLog.every(f => !String(f.body ?? "").includes("AdminMacaroonSecret") && !f.url.includes("AdminMacaroonSecret")),
      "the lndconnect macaroon never leaves the page");
    eq([lpost.tor_proxy, lpost.wallets.length, lpost.gap_limit], [config.tor_proxy, config.wallets.length, config.gap_limit], "…with the rest of the config as it is");
    check($("ln-cert").value === "" && $("ln-mac-hex").value === "" && $("ln-mac-name").textContent === "" && $("ln-pass").value === "",
      "after saving, the secrets are cleared from the form");
    check($("ln-saved").textContent.includes("connecting to your Lightning node"), "the saved line");
    check(fetchLog.filter(f => f.url === "/api/lightning").length >= 1, "…and the Lightning state is read again");
    const big = { name: "admin.macaroon", size: 5000, arrayBuffer: async () => new ArrayBuffer(5000) };
    $("ln-mac-file").files = [big]; $("ln-mac-file").dispatch("change"); await settle();
    check($("ln-error").textContent.includes("too large"), "an oversized file is refused on the page");

    // Core Lightning: the kind selector swaps to the rune setup, its exact command and server.pem.
    const RUNE_CMD = `lightning-cli createrune restrictions='[["method=getinfo","method=listpeerchannels","method=listclosedchannels","method=listchainmoves","method=listsendpays","method=listinvoices","method=decode"]]'`;
    BT = boot({ hash: "#settings" }); await settle();
    $("sub-node").click(); await settle();
    const pageCln = readFile(`${root}/src/web/index.html`);
    check(pageCln.includes(`<pre class="cmd" id="ln-rune-create">${RUNE_CMD}</pre>`), "the exact rune create command is on the page");
    $("ln-kind-cln").click(); await settle();
    check($("ln-kind-cln").getAttribute("aria-pressed") === "true" && $("ln-kind-lnd").getAttribute("aria-pressed") === "false" &&
          $("ln-lnd-link-box").hidden && !$("ln-cln-address-hint").hidden && $("ln-lnd-step2").hidden && !$("ln-cln-step2").hidden &&
          $("ln-lnd-cred").hidden && !$("ln-cln-cred").hidden, "Core Lightning chosen: the lndconnect link and macaroon steps give way to the rune ones");
    eq([$("ln-cert-label").textContent, $("ln-port").placeholder, $("ln-port").value], ["Your node's server.pem", "3010", ""], "Core Lightning's certificate file, clnrest's usual port and an empty port (the default applies)");
    $("ln-rune-create").textContent = RUNE_CMD;
    $("ln-copy-rune").click(); await settle();
    eq(clipboard[clipboard.length - 1], RUNE_CMD, "the rune command has its own Copy button");
    // No rune yet: refused on the page, nothing posted.
    fetchLog.length = 0;
    $("ln-onion").value = ONION_LN;
    routes.unshift(["/config", [200, ""]]);
    $("ln-save").click(); await settle();
    check($("ln-error").textContent.includes("Add the rune") && BT.S.cfg.ask === null && fetchLog.every(f => f.url !== "/config"),
      "Core Lightning with no rune: asked for, nothing sent");
    // A rune and a certificate: sent with kind "cln", the rune trimmed, never a macaroon.
    $("ln-rune").value = "  test-rune-value  ";
    $("ln-cert").value = "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----";
    $("ln-save").click(); await settle();
    check($("ln-ask-text").textContent.startsWith(`Save your Lightning node: ${ONION_LN.slice(0, 10)}…${ONION_LN.slice(-12)}:3010, a new rune, a pinned certificate.`) &&
          !$("ln-ask-text").textContent.includes("different node"),
      "the Core Lightning confirm says what will be saved, with no warning about an old node");
    $("ln-pass").value = "pw"; $("ln-ok").click(); await settle();
    const cpost = JSON.parse(fetchLog.find(f => f.url === "/config").body);
    eq(cpost.lightning, { onion: ONION_LN, port: 3010, kind: "cln", rune: "test-rune-value",
      cert: "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----" },
      "Save posts kind cln, the address, port 3010 by default, the rune and the pinned certificate");
    check($("ln-rune").value === "" && $("ln-cert").value === "" && $("ln-pass").value === "", "after saving, the rune and certificate are cleared from the form");
    check(!JSON.stringify(cpost).includes("macaroon"), "a Core Lightning save never sends a macaroon");

    // A stored Core Lightning node: a rune summary, no unavailable-wallet warning, and a rune
    // missing a method names it with rune advice (never a macaroon one).
    const CLN_CALLS = ["getinfo", "listpeerchannels", "listclosedchannels + listchainmoves", "listsendpays", "listinvoices + decode"];
    const lnClnCfg = { ...config, lightning: { kind: "cln", onion: ONION_LN, port: 3010, calls: CLN_CALLS,
      missing: ["unavailable on Core Lightning"], cert_pinned: true } };
    BT = boot({ hash: "#settings" });
    routes.unshift(["/api/config", [200, lnClnCfg]]);
    await settle();
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#settings"; fire("hashchange"); await settle();
    $("sub-node").click(); await settle();
    check($("ln-current").textContent.includes(":3010 · Core Lightning · rune set · 5 of 5 calls allowed · certificate pinned") &&
          !$("ln-current").textContent.includes("unavailable on Core Lightning") && !$("ln-current").textContent.includes("macaroon") &&
          $("ln-current-note").hidden, "a complete rune: rune summary, 5 of 5 calls, no missing-permission warning");
    check($("ln-remove-hint").textContent.includes("rune and certificate") && !$("ln-remove-hint").textContent.includes("macaroon") &&
          $("ln-remove-hint").textContent.includes(`deletes ${STORED_ROWS} copied from it`) &&
          $("ln-acc-intro-lnd").hidden && $("ln-acc-read").hidden,
      "the remove hint and the on-chain wallet button follow the node kind");
    const clnMissingCfg = { ...lnClnCfg, lightning: { ...lnClnCfg.lightning,
      calls: CLN_CALLS.filter(c => c !== "listsendpays"), missing: ["listsendpays", "unavailable on Core Lightning"] } };
    BT.S.cfg.server = clnMissingCfg; BT.showSection("node"); await settle();
    check($("ln-current").textContent.includes("4 of 5 calls allowed (not listsendpays)") &&
          !$("ln-current").textContent.includes("unavailable on Core Lightning") && !$("ln-current-note").hidden &&
          $("ln-current-note").textContent.includes("rune doesn't allow listsendpays") &&
          $("ln-current-note").textContent.includes("create a new rune") && !$("ln-current-note").textContent.includes("macaroon"),
      "a rune missing a method: the warning names it, with advice for a rune");
    BT.S.cfg.server = lnClnCfg; BT.showSection("node"); await settle();
    $("ln-remove").click(); await settle();
    check($("lnrm-ask-text").textContent.startsWith("Remove your Lightning node from this app? Its address, rune and certificate are deleted") &&
          $("lnrm-ask-text").textContent.includes(`${STORED_ROWS} are deleted from history.db`),
      "Remove on a Core Lightning node names its rune and the stored rows");
    $("lnrm-ask-no").click(); await settle();
    $("ln-change").click(); await settle();
    check(!$("ln-form").hidden && $("ln-summary-box").hidden && $("ln-kind-cln").getAttribute("aria-pressed") === "true" &&
          !$("ln-cln-cred").hidden && $("ln-lnd-cred").hidden && document.activeElement === $("ln-onion"),
      "Change on a Core Lightning node opens the rune steps at its onion address");
    eq(String($("ln-port").value), "3010", "opening Change fills in the stored Core Lightning port");
    $("ln-kind-lnd").click(); await settle();
    check($("ln-port").value === "" && $("ln-port").placeholder === "8080",
      "switching a stored Core Lightning node to LND clears the clnrest port so LND's 8080 default applies");
    $("ln-kind-cln").click(); await settle();
    eq($("ln-port").value, "3010", "switching back to the stored kind restores the stored Core Lightning port");
    $("ln-port").value = "3011"; $("ln-save").click(); await settle();
    check(!$("ln-ask-text").textContent.includes("different node"), "changing only a Core Lightning port: no warning about another node's history");
    $("ln-pass").value = "pw"; $("ln-ok").click(); await settle();
    const cport = JSON.parse(fetchLog.filter(f => f.url === "/config").pop().body).lightning;
    eq(cport, { onion: ONION_LN, port: 3011, kind: "cln" }, "changing a CLN port only: kind cln, no rune sent (the stored one is kept)");
    $("ln-change").click(); await settle();
    $("ln-onion").value = ONION_LN2; $("ln-save").click(); await settle();
    check($("ln-ask-text").textContent.includes(DIFFERENT_NODE),
      "changing a Core Lightning node's address: the confirm warns the old node's stored rows go");
    $("ln-ask-no").click(); await settle();
    $("ln-onion").value = ONION_LN;
    $("ln-kind-lnd").click(); await settle();
    check(!$("ln-lnd-link-box").hidden && $("ln-cln-step2").hidden && !$("ln-lnd-step2").hidden && $("ln-cert-label").textContent === "Your node's tls.cert",
      "switching the open form to LND brings back the macaroon steps");
    fetchLog.length = 0; routes.unshift(["/config", [200, ""]]);
    $("ln-port").value = "8080"; $("ln-save").click(); await settle();
    check($("ln-error").textContent.includes("Add the macaroon") && fetchLog.every(f => f.url !== "/config"),
      "switching from a CLN node to LND needs a macaroon, asked for before anything is sent");
    $("ln-mac-hex").value = "0201ab"; await saveWith("ln-save", "ln", "pw");
    const cswitch = JSON.parse(fetchLog.find(f => f.url === "/config").body).lightning;
    eq(cswitch, { onion: ONION_LN, port: 8080, kind: "lnd", macaroon: "0201ab" }, "a switch to LND sends kind lnd and the macaroon, no rune");
    // A macaroon missing a call keeps its old warning and advice (no core-lightning phrase).
    const lndMissing = { ...lnClnCfg, lightning: { kind: "lnd", onion: ONION_LN, port: 8080,
      calls: ["/lnrpc.Lightning/GetInfo"], missing: ["/lnrpc.Lightning/ListChannels"], cert_pinned: false } };
    check(BT.lnCurrentText(lndMissing.lightning).includes("LND · macaroon set · 1 of 2 calls allowed (not ListChannels)") &&
          !BT.lnCurrentText(lndMissing.lightning).includes("unavailable on Core Lightning"),
      "an LND macaroon missing a call keeps its macaroon summary");

    // A stored node: only its address comes back; a save without new secrets sends none.
    const lnCfg = { ...config, lightning: { onion: ONION_LN, port: 8080, calls: ["/lnrpc.Lightning/GetInfo", "/lnrpc.Lightning/ListChannels",
      "/lnrpc.Lightning/PendingChannels", "/lnrpc.Lightning/ClosedChannels", "/lnrpc.Lightning/ChannelBalance",
      "/lnrpc.Lightning/ListPayments", "/lnrpc.Lightning/ListInvoices"], missing: [], cert_pinned: true } };
    BT = boot({ hash: "#settings" });
    routes.unshift(["/api/config", [200, lnCfg]]);
    await settle();
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#settings"; fire("hashchange"); await settle();
    $("sub-node").click(); await settle();
    check($("ln-current").textContent.includes(":8080 · LND · macaroon set · 7 of 7 calls allowed · certificate pinned") && !$("ln-remove-box").hidden &&
          !$("ln-summary-box").hidden && $("ln-form").hidden, "a stored node: a summary line (where, how many calls, pinned) with Change — and Remove");
    check($("ln-remove-hint").textContent.includes("macaroon and certificate") && !$("ln-remove-hint").textContent.includes("rune") &&
          $("ln-remove-hint").textContent.includes(`deletes ${STORED_ROWS} copied from it`),
      "the LND remove hint names the macaroon and the stored rows it deletes");
    check(!$("ln-acc-box").hidden, "…and Wallets offers 'Watch the node's on-chain wallet'");
    const pageN = readFile(`${root}/src/web/index.html`);
    const nodeHTML = pageN.slice(pageN.indexOf('id="set-node"'), pageN.indexOf('id="set-privacy"'));
    check(nodeHTML.indexOf('id="ln-form"') < nodeHTML.indexOf('class="danger" id="ln-remove-box"') && /class="danger" id="ln-remove-box"[\s\S]*<\/section>\s*$/.test(nodeHTML.slice(0, nodeHTML.lastIndexOf("</section>") + 10)),
          "Remove sits in a danger area at the bottom of the Node section");
    $("ln-change").click(); await settle();
    check(!$("ln-form").hidden && $("ln-summary-box").hidden && !$("ln-cancel").hidden && document.activeElement === $("ln-link"), "Change opens the steps");
    $("ln-port").value = "9999"; $("ln-cancel").click(); await settle();
    check($("ln-form").hidden && String($("ln-port").value) === "8080" && document.activeElement === $("ln-change"), "Cancel closes them, the stored values back");
    $("ln-change").click(); await settle();
    eq([$("ln-onion").value, String($("ln-port").value), $("ln-cert").value, $("ln-mac-hex").value], [ONION_LN, "8080", "", ""], "only the address is filled in");
    $("ln-onion").value = ONION_LN2; $("ln-save").click(); await settle();
    check($("ln-ask-text").textContent.includes(DIFFERENT_NODE),
      "changing the LND address: the confirm warns the old node's stored rows go");
    $("ln-ask-no").click(); await settle();
    $("ln-onion").value = ONION_LN;
    $("ln-kind-cln").click(); await settle();
    check($("ln-port").value === "" && $("ln-port").placeholder === "3010",
      "switching a stored LND node to Core Lightning clears the LND port so clnrest's 3010 default applies");
    $("ln-kind-lnd").click(); await settle();
    eq($("ln-port").value, "8080", "switching back to the stored kind restores the stored LND port");
    eq(BT.lnCurrentText({ ...lnCfg.lightning, calls: lnCfg.lightning.calls.slice(0, 2), missing: lnCfg.lightning.calls.slice(2), cert_pinned: false }).split(" · ").slice(3).join(" · "),
      "2 of 7 calls allowed (not PendingChannels, ClosedChannels, ChannelBalance, ListPayments, ListInvoices) · any certificate for this onion", "a subset and no pin, in words");
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    $("ln-port").value = "8081"; $("ln-save").click(); await settle();
    check(!$("ln-ask-text").textContent.includes("different node"), "changing only the LND port: no warning about another node's history");
    $("ln-pass").value = "pw"; $("ln-ok").click(); await settle();
    eq(JSON.parse(fetchLog.find(f => f.url === "/config").body).lightning, { onion: ONION_LN, port: 8081 }, "changing the port only: no macaroon, no certificate sent");
    check($("ln-form").hidden && !$("ln-summary-box").hidden, "saved: back to the summary line");
    // Remove asks first (inline, with the passphrase), then posts remove.
    fetchLog.length = 0;
    $("ln-remove").click(); await settle();
    check(!$("lnrm-ask").hidden && fetchLog.every(f => f.url !== "/config") && $("lnrm-ok").textContent === "Remove" &&
          $("lnrm-ask-text").textContent.startsWith("Remove your Lightning node from this app?") &&
          $("lnrm-ask-text").textContent.includes("macaroon and certificate") &&
          $("lnrm-ask-text").textContent.includes(`${STORED_ROWS} are deleted from history.db`),
          "Remove asks first, naming the macaroon and the stored rows");
    $("lnrm-pass").value = "pw"; $("lnrm-ok").click(); await settle();
    eq(JSON.parse(fetchLog.find(f => f.url === "/config").body).lightning, { remove: true }, "…then posts remove");
    // A refusal from the server (the admin macaroon) is shown as text.
    routes.unshift(["/config", [400, "This macaroon allows more than this app reads (info:read, <b>x</b>), so it is refused … lncli bakemacaroon"]]);
    $("ln-change").click(); $("ln-mac-hex").value = "0201"; await saveWith("ln-save", "ln", "pw");
    check($("ln-ask-error").textContent.includes("so it is refused") && !$("ln-ask-error").innerHTML.includes("<b>"), "a refused macaroon: the server's reason, as text");
    // Saving another section never sends the node.
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    await saveWith("c-save", "c", "pw");
    check(!("lightning" in JSON.parse(fetchLog.find(f => f.url === "/config").body)), "Save connection sends no lightning field");
    // Restart before Settings has been opened: the Lightning view read at open says a node is there.
    BT = boot({ hash: "#overview", ln: { ...LN_NONE, state: "connected" } });
    await settle();
    BT.onState({ ...liveState, phase: "failed", error: "internal error: x" });
    check(BT.S.cfg.server === null && !$("pill-restart").hidden && $("pill-restart").title.includes(LIGHTNING_LOSS),
      "Restart, Settings never opened: its title names the stored Lightning history");
    // Same onion, the other node software: another node, so the old rows go.
    for (const [from, to, port] of [["lnd", "cln", 8080], ["cln", "lnd", 3010]]) {
      BT = boot({ hash: "#overview" });
      routes.unshift(["/api/config", [200, { ...config, lightning: { kind: from, onion: ONION_LN, port, calls: [], missing: [], cert_pinned: false } }]]);
      G.location.hash = "#settings"; fire("hashchange"); await settle();
      $("sub-node").click(); await settle();
      $("ln-change").click(); await settle();
      $(`ln-kind-${to}`).click(); await settle();
      if (to === "cln") $("ln-rune").value = "r"; else $("ln-mac-hex").value = "0201ab";
      $("ln-save").click(); await settle();
      check($("ln-ask-text").textContent.includes(DIFFERENT_NODE), `${from} to ${to} at the same onion: the confirm warns the old node's stored rows go`);
    }

