# Spec 00 — Overview, phases, requirement map

## Purpose
Single entry point mapping Phase 0 specs to project requirements (`EX-*`
from the project specification, 106 numbered requirements) and phases.

## Phase 0 exit criteria
1. A fake task traverses API → job queue → temporary-agent delegation →
   journalised result, and its state survives a core restart.
2. EX-PLUG-10 passes in CI: fake provider + fake harness plugins install,
   activate, deactivate, uninstall without touching the core.

## Spec map
| Spec | Domain | Main EX-* | Step |
|---|---|---|---|
| 01 | Core: agents, scoped memory, audit, secrets | EX-AGENT-1/3, EX-MEM-2/5, EX-ARCH-2/4, EX-SEC-1/5 | 0.2 |
| 02 | Job queue and delegation | EX-ARCH-3, EX-AGENT-2/4/5/6 | 0.3 |
| 03 | Plugin API: manifest and lifecycle | EX-PLUG-1..4/6/7/10, EX-FOUR-1/2 | 0.4 |
| 04 | Subprocess plugin isolation | EX-PLUG-5, EX-FOUR-4 | 0.4 |
| 05 | WASM plugin isolation | EX-PLUG-5, EX-ARCH-5 | 0.5 |
| 06 | HTTP API and static page | EX-CTX-2/3, EX-AGENT-7 (minimal) | 0.6 |
| 07 | Deployment and footprint | EX-DEP-1, EX-ARCH-1/4 | 0.1, 0.7 |

## Global rules (all specs)
- Confidentiality levels: C0 public, C1 personal non-sensitive, C2 personal
  sensitive, C3 secret. Phase 0 stores/carries the level; routing policy is
  Phase 1. C3 never goes to a model.
- Every state transition named in a spec is written to the audit log.
- Errors are explicit and journalised with the step reached; nothing fails
  silently or leaves an empty result without explanation.
- Timestamps: UTC, RFC 3339, stored as text. IDs: UUIDv4 text unless stated.
- JSON fields are `snake_case`. Unknown JSON fields are ignored on input,
  never echoed back as trusted data.
- **EX-LIC-2 amendment (ADR 0011, 2026-12-31):** systematic `Generated-by`
  declarations are no longer required on commits or PRs (owner decision).
  Mandatory pre-merge review by a human or second agent (`EX-ARCH-6`) and
  full submitter accountability remain required.
