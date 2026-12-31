# Spec 06 — HTTP API and minimal static page

## Purpose
Prove the API surface and let the user watch real server state from a
phone. Step 0.6. `GET /health` exists from step 0.1.

## Requirements covered
EX-CTX-2 (mobile-first, compact), EX-CTX-3 (running-action animation
reflecting real server state), EX-AGENT-7 (minimal agent visibility),
EX-SEC-2 (fail-closed local authentication).

## Behaviour
- Axum server, bind address configurable (`MYRIAS_BIND`, default
  `127.0.0.1:8787`). JSON API under `/api/v1`, `snake_case`.
- `GET /health` → `200 {"status":"ok","version":"..."}`; no auth, no data.
- Auth (`EX-SEC-2`, **fail-closed**):
  - No token configured and none generatable ⇒ the binary refuses to start
    (non-zero exit, no port bound); the API is never served unauthenticated.
  - If `MYRIAS_API_TOKEN` is set, it must be non-empty (after trimming
    whitespace); an empty/whitespace-only value refuses startup.
  - If `MYRIAS_API_TOKEN` is unset, a local bearer token is generated at
    first startup, stored SHA-256 hashed in SQLite (`api_tokens`), and
    written once to `<data_dir>/api.token` with mode `0600` (never printed
    to stdout/stderr/logs; only the file path is logged). If generation or
    file creation fails, startup aborts before binding any port.
  - Every `/api/v1` route requires a valid `Authorization: Bearer <token>`
    header; comparison is performed in constant time. Missing, empty, or
    wrong token — or an instance with no configured token — returns `401`
    with no detail leaked. (Full multi-user auth is Phase 1.)
  - **Manual rotation (Phase 0)**: stop the binary, delete rows from
    `api_tokens` and remove `<data_dir>/api.token` (or change
    `MYRIAS_API_TOKEN`), then restart so a new token is generated/loaded.
- Routes (Phase 0): `GET /api/v1/agents`, `GET /api/v1/agents/{id}/memory`
  (scoped, paginated), `POST /api/v1/jobs` (echo/delegate),
  `GET /api/v1/jobs/{id}`, `GET /api/v1/plugins`,
  `POST /api/v1/plugins/install` (body `{"path": "<local dir>"}`, Phase 0
  local path only — no upload),
  `POST /api/v1/plugins/{id}/activate`,
  `POST /api/v1/plugins/{id}/disable`,
  `POST /api/v1/plugins/{id}/call` (body `{"method": "...", "params": {...}}`),
  `POST /api/v1/plugins/{id}/uninstall` (body `{"keep_data": bool}`, required),
  `GET /api/v1/audit` (paginated, read-only).
- `GET /api/v1/plugins` includes `permissions`, `artefact_hash`, and
  `last_error` in addition to `id`, `name`, `version`, `family`,
  `execution`, and `state`.
- Errors: `{ "error": { "code": "...", "message": "..." } }` with correct
  HTTP status; internal errors never leak stack traces or secrets.
- Static page at `/`: single HTML file, no build, mobile-first, lists
  agents/jobs/plugins, allows installing a plugin from a local directory,
  activating/disabling, invoking a test call, and uninstalling with
  explicit `keep_data` or `erase_data`, launches the fake task, and shows a
  running animation driven by polling real job state — it disappears when
  the job finishes and never stays stuck if the job died (EX-CTX-3). The
  bearer token is stored only in `sessionStorage` (or in memory), never in
  `localStorage`.

## Edge cases and errors
- Oversized body → `413`; malformed JSON → `400` (`bad_json`); invalid
  query parameters → `400` (`invalid_query`); unsupported HTTP method →
  `405` (`method_not_allowed`), all as coded JSON.
- Internal errors (`500`) log details server-side and return only the
  generic message `"internal server error"` — never `e.to_string()`, stack
  traces, or secrets.
- Unknown route → `404` JSON, not HTML.
- Job creation for a disabled agent → `409` with reason.
- Unwritable data directory / read-only database when generating the
  local API token → startup exits non-zero, no listening socket opened.

## Acceptance criteria
1. `/health` answers from the binary and from the Docker image (CI smoke).
2. Every `/api/v1` route rejects missing/wrong token and fails closed (`401`)
   even if no token exists in state or database.
3. Startup fails closed (non-zero exit, no port opened) if no token is
   configured and none can be generated.
4. Generated token is written to `<data_dir>/api.token` (mode `0600`),
   never printed to logs, and required on `/api/v1`.
5. Static page never stores the API token in `localStorage`.
6. Fake task launched from the page is followable to completion on mobile
   viewport; animation reflects server state.

## Tests to write
- `health_endpoint_returns_ok`
- `api_requires_bearer_token`
- `api_fails_closed_without_any_token_configured`
- `startup_fails_closed_when_token_cannot_be_generated`
- `generated_token_written_0600_not_logged_and_required_on_api`
- `ui_does_not_use_local_storage`
- `create_and_follow_echo_job_via_api`
- `memory_route_is_scoped_to_agent`
- `errors_are_json_with_codes`

## Out of scope
TypeScript PWA, websockets/SSE (polling is enough in Phase 0), spaces UI,
user accounts, TLS termination (reverse proxy's job).
