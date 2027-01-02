# Security policy

Myrias handles personal data (memory, conversations) and secrets (provider
keys). Security issues are taken seriously even in Phase 0.

## Reporting

Please report vulnerabilities privately via GitHub Security Advisories:
https://github.com/myrias-project/myrias/security/advisories/new

Do not open a public issue for an exploitable flaw. Include reproduction steps
and the affected version or commit. We will acknowledge receipt of your report
within 48 hours.

## Scope and principles

- Third-party plugins, skills and MCP servers are third-party code: manifest
  + declared permissions + isolation (WASM sandbox or bounded subprocess),
  never in-process in the core.
- Secrets are encrypted at rest (age), injected one by one, never logged,
  never sent to a model (confidentiality level C3).
- Confidentiality levels C0–C3 govern routing; no silent fallback that
  lowers confidentiality.
- Messaging connectors are structurally read-only.
- Dependencies are pinned (`Cargo.lock`) and updated via Dependabot;
  sandbox-related dependencies (Wasmtime) get priority review.
