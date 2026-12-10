    // ---- Settings → Node → Lightning (D45, D58) ----
    for (const sec of ["connection", "security", "wallets", "privacy", "none"]) {
      check(!("lightning" in BT.sectionPayload(config, sec, { wallets: [], tor_proxy: "", electrum_onion: "", electrum_port: 1, gap_limit: 1, auto_lock_minutes: 1, dust_threshold_sats: 1 }, "pw")),
        `a ${sec} save sends no lightning field (the server keeps the node)`);
    }
    // lndconnect: host, port and cert kept; the macaroon never read.
    const ONION_LN = "fakenodefakenodefakenodefakenodefakenodefakenodefakenode.onion";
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
    eq((steps.match(/id="ln-copy-[a-z]+"/g) || []).length, 1, "one Copy button");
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
    check($("ln-ask-text").textContent.startsWith(`Save your Lightning node: ${ONION_LN.slice(0, 10)}…${ONION_LN.slice(-12)}:8080, a new macaroon, a pinned certificate.`),
      "the confirm says what will be saved");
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

    // A stored node: only its address comes back; a save without new secrets sends none.
    const lnCfg = { ...config, lightning: { onion: ONION_LN, port: 8080, calls: ["/lnrpc.Lightning/GetInfo", "/lnrpc.Lightning/ListChannels",
      "/lnrpc.Lightning/PendingChannels", "/lnrpc.Lightning/ClosedChannels", "/lnrpc.Lightning/ChannelBalance",
      "/lnrpc.Lightning/ListPayments", "/lnrpc.Lightning/ListInvoices"], missing: [], cert_pinned: true } };
    BT = boot({ hash: "#settings" });
    routes.unshift(["/api/config", [200, lnCfg]]);
    await settle();
    BT.S.stale.cfg = true; G.location.hash = "#overview"; fire("hashchange"); G.location.hash = "#settings"; fire("hashchange"); await settle();
    $("sub-node").click(); await settle();
    check($("ln-current").textContent.includes(":8080 · macaroon set · 7 of 7 calls allowed · certificate pinned") && !$("ln-remove-box").hidden &&
          !$("ln-summary-box").hidden && $("ln-form").hidden, "a stored node: a summary line (where, how many calls, pinned) with Change — and Remove");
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
    eq(BT.lnCurrentText({ ...lnCfg.lightning, calls: lnCfg.lightning.calls.slice(0, 2), missing: lnCfg.lightning.calls.slice(2), cert_pinned: false }).split(" · ").slice(2).join(" · "),
      "2 of 7 calls allowed (not PendingChannels, ClosedChannels, ChannelBalance, ListPayments, ListInvoices) · any certificate for this onion", "a subset and no pin, in words");
    fetchLog.length = 0;
    routes.unshift(["/config", [200, ""]]);
    $("ln-port").value = "8081"; await saveWith("ln-save", "ln", "pw");
    eq(JSON.parse(fetchLog.find(f => f.url === "/config").body).lightning, { onion: ONION_LN, port: 8081 }, "changing the port only: no macaroon, no certificate sent");
    check($("ln-form").hidden && !$("ln-summary-box").hidden, "saved: back to the summary line");
    // Remove asks first (inline, with the passphrase), then posts remove.
    fetchLog.length = 0;
    $("ln-remove").click(); await settle();
    check(!$("lnrm-ask").hidden && fetchLog.every(f => f.url !== "/config") && $("lnrm-ok").textContent === "Remove" &&
          $("lnrm-ask-text").textContent.startsWith("Remove your Lightning node from this app?"), "Remove asks first");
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

