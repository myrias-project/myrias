# ADR 0010 — Only OpenCode and Antigravity harnesses are maintained

Status: accepted (2026-12-29)

## Context
The maintainer can only test harnesses he actually uses (OpenCode, Antigravity CLI with his Gemini subscription).

## Decision
Those two are the reference harness plugins. Claude Code, Codex and others are possible community plugins via the documented interface and SDK — never shipped or promised by the project. Official unmodified CLIs in headless mode only; token extraction is forbidden.

## Consequences
The plugin SDK and conformance tests carry the ecosystem; the core never hard-codes a harness.
