# D32 — Tabbed dashboard aligned with the Bitcoin Design Guide; CSP without `'unsafe-inline'`; server-side QR; receive addresses capped at the gap limit (UX review; the UI of D27's live layer)
Status: Accepted · Date: 2026-11-01 · Revised by D35, D41, D42, D51, D58 · Supersedes —

## Context

The single scrolling page (balance, chart, wallets with nested coin tables, transactions, an "Edit
config" panel) had outgrown itself, and the pending rows of D31 were a placeholder. The layout was
chosen on 2026-11-01 against the [Bitcoin Design Guide](https://bitcoin.design/guide/).

## Decision

- **Information architecture.** The first layout had **five tabs** — Overview · Activity · Coins ·
  Receive · Settings — with **hash routing** (`#activity`, …: Back/Forward and bookmarks work
  without a server router; focus moves to the tab's `<h1>` on a change). D41 added a sixth,
  **Privacy**, between Coins and Receive; D42 added the coin-history view, opened from Coins or
  Privacy (`#coins/history/…`, `#privacy/history/…`); D58 settled the current five tabs —
  **Overview · Activity · Coins · Privacy · Lightning** — with Receive as the top bar's primary
  button and Settings a gear. The invariants survived every revision: hash routing, one SSE
  stream for the whole app; each tab loads what it needs and marks the rest stale; the **total
  lives only in Overview**, never in the top bar — so the Receive screen, which may be shown to a
  payer, never shows a balance.
- **Design Guide alignment.** Received amounts are green with `+`; sent amounts carry `−` (U+2212)
  and stay in the text colour — **red is for errors only**, a payment is not an error; a direction
  icon backs up the colour. Amounts right-aligned, satcomma, trailing zeros kept. "**Coins**"
  rather than "UTXOs" in the UI. **Hide amounts** masks every amount on every tab (including the
  chart's scale, shares and fees). Unit and hide are remembered in `localStorage` — optional:
  every access is in `try/catch`. Text colours ≥ 4.5:1 on their backgrounds; `--dim` (3.1:1) is
  for lines only; targets ≥ 40–44 px; `prefers-reduced-motion` stops every animation.
- **CSP without `'unsafe-inline'`.** The page's JS and CSS moved to same-origin files (`/app.js`,
  `/app.css`, `/setup.js`, `/unlock.js`, `/auth.css`, still compiled into the binary) and the CSP
  became `script-src 'self'; style-src 'self'` (every other directive unchanged). An escaping bug
  can then no longer become script execution or restyling: the browser refuses inline code
  outright. Cost: no inline handlers or `style` attributes, ever — events via `addEventListener`,
  geometry via SVG attributes or CSSOM. A router test greps for regressions.
- **Server-side QR via the `qrcode` crate** (SVG renderer only, no image codecs), served as
  `image/svg+xml` and shown with `<img>` (D51 changed the loading path; see Amendments). It
  encodes `BITCOIN:<UPPERCASE BECH32>` — BIP21 allows any case for the scheme, bech32 is
  case-insensitive, and upper case lets the QR use its alphanumeric mode: a smaller, more
  scannable code; base58 addresses keep their case. It only ever encodes an address the server
  derived.
- **Receive addresses capped at the gap limit; stateless next address.** `/api/receive` hands out
  the **lowest unused** receive address (not in `addresses`, not paid by anything the engine sees
  in the mempool); "Next address" passes `index = shown + 1` and the server returns the first
  unused one at or after it — the server keeps no "last handed out" state, so nothing new needs
  storing or forgetting (the vault format is unchanged), and the same unused address may be shown
  again after a reload (harmless: it is still unused). It **never goes past last used +
  `gap_limit`** (409 with the reason): an address beyond it would be invisible to this app's sync
  and to any wallet restored from the descriptor — money sent there would look lost.
- **Wallet type labels from the server**, read from the parsed miniscript tree
  (`config::wallet_kind`): Native SegWit, Taproot, Nested SegWit, Legacy, "Multisig M-of-N ·
  SegWit / Nested SegWit / Taproot / Legacy", else "Script · …"; plus each wallet's first receive
  address. The page's prefix-guessing (`scriptKind`) is gone. Multisig addresses get a **verify on
  your coordinator** warning: a `multi`/`sortedmulti` or key-order mismatch derives valid-looking
  addresses nobody can spend. D35 verified the supported multisig forms against Bitcoin Core
  vectors; the warning stays and asks to compare more than one address (see Amendments).
- **Server-side type filter** (`type=received|sent|internal`), so pages hold only matches and the
  cursor stays exact (the filter is applied by the classifier while paging; see architecture).
  **Settings** became one card per section, each saving only its own fields with its own
  passphrase prompt — to the unchanged `POST /config`, with the server's current config for every
  other field. Inputs/outputs carry their derivation `path` for "yours (Wallet, 0/3)".
- **Why.** A tabbed layout keeps each view short, a single stream keeps it current, and a page
  without inline code, external requests or an external QR service keeps the wallet's data on the
  machine.

## Alternatives considered

- **Separate server pages per tab.** Rejected: more routes, a stream per page load, and lost state.
- **CSP nonces or hashes.** Rejected: per-response templating for no gain over separate files.
- **A hand-written QR encoder.** Rejected: error-prone and untested.
- **A JavaScript QR library.** Rejected: a dependency in the page.
- **An online QR service.** Rejected: a privacy leak.
- **Tracking handed-out receive addresses.** Rejected: state to keep, and a reason to widen the
  scan window.
- **Guessing the wallet type from the address prefix in the page.** Rejected: the parsed
  descriptor already knows the type, and prefix guessing can be wrong.

## Consequences

The Receive screen can be shown to a payer without revealing a balance, and the total has one home.
One SSE stream serves every tab, and hash routing keeps Back/Forward and bookmarks without a
server router. The CSP refuses inline code outright, so an escaping bug cannot become script or
style; the cost is that every event and every geometry value goes through `addEventListener`, SVG
attributes or CSSOM. The QR is generated locally, smaller in uppercase bech32, and can only encode
a server-derived address. Receive is stateless and stops at the gap limit, so an address the app
would not watch is never handed out. Multisig labels come from the parsed descriptor, and the
coordinator warning remains for every multisig, including the forms the vectors do not cover.
Settings saves one section at a time. The page remembers unit and hide only optionally, because
`localStorage` may be unavailable.

## Amendments

- **2026-11-03 — D35.** Multisig is verified against Bitcoin Core v31.2.0 vectors at five indexes
  with public test keys. The coordinator warning stays and asks to compare more than one address.
  Verified: `wsh(sortedmulti/multi)`, `sh(wsh(sortedmulti))` and `tr(KEY, multi_a)`. Not covered:
  bare `sh(multi)`, other Taproot trees and other miniscript policies — still accepted and derived
  by the same code, with the coordinator advice for every multisig.
- **2026-11-11 — D41.** A sixth tab, **Privacy**, between Coins and Receive.
- **2026-11-15 — D42.** The coin-history view, opened from Coins or Privacy
  (`#coins/history/…`, `#privacy/history/…`).
- **2026-11-19 — D51.** The page no longer loads the QR code with `<img src>` (a 401 since D44):
  it fetches it through `api()` and shows it from a `blob:` object URL; the CSP's `img-src` gains
  `blob:`.
- **2026-11-21 — D58.** Five tabs (Overview · Activity · Coins · Privacy · Lightning); Receive is
  the top bar's primary button, Settings a gear; Settings in five sections with the passphrase
  asked on Save.
- **2026-12-27 — D32.** Receive asks for an address again on every visit and when Live arrives or
  a live change may have paid it. An unchecked address carries a warning until a Live answer
  confirms it; an address already checked while Live that is then paid stays on screen with a
  notice to take a new one for the next payment, instead of changing under a user who may be
  copying or showing it (alternative: always replace — rejected). A label editor being typed
  keeps its text and address while checks still update the warning or notice; a replacement for
  an unchecked used address waits until the editor closes, and Hide amounts hides the editor
  without stopping checks or the wallet's button. A live recheck that keeps a paid address takes
  the widened gap limit from the answer so Next address works. On a visit, the QR code is fetched
  only after a fresh answer confirms the shown address, never for a paid address or one whose
  fresh answer is still awaited.
- **2027-01-01 — D32.** On a window at most 760 px wide or 500 px high, the top bar scrolls
  away with the page; on larger windows it stays sticky, and the page keeps the scroll padding
  at the bar's real height so a focused control stops below it. Text fields' borders use
  `--lv-note` (≥ 3:1 on `--bg` and `--panel`) on the dashboard and the setup and unlock pages;
  buttons, selects and the orange focus ring stay as they are.
