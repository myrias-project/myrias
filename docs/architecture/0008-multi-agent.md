# ADR 0008 — Permanent and temporary agents, scoped memory

Status: accepted (2026-12-29)

## Context
Unlike single-agent assistants, Myrias must run several agents, each with its own memory, communicating when needed.

## Decision
Permanent agents: durable identity/memory/settings; exactly one by default (the main agent), none specialised preinstalled, user creates the rest. Temporary agents: bounded charter, ephemeral memory, structured result, explicit promotion only. No agent reads another's memory directly; typed messages via the core, confidentiality-propagated, bounded delegation.

## Consequences
Agent identity and scoped memory are in the Phase 0 foundation, not retrofitted.
