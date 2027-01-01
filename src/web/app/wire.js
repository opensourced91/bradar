  // Settings → Node, on the Lightning node's form (a "Open Settings → Node" button).
  function openNodeSettings() {
    location.hash = "#settings";
    showSection("node");
    if (S.cfg.server?.lightning) changeNode("ln");
    else (S.ln.formKind === "cln" ? $("ln-onion") : $("ln-link")).focus();
  }

  // ---------- wiring: every event via addEventListener (CSP: no inline handlers) ----------
  function wire() {
    window.addEventListener("hashchange", () => route(true));
    $("unit-btc").addEventListener("click", () => setUnit("btc"));
    $("unit-sats").addEventListener("click", () => setUnit("sats"));
    $("hide-toggle").addEventListener("click", () => setHide(!S.hide));
    $("lock").addEventListener("click", lock);
    $("pill-restart").addEventListener("click", () => rescan(true));

    $("act-wallet").addEventListener("change", () => loadTransactions());
    $("act-type").addEventListener("change", () => loadTransactions());
    $("act-source").addEventListener("click", e => {
      const b = e.target.closest("[data-source]");
      if (b) setTxSource(b.dataset.source);
    });
    $("tx-show").addEventListener("click", () => { $("tx-new").hidden = true; loadTransactions(); });
    $("tx-more").addEventListener("click", () => loadTransactions(true));
    const actSearch = debounce(() => {
      const q = $("act-q").value.trim();
      if (q === S.tx.q) return;
      S.tx.q = q;
      loadTransactions();
    }, 300);
    $("act-q").addEventListener("input", actSearch);
    for (const id of ["tx-list", "tx-focus", "coins-table"]) {
      $(id).addEventListener("input", onLabelInput);
      $(id).addEventListener("change", onOriginChange);
      $(id).addEventListener("keydown", e => {
        if (e.target && e.target.id === "lbl-edit-input" && e.key === "Enter") {
          const save = S.edit && { dataset: { labelAct: "save", kind: S.edit.kind, ref: S.edit.ref } };
          if (save) labelAction(save);
        } else if (e.key === "Escape" && S.edit) closeLabelEditor();
      });
    }
    $("coins-table").addEventListener("click", e => {
      const lb = e.target.closest("[data-label-act]");
      if (lb) { labelAction(lb); return; }
      const so = e.target.closest("[data-set-origin]");
      if (so) { setOriginKyc(so.dataset.setOrigin); return; }
      const group = e.target.closest("[data-pv-group]");
      if (group) { showCoinGroup(group.dataset.pvGroup); return; }
      const link = e.target.closest("[data-clk]");
      if (link) { toggleCoinLinkList(link.dataset.clk); return; }
      const open = e.target.closest("[data-coin-open]");
      if (open) { toggleCoin(open.dataset.coinOpen); return; }
      // A click anywhere else on a coin's row opens it — but not on a link, a control, or text
      // being selected.
      if (e.target.closest("a, button, input, select, summary")) return;
      const row = e.target.closest("[data-coin]");
      if (row && !String(window.getSelection?.() ?? "")) toggleCoin(row.dataset.coin);
    });
    $("privacy-body").addEventListener("click", e => {
      const so = e.target.closest("[data-set-origin]");
      if (so) { setOriginKyc(so.dataset.setOrigin); return; }
      const g = e.target.closest("[data-gref]");
      if (g) { showGroupCard(g.dataset.gref); return; }
      const cg = e.target.closest("[data-coin-go]");
      if (cg) { showPrivacyCoin(cg.dataset.coinGo); return; }
      const ag = e.target.closest("[data-adv-go]");
      if (ag) { showAdvice(Number(ag.dataset.advGo)); return; }
      const fg = e.target.closest("[data-fp-go]");
      if (fg) { showFingerprint(fg.dataset.fpGo); return; }
      const l = e.target.closest("[data-clk]");
      if (l) { toggleLinkList(l.dataset.clk); return; }
      const sc = e.target.closest("[data-show-coins]");
      if (sc) { showCoinsFor(sc.dataset.showCoins); return; }
      const c = e.target.closest("[data-pvc]");
      if (c) togglePrivacyCoin(c.dataset.pvc);
    });
    // The long lists' "Show N more" buttons and gap rows (format.js foldMore / foldRuns).
    for (const id of ["tx-list", "tx-focus", "coins-table", "privacy-body", "ln-body"]) {
      $(id).addEventListener("click", e => {
        const f = e.target.closest("[data-fold]");
        if (f) toggleFold(f.dataset.fold);
      });
      // `toggle` does not bubble; listen in the capture phase for folded details (format.js).
      $(id).addEventListener("toggle", onDetailToggle, true);
    }
    // The history: a step's details, the notes folds, the zoom, "Same step as in …", and — in
    // the overview — a card that zooms back in on itself (Enter does what a click does).
    $("history-body").addEventListener("click", e => {
      const b = e.target.closest("[data-st]");
      if (b) { toggleStep(Number(b.dataset.st)); return; }
      const f = e.target.closest("[data-fold]");
      if (f) { toggleFold(f.dataset.fold); return; }
      const z = e.target.closest("[data-zoom]");
      if (z) { if (z.dataset.zoom === "fit") zoomFit(); else zoomBy(z.dataset.zoom); return; }
      const g = e.target.closest("[data-goto]");
      if (g) { goToStep(Number(g.dataset.goto)); return; }
      if (e.target.closest("a, button")) return;
      const card = e.target.closest("[data-zoomin]");
      if (card) setZoom(1, Number(card.dataset.zoomin));
    });
    $("history-body").addEventListener("keydown", e => {
      if (e.key !== "Enter") return;
      const card = e.target.closest("[data-zoomin]");
      if (card && !e.target.closest("a, button")) { e.preventDefault?.(); setZoom(1, Number(card.dataset.zoomin)); }
    });
    // Scroll events don't bubble: caught on the way down, to fade the tree's right edge.
    $("history-body").addEventListener("scroll", () => treeEdge(), true);
    for (const id of ["tx-list", "tx-focus"]) {
      $(id).addEventListener("click", e => {
        const lb = e.target.closest("[data-label-act]");
        if (lb) { labelAction(lb); return; }
        const copyBtn = e.target.closest("[data-copy]");
        if (copyBtn) { copy(copyBtn.dataset.copy, "Transaction ID"); return; }
        if (e.target.closest("[data-act=close-focus]")) { closeTxFocus(); return; }
        if (e.target.closest("[data-ln-failed]")) { S.tx.failed = !S.tx.failed; S.tx.refocus = "tx-failed-btn"; loadTransactions(); return; }
        if (e.target.closest("[data-ln-settings]")) { openNodeSettings(); return; }
        const row = e.target.closest("button.tx-row");
        if (row) toggleTx(row);
      });
    }

    $("coins-wallet").addEventListener("change", () => { S.coins.wallet = $("coins-wallet").value; syncCoinsHash(); renderCoins(); });
    $("coins-sort").addEventListener("change", () => { S.coins.sort = $("coins-sort").value; renderCoins(); });
    $("coins-pv").addEventListener("change", () => { S.coins.pvFilter = $("coins-pv").value; renderCoins(); });
    $("coins-group-clear").addEventListener("click", clearCoinGroup);
    $("coins-q").addEventListener("input", debounce(() => {
      const q = $("coins-q").value.trim();
      if (q === S.coins.q) return;
      S.coins.q = q;
      searchCoins();
    }, 300));

    $("recv-wallets").addEventListener("click", e => {
      const b = e.target.closest("[data-wallet]");
      if (!b) return;
      // The wallet shown: back to its first unused address (after Next address). A label editor
      // open on screen is left alone; one hidden by Hide amounts does not stop the button.
      if (b.dataset.wallet === S.recv.wallet) { if (!receiveEditorOpen()) loadReceive(undefined, { replace: true }); return; }
      S.recv.wallet = b.dataset.wallet;
      S.recv.data = null;
      S.recv.error = "";
      S.recv.editing = false;
      S.recv.checked = false;
      S.recv.paid = false;
      S.recv.pendingCheck = false;
      S.recv.stale = true;
      S.recv.req = null;
      S.recv.recheckAfter = false;
      renderReceive();
      loadReceive();
    });
    $("recv-copy").addEventListener("click", () => S.recv.data && copy(S.recv.data.address, "Address"));
    $("recv-copy-uri").addEventListener("click", () => S.recv.data && copy(S.recv.data.uri, "bitcoin: link"));
    $("recv-next").addEventListener("click", () => S.recv.data && loadReceive(S.recv.data.index + 1, { replace: true }));
    $("recv-lbl-add").addEventListener("click", openReceiveLabel);
    $("recv-lbl-save").addEventListener("click", () => saveReceiveLabel());
    $("recv-lbl-remove").addEventListener("click", () => saveReceiveLabel(true));
    $("recv-lbl-input").addEventListener("input", () => {
      clampLabel($("recv-lbl-input"));
      countReceiveLabel();
      $("recv-lbl-origin").value = originOf($("recv-lbl-input").value);
      syncSource($("recv-lbl-input").value, "recv-lbl");
    });
    $("recv-lbl-source").addEventListener("input", () => checkSourceInput($("recv-lbl-source"), "recv-lbl"));
    $("recv-lbl-source").addEventListener("change", () => applySourceField($("recv-lbl-source"), "recv-lbl"));
    $("recv-lbl-origin").addEventListener("change", () =>
      applyOrigin($("recv-lbl-origin"), $("recv-lbl-input"), $("recv-lbl-count"), "recv-lbl-error"));
    $("recv-lbl-cancel").addEventListener("click", closeReceiveLabel);
    $("recv-lbl-input").addEventListener("keydown", e => { if (e.key === "Enter") saveReceiveLabel(); });

    for (const s of SECTIONS) {
      $(`sub-${s}`).addEventListener("click", () => showSection(s));
    }
    $("lbl-fmt-age").addEventListener("change", () => { S.labels.fmt = "age"; S.labels.exportWarn = ""; closeAsk("lbl"); renderLabelsSection(); });
    $("lbl-fmt-plain").addEventListener("change", () => { S.labels.fmt = "jsonl"; S.labels.exportWarn = ""; closeAsk("lbl"); renderLabelsSection(); });
    $("lbl-export").addEventListener("click", exportLabels);
    $("lbl-choose").addEventListener("click", () => $("lbl-file").click());
    $("lbl-file").addEventListener("change", chooseImport);
    $("lbl-open").addEventListener("click", previewImport);
    $("lbl-preview").addEventListener("click", e => {
      if (e.target.closest("[data-import=yes]")) confirmImport();
      else if (e.target.closest("[data-import=no]")) cancelImport();
    });
    $("w-list").addEventListener("click", e => {
      const b = e.target.closest("[data-act]");
      if (b) { showSaved("wallets", ""); walletAction(b.dataset.act, Number(b.dataset.i)); }
    });
    // The wallet editor's Origin selector shows/hides its Source field; its Source field
    // checks as you type and normalises on change (settings.js, same rule as the label editor).
    $("w-list").addEventListener("input", e => {
      const id = e.target && e.target.id;
      if (id && /^w-source-\d+$/.test(id)) walletSourceInput(Number(id.slice(9)));
    });
    $("w-list").addEventListener("keydown", e => {
      if (e.key === "Escape") cancelWalletRemove();
    });
    $("w-list").addEventListener("change", e => {
      const id = e.target && e.target.id;
      if (!id) return;
      if (/^w-origin-\d+$/.test(id)) walletOriginChanged(Number(id.slice(9)));
      else if (/^w-source-\d+$/.test(id)) walletSourceChanged(Number(id.slice(9)));
    });
    // Editing a section again clears its saved confirmation and closes its open ask (which
    // would save what it said before the edit).
    for (const [section, ids] of Object.entries(SECTION_IDS)) {
      for (const id of ids.fields) {
        for (const type of ["input", "change"]) $(id).addEventListener(type, () => { showSaved(section, ""); closeAsk(ids.ask); });
      }
    }
    // The passphrase confirms: Enter submits, Escape (anywhere in one) cancels.
    for (const k of ASKS) {
      $(`${k}-ok`).addEventListener("click", () => submitAsk(k));
      $(`${k}-ask-no`).addEventListener("click", () => closeAsk(k, true));
      $(`${k}-pass`).addEventListener("keydown", e => { if (e.key === "Enter") submitAsk(k); });
      $(`${k}-ask`).addEventListener("keydown", e => { if (e.key === "Escape") closeAsk(k, true); });
    }
    $("w-add").addEventListener("click", () => { showSaved("wallets", ""); addWallet(); });
    $("w-save").addEventListener("click", () => saveSection("wallets"));
    $("c-change").addEventListener("click", () => changeNode("c"));
    $("c-cancel").addEventListener("click", () => cancelNode("c"));
    $("ln-change").addEventListener("click", () => changeNode("ln"));
    $("ln-cancel").addEventListener("click", () => cancelNode("ln"));
    $("ln-kind-lnd").addEventListener("click", () => setLightningKind("lnd"));
    $("ln-kind-cln").addEventListener("click", () => setLightningKind("cln"));
    $("c-save").addEventListener("click", () => saveSection("connection"));
    $("s-save").addEventListener("click", () => saveSection("security"));
    $("p-save").addEventListener("click", () => saveSection("privacy"));
    $("pw-change").addEventListener("click", changePassphrase);
    $("ln-save").addEventListener("click", () => saveSection("lightning"));
    $("ln-link-use").addEventListener("click", useLndconnect);
    $("ln-link").addEventListener("keydown", e => { if (e.key === "Enter") useLndconnect(); });
    $("ln-bake-lncli").addEventListener("click", () => { S.bake = "lncli"; renderBake(); });
    $("ln-bake-umb").addEventListener("click", () => { S.bake = "umbrel"; renderBake(); });
    $("ln-copy-bake").addEventListener("click", () => copy(bakeShown(), "Command"));
    $("ln-copy-rune").addEventListener("click", () => copy(runeCreateText(), "Command"));
    $("ln-mac-choose").addEventListener("click", () => $("ln-mac-file").click());
    $("ln-mac-file").addEventListener("change", chooseMacaroon);
    $("ln-mac-hex").addEventListener("input", () => { if (S.ln.macaroon) { S.ln.macaroon = ""; S.ln.macaroonName = ""; renderLightningSettings(); } });
    $("ln-remove").addEventListener("click", askRemoveLightning);
    $("ln-acc-read").addEventListener("click", readAccounts);
    $("ln-acc-save").addEventListener("click", saveAccounts);
    $("ln-acc-body").addEventListener("change", e => {
      const box = e.target && e.target.dataset && e.target.dataset.lnAcc;
      if (box === undefined) return;
      const i = Number(box);
      if (e.target.checked) S.ln.acc.ticked.add(i); else S.ln.acc.ticked.delete(i);
      showSaved("lnacc", "");
      closeAsk("lnacc");
    });
    $("ln-acc-body").addEventListener("click", e => {
      if (e.target.closest("[data-ln-gap]")) { showSection("node"); changeNode("c"); $("c-gap").focus(); }
    });
    $("ln-body").addEventListener("click", e => {
      if (e.target.closest("[data-ln-settings]")) openNodeSettings();
    });
    $("rescan-ask").addEventListener("click", askRescan);
    $("rescan-yes").addEventListener("click", () => rescan(false));
    $("rescan-no").addEventListener("click", () => hideRescanConfirm(true));
    $("rescan-confirm").addEventListener("keydown", e => {
      if (e.key === "Escape") hideRescanConfirm(true);
    });

    for (const type of ["keydown", "pointerdown", "pointermove", "wheel"]) {
      window.addEventListener(type, heartbeat, { passive: true });
    }
    // A waited-for control is not focused if the user moves the focus elsewhere first.
    window.addEventListener("focusin", cancelFocusWait);
    // Offline: the countdown and "X ago" move with the clock, not with events.
    setInterval(() => {
      if (S.live.view && disconnected(S.live.view.phase)) renderPill();
      if (S.tab === "lightning" && S.ln.view?.state === "offline") renderLnStatus();
    }, 1000);
    // The top bar wraps to more lines as its status text or the window changes: keep the page's
    // scroll padding at the bar's real height while it is sticky, so a focused control scrolled
    // into view stops below it. On small windows the stylesheet makes the bar static; then the
    // padding is cleared and the stylesheet's small-window value applies.
    const bar = $("topbar");
    const fitScrollPadding = () => {
      document.documentElement.style.scrollPaddingTop =
        getComputedStyle(bar).position === "sticky" ? `${bar.offsetHeight + 16}px` : "";
    };
    new ResizeObserver(fitScrollPadding).observe(bar);
    window.addEventListener("resize", fitScrollPadding);
    fitScrollPadding();
  }

  function boot() {
    wire();
    renderPrefs();
    // No page key (storage cleared or blocked): the cookie alone can't do anything, so sign in
    // again on the unlock page — before any request.
    if (!pageKey) { location.href = "/unlock"; return; }
    showSection("wallets");
    route(false);
    loadPortfolio();
    loadLightning();
    connectEvents();
  }

  // Test hooks (the JavaScriptCore harness reads these; harmless in a browser).
  window.BT = { S, parseHash, receiveWallets, accTickable, pillModel, planReload, pendingCallout, sectionPayload,
                walletsToForget, walletChanges, coinRows, byMonth, addressGroups, addressLines, amtText, txQuery,
                fmtAge, route, saveSection, toggleTx, onState, renderAll, niceTicks, fmtAxis,
                dateTicks, ioLabel, feeText, walletCardsHTML, rowTitle, labelStats, previewHTML,
                isAge, forgetLine, showSection, cleanLabel, renderLabelsSection, importedText,
                walletLabel, failure, MASK, LABEL_MASK_TEXT, privacyHTML, findingPlaces,
                originOf, withOrigin, sourceName, sourceNames, withSource, sourceFieldState, coinNotesHTML, pvKeeps, sourceText, coinSourcesHTML, summaryText, linkStepsHTML, linkPlan, sourceListHTML,
                spentOriginText, mixSentence, savedText, coinRef, historyReach, historySummary,
                parentsOf, forkColumns, branchName, fitZoom, historyHTML, renderHistory, stepAmounts,
                adviceItemHTML, privacyTabHTML, levelBarHTML, fingerprintsHTML, traitsText, nextSpendLineHTML,
                whoKnowsHTML, whoDatesText, shareText, showCoinsFor,
                effectiveOriginText, parseLndconnect, lnStatusModel, lightningHTML, lightningCardHTML,
                lnCurrentText, lnOwned, lnSatsText, msatText, lnTxRowHTML, waitingRowHTML, lnPaymentsLineHTML, satsAmt, setTxSource,
                accountsHTML, accountsPreset, channelWord, detailHTML, subLine, lnPrivacyHTML, lnFactsText,
                closeHTML, setOriginButton, setOriginKyc, editorHTML, coinDetailHTML, adviceIndex, backLinksHTML, mixedIn,
                afterLabelsChanged };
  boot();
})();
