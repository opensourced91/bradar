# D63 — Decisions as architecture decision records
Status: Accepted · Date: 2026-11-28 · Supersedes —

## Context

The decision log used to be one long `decisions.md` with an index. It held product and technical
choices next to material that is not a property of B-Radar. The repository is intended to be
public, where the decisions are useful to any developer but that other material is not. One file
per decision also makes it possible to link a decision without an anchor and to read one entry
without opening the whole log.

## Decision

- **One file per decision**, `docs/adr/NNNN-slug.md` (for example `0044-hardening.md`), with
  the heading `# D44 — <title>`. The numbers do not change, so existing `D#` references in code,
  docs and commits stay valid.
- **One template**, MADR-lite: a `Status:` line (`Accepted`, `Revised by Dn`, `Superseded by Dn`,
  with the date first decided and any superseded ADR), then `## Context`, `## Decision`,
  `## Alternatives considered`, `## Consequences`, and dated `## Amendments` when a later change
  amended the entry.
- **`docs/adr/README.md` is the index**: it states that `D44` is `0044-…`, lists every ADR with its
  status and a link, and states these rules.
- **A body is fixed once accepted.** A later change is a dated `## Amendments` entry. A replacement
  is a new ADR with `Supersedes Dn`, and the old ADR's status becomes `Superseded by Dm`.
- **Every ADR is public.** Decisions about how the repository is worked on use general terms a
  contributor can apply: documentation conventions, one home per explanation, lints, tests. What
  is not a property of B-Radar itself is left out. An ADR with nothing general left
  keeps its file with status `Superseded` and one neutral paragraph.
- **This move was a one-time exception to append-only**, so the existing entries could be split and
  neutralised. From here on the rules above apply.

## Alternatives considered

- **Keep one `decisions.md` with anchors.** Rejected: the file mixes public decisions with other
  material, and every reader pays for the whole log.
- **Renumber the decisions.** Rejected: about 1,300 `D#` references in code and docs would have to
  change, with no benefit to a reader.
- **Keep the log append-only through the move.** Rejected by the one-time rewrite: wording that was
  not about B-Radar had to be removed before the repository could be public.

## Consequences

A decision can be read, linked and changed on its own. The cost is a directory of small files and
an index that must be kept in step with them; the index and the fixed-body rule keep that
manageable. Material that is not about B-Radar no longer blocks publishing the decision history,
and a technical fact stays in the ADR that decided it. The one-time rewrite means the old text is
not byte-identical to the new ADRs, but every technical fact is kept; the old log remains in the
repository's earlier history.

*(Decided 2026-11-28; built 2026-12-02.)*

## Amendments

**2026-12-05 — before the first public release.** The public repository starts with a fresh
history at 0.1.0, so the old log and the history before it are not part of it. A second and last
neutralising pass removed every mention of material outside the public repository: D4, D9, D15,
D16, D19, D36, D38, D47, D52 and D59 state facts instead of pointing at notes or plans that are not
published, D7 names the public docs, D54 and D57 measure in bytes, and D17, D19, D27, D30, D31,
D32, D34, D37, D38, D39, D40, D41, D42, D43, D45, D46, D47, D48, D50, D52, D53 and D62 tell their
history without the old plan's stage and batch names; D44 and D58 drop the review numbering from
their titles (eight file names changed with it: D40, D44, D45, D46, D47, D48, D58 and D59; the
numbers stay). D61 is withdrawn as `Superseded`.
New decisions follow the rules above.
