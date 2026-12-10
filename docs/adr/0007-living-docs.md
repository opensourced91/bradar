# D7 — Maintain living docs + version control
Status: Accepted · Date: 2026-07-05 · Revised by D63 · Supersedes —

## Context

The project's reasoning and references are useful only if they stay current with the code, and changes need a history.

## Decision

Keep the documentation (the decision records and their index, the architecture, the code map and the user guide) updated as work proceeds, in the same change as the code it describes. Use git for version control, committing once there is something worth committing.

## Alternatives considered

No alternatives were recorded.

## Consequences

Documentation is part of each change rather than a later cleanup, which costs some ongoing effort. Git provides the history of those changes.
