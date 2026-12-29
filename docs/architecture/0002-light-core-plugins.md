# ADR 0002 — Light core, everything else is a plugin

Status: accepted (2026-12-29)

## Context
AI evolves too fast to foresee every feature. Harnesses, providers, connectors, spaces, skills/MCP and interface channels must be addable without bloating the application when unused.

## Decision
Core contains only orchestration, routing/policy, memory, job queue, approvals/audit, plugin manager and base UI. Everything optional is an activatable/deactivatable plugin with manifest, declared permissions and isolation. No third-party plugin runs in-process.

## Consequences
Modularity must be proven continuously (EX-PLUG-10), not declared. Plugin API stability becomes a core responsibility.
