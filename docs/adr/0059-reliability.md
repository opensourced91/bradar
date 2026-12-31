# D59 — Reliable when trusted infrastructure fails, stalls or grows large — not defended against a Byzantine node
Status: Accepted · Date: 2026-11-22 · Supersedes —

## Context

A six-part read-only review on 2026-11-22 covered external data security, resilience, performance,
correctness, developer and user docs, with a **compromised Electrum/LND** in its threat model.
The north star says *trust your own node* (D5), so the findings are sorted by what they protect
against, not by the review's first severities.

## Decision

- **The goal:** the app stays correct and available when trusted infrastructure **fails,
  stalls, returns unexpected (honest) data, or the wallet is large** — not when the user's own
  node lies.
- **Fixed first: ordinary-use correctness** — bugs that need no malicious node (the config save
  racing an unlock, Lightning writes after Lock, hold invoices not reread after expiry, mainnet
  not enforced, a confirmation double-counting for a moment, channel facts lost in a merge,
  same-timestamp balance points, origin-only label imports, small validation gaps), each with a
  regression test; and the docs where they are wrong about **data loss** (a node change and a
  rescan delete Lightning history; a restore is the whole folder).
- **Kept: cheap sanity checks** that also catch our own bugs or odd honest data — a stored
  non-coinbase transaction paying out more than it spends is refused; ports are 1–65535; the
  Tor proxy's resolved addresses must be loopback (the boundary D29 states); individual and
  per-operation response budgets; absolute deadlines on blocking network setup; no quadratic
  algorithm on a large history.
- **Resource findings stay — for honest reasons:** a large wallet, a long-lived node or a slow
  Tor circuit hit the same limits. Work is driven by **measured supported sizes** (D47's tiers)
  and graceful degradation, never by caps that would lock out a legitimate large wallet.
- **Order:** correctness → reliability on large honest workloads → low-risk performance,
  measured → structural work (snapshots, caches) only if measurements justify it; documentation
  corrected alongside each change.

## Alternatives considered

- **A design that does not trust the node (SPV-like).** Rejected as outside this project: a node
  that lies can always omit history or serve another self-consistent view, and removing that
  trust would need a different design.
- **Reconcile pending values across separate RPCs.** Out of scope as optional defence in depth:
  an honest mempool changes between calls.
- **Total history or database caps aimed at a malicious node.** Out of scope as optional defence
  in depth.
- **Reject LND reread entries before knowing honest LND never sends them.** Out of scope as
  optional defence in depth.
- **Prune channel history.** Out of scope as optional defence in depth.
- **Caps that would lock out a legitimate large wallet.** Rejected: work is driven by measured
  supported sizes and graceful degradation.

## Consequences

Correctness and availability hold for honest infrastructure that fails, stalls, returns
unexpected data or grows large; a node that lies is out of scope. Ordinary-use bugs were fixed
first, each with a regression test, and the docs that were wrong about data loss were corrected.
Cheap sanity checks stay because they also catch the app's own bugs and odd honest data. Resource
limits are driven by measured supported sizes (D47's tiers) and graceful degradation, so a large
honest wallet still works. The order is correctness first, then reliability on large honest
workloads, then low-risk measured performance, and structural work only when measurements justify
it; documentation is corrected alongside each change.

## Amendments

**Session save re-check.** After validation, once it holds the KDF slot, a save re-checks its
session DB and config; a replaced session gets 401 and changed settings get 409 before any
mutation. Engine removal is scoped to that DB as well.

**Lock and write-gate ordering.** Every `Lightning` drop advances the hub generation before
aborting the task, so a queued DB step goes stale. Finish-running-step semantics were chosen: the
one step already inside its DB closure may commit; within one session, a config-save or rescan
purge takes the same DB lock and is therefore ordered after it. No outstanding-step tracker or
bounded wait is introduced.

**Partial low-R knowledge (open question).** `fingerprint::traits` drops `None` from owned inputs
and aggregates only the remaining answers. The characterisation test
`mixed_low_r_and_unknown_inputs_characterise_known_only_aggregation` records that two owned
P2WPKH inputs—one known low-R, one unknown—produce `Some(true)`. The per-spend aggregate reaches
`FindingKind::WalletFingerprint` (Activity's *short signatures* wording) and `WalletProfile::low_r`
through `profiles` (the Privacy tab's share). It does not reach advice: `fingerprint::advice`
reads only the change-position habit; low-R is also absent from `Traits::style`, so it cannot
cause a fingerprint-changed finding. **Recommendation:** make the aggregate `None` when any owned
input except a known Taproot input has `low_r == None`; Taproot remains not applicable, while an
unknown script or a missing/unparseable signature can no longer be hidden by another known input.
The alternative is to retain known-only aggregation and qualify the wording accordingly.
Production behaviour is unchanged pending a choice.

**Low-R aggregation and vault folder sync (2026-11-26).** (a) The 2026-11-26 low-R decision is
implemented: the aggregate is unknown when any owned non-Taproot input has an unknown low-R
answer, so a readable signature cannot hide an unreadable one. Owned Taproot inputs remain not
applicable and are skipped; pre-v9 rows still have no traits. (b) a vault save opens and syncs the
containing directory after the rename. That sync's failure is logged as "vault saved, but its
folder could not be synced" and returns `Ok`, because the rename has already committed the new
vault; `save_config` must still purge and put that config in force. Errors before or at the rename
remain errors. No power-cut test was performed.

**Vault rename durability (open question).** The writer syncs the temp file and renames it, but
does not sync the containing directory. [`std::fs::rename`] delegates to `rename` on Unix;
[Linux `rename(2)`] and [macOS `rename(2)`] promise atomic name replacement, which is distinct
from persistence of the latest name after power loss. [POSIX `fsync`] says an application that
modifies a directory can sync that directory to synchronize its entries, and [Linux `fsync(2)`]
states explicitly that syncing the file does not necessarily sync its directory entry. On macOS,
[APFS's copy-on-write crash protection and atomic safe-save] describe consistent old-or-new state,
not an explicit guarantee that the just-completed save is the state recovered after power loss;
[macOS `fsync(2)`] separately warns about device-cache loss and reordering and points to
`F_FULLFSYNC`. Rust's [Unix `File::sync_all` implementation] uses `F_FULLFSYNC` on Apple platforms
and `fsync` elsewhere, so a directory `sync_all` needs no new dependency or project `unsafe`.
**Recommendation:** if a successful vault save is meant to make the new contents survive a later
power cut, open the containing directory and call `sync_all` after the rename on both supported
platforms, propagating the error with the knowledge that the rename has already happened. Keeping
the current sequence means accepting that power loss may roll back to the previous vault (or its
absence on first setup) despite a completed save. No power-cut experiment was performed, so this
is a durability-contract recommendation, not a demonstrated data-loss bug. Sources:
[`File::sync_all`], [`std::fs::rename`], [POSIX `fsync`], [Linux `fsync(2)`], [Linux `rename(2)`],
[macOS `fsync(2)`], [macOS `rename(2)`], [APFS's copy-on-write crash protection and atomic
safe-save], [Unix `File::sync_all` implementation].

[`File::sync_all`]: https://doc.rust-lang.org/1.89.0/std/fs/struct.File.html#method.sync_all
[`std::fs::rename`]: https://doc.rust-lang.org/std/fs/fn.rename.html
[POSIX `fsync`]: https://pubs.opengroup.org/onlinepubs/9799919799/functions/fsync.html
[Linux `fsync(2)`]: https://man7.org/linux/man-pages/man2/fsync.2.html
[Linux `rename(2)`]: https://man7.org/linux/man-pages/man2/rename.2.html
[macOS `fsync(2)`]: https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/fsync.2.html
[macOS `rename(2)`]: https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/rename.2.html
[APFS's copy-on-write crash protection and atomic safe-save]: https://developer.apple.com/library/archive/documentation/FileManagement/Conceptual/APFS_Guide/Features/Features.html
[Unix `File::sync_all` implementation]: https://doc.rust-lang.org/1.89.0/src/std/sys/fs/unix.rs.html#1208-1219

**Large-history baseline (2026-11-27).** The deterministic generator and opt-in runner are in
`testing/large_fixtures.rs` and `examples/measure_large.rs`; their methodology and reproduction
command are in architecture § Measuring. No production behaviour, dependency or schema changed.
The machine was a Mac16,12 (Apple M4, 10 cores, 16 GiB) running macOS 26.6.2; rustc 1.96.1,
release profile, production modules at 57b4e87 plus the measurement tooling. HTTP used one warm-up
and two waves per concurrency. Every table cell below is **C1 / C4 / C16**. Latencies and DB
maxima are milliseconds. RSS records the whole-process **start→sampled peak (+growth)** in MiB;
start and peak include fixture, fakes, client and server, while growth is the workload's sampled
contribution. RPC is Electrum/LND requests over the whole workload. The runner also prints DB
totals, critical-section counts and response bytes.

| Tier | Workload | p50 ms | p95 ms | RSS start→peak (+growth) MiB | DB wait max ms | DB hold max ms | RPC E/L |
|---|---|---:|---:|---:|---:|---:|---:|
| S | catch-up | 46.15 / 1095.95 / 3222.57 | 46.15 / 2100.00 / 7220.66 | 288.8→296.1 (+7.3) / 297.2→316.1 (+18.9) / 316.8→357.3 (+40.6) | 0.01 / 0.00 / 0.00 | 13.45 / 28.18 / 93.35 | 1341/0 / 5364/0 / 21456/0 |
| S | lightning-backfill | 204.97 / 203.99 / 512.92 | 204.97 / 204.04 / 513.12 | 108.6→123.8 (+15.2) / 379.8→395.0 (+15.2) / 394.9→460.6 (+65.7) | 0.00 / 0.00 / 0.00 | 43.34 / 42.85 / 119.64 | 0/16 / 0/64 / 0/256 |
| S | privacy | 8.48 / 13.00 / 34.32 | 9.05 / 19.88 / 61.65 | 460.7→460.8 (+0.1) / 460.8→460.9 (+0.2) / 460.9→462.1 (+1.1) | 0.00 / 10.36 / 52.49 | 2.07 / 2.22 / 2.12 | 0/0 / 0/0 / 0/0 |
| S | privacy-history | 6.94 / 9.82 / 24.59 | 7.16 / 14.31 / 43.82 | 462.1→462.1 (+0.0) / 462.1→462.2 (+0.0) / 462.2→462.3 (+0.2) | 0.00 / 7.24 / 36.63 | 1.96 / 2.10 / 2.10 | 0/0 / 0/0 / 0/0 |
| S | transaction-detail | 5.77 / 11.31 / 44.91 | 5.94 / 22.56 / 87.20 | 462.3→462.3 (+0.0) / 462.3→462.3 (+0.0) / 462.3→462.3 (+0.0) | 0.00 / 16.58 / 82.95 | 5.66 / 5.62 / 5.70 | 0/0 / 0/0 / 0/0 |
| S | transactions | 2.93 / 5.79 / 22.38 | 2.97 / 11.30 / 43.99 | 462.4→462.4 (+0.0) / 462.4→462.4 (+0.0) / 462.4→462.5 (+0.1) | 0.00 / 8.18 / 40.81 | 2.67 / 2.77 / 2.80 | 0/0 / 0/0 / 0/0 |
| S | transactions-q | 1.21 / 2.36 / 9.01 | 1.31 / 4.42 / 17.35 | 462.5→462.5 (+0.0) / 462.5→462.5 (+0.0) / 462.5→462.5 (+0.0) | 0.00 / 3.06 / 15.72 | 1.07 / 1.05 / 1.14 | 0/0 / 0/0 / 0/0 |
| S | portfolio | 0.56 / 1.12 / 3.44 | 0.57 / 1.81 / 6.15 | 462.5→462.5 (+0.0) / 462.5→462.5 (+0.0) / 462.5→462.5 (+0.0) | 0.00 / 1.07 / 5.09 | 0.33 / 0.38 / 0.37 | 0/0 / 0/0 / 0/0 |
| S | balance-history | 1.33 / 2.60 / 9.21 | 1.37 / 4.82 / 17.44 | 462.5→462.5 (+0.0) / 462.5→462.5 (+0.0) / 462.5→462.6 (+0.0) | 0.00 / 3.33 / 15.98 | 1.07 / 1.13 / 1.10 | 0/0 / 0/0 / 0/0 |
| M | catch-up | 251.29 / 1554.15 / 5295.78 | 251.29 / 2552.75 / 8334.87 | 377.5→419.3 (+41.8) / 431.5→441.7 (+10.2) / 603.8→980.5 (+376.8) | 0.00 / 0.01 / 0.02 | 116.97 / 205.16 / 1170.88 | 10091/0 / 40364/0 / 161456/0 |
| M | lightning-backfill | 9525.32 / 10424.44 / 16110.52 | 9525.32 / 10424.54 / 16214.37 | 827.3→849.1 (+21.9) / 1105.1→1136.4 (+31.3) / 1136.3→1247.2 (+110.9) | 0.00 / 0.00 / 0.01 | 72.14 / 71.86 / 112.34 | 0/80 / 0/320 / 0/1280 |
| M | privacy | 97.78 / 131.21 / 302.25 | 98.10 / 186.80 / 518.94 | 1247.7→1247.7 (+0.0) / 1247.7→1251.8 (+4.1) / 1251.8→1252.8 (+1.0) | 0.00 / 79.93 / 443.09 | 22.86 / 26.13 / 26.60 | 0/0 / 0/0 / 0/0 |
| M | privacy-history | 84.24 / 115.30 / 266.04 | 84.37 / 162.68 / 464.98 | 1252.9→1252.9 (+0.0) / 1252.9→1252.9 (+0.0) / 1252.9→1253.0 (+0.2) | 0.00 / 72.70 / 376.47 | 22.79 / 24.67 / 26.54 | 0/0 / 0/0 / 0/0 |
| M | transaction-detail | 77.37 / 157.23 / 633.62 | 79.95 / 318.99 / 1246.17 | 1253.0→1253.0 (+0.0) / 1253.0→1253.0 (+0.0) / 1253.0→1253.0 (+0.0) | 0.00 / 236.93 / 1176.09 | 79.56 / 81.62 / 85.18 | 0/0 / 0/0 / 0/0 |
| M | transactions | 2.93 / 5.90 / 23.04 | 3.00 / 11.48 / 44.42 | 1253.0→1253.0 (+0.0) / 1253.0→1253.0 (+0.0) / 1253.0→1253.1 (+0.0) | 0.00 / 8.30 / 41.95 | 2.72 / 2.80 / 2.88 | 0/0 / 0/0 / 0/0 |
| M | transactions-q | 10.18 / 20.49 / 80.97 | 10.27 / 40.54 / 159.44 | 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) | 0.00 / 30.49 / 150.88 | 10.02 / 10.38 / 10.34 | 0/0 / 0/0 / 0/0 |
| M | portfolio | 3.88 / 7.48 / 28.54 | 3.91 / 14.51 / 56.26 | 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) | 0.00 / 10.53 / 52.04 | 3.61 / 3.60 / 3.56 | 0/0 / 0/0 / 0/0 |
| M | balance-history | 13.98 / 28.12 / 110.82 | 14.35 / 55.37 / 217.47 | 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) / 1253.1→1253.1 (+0.0) | 0.00 / 40.36 / 205.17 | 13.47 / 14.04 / 14.19 | 0/0 / 0/0 / 0/0 |
| L | catch-up | 2868.16 / 10501.42 / 44181.70 | 2868.16 / 11861.93 / 48637.65 | 804.0→868.1 (+64.0) / 1079.9→1482.8 (+402.9) / 1540.7→3557.3 (+2016.6) | 0.00 / 0.01 / 10.72 | 660.39 / 1001.85 / 8113.37 | 97541/0 / 390164/0 / 1560656/0 |
| L | lightning-backfill | 54918.04 / 68212.06 / 138482.65 | 54918.04 / 68315.35 / 139520.83 | 3111.1→3791.3 (+680.2) / 3802.6→3814.9 (+12.2) / 3321.3→3344.3 (+23.0) | 0.00 / 0.00 / 0.01 | 74.09 / 74.08 / 109.44 | 0/320 / 0/1280 / 0/5120 |
| L | privacy | 3196.66 / 6592.30 / 15874.22 | 3290.02 / 7475.29 / 20018.20 | 3297.6→3301.9 (+4.3) / 3297.7→3623.2 (+325.5) / 3619.2→4093.3 (+474.1) | 0.00 / 1715.13 / 11516.27 | 531.32 / 674.98 / 888.58 | 0/0 / 0/0 / 1/8 |
| L | privacy-history | 2440.28 / 5546.57 / 13606.63 | 2480.11 / 6313.88 / 17746.14 | 3770.0→3770.0 (+0.0) / 3718.0→3718.5 (+0.5) / 3718.2→3756.5 (+38.2) | 0.00 / 1576.62 / 11245.82 | 467.62 / 608.25 / 928.55 | 0/0 / 0/0 / 1/8 |
| L | transaction-detail | 2371.63 / 4802.28 / 18921.58 | 2455.90 / 9509.97 / 37444.10 | 3767.3→3793.4 (+26.1) / 3793.4→3819.3 (+25.9) / 3454.9→3476.2 (+21.3) | 0.00 / 7149.03 / 37410.38 | 2455.38 / 2438.18 / 2418.94 | 0/0 / 0/0 / 1/5 |
| L | transactions | 3.54 / 6.86 / 25.58 | 3.83 / 12.91 / 49.42 | 3476.1→3476.1 (+0.0) / 3476.1→3477.5 (+1.4) / 3480.5→3483.2 (+2.8) | 0.00 / 9.49 / 47.95 | 3.41 / 3.36 / 3.66 | 0/0 / 0/0 / 0/1 |
| L | transactions-q | 84.58 / 169.87 / 665.65 | 95.27 / 336.14 / 1326.84 | 3483.3→3483.3 (+0.0) / 3483.3→3483.4 (+0.1) / 3483.4→3483.5 (+0.0) | 82.37 / 252.27 / 1246.01 | 91.52 / 86.02 / 85.08 | 0/1 / 0/0 / 0/0 |
| L | portfolio | 45.90 / 92.51 / 369.19 | 46.56 / 184.06 / 732.68 | 3483.5→3483.5 (+0.0) / 3483.5→3483.5 (+0.0) / 3483.5→3483.5 (+0.0) | 0.00 / 137.38 / 687.90 | 46.01 / 46.43 / 46.95 | 0/0 / 0/0 / 0/0 |
| L | balance-history | 251.09 / 499.31 / 2014.09 | 254.90 / 997.93 / 4010.70 | 3489.3→3489.3 (+0.0) / 3489.3→3502.2 (+12.8) / 3502.2→3639.4 (+137.2) | 0.00 / 740.48 / 3767.86 | 250.18 / 251.99 / 284.94 | 0/0 / 0/0 / 0/0 |

The cheap stored-row sanity counts (txs / inputs / outputs / payments / invoices / channel txs /
labels) were S **1000 / 1000 / 1990 / 2000 / 2000 / 636 / 2**, M **9500 / 9500 / 18950 /
10000 / 10000 / 636 / 10**, L **95000 / 95000 / 189750 / 40000 / 40000 / 636 / 96**.
Per-request SQL statement and row-read counts were not cheap to obtain with the enabled safe
rusqlite API, so none are claimed. Small nonzero HTTP RPC counts at L are steady-state polls
during long measurements, not network work initiated by those handlers.

**Alarms, recorded without optimising during the measurement:** no measured workload crashed. Lightning
backfill needs 1/4/16 rounds at S/M/L (2,500 entries per kind per round), roughly 0/8/32 s of
deliberate `Timing::catch_up` pacing. M's raw p95 was 9.53 / 10.42 / 16.21 s at C1/C4/C16, or
**1.53 / 2.42 / 8.21 s after pacing**. L's raw p95 was 54.92 / 68.32 / 139.52 s, or **22.92 /
36.32 / 107.52 s after pacing**; that unpaced work, not the deliberate waits, is the backfill
signal. C4/C16 catch-up rows also include contention in the single shared `FakeElectrum` (its
`Mutex<Node>` and CPU); all multi-session sync rows are synthetic stress, so C1 is the
single-session sync number and C4/C16 are stress numbers. L's catch-up p95 was 2.87 s at C1 and
11.86 / 48.64 s at C4/C16; C16 went from 1,540.7 to 3,557.3 MiB RSS, a workload growth of
2,016.6 MiB. L's backfill peaked at 3,791.3 MiB but grew 680.2 MiB from its start. At L, C16 p95
was 20.02 s for privacy (4,093.3 MiB peak, 474.1 MiB growth), 17.75 s for privacy history
(38.2 MiB growth) and 37.44 s for transaction detail (C4: 9.51 s; 21.3 MiB growth). Thus the
multi-GB HTTP peaks are mostly the already-loaded fixture/fakes; the growth column is the
workload's share. These are the baseline for the later reliability and performance work, not
accepted budgets or changes hidden in the baseline.

**Setup single-flight, inbound HTTP and whole-history bounds.** Setup takes the KDF slot after the
cheap existing-vault refusal but before descriptor parsing and validation. The blocking task owns
the permit through validation, so disconnecting cannot release it early; the same permit covers
vault creation, whose atomic existence check remains the final race guard. A concurrent setup gets
429. **Inbound HTTP:** the accept loop holds one owned semaphore permit per connection (64), hyper
applies a 10 s header-read deadline, and a body stream applies a 30 s idle deadline to each frame.
Eight event streams plus the large-history baseline's 16-request wave fit with >2× headroom. There
is no blanket request or response deadline, so the long-lived event stream is unaffected. Accept
errors do not leave the loop: refused/aborted/reset is skipped, other errors log only their
`ErrorKind` and retry after 1 s; the permit acquired before accept is dropped first.
**Whole-history work:** the large-history baseline justifies a bound: at L, privacy's C4/C16
sampled RSS growth was 325.5/474.1 MiB and p95 was 7.48/20.02 s. Four jobs run at once; further
privacy, coin-history, transaction-detail, portfolio and label-import-preview requests wait before
entering the blocking pool. C4 therefore remains unqueued. The import confirm already holds the
single KDF slot and needs no second limiter. Each spawned job owns its permit until it finishes,
even if disconnected. **Vault and diagnostics:** vault ciphertext and plaintext each have a 1 MiB
ceiling; fifty maximum-length descriptors need about 200 KiB, leaving ample room for the rest of
the format. Metadata refuses an oversized file before reading, and take bounds cover file growth
and age's plaintext reader. Remote error text keeps 4 KiB on a UTF-8 boundary (plus an ellipsis)
before Electrum errors or the live engine retain it; the live view applies the same bound before
SSE. **Descriptor parsing (skipped):** a valid 4,096-byte multisig descriptor built from the
public BIP84 test key took 591.39 ms for 1,000 parse-and-canonicalize calls — **0.591 ms per
call** in the test profile with optimized dependencies. That cannot meaningfully stall an async
worker, so `/api/wallet-id` and its answers stay unchanged rather than paying for a blocking-task
hop.

**Reply budgets (2026-11-28).** The catch-up byte budget stays **256 MiB** even though
`MAX_NEW_TXS` admits larger honest rounds. For example, 100,000 new transactions with two foreign
parents each, at about 1 KiB of hex apiece, charge about **300,000 KiB (293 MiB)** before
histories and block times. Such a round fails loudly and stays failed on retry: bounded memory
was chosen over avoiding that lockout on 2026-11-28. The item ceilings are **3,000,000** for a
standalone batch or catch-up round and **750,000** for a pending refresh, derived from their byte
ceilings and the smallest honest history entry (~90 bytes), rounded up. Honest-shaped replies
therefore hit the byte budget first; no `MAX_NEW_TXS`-admitted round is refused merely by its item
count.

**LND reread pages (sources fetched 2026-11-29).**

1. **An honest reread can contain a fresh index.** An entry created between the newer and
   reread passes is enough. The KV backends allocate invoice indexes with `NextSequence` and
   payment indexes with a persisted, increasing sequence ([invoice allocation], [payment
   allocation]); payment block allocation can skip indexes after a restart, not fill them later.
   A payment retry removes its old index and assigns a new one ([payment retry]). Native-SQL
   invoices need a qualification to the API's monotonic wording: their `id INTEGER PRIMARY KEY`
   is inserted automatically without `AUTOINCREMENT` ([SQLite schema], [invoice insert]), and
   [SQLite's ROWID rules] permit reuse after deleting the highest row. Thus canceling and
   garbage-collecting the highest invoice lets a later invoice reuse its `add_index`. PostgreSQL
   rewrites the column to `BIGSERIAL` and does not have that SQLite exception ([PostgreSQL
   rewrite]). Rereads therefore cannot be update-only. A reused suffix can also sit behind the
   highest-stored-index cursor; unless an unfinished reread covers it, discovering that distinct
   new invoice is a separate high-water reconciliation limitation, not changed by this cap fix.
2. **Such a reread could exceed `max_rows`; the cap now holds for every mark.** `store` accepts
   fresh reread indexes while room remains. At the cap it updates known rows, logs `history
   full` for each additional fresh index, marks the kind capped, and leaves that fresh row out
   rather than deleting a stored row to make room. One bounded query finds the page's known
   indexes and a running count avoids a `COUNT(*)` per entry. The regression test covers both
   payments and invoices: a reused lower index fills the last slot, the next fresh index is
   ignored, known terminal statuses still update, the count stays at the cap, and
   `summary.capped` is true. Newer/older pages keep their existing newest-rows cap behavior.
3. **Offsets are exclusive over the available ordered indexes, not a contiguous or cross-call
   snapshot.** The [payment query contract] selects the next higher available index forwards or
   next lower backwards; the shared [KV paginator] explicitly handles gaps, and reversed pages
   are reversed back to ascending before return. KV invoices use the same paginator ([KV invoice
   query]); native SQL applies inclusive bounds after adding/subtracting one and `ORDER BY id`
   ([SQL invoice query], [invoice filter/order]). Deletions and payment retries can leave gaps.
   Each call sees its own database state, so additions between calls are valid; the app must not
   require adjacent indexes or an unchanged list across requests.
4. **A successful unfiltered page still proves invoice absence in its covered range.** B-Radar
   sets neither `pending_only` nor creation-date bounds. KV `QueryInvoices` runs the whole scan
   in one `kvdb.View` and skips rows only for those requested filters ([KV invoice query]).
   Native SQL runs its internal batches in one read transaction ([SQL invoice query]), requested
   as `LevelSerializable` ([SQL transaction]). Concurrent addition/update therefore does not
   make a covered, still-held ordinary invoice disappear from a successful page. Deletion is
   consistent with cancellation: `DeleteCanceledInvoice` rejects any non-canceled invoice
   ([deletion RPC]), and the [garbage-collection query] deletes state 2 (canceled). SQLite index
   reuse requires that canceled/deleted original first, so it does not falsely cancel the
   original; it is a distinct new-invoice discovery case. Active debug invoices are in-memory
   and are never returned for B-Radar to store in the first place. The `cancel_absent` inference
   and its full/short-page bounds stay unchanged; question 4 found no fix to make.

[invoice allocation]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/channeldb/invoices.go#L1205-L1222
[payment allocation]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/payments/db/kv_store.go#L679-L721
[payment retry]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/payments/db/kv_store.go#L237-L260
[SQLite schema]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/sqlc/migrations/000001_invoices.up.sql#L13-L20
[invoice insert]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/sqlc/queries/invoices.sql#L1-L8
[SQLite's ROWID rules]: https://www.sqlite.org/autoinc.html
[PostgreSQL rewrite]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/postgres.go#L26-L37
[payment query contract]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/payments/db/query.go#L9-L34
[KV paginator]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/channeldb/paginate.go#L65-L132
[KV invoice query]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/channeldb/invoices.go#L534-L619
[SQL invoice query]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/invoices/sql_store.go#L987-L1049
[invoice filter/order]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/sqlc/queries/invoices.sql#L68-L108
[SQL transaction]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/interfaces.go#L414-L423
[deletion RPC]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/rpcserver.go#L7615-L7651
[garbage-collection query]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/sqldb/sqlc/queries/invoices.sql#L145-L148

**Native-SQLite invoice index reuse (2026-11-29).** Option c was chosen on 2026-11-29. The
fake-node regression reproduced the finding before the fix: after canceled invoice 3 was deleted
and a settled invoice with another payment hash reused index 3, the only invoice request was
forwards from offset 3 and the old canceled row remained. The sync reads one reversed invoice
page of at most `CANCELED_TOP_PAGE` (25) entries ending at the highest stored index, but only
while that stored row is canceled. LND's deletion RPC rejects every other state, so a settled or
open top cannot hide deletion and reuse; the ordinary unfinished reread already covers an open
top. The exclusive request offset is highest + 1. Deleted indexes do not occupy the page, so a
deleted canceled run longer than 25 still leaves the remaining and reused top in it; the
regression test uses a 29-row run. Up to 25 replacements between rounds are covered, and a larger
burst can leave older reused indexes undiscovered. The normal upsert replaces the complete row
when the payment hash changes, and the paging checks, reread row cap and `cancel_absent` range
proof are unchanged. **Measured request cost.** In the terminal-top fixture, a full poll made 7
requests (5 info / channel reads + 2 history-list reads). Option (a) with N=1 would make 8 every
steady round, +60 requests/hour at the 60-second poll. Option c adds no request with a settled
top (still 7 in that fixture) and adds one only with a canceled top (8, or +60/hour while that
state lasts); an open top adds nothing beyond its existing unfinished reread. Each canceled-top
round reads and upserts at most 25 invoices, or 36,000 entries/day at the steady 60-second poll,
rather than a normal page of up to 500 (720,000 entries/day). A reused index within the newest 25
replacements is found on the next round, with no N-round delay. Option (b) was not chosen: the
[GetInfo response] has no invoice high-water, deletion or backend signal, and an empty newer page
is also normal for an idle node whose backend never reuses indexes. No real node or real Tor
latency was used for the measurement.

[GetInfo response]: https://github.com/lightningnetwork/lnd/blob/v0.20.0-beta/lnrpc/lightning.proto

**2026-12-02 — low-risk performance, measured with fakes.** Ten items, no behaviour change.
Every pair was measured in one release-mode process on synthetic histories, alternating the two
paths and taking the best of five (the machine was shared with other work, so the like-for-like
in-process pair is the claim, not a wall-clock budget).

| Item | Before | After | At |
|---|---:|---:|---|
| 1 wallet profiles once per report | 10.12 ms | 6.13 ms | 9,500 spends, two passes → one + a focused pass |
| 2 detail analysis outside the DB lock | 18.49 ms held | 10.43 ms held | 9,500 txs; the M detail hold max 84.5 → 51.9 ms |
| 3 Lightning `latest` without the failed count | 12.90 ms | 10.59 ms | 100,000 payments, 90% failed |
| 4 spent outputs batched | 43.33 ms | 4.76 ms | 10,000 outpoints, 500 per query |
| 5 page rows batched | 2.24 ms | 0.42 ms | a 200-tx page, 3 statements total |
| 6 label search from its matches | 3.28 ms | 0.018 ms | 5,000 txs, one match at the oldest end |
| 7 whole-history load | 26.23 ms | 12.53 ms | 20,000 inputs, ownership tags not a correlated EXISTS |
| 8 graph paths | 235.8 ms | 0.46 ms | 2,000 leaf paths in a 4,095-address balanced group |
| 9 catch-up bookkeeping | 653.26 ms | 0.51 ms | 1,000 addresses sharing a 1,000-tx history |
| 10 one age/scrypt helper | — | — | behaviour-preserving; both work factors stay pinned |

Item 9's extension loop also read `address_statuses` on every pass (0.25 ms per 1,000 rows,
about 5 ms at 20,000 watched addresses); it is now read once per catch-up and kept current in
memory. The fake-node round trips are unchanged: parents and transactions were already fetched
once per round. Item 10 has no number to show: it removes a copied encryptor, it does not speed
anything up. Nothing was rejected for lack of a gain.

**Config save revision (2026-12-25).** The settings a save is based on are named by a revision
counter in the session, in memory only (never the vault or the database): raised whenever
`restart_engine` puts a different config in force (a failed save puts the same config back and
keeps the revision), returned by `GET /api/config`, and sent back by each section's save. The
pairs of settings and revision are captured together on the page, so a confirm opened on old
settings sends its old revision even after a reload. `save_config` refuses a save whose revision
is missing or not the session's current revision with the same 409 and nothing changed — before
validation (whatever the payload holds) and again under the lock that already re-checks the
session DB and captured config; a new session starts at 0 and a page from an earlier session
still gets 401 from the page key. Setup shares the payload and sends no revision. On that 409
the page reloads the current settings, closes the passphrase confirm so its stale values cannot
be resent, and tells the user that this save changed nothing, the current settings are shown and
typing may have been lost; it does not resend the save. This keeps a tab with old settings from
removing a wallet added or undoing settings changed elsewhere, and applies to every section, not
only Wallets.

**Honest LND invoice hashes (2026-12-30).** LND stores a spontaneous AMP receipt with no preimage
and no payment request; `decodePayReq` then returns a dummy request with no hash
([`processAMP`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/invoices/invoiceregistry.go#L1142-L1184),
[`decodePayReq`/`dummyPayReq`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/lnrpc/invoicesrpc/utils.go#L55-L91),
v0.18.5 [`decodePayReq`](https://github.com/lightningnetwork/lnd/blob/v0.18.5-beta/lnrpc/invoicesrpc/utils.go#L19-L41)).
From v0.22 a hold invoice whose stored request no longer decodes and whose preimage is unknown
gets the same empty hash with `is_amp: false`. `CreateRPCInvoice` leaves `RHash` nil when the
decoded request has no hash
([`utils.go`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/lnrpc/invoicesrpc/utils.go#L95-L106)),
the REST JSON encoder emits empty fields
([`RESTJsonMarshalOpts`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/lnrpc/rpc_utils.go#L42-L47))
and `ListInvoices` filters no invoice out
([`ListInvoices`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/rpcserver.go#L6120-L6179)).
An empty `r_hash` is therefore kept as an empty hash, not decided by `is_amp`; every other wrong
length and bad base64 is still refused. Rows are keyed by `(node_pubkey, idx)` and a payment's
hash is always 64 hex, so an empty hash never matches a payment (no false payment to yourself)
and two receipts stay two rows. Later payments to a reusable AMP invoice are not counted: the
stored row keeps the amount received when the app first read the invoice as settled (two
payments before that read, or a rescan from scratch, store the sum), and the guide states the
limit.

**Retried LND payments (2026-12-30).** LND removes a failed payment when it is retried. The KV
store deletes the old index entry and stores the retry under a new sequence number (v0.22.0
[`kv_store.go`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/payments/db/kv_store.go#L232-L258),
v0.18.5 [`payment_control.go`](https://github.com/lightningnetwork/lnd/blob/v0.18.5-beta/channeldb/payment_control.go#L195-L221));
the native SQL store deletes the failed payment and inserts the retry (v0.22.0
[`sql_store.go`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/payments/db/sql_store.go#L1231-L1264)),
and on SQLite its `id INTEGER PRIMARY KEY` without `AUTOINCREMENT` reuses the deleted highest index
([`000010_payments.up.sql`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/sqldb/sqlc/migrations/000010_payments.up.sql#L23-L25));
PostgreSQL rewrites it to `BIGSERIAL` ([PostgreSQL rewrite]) and does not. Two answers follow:
- While the newest stored payment is failed, the newer page starts one index earlier, so a retry
  that reused its index is read in the same page and replaces the row. It is the same request
  with at most one extra entry; the trigger holds only while the newest stored payment is failed,
  so at most one extra entry per poll round then (1,440 entries a day at the 60-second poll if it
  held every round), against a page of up to 500 entries.
- An in-flight payment a checked reread page proves gone becomes failed only when the same hash
  is stored under a higher index: LND allows a retry only after a failure and removes the old
  index, so this is a fact. Without a newer try of the same hash nothing is inferred: a payment
  missing from the page stays in flight. The update shares the reread's DB step. Core Lightning's
  grouped payments and invoice paths are unchanged.

**Renumbered or rebuilt Lightning nodes (2026-12-30).** A Lightning node can number its payments
or invoices differently while keeping its public key. LND's native-SQL migration gives payments
sequential indexes from 1 in the same order (and invoices when canceled ones were deleted or
some could not be migrated; [`sql_migration.go`](https://github.com/lightningnetwork/lnd/blob/v0.20.8-beta/invoices/sql_migration.go#L261),
[`sql_store.go`](https://github.com/lightningnetwork/lnd/blob/v0.22.0-beta/payments/db/sql_store.go#L636));
`db.skip-native-sql-migration` starts an empty database; SQLite `deletepayments --all` restarts
ids at 1; deleting all payments on SQLite LND therefore restarts its numbering and is reported
like a rebuild once new payments arrive. A node rebuilt from its seed (LND's recovery keeps the
node key and rebuilds channels and on-chain funds; Core Lightning uses `hsm_secret` and
`emergency.recover`) starts its lists from 1 in a fresh database. Every sync step reads by
index, so it misses new entries (for years after a 1,000-block LND KV gap), stores some twice,
marks an open invoice canceled (LND) or `deleted_unknown` (Core Lightning), and on a rebuilt node
can delete or cancel the only copy.

The app compares the node's numbering with the stored one at each list's first round with rows,
after an outage, and once every `NUMBERING_ROUNDS` (60) rounds — an hour at the ordinary 60-second
refresh. On LND it anchors at the highest stored settled invoice or succeeded payment, preferring
one with a non-empty hash (`lightning/store.rs::highest_done`), or the stored top when there is
none, and asks from anchor + 1 reversed for the newest entry at or below it (LND accepts a
reversed offset past its last index); Core Lightning keeps its forward-only offset 0 (oldest)
path. That one entry settles the check only when it matches where it was stored (an empty hash
stored at the anchor matches an empty hash listed there), or nothing listed is at or below the
stored top; otherwise the app asks for up to `PAGE_MIN` (25) entries and that larger page
decides. The proof lives in `lightning/store.rs::same_numbering` (and `same_cln_payments`
for Core Lightning's grouped payment parts) and returns `Same`, `Changed`, `Unplaced` or
`Unclear`: a finished stored entry's hash at another index, or nothing listed where it was stored
and something contradicting a finished stored row, is `Changed`; on a backwards backend a
different hash at the anchor or below it contradicts, and for LND invoices a non-empty page that
doesn't list the settled anchor proves the change (LND deletes only canceled invoices). An
`Unplaced` page neither matches nor contradicts but places a listed entry outside a stored row
(on a backwards backend, or where a different stored row is) while a `succeeded` / `settled` row
is stored. An empty invoice hash is listed but never a match, except that an empty hash where an
empty hash is stored at the finished anchor matches; elsewhere a stored empty hash matches only
itself and neither stops nor holds the list. An empty list proves nothing. While finished rows
are stored, an empty invoice list or an `Unplaced` larger page holds the list for the round:
steps ②–④ do not run (so `cancel_absent` / `deleted_absent` never run and open invoices stay
open). Step ① runs for unanchored invoices and for payments so an honest node whose finished
rows are gone can leave the hold, but it waits too for an LND invoice list anchored at a
settled row, since an entry stored during the hold must not become the next check's top. When
an anchored LND invoice list's page at or below the anchor is empty, the check asks for one
entry forwards from the anchor: an entry above the missing settled invoice proves the change
(LND deletes only canceled invoices) and none keeps the hold. An empty payment list is never
held: absence cancels nothing, steps ②–④ run, and the check runs again at the next round so an
entry at or below the anchor is compared (one above the stored top is stored by step ①). A new
entry or matching page normally lets the check decide. Deleted old entries (except all payments
on SQLite LND, above), holes, the KV numbering going on, a reused SQLite top beside matching
entries (or one reused invoice), and Core Lightning deletions/autoclean are accepted. Limits:
Core Lightning's grouped-payment check is skipped once the row cap evicted an entry or a
skipped unamountable entry set `ln_cln_payments_inexact`, because the stored copy doesn't hold
every entry at or below the cursor; its invoice check cannot prove a change against entries the
row cap evicted (the oldest indexes are not stored to contradict). A node that restarts between
two refreshes without the app seeing an outage is compared only at the next hourly check, so an
open invoice can still be marked canceled (LND) or `deleted_unknown` (Core Lightning) before
then. Rare LND states go unnoted without proof: two stay held with no message and new entries
missing — an LND payment list whose stored copy is incomplete (beyond the row cap, or the first
copy was interrupted), when the node was rebuilt or renumbered and its newest 25 entries are
all new at numbers below the stored ones; and an LND invoice list where the anchor's number
holds an entry without a hash and no other listed entry decides (LND 0.22 also returns an empty
hash for an old hold invoice whose stored request it can no longer decode, so it isn't proof
and isn't reported). Two more go unnoticed: an LND payment list whose rebuilt entries all sit
between the anchor and the stored top (the page at or below the anchor is empty, step ① starts
above them, and failed rows between are not reread), so those payments aren't shown; and an
LND invoice list whose only settled rows are receipts without a hash where a different receipt
without a hash at the anchor matches, so nothing is reported and a stored open invoice at a
reused number can be replaced.

On proof that list stops before any newer/older/reread step (so `cancel_absent` and
`deleted_absent` never run for it in that round), reports an `unavailable` reason saying what a
rescan deletes (the stored payments, invoices and channel transactions; entries the node doesn't
list would then be gone), and deletes nothing. It makes no further requests until an outage or a
fresh task; the user chooses **Rescan from scratch** (D59: only proof stops a list, and honest
gaps and deletions are never errors). Cost: one or two small requests per stored list per start
and per hour, about 48 requests a day in steady state; anchoring at the finished row often saves
the 25-entry fallback page after a canceled or failed top, and that page runs only when the one
entry doesn't settle it. While a list is held (an empty invoice list or `Unplaced` with finished
rows stored), its check runs every round: an empty invoice list adds one small request a round,
and an anchored empty list whose anchor is missing adds a second one-entry forward request; an
`Unplaced` list (payments or invoices) adds the one-entry and 25-entry pages (a forward-only
capped list is `Unclear`, not held). An empty payment list keeps its check every round (one
small request a round) while steps ②–④ run normally.
Rejected: purging and refetching automatically (a rebuilt node
would lose the only copy silently), and keeping the old rows beside a new numbering (a separate
schema-change decision; the proof stays in one place for it).
