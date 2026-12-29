# crates/AGENTS.md

Local rules; the root `AGENTS.md` governs.

- Keep crates small and single-purpose; a new dependency between crates
  needs a reason stated in the commit body.
- `myrias-core` has **no HTTP, no Axum, no plugin-host dependency**: domain
  logic and persistence only, fully testable without a server.
- `myrias-plugin-sdk` contains only shared types/protocol; no I/O.
- `myrias-api` translates HTTP ↔ core calls; no business rules in handlers.
- `myrias-plugin-host` never imports `myrias-api`.
- Errors: typed error enums per crate (`thiserror`), no `unwrap()`/`expect()`
  on reachable paths in production code (tests may unwrap).
- Public items get doc comments stating the spec section they implement.
