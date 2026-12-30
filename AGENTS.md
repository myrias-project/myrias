# AGENTS.md — Myrias

Instructions for every coding agent (and human) working in this repository.
Read this file first, then the spec for your task. If this file and a spec
disagree, stop and flag the conflict instead of guessing.

## What Myrias is

Myrias is a self-hosted personal AI agent platform: many agents, each with
its own durable memory, living spaces, scheduled watchers, and a light core
extended by plugins. It runs on a home NAS (reference: UGREEN NASync
DXP4800 Plus under TrueNAS, 64 GB RAM) and must stay light: **core idle RAM
budget < 256 MiB**, container image < 200 MiB. Mascot: Briareos, the
hundred-armed giant. Licence: Apache-2.0.

Current phase: **Phase 0** — prove the vertical slice, no user-facing
feature. Exit criteria (both automated, replayable in CI):
1. A fake task traverses the whole system and survives a restart.
2. EX-PLUG-10: a fake model-provider plugin and a fake harness plugin
   install, activate, deactivate and uninstall **without touching the core**
   and without a full restart.

## Stack (decided 2026-12-29, do not reopen without a demonstrated blocker)

- Backend: **Rust** (stable), Tokio, Axum 0.8. Small crates, see layout.
- Database: **SQLite via rusqlite** (bundled), hand-written versioned SQL
  migrations. No sqlx in Phase 0.
- Plugins: Wasmtime component model + WIT for WASM plugins; JSON-RPC 2.0
  over stdio for subprocess plugins (Python/TypeScript/native).
- Plugin manifest: `plugin.toml`, validated against a schema.
- Secrets: encrypted with **age**; master key from env var or 0600 file.
- UI Phase 0: one static page, no build step. TypeScript PWA is Phase 1.
- Deployment: multi-stage Dockerfile, Docker Compose, GitHub Actions CI.
- `Cargo.lock` is committed, always. Pin dependency versions; never follow
  `latest` blindly (Wasmtime ships a major per month and had frequent
  security advisories in late 2026).

## Repository layout

```
crates/myrias-core/         domain: agents, scoped memory, jobs, audit, secrets, policy
crates/myrias-api/          Axum HTTP routes, local auth
crates/myrias-plugin-host/  manifest, lifecycle, WASM + subprocess hosts
crates/myrias-plugin-sdk/   shared types, JSON-RPC protocol, manifest types
crates/myrias/              binary: wires everything, minimal CLI
specs/                      SDD specifications (source of truth for behaviour)
docs/architecture/          ADRs (architecture decision records)
docs/backlog.md             ordered atomic tasks for agents
plugins/                    reference fake plugins (echo-*)
migrations/                 versioned SQL
ui/                         static page (Phase 0)
crates/myrias/tests/         cross-crate integration tests (incl. EX-PLUG-10)
```

Nested `AGENTS.md` files in `crates/`, `plugins/` and `specs/` add local
rules; they never override this file.

## SDD — Spec-Driven Development (mandatory)

1. **No implementation without an up-to-date spec.** Every behaviour change
   starts in `specs/`: update or create the spec first, in the same commit
   series, before the code that implements it.
2. Each spec states: requirement IDs covered (`EX-*` from the project
   specification), precise expected behaviour, edge cases and errors,
   testable acceptance criteria, the tests to write (names + intent), and
   explicit out-of-scope.
3. If behaviour is not specified and cannot be derived from a spec, do not
   invent it silently: write the smallest spec addition, mark assumptions,
   and flag them in your report.
4. Specs describe behaviour, not implementation, except where the stack
   decision above fixes a technology.
5. A spec change that contradicts an ADR requires a new ADR superseding it.

## TDD — Test-Driven Development (mandatory, strict)

1. **Red first**: write a failing test that expresses the spec's acceptance
   criterion. Run it and confirm it fails for the expected reason.
2. **Green**: write the minimum production code to pass.
3. **Refactor**: clean up with tests green.
4. **No production code without a test that failed first.** Bug fixes start
   with a regression test reproducing the bug.
5. Tests are deterministic, offline, and fast. No network, no real provider,
   no real credentials in tests. Use temp dirs and in-memory/temp SQLite.
6. Name tests after the behaviour: `agent_cannot_read_another_agents_memory`.

## Commands

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p myrias -- --help
```

All four must pass before any commit is considered done. CI runs the same.

## Choosing the next task

1. Open `docs/backlog.md`. Take the first unblocked task whose dependencies
   are done. Do not skip ahead to a later phase.
2. Read the spec(s) the task references, completely.
3. One task = one coherent commit series. Do not bundle unrelated changes.
4. Update the backlog status in the same commit that completes the task.

## Definition of done

- Spec updated first (SDD) and acceptance criteria covered by tests (TDD).
- `fmt`, `clippy -D warnings`, full test suite green locally and in CI.
- No new warning, no `todo!()`/`unimplemented!()` on a reachable path.
- Audit logging for every state transition the spec requires.
- Backlog updated; report written in the format below.
- Reviewed by a human or a second agent before merge (EX-ARCH-6).

## Worktrees and branching

- **Work in a dedicated `git worktree` and branch** for each task or stream of
  work so multiple agents or humans can work in parallel without interfering
  with each other or with the main checkout.
- Before finishing, **verify the branch merges cleanly** into the target branch
  (e.g. `main`): rebase or merge latest upstream changes, resolve conflicts
  explicitly, and re-run all required checks on the resulting state.
- Remove temporary worktrees cleanly once their branch is merged.

## Commit conventions

- **Commit regularly** at each meaningful, working milestone (spec update,
  failing test/red if useful, green implementation, refactor, backlog update)
  so any step can be inspected or rolled back easily.
- **Keep git history readable**: one coherent logical change per commit,
  clear Conventional Commit subjects (`feat(core): ...`,
  `fix(plugin-host): ...`, `docs(specs): ...`, `test(core): ...`,
  `chore(ci): ...`), and short bodies explaining *why* when not obvious.
- Avoid giant omnibus commits or bundling unrelated changes. Spec commit
  before or with the code it specifies.
- All contributions must be reviewed by a human or a second agent before
  merge (EX-ARCH-6).

## Hard prohibitions

- **No personal data, no secrets, no credentials in the repository**, ever —
  including in tests, fixtures, docs and commit messages. Test secrets are
  obviously fake (`test-only-not-a-secret`).
- **No third-party plugin ever runs in-process in the core.** WASM sandbox
  or bounded subprocess/container only (EX-PLUG-5).
- **No silent fallback**: a provider/routing fallback that lowers
  confidentiality requires explicit user confirmation (EX-ROUT-5). Phase 0
  only carries the C0–C3 field; do not build routing early.
- **No messaging write path**: no code that sends/reacts/marks-read on
  Messenger/WhatsApp/Telegram, not even behind a flag (EX-CON-1).
- **No token extraction** from subscription CLIs; official unmodified CLI
  in headless mode only, via its plugin.
- **Licences**: core and SDK Apache-2.0. New dependencies must be
  Apache-2.0/MIT/BSD-compatible; flag anything else. Plugins keep their
  own licence, declared in the manifest.
- **Phase discipline**: nothing from a later phase (real providers, LiteLLM,
  real harnesses, spaces, connectors, skills, MCP client, embeddings,
  registry, OCI artefacts, public SDK) without an explicit decision
  recorded in an ADR. New ideas go to the backlog, not into Phase 0.
- Never weaken a sandbox, permission check or audit log to make a test pass.

## Report format (end of every task)

```
Task: <backlog id + title>
Spec: <files changed, EX-* covered>
Tests: <new tests, red→green evidence, full suite result>
Commits: <SHAs + messages>
CI: <green/red/not checked, link if available>
Left / blocked: <honest list, with evidence>
Next task: <exact backlog id>
```
