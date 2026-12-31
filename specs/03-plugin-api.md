# Spec 03 — Plugin API v0: manifest and lifecycle

## Purpose
Typed, versioned extension points; mandatory manifest; full lifecycle.
Two families in Phase 0: `model-provider` and `harness`. Steps 0.4–0.5,
exit criterion 2 (EX-PLUG-10).

## Requirements covered
EX-PLUG-1 (light core, enable/disable), EX-PLUG-2 (typed versioned
extension points), EX-PLUG-3 (mandatory manifest), EX-PLUG-4 (lifecycle),
EX-PLUG-6 (core rules prime), EX-PLUG-7 (API versioning), EX-PLUG-10
(modularity acceptance test), EX-FOUR-1 (two distinct interfaces),
EX-FOUR-2 (capability sheet, declared side).

## Behaviour

### Extension points (v0)
- `model-provider`: `capabilities() -> CapabilitySheet`,
  `complete(messages, options) -> {content, usage}`.
- `harness`: `capabilities() -> CapabilitySheet`,
  `run(task, workdir, permissions, timeout) -> {status, summary, log}`.
- A harness is a complete delegated agent, never simulated as a model API,
  and vice versa (EX-FOUR-1).
- Unknown family or incompatible plugin-API version → installation refused
  with a clear reason naming both the requested and implemented versions.
  Plugin API version is `major.minor` (semver-style):
  - **Pre-1.0 (`0.x`)**: strict `major.minor` equality (`plugin == core`),
    because minor bumps may break compatibility in `0.x`.
  - **Stable (`>= 1.0`)**: same major and `plugin.minor <= core.minor`
    (a core implementing `1.2` accepts plugins targeting `1.0`, `1.1`, or
    `1.2`, and refuses plugins requiring newer `1.3` or another major).
  - Examples:

    | Core API | Plugin API | Result | Reason |
    |---|---|---|---|
    | `0.1` | `0.1` | accepted | exact `0.x` match |
    | `0.1` | `0.0` | refused | different `0.x` minor |
    | `0.1` | `0.2` | refused | different `0.x` minor (breaking in `0.x`) |
    | `0.1` | `0.99` | refused | different `0.x` minor (breaking in `0.x`) |
    | `0.1` | `1.0` | refused | different major |
    | `1.2` | `1.0` | accepted | same major, plugin minor ≤ core minor |
    | `1.2` | `1.2` | accepted | same major, equal minor |
    | `1.2` | `1.3` | refused | plugin requires newer minor |
    | `1.2` | `0.9` | refused | different major |
    | `1.2` | `2.0` | refused | different major |

  Deprecation policy per EX-PLUG-7.

### Manifest `plugin.toml` (all fields mandatory unless marked optional)
```toml
id = "echo-provider"          # [a-z0-9-], unique
name = "Echo Provider"
version = "0.1.0"             # semver
author = "..."
licence = "Apache-2.0"
family = "model-provider"     # or "harness"
plugin_api = "0.1"            # API version implemented
execution = "wasm"            # or "subprocess"
entrypoint = "echo_provider.wasm"  # artefact, relative to plugin dir

[permissions]
network_domains = []          # empty = no network
directories = []              # relative dirs granted, beyond own data dir
secrets = []                  # named secrets it may receive, one by one
tools = []                    # tool names it may call back into
```
- Incomplete manifest, unknown permission key, unknown family, path
  traversal in `entrypoint`/`directories`, or artefact hash mismatch →
  refused, reason shown, nothing installed.
- Artefact hash (SHA-256) recorded at install, verified before activation.
- A plugin requesting a capability that violates core rules (messaging
  write, confidentiality lowering, self-widening permissions) is refused
  at install, not merely unused (EX-PLUG-6).

### Lifecycle
- Storage layout (real runtime path, never inside the supplied source dir):
  - Installed artefacts live under `<data_dir>/plugins/<id>/` (copied from
    the local source directory at install time; symlinks escaping the
    source directory are refused; any `data/` directory inside the source
    is never copied).
  - Plugin runtime data lives strictly under `<data_dir>/plugins/<id>/data/`.
- Persistence: the plugin registry is persisted in SQLite (`plugins` table:
  `id`, `version`, `family`, `manifest_json`, `permissions_json`, `state`,
  `artefact_hash`, `install_dir`, `last_error`, `created_at`, `updated_at`).
- Reload on startup: when the binary starts, persisted plugins are reloaded
  from SQLite. Plugins whose persisted state was `active` verify their
  artefact hash and reactivate; if reactivation fails (e.g. hash mismatch
  or missing artefact), startup continues, `last_error` is recorded, state
  returns to `installed`, and the failure is audit-logged.
- States: `installed → active ⇄ disabled → uninstalled`.
- Install: from a local directory (Phase 0: local path only, no upload;
  archive/OCI later phases). Copies the artefact under
  `<data_dir>/plugins/<id>/`; creates `<data_dir>/plugins/<id>/data/`;
  records manifest, granted permissions, SHA-256 hash, and `installed`
  state in SQLite. No auto-install, ever.
- Activate: verifies hash + API compatibility, starts host (spec 04/05),
  registers in extension registry, persists `active` state.
- Disable: stops processes/instances, removes from registry, keeps data
  and config, persists `disabled` state, no core restart.
- Uninstall: explicit choice `keep_data` or `erase_data`; removes artefact
  and SQLite registry entry. `erase_data` removes `<data_dir>/plugins/<id>/`
  entirely; `keep_data` removes manifest/artefact/non-data files while
  preserving `<data_dir>/plugins/<id>/data/`.
- Every transition (`plugin.installed`, `plugin.activated`,
  `plugin.activate_failed`, `plugin.disabled`, `plugin.uninstalled`,
  `plugin.called`) is audit-logged; a failed transition leaves the
  previous state and records the reason (`last_error`).
- A plugin that is not installed is not loaded, not listed as an available
  feature, and costs no memory (EX-PLUG-1).

## Edge cases and errors
- Installing an id that already exists: refused (update flow is a later
  phase; never silent overwrite).
- Activating a plugin whose artefact changed on disk: hash mismatch →
  refused, stays `installed`, audit-logged.
- Plugin crashes on activation: state returns to `installed`, reason kept,
  core unaffected.
- Disabling a plugin with a job in flight: job fails with
  `plugin_disabled`, plugin still disables.

## Acceptance criteria
1. EX-PLUG-10: fake provider + fake harness install/activate/disable/
   uninstall with zero core code change and no core restart, in CI.
2. Every invalid-manifest case above is refused with a specific reason.
3. Disabled plugin is absent from the extension registry and its processes
   are gone; its data survives disable and `keep_data` uninstall.

## Tests to write
- `ex_plug_10_fake_provider_and_harness_lifecycle`
- `manifest_missing_field_refused`
- `manifest_unknown_permission_refused`
- `manifest_path_traversal_refused`
- `incompatible_plugin_api_refused`
- `hash_mismatch_blocks_activation`
- `disable_removes_from_registry_keeps_data`
- `core_rule_violating_permission_refused_at_install`

## Out of scope
Registry, updates with permission diff, OCI artefacts, other families
(image, decision, audio, connector, space, channel), public SDK (Phase 4).
