# ADR 0009 — Confidentiality levels and no silent fallback

Status: accepted (2026-12-29)

## Context
Personal data must not leak to cloud providers by accident; users must always know where a request went.

## Decision
Levels C0–C3. Conversation tracking is C2-strict (local only) by default, with a global opt-in allowing cloud for C2 (for cloud-only users), off by default, warned and journalised; per-task overrides win; C3 never leaves. No silent fallback; confidentiality-lowering fallback needs confirmation. LiteLLM may proxy model APIs but policy stays in the core and its internal fallbacks are disabled or same-level only.

## Consequences
Routing is Phase 1; Phase 0 only carries the level field so nothing is retrofitted.
