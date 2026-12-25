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
    }
