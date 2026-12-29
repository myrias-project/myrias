# Spec 07 — Deployment and footprint

## Purpose
Reproducible container, Compose deployment (TrueNAS custom app and plain
Docker), measured footprint. Steps 0.1 and 0.7.

## Requirements covered
EX-DEP-1 (Compose, Actions-built images, digest pinning, one-command
update with rollback), EX-ARCH-1 (NAS orchestrates, no heavy inference),
EX-ARCH-4 (single-file database).

## Behaviour
- Multi-stage Dockerfile: build stage (pinned Rust), runtime stage minimal
  (distroless/scratch-class), non-root user, read-only root filesystem
  compatible, data volume for DB/plugins/secrets key.
- `compose.yaml`: one `myrias` service, named volume, healthcheck hitting
  `/health`, resource limits commented with the Phase 0 budgets
  (core idle RAM < 256 MiB, image < 200 MiB), env for bind address and
  master-key file path. No secret value in the Compose file.
- CI builds the image on every push; release images are referenced by
  digest. Update = pull new digest + restart; rollback = previous digest;
  database migrations must tolerate one-version rollback or say so in the
  release notes.
- The same Compose file works on TrueNAS (custom app) and plain Docker;
  nothing TrueNAS-specific is hard-coded.
- Step 0.7 measures and records in the repo: idle/loaded RAM, image size,
  cold start time, CI build time, on the reference NAS.

## Edge cases and errors
- Missing master key / unwritable data volume: container exits non-zero
  with a clear log line; healthcheck stays red (never fake-healthy).
- Port already in use: clear startup error.

## Acceptance criteria
1. CI builds the image and the `/health` smoke test passes.
2. `docker compose up` on a clean host reaches healthy with an empty volume
   and creates exactly one main agent.
3. Footprint numbers recorded at step 0.7 against the budgets above.

## Tests to write
- CI docker smoke test (spec 06 `health_endpoint_returns_ok` equivalent).
- `compose_file_has_no_secret_values` (grep-level CI check or test).

## Out of scope
LiteLLM/harness/MCP sidecar containers (Phase 1), backup/restore drills
(Phase 4), multi-arch images beyond the NAS architecture.
