# Backlog — ordered atomic tasks for agents

Rules: take the first unblocked task; read its spec fully; SDD then TDD
(see `AGENTS.md`); update the status here in the completing commit.
Status: `todo` · `doing` · `done` · `blocked: <reason>`.

## Step 0.1 — Skeleton and CI
- [x] **T0.1.1** Cargo workspace: crates `myrias-core`, `myrias-api`,
  `myrias-plugin-host`, `myrias-plugin-sdk`, binary `myrias`; all compile.
  Spec: 00, 07. Done when: `cargo test --workspace` green.
- [x] **T0.1.2** `GET /health` in `myrias-api`, served by the binary.
  Spec: 06. Test first: `health_endpoint_returns_ok`.
- [x] **T0.1.3** Dockerfile (multi-stage, non-root) + `compose.yaml` +
  CI docker smoke test. Spec: 07.
- [x] **T0.1.4** CI: fmt, clippy `-D warnings`, tests, cargo cache;
  Dependabot. `.github/workflows/ci.yml` pushed on `main` (includes
  `wasm32-wasip2` target); Dependabot configured. Done when: CI green on `main`.

## Step 0.2 — Core: database, agents, memory, audit, secrets
- [x] **T0.2.1** SQLite open + versioned migrations + `schema_version`.
  Spec: 01. Tests: `migrations_are_idempotent`.
- [x] **T0.2.2** Main agent created exactly once on first startup.
  Spec: 01. Tests: `first_startup_creates_exactly_one_main_agent`,
  `restart_does_not_create_a_second_main_agent`.
- [x] **T0.2.3** Scoped memory CRUD + FTS5 search + provenance + shared
  scope promotion. Spec: 01. Tests: isolation, FTS scope, inferred,
  promotion (names in spec 01).
- [x] **T0.2.4** Append-only audit log with trigger + transition logging.
  Spec: 01. Test: `audit_log_is_append_only`.
- [x] **T0.2.5** age-encrypted secrets, redacted Debug, wrong-key failure.
  Spec: 01. Tests: secret round-trip / plaintext absent / wrong key.
- [x] **T0.2.6** Agent create/duplicate/disable/delete with memory fate.
  Spec: 01. Test: `delete_agent_without_memory_fate_is_refused`.

## Step 0.3 — Job queue and delegation
- [x] **T0.3.1** Persistent jobs table + enqueue/state/result API (core).
  Spec: 02.
- [x] **T0.3.2** Tokio executor, `echo` kind, failure step+reason, deadline.
  Spec: 02. Test: `failed_job_records_step_and_reason`.
- [x] **T0.3.3** Restart recovery by job kind. Spec: 02.
  Test: `running_job_recovers_on_restart_by_kind`.
- [x] **T0.3.4** Temporary-agent delegation: charter, bounds (depth,
  concurrency, loop detection, strict call-budget debit/inheritance,
  mid-run deadline), ephemeral memory, explicit `archive` (to journal) /
  `promote_to_creator` / `erase` (unknown refused), promotion to permanent
  agent, cascade cancel, typed messages with charter-driven confidentiality
  enforcement (C7). Real monetary cost metering (`used_cost_cents`) deferred
  to Phase 1 model providers. Spec: 02.
  Tests: names in spec 02, incl. exit-criterion-1 integration test
  `fake_task_traverses_queue_and_survives_restart`.

## Step 0.4 — Subprocess plugin host
- [x] **T0.4.1** Manifest types + validation (all refusal cases). Spec: 03.
- [x] **T0.4.2** Lifecycle install/activate/disable/uninstall + registry +
  audit. Spec: 03.
- [x] **T0.4.3** JSON-RPC stdio host: env cleaning, secret injection,
  timeout, continuous stderr drain (64 KiB ring buffer), pre-allocation
  bounded stdout cap, Unix `setrlimit` CPU/memory caps, concurrent disable,
  crash handling (C6). Filesystem and network egress remain unconfined in
  Phase 0 subprocess host (documented in spec 04). Spec: 04.
- [x] **T0.4.4** `plugins/echo-harness` Python reference plugin + tests.
  Spec: 03, 04.

## Step 0.5 — WASM plugin host
- [x] **T0.5.1** WIT v0 for `model-provider` in `wit/model-provider.wit`
  (`myrias:plugin@0.1.0`). Spec: 05.
- [x] **T0.5.2** Wasmtime component host (`wasmtime =52.0.1`,
  `wasmtime-wasi =52.0.1`): manifest `directories` enforced in both
  directions, unsupported WASM permissions (`network_domains`/`secrets`/
  `tools`) explicitly refused at activation, binary size & compile-time
  caps, memory/fuel limits, typed trap errors (C5). Spec: 05.
- [x] **T0.5.3** `plugins/echo-provider` Rust component + hostile sandbox
  fixtures and tests (filesystem, live local TCP listener with control
  check, `data/` permission gate, oversized artefact, infinite loop,
  wrong WIT, C5). Spec: 05.
- [x] **T0.5.4** `plugins/echo-provider-py` subprocess provider proving
  language agnosticism. Spec: 05.
- [x] **T0.5.5** EX-PLUG-10 end-to-end integration test in CI
  (`crates/myrias/tests/ex_plug_10.rs`, C2): auth active, HTTP install
  into `<data>/plugins/<id>/`, WASM provider + subprocess harness calls,
  SQLite persistence and reload across restart, uninstall keep/erase data.
  Spec: 03, 06.
  Test: `ex_plug_10_fake_provider_and_harness_lifecycle`.

## Step 0.6 — HTTP API and static page
- [x] **T0.6.1** Fail-closed bearer-token auth (C1, `EX-SEC-2`):
  `MYRIAS_API_TOKEN` or generated local token written 0600 to
  `<data>/api.token` and stored hashed (never logged), constant-time
  compare, JSON error shape, JSON 404 fallback. Spec: 06.
- [x] **T0.6.2** Agents/memory/jobs/plugins (install/activate/disable/call/
  uninstall backed by SQLite registry, C2)/audit routes. Spec: 03, 06.
- [x] **T0.6.3** Static page: agents/jobs/plugins with local install,
  activate/disable, test call, and uninstall (keep/erase data) buttons,
  `sessionStorage` token field, launch fake task, real-state running
  animation, mobile-first. Spec: 06.

## Step 0.7 — Acceptance and NAS measurement
- [ ] **T0.7.1** Deploy on reference NAS (TrueNAS custom app), measure
  RAM/image/start/CI-build, record numbers in repo. Spec: 07.
- [ ] **T0.7.2** Phase 0 exit review: both criteria green in CI, report.

## Step 0.8 — Reserve package names (maintainer only)
- [ ] **T0.8.1** Publish real minimal `myrias` on crates.io, npm, PyPI.
  Not before Phase 0 exit; never empty squat packages.
