# ADR 0007 — Footprint budget: core idle RAM < 256 MiB

Status: accepted (2026-12-29)

## Context
Reference NAS has 64 GB RAM, but the core must stay light for smaller hosts and leave room for sidecars (LiteLLM, MCP, harnesses).

## Decision
Budgets: core idle RAM < 256 MiB, container image < 200 MiB, measured on the reference NAS at step 0.7 and recorded in the repo. A plugin that is not installed costs no memory.

## Consequences
Heavy features belong in plugins/sidecars with their own limits, never in the core baseline.
