  // ---------- Activity ----------
  // Rebuild a wallet filter from the portfolio, selecting `keep` (by default what it shows); a
  // wallet that isn't there (removed, or an unknown id from a link) resets to All wallets.
  function fillWalletSelect(sel, keep = sel.value) {
    sel.innerHTML = `<option value="">All wallets</option>` + (S.p?.wallets || [])
      .map(w => `<option value="${esc(w.id)}">${esc(walletLabel(w.name, w.wallet))}</option>`).join("");
    const ok = (S.p?.wallets || []).some(w => w.id === keep);
    sel.value = ok ? keep : "";
    return !ok && keep !== "";
  }
  function renderWalletFilters() {
    if (fillWalletSelect($("act-wallet"))) { S.stale.tx = true; if (S.tab === "activity") loadTransactions(); }
    if (fillWalletSelect($("coins-wallet"), S.coins.wallet)) { S.coins.wallet = ""; syncCoinsHash(); }
  }

  // The list's query string (pure): wallet, type, cursor, label search, source (D58: "all"
  // is the default, left out), failed Lightning payments.
  function txQuery(wallet, type, before, q, source = "all", failed = false) {
    const qs = [];
    if (wallet) qs.push(`wallet=${encodeURIComponent(wallet)}`);
    if (type) qs.push(`type=${encodeURIComponent(type)}`);
    if (before) qs.push(`before=${encodeURIComponent(before)}`);
    if (q) qs.push(`q=${encodeURIComponent(q)}`);
    if (source && source !== "all") qs.push(`source=${encodeURIComponent(source)}`);
    if (failed) qs.push("failed=1");
    return qs.length ? `?${qs.join("&")}` : "";
  }
  // The source filter pressed (D58): the list starts over, the hash names it.
  function setTxSource(source) {
    if (!SOURCES.includes(source) || source === S.tx.source) return;
    S.tx.source = source;
    S.tx.failed = false;
    S.tx.refocus = `act-src-${source}`;
    if (S.tab === "activity" && !S.tx.focus && window.history?.replaceState) window.history.replaceState(null, "", activityHref(source));
    loadTransactions();
  }
  // Is a Lightning node connected (its payments can be listed)? The filter shows only then.
  const lnConnected = () => !!S.ln.view && S.ln.view.state !== "not_configured";

  // The state that belongs to the rows of one filter: dropped on a failed load with no rows for
  // that filter, so the old pages, open rows, details and banner cannot block a later read.
  function dropFilteredRows(tx) {
    tx.items = []; tx.next = null; tx.pages = 0; tx.matchCount = null; tx.shown = "";
    tx.pending = []; tx.pendingAvailable = true; tx.waiting = [];
    tx.failedCount = 0; tx.lnMissing = [];
    tx.open.clear(); tx.details.clear();
    $("tx-new").hidden = true;
  }

  // Put the focus back on the filter button that started a load, after either answer. When the
  // rows were dropped, a failed "show failed payments" switch has no button left: focus goes to
  // the pressed source instead.
  function focusFilterButton(rowsDropped = false) {
    const id = S.tx.refocus;
    if (!id) return;
    const target = rowsDropped && id === "tx-failed-btn" ? `act-src-${S.tx.source}` : id;
    $(target)?.focus();
    S.tx.refocus = null;
  }

  // `more` = append the next page; otherwise start over (filter change, new data). `keep` =
  // start over but keep the open rows and their (fresh) details — after a label save.
  async function loadTransactions(more = false, keep = false) {
    const tx = S.tx;
    if (!more) { tx.gen++; S.stale.tx = false; tx.error = ""; }
    const gen = tx.gen;
    $("tx-more").disabled = true;
    showError("tx-error", "");
    const filters = txQuery($("act-wallet").value, $("act-type").value, null, tx.q, tx.source, tx.failed);
    try {
      const r = await api("/api/transactions" +
        txQuery($("act-wallet").value, $("act-type").value, more ? tx.next : null, tx.q, tx.source, tx.failed));
      if (r.status === 401) return goHome();
      if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
      const page = await r.json();
      if (gen !== tx.gen) return;
      if (!more) {
        tx.items = []; tx.pages = 0;
        if (!keep) { tx.details.clear(); tx.open.clear(); }
        $("tx-new").hidden = true;
        tx.pending = page.pending ?? [];
        tx.pendingAvailable = page.pending_available !== false;
        tx.matchCount = known(page.match_count) ? page.match_count : null;
        tx.waiting = Array.isArray(page.waiting) ? page.waiting : [];
        tx.failedCount = Number(page.failed_count) || 0;
        tx.lnMissing = Array.isArray(page.ln_missing) ? page.ln_missing : [];
      }
      tx.pages++;
      tx.items = tx.items.concat(page.items);
      tx.next = page.next_cursor;
      tx.loaded = true;
      tx.shown = filters;
      tx.error = "";
      draw("activity");
      // A filter's button is drawn again: the focus goes back to it.
      focusFilterButton();
    } catch (e) {
      if (gen === tx.gen) {
        tx.error = e.message;
        // No rows belong to this filter: drop the old list's state and show only the error.
        const stale = !tx.loaded || filters !== tx.shown;
        if (stale) {
          tx.loaded = false;
          dropFilteredRows(tx);
          renderActivity();
        }
        S.stale.tx = true;
        showError("tx-error", `Couldn't load activity: ${e.message}`);
        focusFilterButton(stale);
      }
    } finally {
      $("tx-more").disabled = false;
    }
  }

  // Fee rate, computed here: fee / vsize, one decimal; unknown when the size isn't stored.
  const RATE_UNKNOWN = "rate unknown";
  // Masked too when amounts are hidden: next to the size, a rate gives the fee away.
  const feeRate = (fee, vsize) => !(known(vsize) && vsize > 0) ? null
    : S.hide ? `${MASK} sat/vB` : `${(fee / vsize).toFixed(1)} sat/vB`;

  // The row's second line: date (or first seen) and, when an input is yours, fee and rate.
  function subLine(t) {
    const parts = [t.pendingRow ? `first seen ${fmtDayTime(t.first_seen)}` : (t.time ? fmtDay(t.time) : "—")];
    if (known(t.fee)) {
      parts.push(`fee ${feeText(t.fee)}${t.fee_shared ? " (shared)" : ""}`);
      parts.push(feeRate(t.fee, t.vsize) ?? RATE_UNKNOWN);
    }
    return esc(parts.join(" · ")) + (channelWord(t.channel) ? ` · ${channelText(t.channel)}` : "");
  }

  function statusHTML(t) {
    if (t.pendingRow) {
      const tags = [`<span class="tag pend">Pending</span>`];
      if (t.replaceable) tags.push(`<span class="tag">replaceable</span>`);
      if (t.height < 0) tags.push(`<span class="tag">waiting on an unconfirmed parent</span>`);
      return tags.join("");
    }
    const tip = S.live.view?.phase === "live" ? S.live.view.tip : null;
    if (known(tip) && t.height > 0) {
      const c = tip - t.height + 1;
      if (c > 0 && c < 6) return `<span class="tag">${c} confirmation${c === 1 ? "" : "s"}</span>`;
    }
    return `<span class="tag">Confirmed</span>`;
  }

  // One row: a real <button aria-expanded> over a lazily filled detail region.
  function txRowHTML(t, prefix, open, body) {
    const dir = dirOf(t.type);
    const id = `${prefix}-${t.txid}`;
    const head = rowTitle(t);
    return `
      <li class="tx">
        <button type="button" class="tx-row" aria-expanded="${open}" aria-controls="${esc(id)}" data-tx="${esc(t.txid)}" id="${esc(`${prefix}-row-${t.txid}`)}">
          <span class="tx-ico ${dir}">${ICONS[dir]}</span>
          <span class="tx-main">${head.title}<span class="tx-sub">${head.typePrefix}${subLine(t)}</span></span>
          <span class="tx-wallets">${t.wallets.map(w => esc(walletName(w))).join(", ")}</span>
          <span class="tx-status">${statusHTML(t)}</span>
          <span class="tx-amt ${dir}">${amt(t.net, { signed: true })}</span>
        </button>
        <div class="tx-detail" id="${esc(id)}"${open ? "" : " hidden"}>${body ?? `<p class="msg">Loading…</p>`}</div>
      </li>`;
  }

  // A Lightning payment in the Activity row grid (D58, pure): its icon, kind, memo or the node
  // it went to, *In flight*, the amount in the current unit with its fee (in sats, with a `+`
  // because it is on top of the amount) under it. No detail to open: a plain row.
  function lnTxRowHTML(r) {
    const d = lnDir(r);
    const status = r.status === "in_flight" ? `<span class="tag pend">In flight</span>` : "";
    // The fee is known once a payment succeeded (in flight it may still change; failed: none).
    const fee = r.kind !== "received" && r.status === "succeeded" && known(r.fee_msat)
      ? `<span class="ln-fee">+ ${lnFee(r.fee_msat)}</span>` : "";
    return `
      <li class="tx ln-tx${d === "failed" ? " ln-failed" : ""}">
        <div class="tx-row">
          <span class="tx-ico ${d === "failed" ? "self" : d}">${ICONS[d === "failed" ? "out" : d]}</span>
          <span class="tx-main"><span class="tx-type">${lnKindText(r)}</span><span class="tx-sub">${lnSubText(r, S.ln.view)}</span></span>
          <span class="tx-wallets">Lightning</span>
          <span class="tx-status">${status}</span>
          <span class="tx-amt ${d}"><span class="ln-amt">${lnAmt(r.amount_msat, d)}</span>${fee}</span>
        </div>
      </li>`;
  }
  // An unpaid invoice in the Pending section (pure): what it asks, when it expires.
  function waitingRowHTML(w) {
    const asks = Number(w.amount_msat) ? lnAmt(w.amount_msat, "") : `<span class="muted">any amount</span>`;
    return `
      <li class="tx ln-tx">
        <div class="tx-row">
          <span class="tx-ico in">${ICONS.in}</span>
          <span class="tx-main"><span class="tx-type">${w.memo ? lnMemo(w.memo) : "Invoice"}</span><span class="tx-sub">expires ${esc(fmtDayTime(w.expires))}</span></span>
          <span class="tx-wallets">Lightning</span>
          <span class="tx-status"><span class="tag pend">Waiting to be paid</span></span>
          <span class="tx-amt"><span class="ln-amt">${asks}</span></span>
        </div>
      </li>`;
  }
  // The credential can't list payments (pure): which calls it lacks, and how to make a new one —
  // a macaroon with lncli, or a rune with lightning-cli (D62).
  function lnMissingHTML(missing) {
    const names = missing.map(c => esc(String(c).split("/").pop())).join(" and ");
    const which = missing.length > 1 ? "your Lightning payments and invoices aren't" : "some of your Lightning payments aren't";
    const open = `<div class="actions"><button type="button" class="btn-sm" data-ln-settings>Open Settings → Node</button></div>`;
    if (lnKind(S.ln.view || S.cfg.server?.lightning) === "cln") {
      const create = esc(($("ln-rune-create").textContent || "").trim());
      return `<div class="ln-missing"><p class="msg">Your rune doesn't allow ${names}, so ${which} shown. To see them, create a new rune with this command on your node and add it in Settings → Node:</p>
        <pre class="cmd">${create}</pre>${open}</div>`;
    }
    const bake = esc(($("ln-bake").textContent || "").trim());
    const umbrel = esc(($("ln-bake-umbrel").textContent || "").trim());
    return `<div class="ln-missing"><p class="msg">Your macaroon doesn't allow ${names}, so ${which} shown. To see them, bake a new macaroon with this command on your node and add it in Settings → Node:</p>
        <pre class="cmd">${bake}</pre><p class="hint">On Umbrel:</p><pre class="cmd">${umbrel}</pre>${open}</div>`;
  }

  // What an input or output's address line says (pure). A coin's value can be unknown, and is
  // then never shown as zero: pending, a coin too deep in a chain of unconfirmed transactions
  // to resolve; otherwise a coin whose amount and address aren't stored. A known value with no
  // address is a script that has no address form.
  const IO_COINBASE = "coinbase — newly mined coins";
  const IO_UNKNOWN = "Unknown coin — amount and address not stored";
  const IO_UNRESOLVED = "Unknown while pending — too deep in a chain of unconfirmed transactions";
  const IO_NONSTANDARD = "Non-standard script (no address)";
  function ioLabel(x, isInput, pending) {
    if (isInput && x.prev_txid === COINBASE_PREV) return IO_COINBASE;
    if (!known(x.value)) return pending ? IO_UNRESOLVED : IO_UNKNOWN;
    return x.address ?? IO_NONSTANDARD;
  }

  // The label line under one of your inputs/outputs (pure): its coin's label (an input shows the
  // coin it spends), or "No label"; with its editor when open. `ref` = that coin.
  function ioLabelHTML(lab, isInput, ref, scope = "") {
    if (editing("output", ref, scope)) return editorHTML("output", ref, lab && lab.from === "coin" ? lab.text : "", "coin", scope);
    if (S.hide) return lab ? `<span class="io-label">${masked("io-lbl")}</span>` : "";
    const src = !lab ? "" : lab.from === "address" ? "address label" : isInput ? "coin label" : "";
    const text = lab ? `${labelHTML(lab.text, "io-lbl", !!src)}${src ? `<span class="src">${src}</span>` : ""}`
      : `<span class="muted">No label</span>`;
    return `<span class="io-label">${text}${editButton("output", ref, lab && lab.from === "coin", undefined, scope)}</span>`;
  }

  // `mark` = "#2" when a privacy finding points at this coin (its place in the list), else "".
  function ioHTML(x, isInput, pending, lab, txid, mark = "", scope = "") {
    const coinbase = isInput && x.prev_txid === COINBASE_PREV;
    const where = ioLabel(x, isInput, pending);
    const value = known(x.value) ? amt(x.value)
      : coinbase ? "" : `<span class="muted">amount unknown</span>`;
    const path = Array.isArray(x.path) ? `, ${x.path[0]}/${x.path[1]}` : "";
    const who = coinbase ? "" : x.owner
      ? `<span class="tag mine">yours (${esc(walletName(x.owner))}${esc(path)})</span>`
      : `<span class="tag">external</span>`;
    const change = x.change ? `<span class="tag">change</span>` : "";
    const cls = known(x.address) || coinbase ? "io-addr" : "io-addr io-note";
    const coin = isInput ? `${x.prev_txid}:${x.prev_vout}` : `${txid}:${x.vout}`;
    const labelLine = x.owner && !coinbase ? ioLabelHTML(lab ?? null, isInput, coin, scope) : "";
    const ref = mark ? `<span class="pv-ref">${esc(mark)}</span>` : "";
    return `<li${mark ? ` class="pv-mark"` : ""}>${ref}<span class="${cls}">${esc(where)}</span><span class="io-line"><span class="io-val">${value}</span>${who}${change}</span>${labelLine}</li>`;
  }

  // The transaction's own label at the top of its detail (pure), or its editor.
  function txLabelHTML(d, label, scope = "") {
    if (editing("tx", d.txid, scope)) return editorHTML("tx", d.txid, label ?? "", "transaction", scope);
    if (S.hide) return label ? `<div class="label-box">${masked("label-text")}</div>` : "";
    return `<div class="label-box">${label ? labelHTML(label, "label-text", false) : `<span class="muted">No label</span>`}${editButton("tx", d.txid, !!label, undefined, scope)}</div>`;
  }

  // ---------- privacy findings (D37): the server sends a kind and its data, the page words it ----------
  const hasOwn = (o, k) => Object.prototype.hasOwnProperty.call(o, k);
  const LEVEL_NAMES = { note: "Note", caution: "Caution", exposed: "Exposed" };
  const COINJOIN_NAMES = { whirlpool: "a Whirlpool coinjoin", wabisabi: "a WabiSabi coinjoin", generic: "a coinjoin" };
  const CHANGE_REASONS = {
    script_type: "it has the script type of the coins spent while the payment doesn't",
    round_payment: "the payment is a round amount while the change isn't",
    unnecessary_input: "it is smaller than every coin spent (to pay that little, a wallet wouldn't have added a coin it didn't need)",
    reused_address: "it goes to an address that was used before",
    position: "it sits where this wallet always puts its change",
    next_spend: "its next spend was built like this one while the payment's wasn't (or the payment hasn't been spent)",
  };
  // A wallet's fingerprint, in words (the server sends the traits as data; unknown ones are
  // simply absent). Traits only — never a guess at which software it is.
  const VERSION_WORDS = { v1: "Version 1", v2: "Version 2", v3: "Version 3", other: "an unusual version" };
  const LOCKTIME_WORDS = { zero: "no locktime", at_height: "locktime at the block height", other_height: "locktime at another block height", time: "a time-based locktime" };
  const SEQUENCE_WORDS = { final: "every input final (RBF off)", no_rbf: "RBF off (locktime on)", rbf: "RBF on", other: "unusual sequence numbers", mixed: "mixed sequence numbers" };
  // Sequence styles whose words already say RBF on or off: the bare RBF word is left out.
  const SEQUENCE_SAYS_RBF = new Set(["final", "no_rbf", "rbf"]);
  const SIDE_WORDS = { first: "the first output", middle: "a middle output", last: "the last output" };
  const ORDER_WORDS = { sorted: "sorted", unsorted: "not sorted" };
  const word = (table, k) => hasOwn(table, k) ? table[k] : null;
  // A whole fee rate, "7 sat/vB" — masked with the amounts, like every fee rate (plain text).
  const rateWord = n => `${S.hide ? MASK : fmtNum(n)} sat/vB`;
  function traitsText(t) {
    if (!t || typeof t !== "object") return [];
    const parts = [word(VERSION_WORDS, t.version), word(LOCKTIME_WORDS, t.locktime)];
    parts.push(word(SEQUENCE_WORDS, t.sequence));
    if (typeof t.rbf === "boolean" && !SEQUENCE_SAYS_RBF.has(t.sequence)) parts.push(t.rbf ? "RBF on" : "RBF off");
    const io = (k, what) => word(ORDER_WORDS, k) && `${what} ${ORDER_WORDS[k]}`;
    parts.push(io(t.inputs_order, "inputs"), io(t.outputs_order, "outputs"));
    if (typeof t.low_r === "boolean") parts.push(t.low_r ? "short signatures" : "not all signatures short");
    if (t.whole_fee_rate === true && known(t.fee_rate)) parts.push(`whole-number fee rate (${rateWord(t.fee_rate)})`);
    return parts.filter(Boolean);
  }
  const styleText = st => !st ? "" : [word(VERSION_WORDS, st.version), word(LOCKTIME_WORDS, st.locktime), word(SEQUENCE_WORDS, st.sequence)].filter(Boolean).join(" · ");
  const CHANGE_POSITION_TODO = "The order of outputs is set by your signing wallet: look for a setting that shuffles or sorts them (sorting by BIP69 puts the change wherever its amount falls). If it has none, a wallet that randomises the order avoids this pattern.";
  const andList = xs => xs.length < 2 ? (xs[0] ?? "") : `${xs.slice(0, -1).join(", ")} and ${xs[xs.length - 1]}`;
  const outputValue = (d, vout) => (d.outputs || []).find(o => o.vout === vout)?.value;
  // One entry per kind: `text` (HTML: numbers via fmtNum/amt, names via esc), `why` and `todo`
  // (plain text). Every piece of advice is for the signing wallet: this app only watches.
  const FINDINGS = {
    address_reuse: {
      text: f => `This address received ${esc(fmtNum(f.times))} times — an observer can link all those payments to the same owner.`,
      why: "Every coin sent to an address is public under that address. Anyone who learns it is yours — a payer, an exchange — can see every payment to it and every spend from it.",
      todo: "Use a fresh address for every payment (your signing wallet and Receive give you one each time). Avoid spending the coins at this address together with your other coins.",
    },
    merged_coins: {
      text: (f, d) => {
        const names = (f.wallets || []).map(walletName);
        // A channel open (the detail's channel tag): the same finding, said where it happened.
        const open = d && d.channel && d.channel.role === "open" ? " to open a Lightning channel" : "";
        return names.length > 1
          ? `${esc(fmtNum(f.count))} coins from ${esc(andList(names))} are spent together${open} — an observer could link these wallets to the same owner.`
          : `${esc(fmtNum(f.count))} of your coins are spent together${open} — an observer could conclude they have one owner and link their histories.`;
      },
      why: "Most transactions spend coins of a single owner, so chain analysis assumes every coin spent in one transaction belongs to the same person (the common-input-ownership heuristic).",
      todo: "Use coin control in your signing wallet: pay with a single coin when one covers the amount, and keep coins you want apart — from different sources or wallets — out of the same transaction.",
    },
    kyc_merge: {
      text: (f, d, id) => {
        const names = sourceListHTML(f.sources, `${id || "f"}-kyc-merge`);
        if (!names) return `${esc(coinCount(f.kyc))} you marked KYC and ${esc(coinCount(f.non_kyc))} you marked non-KYC are spent together — an observer who knows the KYC coins are yours can now tie the others to you too.`;
        return `${esc(coinCount(f.kyc))} you marked KYC (known to ${names}) and ${esc(coinCount(f.non_kyc))} you marked non-KYC are spent together — an observer who knows the KYC coins are yours can now tie the others to you too.`;
      },
      why: "An exchange that checked your identity knows which coins it sent you, and so does anyone it shares its records with. Chain analysis assumes every coin spent in one transaction has one owner, so your non-KYC coins now carry your name as well.",
      todo: "Keep KYC and non-KYC coins apart: in separate wallets or accounts, and never selected together in your signing wallet's coin control.",
    },
    sources_together: {
      text: (f, d, id) => `Coins known to ${sourceListHTML(f.sources, `${id || "f"}-sources-together`) || "a KYC source"} are spent together — a source that knows one of them can now link the coins only another knew.`,
      why: "Chain analysis assumes every coin spent in one transaction has one owner. A source that knows one coin of the spend can tie the others to the same person, reaching coins it never saw before.",
      todo: "Keep each source's coins apart: never select coins linked to different sources for the same payment. Separate wallets or accounts make that hard to do by mistake.",
    },
    non_kyc_deposit: {
      text: (f, d, id) => `This deposit to ${sourceListHTML(f.sources, `${id || "f"}-non-kyc-deposit`) || "a KYC source"} spends ${esc(coinCount(f.non_kyc))} you marked non-KYC — a source that knows the deposit can now tie those coins to your identity.`,
      why: "The coins you pay a source are the transaction's inputs. A source you paid sees them, so coins you marked non-KYC stop being separate from your identity there.",
      todo: "Pay a source only with coins already linked to it, or keep coins you marked non-KYC out of payments to a source.",
    },
    consolidation: {
      text: f => `${esc(fmtNum(f.count))} of your coins are merged into one — an observer can link all of them to the same owner.`,
      why: "Merging small coins saves fees later, but it ties the merged coins and their histories together for good.",
      todo: "Consolidate only coins that are already linked, such as coins from the same source, and keep coins from different sources apart.",
    },
    change_identifiable: {
      text: (f, d) => {
        const value = outputValue(d, f.outputs?.[0]);
        const reasons = (f.reasons || []).filter(r => hasOwn(CHANGE_REASONS, r)).map(r => CHANGE_REASONS[r]);
        return `An observer could tell which output is your change${known(value) ? ` (${amt(value)})` : ""}, because ${esc(andList(reasons))}.`;
      },
      why: "Knowing which output is your change tells an observer which coin you still own, so they can follow your next payment too.",
      todo: "In your signing wallet, avoid round payment amounts when you can, keep your coins and the payee's address of the same script type, and let coin control pick coins that fit the payment.",
    },
    dust: {
      text: f => `A tiny coin (${amt(f.value)}) arrived from someone else — possibly a dusting attack. Never spend it together with your other coins.`,
      why: "In a dusting attack, someone sends tiny amounts to many addresses and watches which coins they are later spent with, to link your addresses together.",
      todo: "Freeze this coin in your signing wallet (coin control) so it is never spent with your other coins. A label here helps you remember it.",
    },
    coinjoin_mixed: {
      text: f => `Your coin is one of ${esc(fmtNum(f.equal_outputs))} identical outputs of ${esc(COINJOIN_NAMES[f.coinjoin] ?? "a coinjoin")} — an observer can't tell which is yours.`,
      why: "In a coinjoin, many people's coins go in and equal outputs come out, so nobody can tell which input paid which of them.",
      todo: "Keep mixed coins apart from unmixed ones. Spending several together, or with your coinjoin change, can undo the mix.",
    },
    toxic_change: {
      text: () => "This coinjoin change isn't mixed and stays linked to the coins you put in.",
      why: "The amount left over after the equal outputs is unique, so an observer can trace it back to your inputs.",
      todo: "Don't spend it together with your mixed coins: spend it on its own, or mix it again.",
    },
    peel_chain: {
      text: f => `An observer can follow ${esc(fmtNum(f.length))} of your payments in a row up to this coin, each time through your change.` +
        (f.whole_fee_rates === true ? " Every one of them paid a whole-number fee rate — an observer could read that as software paying automatically." : ""),
      why: "When the change of a payment can be told apart, an observer follows it into your next payment, and the next — a peel chain. Each step tells them more about what you hold and whom you pay.",
      todo: "Break the chain in your signing wallet: avoid round payment amounts, keep your coins and the payee of the same script type, and now and then pay from a coin that isn't this chain's change.",
    },
    exchange_payout: {
      text: f => `This payment came in a transaction with ${esc(fmtNum(f.payees))} outputs to ${esc(fmtNum(f.types))} address types — it looks like a payout from an exchange or a service, which would know it paid you.`,
      why: "Exchanges and payment services pay many customers at once, in one transaction with many outputs, to whatever address each customer gave. Whoever sent such a payout keeps a record of whom it paid — often with a name, if it checked your identity.",
      todo: "If it did come from a service that knows who you are, mark the coin's origin KYC (its transaction's label), so the app warns you before you spend it with coins you keep apart. Keep it away from your non-KYC coins either way.",
    },
    kyc_link: {
      text: (f, d, id) => {
        const names = sourceListHTML(f.sources, `${id || "f"}-kyc-link`);
        const known = names ? `known to ${names}` : "known to a KYC source";
        return d.origin === "non_kyc"
          ? `This coin, marked non-KYC, is linked to ${esc(coinCount(f.kyc_coins))} ${known} — an observer who knows those are yours can tie this one to you too.`
          : `This coin is linked to ${esc(coinCount(f.kyc_coins))} ${known} — an observer who knows those are yours could conclude this one is too.`;
      },
      why: "An exchange that checked your identity knows the coins it sent you — and the coins you spent to it. Whatever chain analysis links to them — coins spent together, a change it can tell apart, a reused address — can carry your name as well.",
      todo: "Don't spend this coin with coins you want to keep apart from your identity. If it came from a KYC source anyway, mark it KYC in its label.",
    },
    script_fingerprint: {
      text: f => f.script === "nested_segwit"
        ? "These coins are spent from a nested SegWit wallet — a script type few wallets use, so this spend stands out."
        : "These coins are spent from a multisig wallet — an observer can tell this spend apart from common single-key ones.",
      why: "Every script type leaves a visible trace on the chain. A less common one narrows down which wallets could have made the transaction.",
      todo: "Nothing to do now. When you set up a new wallet, a common single-key type (Native SegWit or Taproot) blends in best.",
    },
    wallet_fingerprint: {
      text: f => `This spend shows: ${esc(traitsText(f.traits).join(" · "))} — an observer could narrow down which wallet software you use.`,
      why: "Wallets build transactions each in their own way: the version, the locktime, whether inputs signal replace-by-fee (RBF), the order of inputs and outputs, the length of signatures. Together these traits narrow down which software made a spend, and help an observer tell your spends from other people's and follow them.",
      todo: "Nothing to do for this spend. A widely used wallet with its default settings blends in best. Changing wallets changes these traits, which an observer can notice too.",
    },
    change_position: {
      text: f => `Your change is always ${esc(word(SIDE_WORDS, f.position) ?? "in the same place")} — in all ${esc(fmtNum(f.spends))} of this wallet's spends with change. An observer who notices can pick out your change every time.`,
      why: "A wallet that puts its change in the same place every time, instead of shuffling or sorting the outputs, gives it away: an observer who has seen the pattern picks that output as your change and follows your next payment.",
      todo: CHANGE_POSITION_TODO,
    },
    ln_public_funding: {
      text: f => {
        const peer = `<bdi>${esc(lnPeerText(f.peer))}</bdi>`;
        const what = f.from === "close" ? `came out of your Lightning channel with ${peer}` : `is the change of opening your Lightning channel with ${peer}`;
        return f.known === true
          ? `This coin ${what}, a public channel — its announcement shows the channel's funding transaction and your node, so an observer can tie this coin to your node.`
          : `This coin ${what}, which may have been public (it closed before this app could tell) — if it was, an observer can tie this coin to your node.`;
      },
      why: "A public channel is announced to the whole Lightning network: the announcement names its funding transaction and the two nodes. Anyone can then follow the funding's change, or the coins that come back when it closes, to your node.",
      todo: "Keep this coin apart from your other coins, and don't spend it with coins you want to keep away from your node. For channels you only use to pay, private (unannounced) channels don't show up in the network's list.",
    },
    ln_channel_close: {
      text: f => `This coin came out of the close of a Lightning channel with <bdi>${esc(lnPeerText(f.peer))}</bdi> — the close shows the channel's two-key script, so an observer can tell this coin came from a Lightning channel.`,
      why: "A classic channel's funds sit in a 2-of-2 multisig. When the channel closes, that script appears on the chain and marks the transaction as a Lightning close. A Taproot channel closed together looks like an ordinary single-key payment.",
      todo: "Nothing to do for this coin. When you open new channels, Taproot channels (where your node and your peer support them) leave no such mark.",
    },
    fingerprint_changed: {
      text: f => `${known(f.time) ? `From ${esc(fmtDay(f.time))}${known(f.height) ? ` (block ${esc(fmtNum(f.height))})` : ""}` : "With a pending spend"}, this wallet's spends are built differently: ${esc(styleText(f.from))} before, ${esc(styleText(f.to))} since — as when the software that signs them changes. An observer could tell the two periods apart.`,
      why: "A change of traits marks the moment the software signing your spends changed. An observer can tell your older and newer spends apart — and, if the change is rare, link them by it.",
      todo: "Nothing to do now. Keeping to one signing wallet keeps your traits steady.",
    },
  };
  const coinCount = n => `${fmtNum(n)} coin${Number(n) === 1 ? "" : "s"}`;
  // Where a finding points (pure): "input #1 · output #2" — places in the lists shown, from 1.
  function findingPlaces(f, d) {
    const place = (rows, key, ns) => (ns || []).map(n => rows.findIndex(x => x[key] === n) + 1).filter(p => p > 0);
    return [
      ...place(d.inputs || [], "vin", f.inputs).map(p => `input #${p}`),
      ...place(d.outputs || [], "vout", f.outputs).map(p => `output #${p}`),
    ].join(" · ");
  }
  // One finding (or one coin's note: `places` false — it is about that coin).
  // `action`: HTML of a button offered under the sentence ("" = none). `scope`: prefix for any
  // fold inside the sentence, kept apart per place shown.
  function findingHTML(f, d, places = true, action = "", key = "") {
    if (!f || !hasOwn(FINDINGS, f.kind) || !hasOwn(LEVEL_NAMES, f.level)) return "";
    const k = FINDINGS[f.kind];
    const at = places ? findingPlaces(f, d) : "";
    const id = key || idSafe(`${d?.txid || "f"}-${findingIdentity(f)}`);
    return `<li class="pv-item"><div class="pv-line"><span class="pv-badge pv-${f.level}">${LEVEL_NAMES[f.level]}</span>` +
      `<span class="pv-text">${k.text(f, d, id)}${at ? ` <span class="pv-at">${esc(at)}</span>` : ""}</span></div>` +
      (action ? `<p class="pv-act">${action}</p>` : "") +
      detailsHTML(`${id}-why`, "pv-why", "Why? · What you can do",
        `<p>${esc(k.why)}</p><p><b>What you can do:</b> ${esc(k.todo)}</p>`) + `</li>`;
  }
  // The Privacy section of a detail (pure): the 3 most serious notes, the rest behind "Show N
  // more notes". `scope` keeps the fold's id apart when one transaction is shown twice.
  function privacyHTML(d, scope = "txd") {
    const foldId = `${scope}-${d.txid}`;
    const sorted = byLevel(Array.isArray(d.privacy) ? d.privacy : []);
    const keys = uniqueKeys(sorted, f => idSafe(`${foldId}-${findingIdentity(f)}`));
    const items = sorted.map((f, i) => findingHTML(f, d, true, "", keys[i])).filter(Boolean);
    const fold = foldMore(items, 3, "notes", `${scope}-${d.txid}-pv`);
    const body = items.length ? `<ul class="pv-list">${fold.items}</ul>${fold.more}`
      : `<p class="msg">No privacy notes for this transaction.</p>`;
    return `<section class="tx-privacy"><h3>Privacy</h3>` +
      `<p class="note">What someone reading the blockchain could learn from this transaction — worked out on this device. Advice is for your signing wallet.</p>${body}</section>`;
  }
  // The places of the coins findings point at (pure): { inputs: Map(vin → "#k"), outputs: … }.
  function markedCoins(d) {
    const marks = { inputs: new Map(), outputs: new Map() };
    for (const f of Array.isArray(d.privacy) ? d.privacy : []) {
      for (const [rows, key, ns, into] of [[d.inputs, "vin", f.inputs, marks.inputs], [d.outputs, "vout", f.outputs, marks.outputs]]) {
        for (const n of ns || []) {
          const p = (rows || []).findIndex(x => x[key] === n) + 1;
          if (p > 0) into.set(n, `#${p}`);
        }
      }
    }
    return marks;
  }

  // Inputs or outputs (pure), in their on-chain order. Up to 6 rows show all; beyond, the rows a
  // privacy note picks out (#k) and the largest stay — and yours, but only when the list mixes
  // yours and someone else's — and each run of the others folds in place into a gap row: how
  // many, their places, whose, their total. What points at every row picks nothing out: a
  // consolidation's inputs are all yours, and its note names them all.
  // Each still carries its #k mark when shown.
  const IO_ALL = 6;
  function ioListHTML(rows, isInput, d, labels, marks, id, scope = "") {
    const key = isInput ? "vin" : "vout";
    const items = rows.map((x, n) => ioHTML(x, isInput, !!d.pending, labels[n], d.txid, marks.get(x[key]), scope));
    if (rows.length <= IO_ALL) return items.join("");
    const largest = Math.max(...rows.map(x => known(x.value) ? Number(x.value) : -1));
    const mixed = rows.some(x => x.owner) && rows.some(x => !x.owner);
    const side = isInput ? "inputs" : "outputs";
    const picked = new Set((Array.isArray(d.privacy) ? d.privacy : []).map(f => Array.isArray(f?.[side]) ? f[side] : [])
      .filter(ns => new Set(ns).size < rows.length).flat());
    const keep = rows.map(x => picked.has(x[key]) || (mixed && !!x.owner) || (known(x.value) && Number(x.value) === largest));
    const noun = isInput ? "inputs" : "outputs";
    return foldRuns(items, keep, id, (from, to, open) => {
      const run = rows.slice(from, to + 1);
      const places = `#${from + 1}–#${to + 1}`;
      if (open) return `Hide ${noun} ${places}`;
      const whose = run.every(x => x.owner) ? "yours" : run.every(x => !x.owner) ? "not yours" : "";
      const total = run.every(x => known(x.value)) ? ` · ${amt(run.reduce((a, x) => a + Number(x.value), 0))}` : "";
      return `${fmtNum(run.length)} more ${noun} · ${places}${whose ? ` · ${whose}` : ""}${total}`;
    });
  }

  // `scope`: the region the detail is drawn in ("txd" the list, "focus" a linked transaction),
  // so its folds' ids stay apart when one transaction is shown in both.
  function detailHTML(d, scope = "txd") {
    const L = d.labels || { tx: null, inputs: [], outputs: [] };
    const marks = markedCoins(d);
    const facts = [];
    if (known(d.tx_fee)) facts.push(`Fee <b>${esc(feeText(d.tx_fee))}</b>`);
    if (known(d.vsize)) facts.push(`size <b>${esc(fmtNum(d.vsize))} vB</b>`);
    if (known(d.tx_fee)) facts.push(`rate <b>${esc(feeRate(d.tx_fee, d.vsize) ?? "unknown")}</b>`);
    facts.push(d.pending ? (d.height < 0 ? "waiting on an unconfirmed parent" : "in the mempool")
                         : `block <b>${esc(fmtNum(d.height))}</b>`);
    const nets = d.nets && d.nets.length > 1
      ? `<p class="tx-nets">${d.nets.map(n => `${esc(walletName(n.wallet))}: ${amt(n.net, { signed: true })}`).join(" · ")}</p>` : "";
    return `${txLabelHTML(d, L.tx, scope)}
      <div class="tx-id"><code>${esc(d.txid)}</code>
        <button type="button" class="btn-sm" id="copy-${esc(scope)}-${esc(d.txid)}" data-copy="${esc(d.txid)}">Copy transaction ID</button></div>
      <p class="tx-facts">${facts.join(" · ")}</p>
      ${channelWord(d.channel) ? `<p class="tx-channel">${esc(channelWord(d.channel))} ${channelText(d.channel)} · channel point <code>${esc(d.channel.channel_point)}</code></p>` : ""}
      <div class="tx-io">
        <div><h3>Inputs${d.inputs.length > IO_ALL ? ` · ${fmtNum(d.inputs.length)}` : ""}</h3><ul>${ioListHTML(d.inputs, true, d, L.inputs, marks.inputs, `${scope}-${d.txid}-in`, scope)}</ul></div>
        <div><h3>Outputs${d.outputs.length > IO_ALL ? ` · ${fmtNum(d.outputs.length)}` : ""}</h3><ul>${ioListHTML(d.outputs, false, d, L.outputs, marks.outputs, `${scope}-${d.txid}-out`, scope)}</ul></div>
      </div>${nets}${privacyHTML(d, scope)}`;
  }

  // Confirmed rows grouped under month headings (pure): [{ month, rows }].
  function byMonth(items) {
    const groups = [];
    for (const t of items) {
      const month = t.time ? fmtMonth(t.time) : "Date unknown";
      const last = groups[groups.length - 1];
      if (last && last.month === month) last.rows.push(t); else groups.push({ month, rows: [t] });
    }
    return groups;
  }

  // The source filter's buttons (D58): shown with a Lightning node (or while a link names a
  // source), the current one pressed.
  const SOURCE_NAMES = { all: "All", onchain: "On-chain", lightning: "Lightning" };
  function renderSourceFilter() {
    const box = $("act-source");
    box.hidden = !lnConnected() && S.tx.source === "all";
    box.innerHTML = SOURCES.map(k => `<button type="button" id="act-src-${k}" data-source="${k}" aria-pressed="${k === S.tx.source}">${SOURCE_NAMES[k]}</button>`).join("");
  }

  function renderActivity() {
    const tx = S.tx, list = $("tx-list");
    renderSourceFilter();
    const row = t => {
      if (t.source === "lightning") return lnTxRowHTML(t);
      const d = tx.details.get(t.txid);
      return txRowHTML(t, "txd", tx.open.has(t.txid), d ? detailHTML(d) : null);
    };
    const lnShown = tx.source !== "onchain";
    if (!tx.loaded) {
      list.innerHTML = tx.error ? "" : `<p class="msg">Loading activity…</p>`;
    } else {
      let html = "";
      if (lnShown && tx.lnMissing.length) html += lnMissingHTML(tx.lnMissing);
      // Each missing call Activity already explains accounts for one unavailable reason; any
      // other stopped list gets the one line, without copying its reason.
      if (lnShown && lnStoppedCount(S.ln.view) > tx.lnMissing.length) {
        html += `<p class="note">Your Lightning rows may be incomplete — <a class="link" href="#lightning">the Lightning tab says why</a>.</p>`;
      }
      if (lnShown && S.ln.view?.history?.payments_inexact) {
        html += `<p class="note">In this history, some payments have no exact amount and aren't listed.</p>`;
      }
      // Pending: your unconfirmed transactions, and your invoices waiting to be paid.
      const waiting = lnShown ? tx.waiting : [];
      const pendingRows = tx.pending.map(p => row({ ...p, pendingRow: true })).concat(waiting.map(waitingRowHTML));
      if (tx.source !== "lightning" && !tx.pendingAvailable) {
        html += `<h2 class="group">Pending</h2><p class="msg">${disconnected(livePhase()) ? PENDING_OFFLINE : PENDING_CHECKING}</p>` +
          (waiting.length ? `<ul class="txs">${waiting.map(waitingRowHTML).join("")}</ul>` : "");
      } else if (pendingRows.length) {
        const notes = [tx.pending.length ? "Unconfirmed until mined — as reported by your node." : "",
          waiting.length ? "Invoices you issued, until paid or expired." : ""].filter(Boolean).join(" ");
        html += `<h2 class="group">Pending</h2><p class="note">${notes}</p><ul class="txs">${pendingRows.join("")}</ul>`;
      }
      // Failed payments: hidden unless asked (D46), when Lightning rows are shown.
      if (lnShown && tx.failedCount && $("act-type").value !== "received") {
        html += `<p class="ln-failed-line">${fmtNum(tx.failedCount)} failed Lightning payment${tx.failedCount === 1 ? "" : "s"} · <button type="button" class="btn-link" id="tx-failed-btn" data-ln-failed aria-pressed="${tx.failed}">${tx.failed ? "hide" : "show"}</button></p>`;
      }
      for (const g of byMonth(tx.items)) {
        html += `<h2 class="group">${esc(g.month)}</h2><ul class="txs">${g.rows.map(row).join("")}</ul>`;
      }
      if (!tx.items.length && !pendingRows.length) {
        html += tx.q
          ? `<p class="msg">No transactions match “${esc(tx.q)}”.</p>`
          : tx.source === "lightning" && $("act-wallet").value
          ? `<p class="msg">Lightning payments belong to your node, not to a wallet — choose All wallets to see them.</p>`
          : tx.source === "lightning" && !lnConnected()
          ? `<p class="msg">No Lightning node connected.</p>`
          : ($("act-wallet").value || $("act-type").value)
          ? `<p class="msg">No activity matches these filters.</p>`
          : tx.source === "lightning"
          ? `<p class="msg">No Lightning payments yet.</p>`
          : `<p class="msg">No activity yet — it appears as the app catches up with your node.</p>`;
      }
      if (tx.q && lnShown && lnConnected()) {
        html += `<p class="note">The search looks at your labels: Lightning payments aren't searched.</p>`;
      } else if (lnShown && lnConnected() && $("act-wallet").value && tx.source !== "lightning") {
        html += `<p class="note">Lightning payments belong to your node, not to a wallet: with a wallet chosen, only its on-chain transactions show.</p>`;
      }
      if (!S.hide && tx.items.concat(tx.pending).some(t => t.label && t.label.inherited)) {
        html += `<p class="note">Labels you set show first; a muted label comes from the address that received the coins.</p>`;
      }
      list.innerHTML = html;
    }
    const n = tx.matchCount;
    $("act-count").textContent = tx.q && known(n) ? `${fmtNum(n)} transaction${n === 1 ? "" : "s"} match “${tx.q}”` : "";
    $("tx-more").hidden = !tx.next;
    renderFocus();
  }

  async function fetchDetail(txid) {
    if (S.tx.details.has(txid)) return S.tx.details.get(txid);
    const r = await api(`/api/transactions/${encodeURIComponent(txid)}`);
    if (r.status === 401) { goHome(); throw new Error("locked"); }
    if (r.status === 404) {
      const e = new Error("not in your history, nor pending — it may have just confirmed or left the mempool");
      e.status = 404;
      throw e;
    }
    if (!r.ok) throw new Error((await r.text()) || `error ${r.status}`);
    const d = await r.json();
    S.tx.details.set(txid, d);
    return d;
  }

  // Expand/collapse in place (the button keeps focus); the detail loads on first open.
  async function toggleTx(button) {
    const txid = button.dataset.tx;
    if (!TXID.test(txid || "")) return;
    const region = $(button.getAttribute("aria-controls"));
    const open = button.getAttribute("aria-expanded") !== "true";
    button.setAttribute("aria-expanded", String(open));
    if (region) region.hidden = !open;
    if (!open) { S.tx.open.delete(txid); return; }
    S.tx.open.add(txid);
    try {
      const d = await fetchDetail(txid);
      if (region) region.innerHTML = detailHTML(d, region.id.split("-")[0]);
    } catch (e) {
      if (region) region.replaceChildren(Object.assign(document.createElement("p"),
        { className: "msg", textContent: `Couldn't load the details: ${e.message}` }));
    }
  }

  // A transaction opened from a link (a coin's "View tx", a recent row): shown expanded on top.
  // Read it again on a live change in place: the old detail stays until the answer, and stays on
  // a failed read. One request at a time, one more if a change came meanwhile. A 404 is "gone"
  // only while the engine is Live (before that the pending list isn't served), and any error is
  // read again on the next change.
  const liveNow = () => !S.live.down && S.live.view?.phase === "live";
  const loadFocus = oneAtATime(async () => {
    const cur = S.tx.focus;
    if (!cur) return;
    const txid = cur.txid;
    const old = S.tx.details.get(txid);
    S.tx.details.delete(txid);
    const read = fetchDetail(txid);
    // An expanded list row keeps its detail until the new one replaces it; a closed row
    // doesn't get the old one back.
    if (old && S.tx.open.has(txid)) S.tx.details.set(txid, old);
    try {
      const detail = await read;
      if (S.tx.focus !== cur) return;
      S.tx.focus = { txid, detail, error: null };
      renderFocus();
    } catch (e) {
      if (S.tx.focus !== cur) return;
      const gone = e.status === 404 && liveNow();
      if (gone || !cur.detail) {
        if (S.edit?.scope === "focus") S.edit = null;
        S.tx.focus = { txid, detail: null, error: e.message };
        renderFocus();
      }
      // any other failure: the detail already shown stays
    }
  });
  async function showTxFocus(txid) {
    if (S.tx.focus?.txid !== txid && S.edit?.scope === "focus" &&
        !(S.edit.kind === "tx" && S.edit.ref === txid)) S.edit = null;
    S.tx.focus = { txid, detail: null, error: null };
    renderFocus();
    await loadFocus();
    // Opened to edit its label ("Set origin: KYC"): the field takes the focus.
    if (S.tx.focus?.detail && S.tx.focus.txid === txid && S.edit?.kind === "tx" && S.edit.ref === txid) {
      $("lbl-edit-input")?.focus();
    }
  }
  function closeTxFocus() {
    if (S.edit?.scope === "focus") S.edit = null;
    S.tx.focus = null;
    renderFocus();
    if (window.history?.replaceState) window.history.replaceState(null, "", activityHref(S.tx.source));
    $("h-activity").focus({ preventScroll: true });
  }
  const EDITOR_FIELDS = ["lbl-edit-input", "lbl-edit-origin", "lbl-edit-source"];
  // A re-render of the focus box must not move the reader: keep the focused element inside it
  // (by id, or by its data attributes), an open label editor's unsaved fields and the scroll
  // position across the innerHTML swap.
  function focusPlace(box) {
    const active = document.activeElement;
    const old = box.innerHTML;
    const editor = editorKey(old);
    const inBox = active && active !== box && (typeof box.contains === "function"
      ? box.contains(active) : !!active.id && old.includes(`id="${active.id}"`));
    const fields = {};
    let error = "";
    if (editor) {
      for (const id of EDITOR_FIELDS) {
        if (!old.includes(`id="${id}"`)) continue;
        const el = document.getElementById(id);
        if (el) fields[id] = el.value;
      }
      const el = document.getElementById("lbl-edit-error");
      if (el) error = el.textContent;
    }
    let where = null;
    if (inBox) {
      if (active.id) where = { id: active.id };
      else {
        const attrs = Array.from(active.attributes || []).filter(a => a.name.startsWith("data-"))
          .map(a => `[${a.name}="${String(a.value).replace(/\\/g, "\\\\").replace(/"/g, '\\"')}"]`);
        if (attrs.length) where = { selector: attrs.join("") };
        else if (active.tagName) {
          const sameTag = typeof box.getElementsByTagName === "function"
            ? Array.from(box.getElementsByTagName(active.tagName)) : [];
          where = { tag: active.tagName, index: sameTag.indexOf(active) };
        }
      }
    }
    return {
      editor, error, where, value: inBox ? active.value : undefined,
      selection: inBox && typeof active.selectionStart === "number" ? [active.selectionStart, active.selectionEnd] : null,
      fields, scroll: typeof window.scrollY === "number" ? [window.scrollX, window.scrollY] : null,
    };
  }
  function restorePlace(box, place) {
    if (!place) return;
    const has = id => box.innerHTML.includes(`id="${id}"`);
    const sameEditor = !!place.editor && editorKey(box.innerHTML) === place.editor;
    if (sameEditor) {
      const input = document.getElementById("lbl-edit-input");
      if (input && place.fields["lbl-edit-input"] !== undefined) input.value = place.fields["lbl-edit-input"];
      const origin = document.getElementById("lbl-edit-origin");
      if (origin && place.fields["lbl-edit-origin"] !== undefined) origin.value = place.fields["lbl-edit-origin"];
      if (input) {
        const count = document.getElementById("lbl-edit-count");
        if (count) count.textContent = `${charCount(input.value)} / ${MAX_LABEL}`;
        syncSource(input.value, "lbl-edit");
      }
      const source = document.getElementById("lbl-edit-source");
      if (source && place.fields["lbl-edit-source"] !== undefined) {
        source.value = place.fields["lbl-edit-source"];
        checkSourceInput(source, "lbl-edit");
      }
      showError("lbl-edit-error", place.error);
    }
    let el = null;
    if (place.where?.id) {
      if (has(place.where.id)) el = document.getElementById(place.where.id);
    } else if (place.where?.selector && typeof box.querySelector === "function") {
      try { el = box.querySelector(place.where.selector); } catch (_) { el = null; }
    } else if (place.where?.tag && place.where.index >= 0 && typeof box.getElementsByTagName === "function") {
      el = box.getElementsByTagName(place.where.tag)[place.where.index] || null;
    }
    if (el && !(EDITOR_FIELDS.includes(place.where?.id) && !sameEditor)) {
      if (place.value !== undefined && el.value !== undefined) el.value = place.value;
      el.focus?.({ preventScroll: true });
      if (place.selection && typeof el.setSelectionRange === "function") {
        try { el.setSelectionRange(place.selection[0], place.selection[1]); } catch (_) {}
      }
    }
    if (place.scroll && typeof window.scrollTo === "function" &&
        (window.scrollX !== place.scroll[0] || window.scrollY !== place.scroll[1])) {
      window.scrollTo(place.scroll[0], place.scroll[1]);
    }
  }
  function renderFocus() {
    const box = $("tx-focus");
    const f = S.tx.focus;
    if (!f) {
      const held = !!S.edit && editorKey(box.innerHTML) === currentEditorKey();
      box.hidden = true;
      box.innerHTML = "";
      if (held) S.edit = null;
      return;
    }
    box.hidden = false;
    let body;
    if (f.detail) {
      const d = f.detail;
      const net = $("act-wallet").value ? (d.nets.find(n => n.wallet === $("act-wallet").value)?.net ?? d.net) : d.net;
      const row = { ...d, net, pendingRow: !!d.pending, first_seen: d.first_seen };
      body = `<ul class="txs">${txRowHTML(row, "focus", true, detailHTML(d, "focus"))}</ul>`;
    } else {
      body = `<p class="msg">${esc(f.error ? `Couldn't show this transaction: ${f.error}` : "Loading…")}</p>`;
    }
    const place = focusPlace(box);
    box.innerHTML = `<div class="focus-head"><span>Selected transaction</span>
      <button type="button" class="btn-sm" data-act="close-focus">Close</button></div>${body}`;
    restorePlace(box, place);
    if (f.error && S.edit && place?.editor === currentEditorKey()) S.edit = null;
  }

  // The list never jumps under the reader: with more pages loaded or a row open, a banner
  // offers the new transactions instead of reloading.
  const txListBusy = () => S.tx.pages > 1 || S.tx.open.size > 0;
  function onTxsChanged() {
    if (S.tab !== "activity") { S.stale.tx = true; return; }
    loadFocus();
    if (txListBusy()) $("tx-new").hidden = false;
    else loadTransactions();
  }

