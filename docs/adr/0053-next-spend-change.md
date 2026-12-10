# D53 — Change found by its next spend: your own server only, capped, cached, schema v14
Status: Accepted · Date: 2026-11-19 · Supersedes —

## Context

The seventh item of the review against published chain analysis, *findNext2*
(Kappos et al. 2022). The design was decided on 2026-11-19 — build it, own Electrum only, capped,
cached, schema v14, after D52 — and built 2026-11-20.

## Decision

- **The rule, from the observer's side.** For a spend `S` of yours an output qualifies when it
  is spent; its address type is in the sender's cluster (`S`'s inputs and every address ever
  co-spent with them, transitively); its spender has `S`'s version, RBF, locktime kind and
  SegWit; that spender's inputs were only ever spent together with each other; and it sits at
  the wallet's change position when the wallet has that habit (D43). **Exactly one** qualifying
  output is taken for the change. A new change reason, `next_spend` (Caution, with the others,
  D39: only when that one output **is** your change).
- **Local where it can be, conservative where it can't.** Your change: all five from the store.
  A payment: the type and the position locally; spent-and-how from your server; *only spent
  together* **taken as satisfied** (asking would need more queries) — so a payment may qualify
  and the finding is not shown: fewer findings, never a false one. Unknown (not asked yet, an
  error, a busy address) is *may qualify*, never *doesn't*. **No question unless the answer can
  matter**: only when your change already qualifies and the payment passes the local
  conditions. Coinjoins, self-transfers, single-output and pending spends are skipped.
- **Network: your configured server only**, through the live engine's existing connection, over
  Tor (D29) — no new host, no new connection type. Per payment: `get_history` of its address,
  then at most **8** of the txs at or after `S`'s block (txid-verified, like every fetch), keeping
  the spender's id, block and four settings — never the whole tx or its other addresses. A
  history longer than **50** → *busy* (an exchange or a service, most likely), never asked again;
  the spender not among the 8 → busy too. An error reply is recorded (`error`, asked again a day
  later) without ending the session: `call_batch` now reads every reply of a chunk before
  reporting the first error (`provider::ServerError`), so the connection stays in step.
- **When, and how much.** In a quiet moment of the live loop (a poll with no notification),
  after a catch-up, one payment at a time: never during a catch-up, never blocking the pill,
  the page or a Lock (the stop flag ends a call within one reply, the write gate keeps it from
  writing). At most **100 an hour** (a sliding window kept across reconnects) and one history
  plus one batch of ≤ 8 txs per second — far from the 600-a-minute history bound, which it
  shares. Offline: nothing. Re-checks: *not spent* and errors after **144** blocks; a spender
  below **6** confirmations (a mempool one included — a reorg can move or replace it); spent
  with 6+ is final.
- **Setting (Settings → Privacy):** *Check how the payments you made were spent next*, on by
  default (absent from a stored config = on), with the sentence on what it asks. Off: no
  request; the answers already stored are **kept and still used** — they are what your server
  already said, and deleting them would only mean asking again when it is turned back on — and
  the Privacy tab says checking is off.
- **Data: schema v14**, one migration: `next_spends` keyed by the payment outpoint, `state`
  `unspent | spent | unknown_busy | error`, encrypted with the rest of `history.db`. Rows exist
  only for a stored spend; purged with it (a vanished tx, a wallet removal, the reconcile at
  unlock); a rescan from scratch clears the table (checked again within the budget). The v9
  fixture migrates on a copy to v14; `BASELINE_VERSION` stays 8.
- **API / UI.** `GET /api/privacy` gains `next_spend {checking, unchecked}`; the reason reaches
  every place change reasons appear (Activity detail, coin notes, groups, a coin's history,
  advice). The Privacy tab's Summary has one quiet line — *N of your payments haven't been
  checked yet …*, or *checking is off* — no progress bar, no new pill state. Also changed with this decision:
  a fingerprint trait counted **0 of N** is no longer listed (traits appear only when they
  happen).
- Tests: the pure rule (each condition both ways for the change and a payment, one / two / none,
  unknown answers, the habit, skipped shapes, re-checks, question order, the reason, the table);
  the worker against the fake Electrum, counting every request (nothing asked for a change that
  doesn't qualify, each state, the busy and candidate caps, the hourly budget, setting off → zero,
  an error reply on the same connection, a mempool spender confirming and moving, Lock, rescan,
  a vanished spend, the purge); the page harness. `cargo audit` exit 0.
  *(Decided 2026-11-19, built 2026-11-20.)*

## Alternatives considered

- **Ask the server whether the spender's inputs were only ever spent together.** Rejected: it
  would need more queries, so that condition is taken as satisfied — fewer findings, never a
  false one.
- **Ask about every payment.** Rejected: no question unless the answer can matter — only when
  your change already qualifies and the payment passes the local conditions.
- **Treat an unknown answer as "doesn't qualify".** Rejected: unknown is *may qualify*, never
  *doesn't*.
- **Delete stored answers when the setting is off.** Rejected: they are what the server already
  said, and deleting them would only mean asking again when it is turned back on.

## Consequences

The rule adds no new host or connection type; it asks only your configured server, through the
live engine's existing Tor connection. It runs one payment at a time in a quiet moment, never
during a catch-up, and its stop flag and write gate keep a Lock and the page responsive. The
budget is at most 100 an hour and one history plus a batch of ≤ 8 txs per second, well under the
600-a-minute history bound. A payment can qualify and still produce no finding, which is the
conservative side of the trade. Answers survive a restart in schema v14 and are kept when the
setting is off; a rescan from scratch clears them and re-checks within the budget. The Privacy
tab has one quiet line and no progress bar, and a fingerprint trait counted 0 of N is no longer
listed. No dependency was added.
