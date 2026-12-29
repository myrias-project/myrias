# ADR 0005 — SQLite via rusqlite in Phase 0

Status: accepted (2026-12-29)

## Context
Single-file database, backup by copy. sqlx's compile-time-checked queries add friction for coding agents in Phase 0.

## Decision
rusqlite (bundled SQLite) with hand-written versioned SQL migrations. Re-evaluate sqlx in Phase 1.

## Consequences
Query correctness rests on tests, not the compiler — another reason TDD is strict here.
