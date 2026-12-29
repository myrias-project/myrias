# Spec 06 — HTTP API and minimal static page

## Purpose
Prove the API surface and let the user watch real server state from a
phone. Step 0.6. `GET /health` exists from step 0.1.

## Requirements covered
EX-CTX-2 (mobile-first, compact), EX-CTX-3 (running-action animation
reflecting real server state), EX-AGENT-7 (minimal agent visibility).

## Behaviour
- Axum server, bind address configurable (`MYRIAS_BIND`, default
  `127.0.0.1:8787`). JSON API under `/api/v1`, `snake_case`.
- `GET /health` → `200 {"status":"ok","version":"..."}`; no auth, no data.
- Auth: local bearer token generated at first startup, stored hashed,
  shown once to the operator, required on every `/api/v1` route. Wrong or
  missing token → `401`, no detail leaked. (Full auth is Phase 1.)
- Routes (Phase 0): `GET /api/v1/agents`, `GET /api/v1/agents/{id}/memory`
  (scoped, paginated), `POST /api/v1/jobs` (echo/delegate),
  `GET /api/v1/jobs/{id}`, `GET /api/v1/plugins`,
  `POST /api/v1/plugins/{id}/activate|disable`, `GET /api/v1/audit`
  (paginated, read-only).
- Errors: `{ "error": { "code": "...", "message": "..." } }` with correct
  HTTP status; internal errors never leak stack traces or secrets.
- Static page at `/`: single HTML file, no build, mobile-first, lists
  agents/jobs/plugins, launches the fake task, and shows a running
  animation driven by polling real job state — it disappears when the job
  finishes and never stays stuck if the job died (EX-CTX-3).

## Edge cases and errors
- Oversized body → `413`; malformed JSON → `400` with code.
- Unknown route → `404` JSON, not HTML.
- Job creation for a disabled agent → `409` with reason.

## Acceptance criteria
1. `/health` answers from the binary and from the Docker image (CI smoke).
2. Every `/api/v1` route rejects missing/wrong token.
3. Fake task launched from the page is followable to completion on mobile
   viewport; animation reflects server state.

## Tests to write
- `health_endpoint_returns_ok`
- `api_requires_bearer_token`
- `create_and_follow_echo_job_via_api`
- `memory_route_is_scoped_to_agent`
- `errors_are_json_with_codes`

## Out of scope
TypeScript PWA, websockets/SSE (polling is enough in Phase 0), spaces UI,
user accounts, TLS termination (reverse proxy's job).
