# plugins/AGENTS.md

Local rules; the root `AGENTS.md` governs.

- Reference plugins here are **fake/test plugins** for Phase 0. They prove
  the plugin API; they must never grow real provider/harness behaviour.
- Every plugin has a complete `plugin.toml` manifest (see
  `specs/03-plugin-api.md`) and a README stating it is a test plugin.
- A plugin only uses capabilities its manifest declares. If a test needs a
  forbidden capability, write a dedicated "hostile" fixture plugin instead
  of widening a reference plugin's manifest.
- Python plugins: standard library only, JSON-RPC 2.0 over stdio, one JSON
  object per line, logs to stderr only.
