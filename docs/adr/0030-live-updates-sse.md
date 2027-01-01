# D30 — Live updates: Server-Sent Events, a status pill, the pending overlay's coins; Refresh and Sync retired (the page side of D27)
Status: Accepted · Date: 2026-11-01 · Revised by D32 · Supersedes —

## Context

Since D27 the engine kept the store current while unlocked, but the page only learned it on a
reload, and two buttons remained: **Refresh** (its own live scan over a second connection) and
**Sync history** (the rescan bridge, waiting up to 10 minutes).

## Decision

- **Push, not poll: Server-Sent Events** (`GET /api/events`). One-way server → page is exactly the
  need; SSE is plain HTTP (no upgrade, no new dependency in the browser), reconnects by itself
  (`retry: 3000`), and `EventSource` to our own origin is already allowed by the CSP's
  `connect-src 'self'` — the CSP is unchanged.
- **The engine publishes on a `tokio::sync::watch`.** It keeps only the **latest** view, so a slow
  page skips states instead of the server queueing them; every change goes through one
  `update_state` that publishes when the `version` moved, under the state lock (in-order
  versions). Stop drops the sender: readers see the channel close and a detached engine can never
  publish again. New view fields: `store_version` (moves only on a store write — new, moved or
  deleted txs, filled vsizes, a finished rescan — so the page reloads chart and list only then),
  `progress` (`walking { checked }`, then `processing { done, total }`; `null` outside a catch-up),
  `last_contact` (the node's last message, updated silently — not worth a publish per second — and
  carried by the next change), `retry_at` (while Offline). The payload stays what `/api/live`
  shows: nothing about addresses, coins or txids.
- **The stream.** Session-gated; **never counts as activity** (D28). At most one `state` event per
  **500 ms** (a burst becomes one event carrying the latest version), `id:` = the version, a
  `: heartbeat` comment after **15 s** of silence. **≤ 4 streams per session, ≤ 8 in all → 429**
  (an atomic "add one unless full"; given back by `Drop` the moment a client goes). **Deterministic
  end:** the session holds a `watch::Sender<()>` that is never sent on and is dropped with the
  session — Lock, logout, auto-lock, or a new unlock rotating the token — so every stream wakes at
  once, sends `event: locked` and ends. A config save replaces the engine: the stream looks the
  new one up (same token) and carries on.
- **The pill** replaces the header's counts: *Connecting to your node…*, *Catching up · walking N
  addresses…* / *· done / total addresses* (pulsing), *Live · block N*, *Offline — retrying in 30 s
  · last seen block N, 12 min ago*, *Sync stopped — [Restart]*, D29's *… — fix it in Settings →
  Connection*; the last error as a tooltip; text carries the meaning (colour only echoes it);
  `aria-live="polite"`, countdown in 10 s steps so it isn't chatty; `prefers-reduced-motion` stops
  the pulse. Offline, everything stays visible, labelled *as of block N · last contact X ago*.
- **Reloads are the page's decision** (pure `planReload`): the stored portfolio when phase, tip,
  pending or `store_version` moved; the chart and the transaction list only when `store_version`
  moved. **The list never jumps**: with more pages loaded or a row open, a banner *"New
  transactions · Show"* waits for the reader. After an `EventSource` reconnect, exactly one full
  reload. `locked` → the unlock screen; a stream error → `GET /api/live`, 401 → the unlock screen.
- **Pending coins and coins being spent** (what only Refresh used to show). For the addresses with
  mempool activity only — never all — a batched `listunspent` next to the existing `get_balance`:
  its height-0 entries become **pending UTXO rows** (`confirmations: Some(0)`, not counted as
  confirmed); and since `listunspent` omits outputs a mempool tx spends, a **stored** coin at such
  an address that it no longer lists is marked **`spending`** (it stays in the confirmed balance —
  Electrum's semantics, confirmed + signed pending, are kept). Pure comparison, no DB read;
  bounded (`MAX_OVERLAY_OUTPUTS = 10 000` → misbehaving).
- **Retired, with nothing lost:** Refresh (`GET /api/portfolio`, `scan.rs`, its client methods
  `tip_height` / `probe_histories`), `POST /sync` and the network single-flight slot (its only
  users). Both routes are **404**. The stored fold lives on in `portfolio.rs`. **Rescan from
  scratch** moves to the Settings tab's *Maintenance* section with an explanation and an in-page
  confirmation, as `POST /rescan`: **202** at once (progress and outcome in the pill), **409** if
  no engine runs or a rescan is still unanswered (single-flight inside `Engine::rescan`); it
  counts as activity and has the usual Origin guard. The pill's *Restart* (Failed) is the same
  call.
- **Page tests.** The page logic has no browser in tests: it runs under JavaScriptCore with a DOM
  stand-in, fed with events captured from a real-binary run.
- **Why.** One SSE stream carries every change the app already knows, so the page stops polling
  and stops needing manual Refresh/Sync; a slow reader skips versions instead of growing a queue.

## Alternatives considered

- **WebSockets.** Rejected: two-way and an upgrade the app does not need.
- **Polling `/api/live`.** Rejected: the latency-versus-load trade-off, and every poll is a
  request.
- **Keep Refresh and Sync as buttons.** Rejected: the engine already has the data; the buttons
  meant a second connection and a manual wait.

## Consequences

The page follows the engine with one stream and one dependency-free protocol, and a slow page
skips states rather than queueing them. Lock ends every stream at once, and a config save hands the
stream to the new engine without a reload. The page decides what to reload: the portfolio on
phase/tip/pending/store changes and the chart and list only on a store change, with a banner when
new rows would move the reader's place. The pending overlay shows pending coins and coins being
spent from the same batched calls, bounded at 10 000 outputs. Refresh and Sync are gone (404), and
Rescan runs from Settings → Maintenance with a 202/409 contract. The test path needs a DOM
stand-in, but no browser.

## Amendments

**2026-12-27 — the total names only a block the app checked up to.** `LiveView` gains
`checked_tip`: the block up to which the store was last completely checked. It is set when a
catch-up ends well; while Live it moves to a new block's tip only once `block_settle` (30 s,
matching ElectrumX's limit for sending a block's changed statuses after its header) has passed
since the header and a quiet moment has no notification queued, every changed address announced
before then stored; it is cleared when a rescan from scratch begins and kept while Offline; an
unlock or a restart starts without one. The total's age
(`asOfText`) names `checked_tip`, never the node's `tip`, and says *from the history stored here ·
not fully checked with your node yet* when there is none; the pill, confirmations and the overlay
still use `tip`.

**2026-12-30 — the pill's error reason is also printed as text.** The pill keeps the last error
as its `title` tooltip, but a tooltip is out of reach for keyboard, touch and some screen
readers, and the user guide's troubleshooting table is indexed by that reason. While the engine
is offline or stopped, the same reason is printed as text twice: under the pending line on
Overview (`pendingCallout`), and under the Electrum server's state in Settings → Node
(`#c-reason`). It is escaped like every server string, and disappears once the engine is Live.

**2026-12-30 — "ago" steps under a minute too.** The pill's "last contact" and "last seen" age and
the Lightning status line's "last contact" share `fmtAgo`, which returned whole seconds under a
minute (59 different texts in the first minute while offline). Under a minute it reads *a few
seconds ago* for under 10 s, then steps of 10 s (10 s ago … 50 s ago), and minutes from 60 s; the
offline countdown already stepped in 10 s (`fmtIn`).
