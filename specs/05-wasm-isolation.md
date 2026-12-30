# Spec 05 — WASM plugin isolation (Wasmtime components + WIT)

## Purpose
Sandboxed WebAssembly host: the reason Rust was chosen. Step 0.5, the
riskiest step. Reference plugin: `echo-provider` (Rust → component), plus
`echo-provider-py` proving the same family over subprocess.

## Requirements covered
EX-PLUG-5 (WASM sandbox, capabilities one by one, no ambient authority),
EX-ARCH-5 (Wasmtime + component model).

## Behaviour
- WIT interfaces in `wit/` (`package myrias:plugin@0.1.0`) define
  `model-provider` v0 (`capabilities`, `complete`) and the host imports a
  plugin may use. The WIT is the contract; generated bindings are not
  hand-edited.
- Wasmtime version pinned exactly in `Cargo.lock`; upgrades are deliberate
  commits that re-run the sandbox tests. Never `latest`.
- Capabilities granted per manifest only: plugin data directory (preopened,
  nothing else), clock, random. **Network off by default**; filesystem
  outside the data dir does not exist for the guest.
- Limits: memory cap (default 64 MiB), fuel or epoch deadline per call
  (default equivalent of 5 s), response size cap as in spec 04.
- Guest trap / out-of-fuel / OOM → call fails with typed reason, instance
  discarded, core unaffected, audit-logged.
- Host imports validate every argument (sizes, UTF-8, confidentiality
  level); guest output is data, never trusted instructions (EX-SEC-4).

## Fallback (decided in the Phase 0 plan)
If the component model blocks for more than two working sessions, fall back
to a core WASM module with a minimal hand-written host ABI, record the
decision in an ADR, and keep the same manifest/permissions/limits. This
does **not** reopen the Rust choice.

## Edge cases and errors
- Guest tries to open a path outside its data dir: denied, test proves it.
- Guest tries network access with no grant: denied, test proves it.
- Infinite loop: fuel/epoch stops it within the deadline.
- Component with wrong WIT version: activation refused with reason.

## Acceptance criteria
1. `echo-provider` WASM answers `capabilities` and `complete` via the API.
2. Sandbox escape attempts (filesystem, network) are denied in tests.
3. Resource exhaustion is contained; core stays responsive.
4. Same family works via subprocess (`echo-provider-py`), proving the
   protocol is language-agnostic.

## Tests to write
- `echo_provider_wasm_capabilities_and_complete`
- `wasm_guest_cannot_read_outside_data_dir`
- `wasm_guest_has_no_network_by_default`
- `wasm_infinite_loop_stopped_by_fuel`
- `wasm_wrong_wit_version_refused`

## Out of scope
WASI HTTP/sockets grants, component composition, plugin-to-plugin calls,
JIT tuning, non-Rust WASM toolchains beyond documenting the WIT.
