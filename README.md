<p align="center">
  <img src="assets/myrias-logo.svg" alt="Myrias logo — a central core with eight curved arms reaching to agents around it" width="180">
</p>

<h1 align="center">Myrias</h1>

<p align="center">
  <strong>Many agents. One home. Yours.</strong>
</p>

<p align="center">
  A self-hosted personal AI agent platform — durable memory, living spaces,<br>
  scheduled watchers, and a hundred hands working while you sleep.
</p>

<p align="center">
  <a href="https://scorecard.dev/viewer/?uri=github.com/myrias-project/myrias"><img src="https://api.scorecard.dev/projects/github.com/myrias-project/myrias/badge" alt="OpenSSF Scorecard"></a>
</p>

---

> **Status: Phase 0 vertical slice (audit fixes C1–C8 applied).** The Rust
> core (agents, scoped SQLite/FTS5 memory, `age` secrets, append-only audit
> log, job queue with guarded cancellation and delegation bounds), hardened
> subprocess and Wasmtime WASM plugin hosts with SQLite-persisted plugin
> registry, fail-closed HTTP API, minimal static UI, and automated Phase 0
> exit criteria (`EX-PLUG-10` end-to-end with auth, real install, and
> restart) are implemented and tested. Exit criteria tested in CI does
> **not** yet mean a user-ready product: NAS acceptance measurement
> (Step 0.7) and the Phase 1 usable MVP come next.

## What is Myrias?

*Myrias* is Greek for **ten thousand — the multitude**. Our mascot is
**Briareos**, the hundred-armed giant of Greek mythology: many hands, each
busy with a different task, none of them ever quite asleep.

Myrias is a personal AI agent you run on your own hardware — a NAS, a home
server, a small PC. It keeps a durable, curated memory of your life and work,
maintains living spaces that track what matters to you (conversations, news,
events, technology), runs scheduled checks, and surfaces only what deserves
your attention. You stay in control: it reads, it prepares, it proposes —
you decide.

## Principles

- **Your hardware, your data.** Self-hosted first. Cloud providers are an
  option you configure, never a requirement — and sensitive data stays local
  unless you explicitly allow otherwise.
- **Many agents, each with its own memory.** One main agent by default;
  create permanent specialists as you need them, and let them delegate bounded
  subtasks to temporary agents. Memories are isolated; agents communicate
  through typed, audited messages.
- **A light core, everything else is a plugin.** Model providers, CLI
  harnesses, connectors, spaces, skills and MCP servers are plugins with
  declared permissions, running sandboxed — never inside the core.
- **Bring your own models.** Local inference, provider API keys, or CLI
  harnesses using your existing subscriptions. Routing is configurable by
  task, cost and confidentiality level, with no silent fallbacks.
- **Impact over completeness.** Watchers surface what matters and stay quiet
  otherwise. No daily noise, no quota-filling.
- **Honest by design.** Capability limits are declared and shown before a
  task runs. Uncertainty is stated, sources are cited, nothing is invented.

## Architecture at a glance

| Layer | Choice |
|---|---|
| Core | Rust — light, memory-safe, one binary |
| Plugin sandbox | Wasmtime / WebAssembly components, capability-based |
| Plugins | Python, TypeScript or Rust — archive or OCI image by family |
| Interface | TypeScript PWA, mobile-first |
| Storage | SQLite to start, your files stay readable (Markdown/JSON export) |
| Deployment | Docker Compose — NAS-friendly, no heavy inference required |

Deployment profiles are first-class settings: **cloud-only**, **hybrid**, or
**local-first**. A cloud-only user and a fully local user run the same Myrias.

## Roadmap

- **Phase 0 — Core and plugin API.** Agent identity and per-agent memory from
  day one, job queue, secrets, audit log, versioned plugin API with manifest,
  lifecycle and sandbox. *Done when a dummy provider plugin and a dummy harness
  plugin install, enable, disable and uninstall without touching the core.*
- **Phase 1 — Usable MVP.** API providers and CLI harnesses, main agent,
  bounded delegation to temporary agents.
- **Phase 2 — Local inference.** First-class support for a home inference PC.
- **Phase 3 — Spaces as plugins.** Conversation tracking, news, events,
  technology watch — the living spaces, as installable plugins.
- **Phase 4 — Public SDK and registry.** *Done when a third party writes a
  harness plugin from the SDK alone.*
- **Phase 5 — Image generation and LoRA.**

## Contributing

Myrias is designed so the community extends it through plugins, without
touching the Rust core. The plugin SDK (TypeScript and Rust reference
implementations, Python template) and conformance tests are part of the
roadmap above. Until then, issues and design discussion are welcome.

<p align="center">
  <img src="assets/briareos-mascotte.webp" alt="Briareos, the Myrias mascot, holding a magnifying glass, a lantern, letters, a calendar and other everyday tools" width="720">
</p>

## License

Apache-2.0 for the core and SDK. Plugins keep their own licenses.

---

<p align="center">
  <em>Briareos never fully sleeps — one pair of eyes always open, a hundred hands always busy.</em>
</p>
