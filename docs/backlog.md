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
- [ ] **T0.1.4** (blocked: `.github/workflows/ci.yml` is written locally but the GitHub App used to push lacks the `workflows` permission — maintainer or an agent with a normal git clone must add it; Dependabot config is pushed) CI: fmt, clippy `-D warnings`, tests, cargo cache;
  Dependabot. Done when: CI green on `main`.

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
- [~] **T0.3.4** (partial: delegation, ephemeral memory, cascade cancel, depth bound and exit-criterion-1 test done; budget/deadline enforcement and promotion-to-permanent remain) Temporary-agent delegation: charter, bounds, ephemeral
  memory, promotion, cascade cancel, typed messages. Spec: 02.
  Tests: names in spec 02, incl. exit-criterion-1 integration test
  `fake_task_traverses_queue_and_survives_restart`.

## Step 0.4 — Subprocess plugin host
- [x] **T0.4.1** Manifest types + validation (all refusal cases). Spec: 03.
- [x] **T0.4.2** Lifecycle install/activate/disable/uninstall + registry +
  audit. Spec: 03.
- [x] **T0.4.3** JSON-RPC stdio host: env cleaning, secret injection,
  timeout, output caps, crash handling. Spec: 04.
- [x] **T0.4.4** `plugins/echo-harness` Python reference plugin + tests.
  Spec: 03, 04.

## Step 0.5 — WASM plugin host
- [ ] **T0.5.1** WIT v0 for `model-provider` in `wit/`. Spec: 05.
- [ ] **T0.5.2** Wasmtime component host: capabilities per manifest,
  memory/fuel limits, typed trap errors. Spec: 05.
- [ ] **T0.5.3** `plugins/echo-provider` Rust component + sandbox tests
  (filesystem, network, infinite loop). Spec: 05.
- [ ] **T0.5.4** `plugins/echo-provider-py` subprocess provider proving
  language agnosticism. Spec: 05.
- [ ] **T0.5.5** EX-PLUG-10 integration test in CI. Spec: 03.
  Test: `ex_plug_10_fake_provider_and_harness_lifecycle`.

## Step 0.6 — HTTP API and static page
- [~] **T0.6.1** (partial: bearer token via MYRIAS_API_TOKEN env + JSON errors done; generated-and-shown-once token remains) Bearer-token auth, JSON error shape. Spec: 06.
- [~] **T0.6.2** (partial: agents/memory/jobs/audit routes done; plugins routes remain) Agents/memory/jobs/plugins/audit routes. Spec: 06.
- [x] **T0.6.3** Static page: agents/jobs/plugins, launch fake task,
  real-state running animation, mobile-first. Spec: 06.

## Step 0.7 — Acceptance and NAS measurement
- [ ] **T0.7.1** Deploy on reference NAS (TrueNAS custom app), measure
  RAM/image/start/CI-build, record numbers in repo. Spec: 07.
- [ ] **T0.7.2** Phase 0 exit review: both criteria green in CI, report.

## Step 0.8 — Reserve package names (maintainer only)
- [ ] **T0.8.1** Publish real minimal `myrias` on crates.io, npm, PyPI.
  Not before Phase 0 exit; never empty squat packages.
