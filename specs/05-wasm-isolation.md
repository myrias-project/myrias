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
- **Manifest permissions in Phase 0 (enforced in both directions)**:
  - `directories`: empty `directories = []` grants **no** filesystem preopen
    at all (not even `data/`). Including `"data"` preopens
    `<data_dir>/plugins/<id>/data/` as `.`; any other safe relative entry
    preopens only that subdirectory under `<data_dir>/plugins/<id>/data/`.
    Nothing outside the plugin's data directory is ever reachable.
  - `network_domains`, `secrets`, `tools`: **not supported / not granted**
    by the Phase 0 WASM host. A WASM plugin manifest declaring any
    non-empty value in those fields is explicitly refused at activation
    (`unsupported_wasm_permission`).
  - Ambient clock and random are available via WASI p2. **Network is off
    by default** and cannot be granted in Phase 0.
- Limits:
  - Artefact binary size cap (default `16 MiB`, checked before reading or
    compiling the WASM binary).
  - Compilation timeout (default `30 s`).
  - Memory cap (default `64 MiB`), fuel or epoch deadline per call
    (default equivalent of `5 s`), response size cap as in spec 04.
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
- Guest tries to write inside `data/` when `directories = []`: denied.
- Guest tries to connect to an active local TCP listener with no grant:
  denied with 0 accepted connections (and a test-only control check with
  network enabled proves the listener test would fail if network were open).
- Manifest declaring `network_domains`, `secrets`, or `tools` on a WASM
  plugin: refused at activation with `unsupported_wasm_permission`.
- Oversized WASM artefact (`> max_wasm_bytes`): refused before compilation.
- Infinite loop: fuel/epoch stops it within the deadline.
- Component with wrong WIT version: activation refused with reason.

## Acceptance criteria
1. `echo-provider` WASM answers `capabilities` and `complete` via the API.
2. Sandbox escape attempts (filesystem, live local TCP listener) are denied
   in tests; the network test is non-vacuous (verified against a control).
3. `directories` is enforced in both directions; unsupported WASM manifest
   permissions are refused at activation.
4. Artefact size and compilation-time limits and per-call resource limits
   are enforced; core stays responsive.
5. Same family works via subprocess (`echo-provider-py`), proving the
   protocol is language-agnostic.

## Tests to write
- `echo_provider_wasm_capabilities_and_complete`
- `wasm_guest_cannot_read_outside_data_dir`
- `wasm_guest_has_no_network_by_default`
- `wasm_data_dir_granted_only_when_declared_in_manifest`
- `wasm_unsupported_manifest_permissions_refused`
- `wasm_oversized_artefact_refused`
- `wasm_infinite_loop_stopped_by_fuel`
- `wasm_wrong_wit_version_refused`

## Out of scope
WASI HTTP/sockets grants, component composition, plugin-to-plugin calls,
JIT tuning, non-Rust WASM toolchains beyond documenting the WIT.
