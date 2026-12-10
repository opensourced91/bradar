# D9 — SOLID *and* YAGNI guide the design, as co-equals (Rust-idiomatic)
Status: Accepted · Date: 2026-07-05 · Revised by D24 · Supersedes —

## Context

Design decisions can drift toward too much abstraction or too little. The project needs a rule that holds both pressures at once.

## Decision

Design decisions are guided by SOLID **held in tension with YAGNI** (equal weight): SOLID pushes toward abstraction, YAGNI pulls back. Applied via Rust idioms (traits, composition, enums, ownership — not inheritance):

- **SRP**: one reason to change per module/type/fn (it drove the derivation/provider/config split, and extracting a pure `parse_balance` from the networked `get_balance`).
- **OCP**: add backends without modifying existing code (the original example was the `BalanceProvider` trait).
- **LSP**: every implementation honors its trait's contract and is freely substitutable.
- **ISP**: prefer small focused traits over one fat trait.
- **DIP**: logic depends on abstractions, not the concrete `FulcrumClient` (the original wiring used `&mut dyn BalanceProvider` / generics); `main` is the composition root.

**YAGNI (co-equal):** build for the present, concrete requirement; introduce an abstraction only when there is a real second case or a named reason to change — never "just in case." Park speculative ideas outside the code. When an abstraction is proposed, it must answer "what is the second case?" (multiple backends were the stated need for `BalanceProvider`; a config knob for the sole hash algorithm would not qualify).

## Alternatives considered

No alternatives were recorded.

## Consequences

The rule keeps abstractions tied to a real second case. D24 removed the `BalanceProvider` trait — one implementation, no consumer — so the original provider examples (OCP, LSP, DIP) no longer describe the code; the SOLID-and-YAGNI rule stands.
