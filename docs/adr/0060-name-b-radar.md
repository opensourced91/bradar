# D60 — The name: B-Radar (`bradar`)
Status: Accepted · Date: 2026-11-28 · Supersedes —

## Context

The app watches wallets and a node and cannot move a coin. "Tracker" sounds like surveillance; a
radar sees without touching, which is what a watch-only viewer does.

## Decision

- **The name is B-Radar.** **The spellings:** prose and page titles say **B-Radar**; code says
  **`bradar`** — the crate, the binary, the data directory, file names and browser storage keys.
- **The one-time move (D38 policy):** the first start under the new name renames the default data
  directory `btc_tracker` → `bradar` (same parent, atomic; never with `--data-dir`), and the
  dashboard copies `btc_tracker.key` / `.unit` / `.hide_amounts` to `bradar.…` and drops the old
  keys. It refuses rather than starting empty: an old directory held by a running copy, or a
  failed rename, stops the app; when both folders exist, the new one is used, the old one is left
  untouched and a warning names it. This path is removed once existing installations have moved.
- **The names:** the macaroon is `bradar.macaroon`, a labels export
  `bradar-labels-YYYY-MM-DD.jsonl[.age]`. **What stays `bt_`:** the session cookie
  `bt_session_<port>` and the `X-BT-Key` header — internal, "BT" still reads as Bitcoin, and
  renaming them would only log out the open tab.

The bake command (the one source is `macaroon::BAKE_COMMAND`):

```
lncli bakemacaroon --save_to bradar.macaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts
```

and on Umbrel (`macaroon::BAKE_COMMAND_UMBREL`):

```
docker exec -it lightning_lnd_1 lncli bakemacaroon uri:/lnrpc.Lightning/GetInfo uri:/lnrpc.Lightning/ListChannels uri:/lnrpc.Lightning/PendingChannels uri:/lnrpc.Lightning/ClosedChannels uri:/lnrpc.Lightning/ChannelBalance uri:/lnrpc.Lightning/ListPayments uri:/lnrpc.Lightning/ListInvoices uri:/walletrpc.WalletKit/ListAccounts
```

## Alternatives considered

- **Keep "tracker" in the name.** Rejected: it sounds like surveillance, while a radar sees
  without touching.
- **Rename the `bt_` session cookie and the `X-BT-Key` header too.** Rejected: they are internal,
  "BT" still reads as Bitcoin, and renaming them would only log out the open tab.

## Consequences

Prose and page titles say B-Radar, while code and file names say `bradar`. The first start under
the new name moves the default data directory in one atomic rename and copies the dashboard's
stored keys, dropping the old ones. The move refuses rather than starting empty: a running copy
holding the old directory or a failed rename stops the app, and when both folders exist the new
one is used, the old one is left untouched and a warning names it. The move path stays until
existing installations have passed it. The macaroon and labels export carry the new name; the
session cookie and `X-BT-Key` keep `bt_` so an open tab stays unlocked.

## Amendments

**Build note — the logo.** The logo is `₿-RADAR`: light, widely spaced system-font capitals, with
the orange ₿ in its own unspaced box and a hidden “B-Radar” for screen readers. CSS gradients and
masks draw the radar, sweep and blips, so the strict CSP needs no image, font, inline style or
script for it. Unlock and Setup share that radar in `auth.css`. In the dashboard, the sweep means
something: slow (8 s) while live, fast (2.5 s) while connecting, catching up or working, and
paused where it is while offline, reconnecting to the app, paused or stopped. Only its `transform`
animates, a small GPU-friendly cost; reduced motion stops every sweep and ping and leaves the
blips lit.

**2026-12-31 — the browser tab icon.** All three pages link `/icon.svg` as the browser tab's icon
(`<link rel="icon" type="image/svg+xml">`): the orange ₿ in the centre of a radar, with two rings,
a beam and a dot, all orange on a transparent background. It is one more asset in `ASSETS`, served
same-origin under the same headers and CSP, and the same while the app is locked; it says nothing
about wallets or state. SVG only: one small text file compiled in, sharp at every tab size and
pixel density, supported by current Chrome and Firefox and by Safari from 26.0 (older Safari
keeps its generic icon). There is no PNG or ICO copy, web app manifest or home-screen icon. The
transparent background lets the orange mark sit on light and dark tab bars alike; the inner ring
is faint at tab size and on light tabs.
