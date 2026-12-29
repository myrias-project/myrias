# ADR 0006 — Static page in Phase 0, TypeScript PWA in Phase 1

Status: accepted (2026-12-29)

## Context
Phase 0 proves the API and vertical slice, not the UI. A build pipeline now would slow every iteration.

## Decision
One static HTML page served by the core in Phase 0; the TypeScript PWA arrives in Phase 1 against the proven API.

## Consequences
Phase 0 UI is deliberately minimal; no feature may depend on it beyond job/agent/plugin visibility.
