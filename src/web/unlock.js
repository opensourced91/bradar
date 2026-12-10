// B-Radar — the unlock page (served as /unlock.js under `script-src 'self'`, D32).
// Sent with fetch (not a plain form post) so each status gets a readable message and the
// browser sends a real Origin header (the server's CSRF check needs it).
"use strict";
(function () {
  const MESSAGES = {
    401: "Wrong passphrase — try again.",
    // The one passphrase slot is taken: another unlock, or a signed-in tab's passphrase check.
    429: "Busy — another passphrase check is running (in another tab?). Try again in a moment.",
    // No port here: it is whatever `--port` chose; the terminal prints the exact address.
    403: "Request blocked — open the dashboard at the address the terminal printed (\"Dashboard: http://127.0.0.1:…\") and try again.",
  };
  // The dashboard keeps its sign-in key in this site's storage; without it, it can't work.
  const STORAGE_BLOCKED = "Unlocked, but this browser blocks site storage for this page, which the dashboard needs to stay signed in. Allow site data for 127.0.0.1 and unlock again.";
  const err = document.getElementById("err");
  const pass = document.getElementById("pass");
  const go = document.getElementById("go");
  document.getElementById("unlock-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    err.textContent = "";
    go.disabled = true;
    try {
      const r = await fetch("/unlock", {
        method: "POST",
        body: new URLSearchParams({ passphrase: pass.value }),
      });
      if (r.ok) {
        // The page key (the session's second credential): kept for the dashboard, this origin only.
        const { key } = await r.json();
        try { localStorage.setItem("bradar.key", key); } catch (_) {
          err.textContent = STORAGE_BLOCKED;
          return;
        }
        location.href = "/";
        return;
      }
      err.textContent = MESSAGES[r.status] || (await r.text()) || `Error (${r.status}).`;
      if (r.status === 401) { pass.value = ""; pass.focus(); }
    } catch (ex) {
      err.textContent = "Couldn't reach the server: " + ex.message;
    } finally {
      go.disabled = false;
    }
  });
})();
