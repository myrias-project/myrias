# specs/AGENTS.md

Local rules; the root `AGENTS.md` governs.

- One spec per domain, numbered `NN-name.md`. `00-overview.md` maps specs to
  requirement IDs (`EX-*`) and phases.
- Required sections: Purpose · Requirements covered · Behaviour · Edge
  cases and errors · Acceptance criteria · Tests to write · Out of scope.
- Acceptance criteria are testable statements, each mapped to at least one
  named test in "Tests to write".
- Changing behaviour = changing the spec first (SDD). Mark open questions
  `OPEN:` and assumptions `ASSUMPTION:` inline; never bury them.
