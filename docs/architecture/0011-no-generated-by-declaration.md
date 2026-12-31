# ADR 0011 — Removal of mandatory `Generated-by` declaration

Status: accepted (2026-12-31, owner decision)

## Context
The initial project specification (`EX-LIC-2`) required AI-generated
contributions to carry a systematic `Generated-by: <agent/model>`
declaration in commit bodies and PR descriptions. In commit `dec99a9`, that
requirement was removed from `AGENTS.md`, `CONTRIBUTING.md`, and the pull
request template, while keeping mandatory pre-merge review (`EX-ARCH-6`). On
2026-12-31, the repository owner explicitly confirmed this removal and its
rationale: simplifying the collaborative workflow and preserving the privacy
of the tooling used by contributors.

Additionally, earlier agent commits used the owner's personal email address
from the global git configuration; future agent commits should use the
owner's GitHub noreply address without rewriting existing history.

## Decision
1. **No mandatory `Generated-by` declaration.** Contributors (human or
   agent-assisted) are no longer required to add `Generated-by` trailers to
   commit messages or PR descriptions. This decision amends `EX-LIC-2`.
2. **Pre-merge review and accountability remain mandatory.** Every
   contribution must still be reviewed by a human or a second agent before
   merge (`EX-ARCH-6`), and the submitter remains responsible for the
   change as if written by hand.
3. **Agent git identity.** Local git configuration for this repository uses
   the owner's GitHub noreply email (`6590154+4lexjm@users.noreply.github.com`)
   for future commits. Existing git history is not rewritten.

## Consequences
- `EX-LIC-2` in the specifications is amended to reflect that systematic
  `Generated-by` tagging is not required.
- `AGENTS.md`, `CONTRIBUTING.md`, and `.github/pull_request_template.md`
  (already updated in `dec99a9`) match this ADR.
- Future agent commits do not expose a personal email address.
