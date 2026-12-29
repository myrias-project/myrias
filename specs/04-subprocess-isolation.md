# Spec 04 — Subprocess plugin isolation (JSON-RPC over stdio)

## Purpose
Bounded subprocess host for Python/TypeScript/native plugins. Step 0.4,
with the `echo-harness` Python reference plugin.

## Requirements covered
EX-PLUG-5 (isolation), EX-FOUR-4 (bounded harness environment).

## Behaviour
- Protocol: JSON-RPC 2.0, one JSON object per line on stdin/stdout; stderr
  is captured to the plugin log, never parsed as protocol. Requests carry
  ids; notifications allowed; malformed line → protocol error, plugin
  marked faulty, core unaffected.
- Methods: `capabilities`, `run` (harness) / `complete` (provider),
  `shutdown`. Unknown method → JSON-RPC error `-32601`.
- Environment: cleaned (only `PATH`, locale, plugin data dir var), working
  directory = plugin's granted dir, secrets injected **one by one** only
  if named in the manifest, never in bulk, never via argv.
- Limits: hard timeout per call (default 60 s, charter may lower), CPU and
  memory limits (`setrlimit` locally, container cgroups in deployment),
  output size cap (default 1 MiB per response; excess truncated + flagged).
- Network: no grant in Phase 0 subprocess host beyond manifest domains;
  ASSUMPTION: enforcement is by not providing credentials/proxy in Phase 0
  and by container network policy in deployment; document honestly, do not
  claim kernel-level egress filtering that does not exist.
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
- `subprocess_crash_is_reported_not_fatal`
- `subprocess_output_flood_is_capped`
- `undeclared_secret_refused_declared_secret_via_env`

## Out of scope
Container-per-plugin orchestration, network egress firewalling, streaming
responses (Phase 1 providers), Windows support.
