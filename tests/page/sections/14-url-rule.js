    // ---- D51: the Receive QR code through api(); no request to a gated route without the key ----
    const SVG_HDR = { "Content-Type": "image/svg+xml" };
    const toRecv = async () => {
      BT = boot({ hash: "#overview" }); await settle();
      G.location.hash = "#receive"; fire("hashchange"); await settle();
    };
    // Answers held back, sent in any order: only the one for the address shown is used.
    let held = [];
    const holdQr = () => routes.unshift([/^\/api\/receive\/qr\?/, url =>
      new Promise(res => held.push({ url, send: () => res([200, QR_SVG, SVG_HDR]) }))]);
    held = []; BT = boot({ hash: "#overview" }); await settle(); holdQr();
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    $("recv-next").click(); await settle();
    eq(held.map(h => /index=(\d+)/.exec(h.url)[1]), [String(seg.index), String(seg.index + 1)], "two QR codes asked, both still on their way");
    check($("recv-qr").hidden, "…no image meanwhile (never another address's code)");
    let made = blobs.made.length;
    held[0].send(); await settle();
    const late = `blob:test/${made + 1}`;
    check($("recv-qr").hidden && blobs.revoked.has(late), "an answer for the address before arrives late: revoked, not shown");
    held[1].send(); await settle();
    check(!$("recv-qr").hidden && $("recv-qr").src === `blob:test/${made + 2}`, "the shown address's answer is the image");
    check($("recv-qr").alt.includes(BT.S.recv.data.address), "…its alt names that address");
    // A wallet switched while its code is on the way.
    held = []; BT = boot({ hash: "#overview" }); await settle(); holdQr();
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    $("recv-wallets").click(targetFor(tagsIn($("recv-wallets").innerHTML, (n, a) => n === "button" && a["data-wallet"] === "sg6uwpvu")[0]));
    await settle();
    made = blobs.made.length;
    held[0].send(); await settle();
    check(held[0].url.includes("wallet=3r0wrtd9") && blobs.revoked.has(`blob:test/${made + 1}`) && $("recv-qr").hidden,
          "a wallet switched meanwhile: the old wallet's code is dropped");
    check(held.length === 2 && held[1].url.includes("wallet=sg6uwpvu"), "…and the new wallet's is asked");
    // Failures: the image hidden, one neutral line; the address and Copy keep working.
    for (const [what, reply] of [["an error", [500, "boom"]], ["not an SVG", [200, "<html></html>", { "Content-Type": "text/html" }]]]) {
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift([/^\/api\/receive\/qr\?/, reply]);
      made = blobs.made.length;
      G.location.hash = "#receive"; fire("hashchange"); await settle();
      check($("recv-qr").hidden && !$("recv-qr-failed").hidden && blobs.made.length === made, `QR code: ${what} → no image, the line instead`);
      $("recv-copy").click(); await settle();
      check($("recv-address").textContent.length > 20 && clipboard[clipboard.length - 1] === seg.address, `…the address and Copy still work (${what})`);
    }
    const failedLine = readFile(`${root}/src/web/index.html`).match(/<p id="recv-qr-failed"[^>]*>[^<]*<\/p>/)[0];
    check(failedLine.includes("Copy the address instead") && !/error|bad|alert/.test(failedLine), "the line is plain words, not an error");
    BT = boot({ hash: "#overview" }); await settle();
    routes.unshift([/^\/api\/receive\/qr\?/, [401, "locked"]]);
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    check(!("bradar.key" in storage) && G.location.href === "/", "QR code: a 401 is the session ending (the key forgotten, the start page)");
    // Receive left, Lock: the object URL is let go.
    await toRecv();
    let shown = $("recv-qr").src;
    G.location.hash = "#coins"; fire("hashchange"); await settle();
    check(blobs.revoked.has(shown) && !$("recv-qr").src, "leaving Receive revokes its QR code's object URL");
    G.location.hash = "#receive"; fire("hashchange"); await settle();
    check(/^blob:/.test($("recv-qr").src) && $("recv-qr").src !== shown && !$("recv-qr").hidden, "…and coming back fetches it again");
    shown = $("recv-qr").src;
    routes.unshift(["/logout", [303, ""]]);
    $("lock").click(); await settle();
    check(blobs.revoked.has(shown), "Lock revokes it too");
    // The recorder itself notices each way round api() (then forgets these test entries).
    const seen = bypasses.length;
    const probe = document.createElement("img");
    probe.src = "/api/receive/qr?wallet=x";
    probe.setAttribute("src", "/api/receive/qr?wallet=x");
    $("recv-index").innerHTML = '<a href="/rescan">x</a>';
    new G.Image().src = "/api/history";
    new G.EventSource("/api/live?k=x");
    await G.fetch("/api/live");
    await G.fetch("/config", { method: "POST" });
    eq(bypasses.splice(seen).map(b => b.split(":")[0]),
       ["src property", "src attribute", "markup href", "new Image", "EventSource", "fetch without X-BT-Key", "fetch without X-BT-Key"],
       "the URL recorder notices an src, an attribute, markup, an Image, a stream elsewhere, a fetch without the key");
    // Over every page booted in this run (every tab the harness drives):
    check(bypasses.length === 0,
      `no request to a gated route goes round api() (only the event stream takes ?k=)${bypasses.length ? ` — ${[...new Set(bypasses)].slice(0, 5).join("; ")}` : ""}`);

