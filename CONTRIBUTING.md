# Contributing to Myrias

Myrias is built spec-first and test-first. Before writing code, read
[`AGENTS.md`](AGENTS.md) — it applies to humans and coding agents alike —
and the relevant file in [`specs/`](specs/).

## Workflow

1. Pick the first unblocked task in [`docs/backlog.md`](docs/backlog.md),
   or open an issue describing the change and the spec section it touches.
2. Update the spec first (SDD), then write a failing test (TDD red), then
   the minimum code to pass, then refactor.
3. Run `cargo fmt --all -- --check`,
   `cargo clippy --workspace --all-targets -- -D warnings` and
   `cargo test --workspace`. All green, no new warnings.
4. Small coherent commits, Conventional Commits format.

## AI-generated contributions

Contributions generated or substantially assisted by AI agents are welcome
and **must be declared** (`Generated-by: <agent/model>` in the commit body
or PR description) and **reviewed by a human or a second agent before
merge** (EX-ARCH-6, EX-LIC-2). The submitter is responsible for the change
exactly as if they had written it by hand.

## Hard rules

- No personal data or secrets in the repository, ever.
- No third-party plugin runs in-process in the core.
- No silent confidentiality-lowering fallback.
- New dependencies: Apache-2.0/MIT/BSD-compatible licences only.
- Respect phase discipline: later-phase features need an ADR first.

By contributing you agree your contribution is licensed under Apache-2.0.
