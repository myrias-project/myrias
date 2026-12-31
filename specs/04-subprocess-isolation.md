# Spec 04 — Subprocess plugin isolation (JSON-RPC over stdio)

## Purpose
Bounded subprocess host for Python/TypeScript/native plugins. Step 0.4,
with the `echo-harness` Python reference plugin.

## Requirements covered
EX-PLUG-5 (isolation), EX-FOUR-4 (bounded harness environment).

## Behaviour
- Protocol: JSON-RPC 2.0, one JSON object per line on stdin/stdout; stderr
  is continuously drained on a background thread into a bounded ring buffer
  (64 KiB) so a noisy plugin can never deadlock on a full pipe, and is never
  parsed as protocol. Requests carry ids; notifications allowed; malformed
  line → protocol error, plugin marked faulty, core unaffected.
- Methods: `capabilities`, `run` (harness) / `complete` (provider),
  `shutdown`. Unknown method → JSON-RPC error `-32601`.
- Environment: cleaned (only `PATH`, locale, plugin data dir var), working
  directory = plugin's granted dir, secrets injected **one by one** only
  if named in the manifest, never in bulk, never via argv.
- Limits: hard timeout per call (default 60 s, charter may lower), CPU and
  memory limits (`setrlimit` on Unix: `RLIMIT_CPU` default 60 s,
  `RLIMIT_AS` default 512 MiB clamped to current hard `rlim_max`; container
  cgroups in deployment), stdout line size cap (default 1 MiB per response,
  enforced **before** unbounded allocation while reading — excess kills the
  process and fails with `protocol error`).
- **What remains unconfined in Phase 0 (explicitly documented):**
  - **Filesystem**: subprocess plugins run as the host user without chroot,
    Landlock, or mount namespace isolation in Phase 0.
  - **Network egress**: subprocess plugins share the host/container network
    namespace with no kernel-level egress filter in Phase 0. Enforcement
    relies on not injecting credentials/proxy and on container network
    policy in deployment.
- Concurrency with lifecycle: the host does **not** hold the global
  registry lock while executing a plugin call. Disabling a plugin during an
  in-flight call succeeds immediately, kills any running subprocess, and
  causes the in-flight call to fail cleanly with `plugin_disabled`
  (spec 03).
- Lifecycle: spawn on activation (or first call), graceful `shutdown`,
  then SIGTERM, then SIGKILL after grace period. Crash → state recorded,
  restart only on next explicit activation/call per policy, never a tight
  restart loop (max 3 restarts/minute, then faulty).
- The plugin has no direct database or core-memory access; callbacks go
  through declared `tools` only.

## Edge cases and errors
- Plugin never answers: timeout kills it, call fails `plugin_timeout`.
- Plugin floods stdout/stderr: caps apply, core memory stays bounded.
- Plugin exits mid-call: call fails `plugin_exited` with exit code + stderr
  tail in the log.
- Secret requested but not in manifest: refused, audit-logged.

## Acceptance criteria
1. `echo-harness` installs, answers `capabilities`, runs a task, shuts down.
2. Timeout, crash, flood and malformed-output cases fail cleanly with typed
   reasons and the core keeps serving.
3. Undeclared secret access is refused; declared secret arrives via env,
   not argv, and never appears in logs.

## Tests to write
- `echo_harness_capabilities_and_run`
- `subprocess_timeout_kills_plugin`
- `subprocess_stderr_flood_does_not_deadlock`
- `subprocess_stdout_flood_bounded_before_allocation`
- `subprocess_rlimit_enforced`
- `disable_plugin_during_inflight_call_fails_call_cleanly`
- `undeclared_secret_refused_declared_secret_via_env`

## Out of scope
Container-per-plugin orchestration, network egress firewalling, streaming
responses (Phase 1 providers), Windows support.
