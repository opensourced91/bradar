# D36 — Documentation redesign: an overview-first architecture with Mermaid diagrams, tables for routes, limits and threats, and an index of decisions
Status: Accepted · Date: 2026-11-03 · Revised by D63 · Supersedes —

## Context

The technical docs had grown with every decision into a wall of text: `architecture.md` was
~1 260 lines of long paragraphs, the routes and limits were scattered through prose, and the
decision log had no way to tell which entries still hold. Checking the docs against the code also
found stale statements (schema v7 instead of v8, rows still described as `<details>`, pending
coins "without View tx", page logic placed in `index.html`).

## Decision

- **Check against the code first, then restructure.** Every claim in `architecture.md`, the
  decision log's cross-references, the notes beside it and the rustdoc comments
  was checked against the code; wrong ones were fixed, nothing else was dropped.
- **Overview first.** `architecture.md` opens with one page: what the system is, a component
  diagram with the trust boundaries, where to start reading the code, and a table of contents.
- **Diagrams as Mermaid in the Markdown.** GitHub renders ```` ```mermaid ```` blocks; they are
  text, so they diff, review and stay next to the prose they explain, with no image tooling and no
  binary files. Six of them: components and trust boundaries, setup/unlock and the key hierarchy,
  catch-up → notifications → store → SSE, the live engine's state machine (derived from `live.rs`),
  the v8 schema as an ER diagram, and the labels import/export.
- **Tables for what readers look up**: every endpoint (method, path, guards, body limit, statuses),
  every limit (constant, value, where, why), threats and mitigations. Long rationale links to the
  decision instead of being repeated; detail that only some readers need sits in collapsible
  `<details>` blocks — moved, not deleted.
- **The decision records stay history.** A body is not rewritten once accepted; the index gives
  each one's status, and a change is a dated `## Amendments` entry (D63).
- **Why.** A reader should find the overview, a route, a limit or a threat in one place, and every
  claim should match the code; text diagrams and tables do that without a separate toolchain.

## Alternatives considered

- **Exported PNG/SVG images for the diagrams.** Rejected: they go stale silently and need a tool to
  edit.
- **ASCII art only.** Rejected for the architecture: it stays in the rustdoc, where a terminal
  reads it, but it is hard to follow at this size.

## Consequences

The docs open with the system and its trust boundaries, and routes, limits and threats are tables
a reader can scan instead of prose to search. Mermaid diagrams diff and review like text and need
no image tooling or binary files. Long rationale lives in the decision entry, with the architecture
linking to it, and detail only some readers need is folded into `<details>` rather than deleted.
The cost is a document that must be kept in step with the code, and Mermaid rendering depends on
the reader's Markdown viewer; the overview, the index and the tables make that maintenance
visible. The decision records remain history: their index says which entries still hold, and a
changed entry carries its dated amendments.
