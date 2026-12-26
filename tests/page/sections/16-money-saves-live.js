    // ---- 16. saves, page figures and live reloads: what a wrong line would change ----
    // Each section's save sends the server's values for every other setting, so a save resets
    // nothing, and an unsaved wallet edit never rides along. No stored value here is a default.
    {
      BT = boot({ hash: "#settings" }); await settle();
      const server = { ...JSON.parse(JSON.stringify(config)), revision: 12, gap_limit: 137, auto_lock_minutes: 7,
        dust_threshold_sats: 777, check_next_spends: false, tor_proxy: "127.0.0.1:9999", electrum_port: 50009 };
      server.wallets[0] = { ...server.wallets[0], origin: "kyc", origin_source: "exchange-a", source: "node", chain: "receive" };
      const KEPT = ["revision", "wallets", "tor_proxy", "electrum_onion", "electrum_port", "gap_limit", "auto_lock_minutes",
        "dust_threshold_sats", "check_next_spends"];
      const asSaved = { ...server, wallets: server.wallets.map(w => ({ name: w.name, descriptor: w.descriptor,
        origin: w.origin ?? null, origin_source: w.origin_source ?? null, source: w.source ?? null, chain: w.chain ?? null })) };
      BT.S.cfg.server = server;
      BT.S.cfg.draft = server.wallets.map(w => ({ ...w, editing: false, orig: { name: w.name, descriptor: w.descriptor } }));
      BT.S.cfg.draft[1].name = "half-typed";
      BT.S.cfg.draft.pop();
      const own = { connection: { tor_proxy: "127.0.0.1:1", electrum_onion: "x.onion", electrum_port: 1, gap_limit: 1 },
        security: { auto_lock_minutes: 1 }, privacy: { dust_threshold_sats: 1, check_next_spends: true },
        wallets: { wallets: [] }, lightning: { lightning: { remove: true } } };
      for (const [section, values] of Object.entries(own)) {
        const body = BT.sectionPayload(server, section, values, "pw");
        const rest = KEPT.filter(k => !(k in values));
        eq(rest.map(k => body[k]), rest.map(k => asSaved[k]), `saving ${section} keeps every other setting as the server has it`);
      }
      // The node's ticked wallets are added after the ones in force, which stay as they are.
      const added = { name: "Node", descriptor: "wpkh(node)", origin: null, origin_source: null, source: "node", chain: null };
      const ticked = BT.accountsPreset(server, { proposal: { accounts: [{ wallets: [{ name: "Node", descriptor: "wpkh(node)", source: "node" }] }] } }, new Set([0]));
      const acc = BT.sectionPayload(server, "lnacc", ticked, "pw");
      eq(KEPT.map(k => acc[k]), KEPT.map(k => k === "wallets" ? [...asSaved.wallets, added] : asSaved[k]),
        "saving the node's ticked wallets keeps every other wallet and setting as the server has it");
    }
    // A pending payment is among the five recent rows, also with five stored ones.
    {
      const recent = JSON.parse(JSON.stringify(fx("tx_recent")));
      while (recent.items.length < 5) recent.items.push({ ...recent.items[0] });
      recent.pending = [{ ...fx("tx_all").pending[0] }];
      BT = boot({ hash: "#overview", recent }); await settle();
      check($("recent").innerHTML.includes(recent.pending[0].txid), "a pending tx is among the five recent rows");
    }
    // A folded run with an unknown value has no total: a partial sum is no figure.
    {
      const d = JSON.parse(JSON.stringify(fx("detail_sent")));
      const many = Array.from({ length: 12 }, (_, i) => ({ ...d.inputs[0], prev_vout: i, owner: null,
        value: i === 5 ? null : i ? 1000 : 5000 }));
      const gap = /\d+ more inputs[\s\S]*?<\/button>/.exec(BT.detailHTML({ ...d, privacy: [], inputs: many }))?.[0] ?? "";
      check(gap.includes("11 more inputs · #2–#12 · not yours") && !gap.includes("amt"),
        "a fold with an unknown value shows no total");
    }
    // A peer chooses its own alias: it is shown as text, never markup.
    {
      const key = "02" + "ab".repeat(32);
      BT.S.ln.view = { channels: [{ remote_pubkey: key, peer_alias: "<a href=//x>pay</a>" }] };
      const row = BT.lnTxRowHTML({ kind: "sent", status: "succeeded", destination: key, amount_msat: 1000, fee_msat: 0, time: 1700000000 });
      check(row.includes("to &lt;a href=//x&gt;pay&lt;/a&gt;") && !row.includes("<a href"), "a hostile peer alias is shown as text");
    }
    // The chart's line: flat until the payment, then straight down or up at its time.
    {
      const T = 1700000000;
      BT = boot({ hash: "#overview" }); await settle();
      routes.unshift(["/api/history", [200, [[T, 100], [T + 86400 * 90, 50]]]]);
      BT.onState(fx("live")); BT.onState({ ...fx("live"), store_version: fx("live").store_version + 1 }); await settle();
      const line = /class="chart-line" d="([^"]*)"/.exec($("chart").innerHTML)?.[1] ?? "";
      const p = line.replace(/[ML]/g, " ").trim().split(/\s+/).map(Number);
      check(p.length === 8 && p[3] === p[1] && p[4] === p[2] && p[5] > p[3] && p[7] === p[5],
        `the chart is a step line (${line})`);
    }
    // A new block, or leaving Live, reloads the balances; an unchanged state does not.
    {
      const live = { store_version: 1, phase: "live", tip: 100, pending: {}, pending_version: 1 };
      eq([BT.planReload(live, { ...live, tip: 101 }).portfolio, BT.planReload(live, { ...live, phase: "offline" }).portfolio,
          BT.planReload(live, live).portfolio], [true, true, false], "a new block or leaving Live reloads the balances");
    }
    // A label file's passphrase travels in a header: percent-encoded, as the server reads it.
    {
      BT = boot({ hash: "#settings" }); await settle();
      Object.assign(BT.S.labels, { file: new Uint8Array([0x61, 0x67, 0x65]).buffer, fileName: "l.age", age: true, preview: null });
      routes.unshift(["/api/labels/import", [422, "x"]]);
      $("lbl-import-pass").value = "café déjà vu";
      $("lbl-open").click(); await settle();
      eq(fetchLog.find(c => c.url === "/api/labels/import")?.headers["x-labels-passphrase"], "caf%C3%A9%20d%C3%A9j%C3%A0%20vu",
        "the label file's passphrase is percent-encoded");
    }
