# D51 — The Receive QR code through `api()`: one rule for page requests to gated routes, four guards
Status: Accepted · Date: 2026-11-19 · Supersedes —

## Context

Since D44 every gated route needs the `X-BT-Key` header; only `/api/events` takes the key as
`?k=`, because `EventSource` can't send headers. The Receive view still set
`img.src = "/api/receive/qr?…"`: an image request sends the cookie but no header → **401** → a
broken image, where the payer should see a QR code. Nothing caught it: the page harness answers
requests from fixtures, with no gate; the Rust tests send the header themselves; the screenshots
were taken — and committed — with the broken image. Every check was looking somewhere else.

## Decision

- **The fix (the key never in a URL).** The page fetches the QR code through `api()`, checks the
  answer's `Content-Type` is `image/svg+xml`, and shows it from `URL.createObjectURL` of the
  blob. The object URL is revoked when it is replaced, when Receive is left and at Lock (and on
  any 401). Answers that come back out of order (*Next address* clicked fast, a wallet switched)
  are dropped and revoked by a generation counter: the image is only ever the shown address's
  code, never another one's next to it. A failed fetch hides the image and shows one neutral
  line — *The QR code couldn't be shown. Copy the address instead.* — the address and Copy keep
  working; a 401 is the usual session-ended path.
- **CSP: `img-src 'self' data: blob:`** — only `img-src` gains `blob:`. Safe: an SVG loaded by
  `<img>` runs no script and loads nothing, and the blob is our own server's answer to our own
  request. The test now pins the whole policy string.
- **The rule, written down** (`app.js` next to `api()`, the architecture's security model):
  *every request from a page to a gated route goes through `api()`; the single exception is the
  event stream (`?k=`).*
- **Four guards, so it can't happen again.** (1) The page harness records every `src`/`href`
  (property, attribute, `innerHTML` markup), `new Image` and `EventSource` URL and every `fetch`
  without the header, over every tab it drives, and fails on any that reaches a gated route; a
  self-test proves the recorder notices each way. (2) A static Rust test over the page sources
  (comments blanked): a gated URL only right after `api(`, or as the event stream's line; a bare
  `fetch(` only to the pre-unlock `/unlock` and `/setup`; every route of the gated router — read
  from `main.rs`'s own source and compared both ways with `GATED_ROUTES` — fetched through
  `api()` or the event stream. Known blind spots: a URL glued from pieces, or one taken from an
  `api(` literal and later handed to an `<img>`. (3) The screenshot run fails on a visible
  `<img>` that didn't load, and on any `session: refused …` line in the app's log — a new
  stderr line per refused session request, with the route's **pattern** only (never a path
  value, query or key). (4) The gate test names `/api/receive/qr` and checks the QR route
  refuses exactly what an image request sends (the cookie alone).
- No new dependency; `cargo audit` exit 0. The three Receive screenshots re-shot with the QR
  code. *(Decided and built 2026-11-19.)*

## Alternatives considered

- **Put the page key in the image's URL.** Rejected: it would be a second exception to "the key
  never in a URL".
- **Add an ungated QR route.** Rejected: it would hand any local server the receive address.

## Consequences

The QR code reaches the payer without the page key ever appearing in a URL, and only `img-src`
gains `blob:`. The object URL is revoked on replacement, on leaving Receive, at Lock and on any
401; a generation counter drops out-of-order answers, so the image always matches the shown
address. A failed fetch leaves the address and Copy usable with one neutral line, and a 401
follows the usual session-ended path. The rule is written next to `api()`, and four guards cover
the page harness, the static source check, the screenshot run and the gate test; the static check
still has two known blind spots (a URL glued from pieces, and one taken from an `api(` literal
and later handed to an `<img>`). No dependency was added.
