// B-Radar — the setup page (served as /setup.js under `script-src 'self'`, D32): no inline
// code; every event is wired with addEventListener.
"use strict";
(function () {
  const $ = id => document.getElementById(id);
  const MIN_PASS = 12; // same minimum as the server (access.rs MIN_PASSPHRASE_CHARS)
  const esc = s => String(s ?? "").replace(/[&<>"']/g,
    c => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  let rows = 0; // a fresh id per row, so each label points at its own input

  function walletRowHTML(n, name, descriptor) {
    return `
      <div class="cfg-wallet">
        <div class="cfg-wallet-head">
          <span class="idx"></span>
          <button type="button" class="btn-sm btn-danger" data-remove>Remove</button>
        </div>
        <div class="field">
          <label for="w-name-${n}">Name</label>
          <input type="text" id="w-name-${n}" class="w-name" autocomplete="off" value="${esc(name)}" placeholder="e.g. Savings">
        </div>
        <div class="field">
          <label for="w-desc-${n}">Descriptor</label>
          <input type="text" id="w-desc-${n}" class="w-desc mono" autocomplete="off" spellcheck="false" value="${esc(descriptor)}" placeholder="wpkh([fingerprint/84h/0h/0h]xpub.../&lt;0;1&gt;/*)">
        </div>
      </div>`;
  }
  function renumberWallets() {
    document.querySelectorAll("#cfg-wallets .cfg-wallet .idx")
      .forEach((el, i) => { el.textContent = `Wallet ${i + 1}`; });
  }
  function addWalletRow(name = "", descriptor = "") {
    $("cfg-wallets").insertAdjacentHTML("beforeend", walletRowHTML(rows++, name, descriptor));
    renumberWallets();
  }

  $("cfg-add").addEventListener("click", () => {
    addWalletRow();
    const names = document.querySelectorAll("#cfg-wallets .w-name");
    names[names.length - 1]?.focus();
  });
  $("cfg-wallets").addEventListener("click", e => {
    const remove = e.target.closest("[data-remove]");
    if (!remove) return;
    remove.closest(".cfg-wallet").remove();
    renumberWallets();
  });

  // Start with one empty row.
  addWalletRow();
  $("cfg-wallets").querySelector(".w-name")?.focus();

  $("setup-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const err = $("cfg-error");
    err.textContent = "";
    const wallets = [...document.querySelectorAll("#cfg-wallets .cfg-wallet")].map((el, i) => {
      const name = el.querySelector(".w-name").value.trim();
      return { name: name || `Wallet ${i + 1}`, descriptor: el.querySelector(".w-desc").value.trim() };
    });
    const passphrase = $("cfg-pass").value;
    // Count characters the way the server does (code points, not UTF-16 units).
    if ([...passphrase].length < MIN_PASS) {
      err.textContent = `Choose a passphrase of at least ${MIN_PASS} characters.`;
      $("cfg-pass").focus(); return;
    }
    if (!wallets.length) { err.textContent = "Add at least one wallet."; return; }
    const bare = wallets.findIndex(w => !w.descriptor);
    if (bare >= 0) {
      err.textContent = `${wallets[bare].name} needs a descriptor.`;
      document.querySelectorAll("#cfg-wallets .w-desc")[bare]?.focus(); return;
    }
    // Refuse only what the server could not read; the allowed ranges stay its own to refuse.
    const port = Number($("cfg-port").value);
    if (!(Number.isInteger(port) && port >= 0 && port < 65536)) {
      err.textContent = "The port must be a whole number from 1 to 65535.";
      $("cfg-port").focus(); return;
    }
    const gap = Number($("cfg-gap").value);
    if (!(Number.isInteger(gap) && gap >= 0 && gap < 4294967296)) {
      err.textContent = "The gap limit must be a whole number from 1 to 1000.";
      $("cfg-gap").focus(); return;
    }
    const body = {
      passphrase,
      wallets,
      tor_proxy: $("cfg-tor").value.trim(),
      electrum_onion: $("cfg-onion").value.trim(),
      electrum_port: port,
      gap_limit: gap,
    };
    const save = e.submitter;
    if (save) save.disabled = true;
    try {
      const r = await fetch("/setup", {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(body),
      });
      if (r.status === 200) {
        // The page key (the session's second credential): kept for the dashboard, this origin only.
        const { key } = await r.json();
        try { localStorage.setItem("bradar.key", key); } catch (_) {
          // The vault exists now: the unlock page says the same if storage stays blocked.
          location.href = "/unlock";
          return;
        }
        location.href = "/";
      } else if (r.status === 409) {
        // A vault already exists, or the data folder holds a history.db without one: the
        // server's text says which, and what to do.
        err.textContent = (await r.text()) || "A vault already exists — unlock it instead.";
      } else if (r.status === 429) {
        // The one passphrase slot is taken: another setup or unlock is running (another tab?).
        err.textContent = "Busy — another setup or unlock is running (in another tab?). Try again in a moment.";
      } else if (r.status === 403) {
        // The CSRF guard (an Origin it doesn't accept); no port here, as on the unlock page.
        err.textContent = "Request blocked — open the setup page at the address the terminal printed (\"Dashboard: http://127.0.0.1:…\") and try again.";
      } else {
        // 400 (invalid descriptor, onion, proxy, gap limit, passphrase): the server's text says why.
        err.textContent = (await r.text()) || `Error (${r.status}).`;
      }
    } catch (ex) {
      err.textContent = "Couldn't reach the server: " + ex.message;
    } finally {
      if (save) save.disabled = false;
    }
  });
})();
