# Spec 01 — Core: agents, scoped memory, audit, secrets

## Purpose
The persistent heart of the core: agent identity, per-agent scoped memory
with provenance, append-only audit log, encrypted secrets. Step 0.2.

## Requirements covered
EX-AGENT-1 (one permanent main agent by default), EX-AGENT-3 (memory
isolation), EX-MEM-2 (provenance), EX-MEM-5 (memory scoped per agent),
EX-ARCH-2/4 (light core, single SQLite file), EX-SEC-1 (secrets vault),
EX-SEC-5 (audit).

## Behaviour

### Storage
- One SQLite database file (path configurable, default `./data/myrias.db`),
  WAL mode, foreign keys on. Backup = file copy.
- Versioned migrations in `migrations/NNNN_name.sql`, applied in order at
  startup inside transactions; `schema_version` table records applied
  version. A failed migration aborts startup with the migration name and
  SQL error; the database is left at the previous version.
- Re-running startup on an up-to-date database is a no-op.

### Agents
- Table `agents(id, kind, name, role, charter, mascot_colour, settings_json,
  created_at, disabled_at)`; `kind ∈ {permanent, temporary}`.
- On first startup (empty `agents`), exactly one permanent agent is created:
  the **main agent** (name `Main`, role `main`). No specialised agent is
  preinstalled. Restarting never creates a second main agent.
- Permanent agents can be created, duplicated, disabled, deleted by the
  user (API in spec 06; core functions here). Deleting an agent requires an
  explicit memory fate: `archive`, `merge_into:<agent_id>` or `erase`.
  Deletion without a fate is refused.
- A disabled agent keeps identity and memory but runs no job.

### Scoped memory
- Table `memory_items(id, agent_id, layer, content, provenance_kind,
  provenance_source, confidentiality, created_at, updated_at)`;
  `layer ∈ {durable, journal, conversation}`,
  `provenance_kind ∈ {user, observed, inferred}`,
  `confidentiality ∈ {C0,C1,C2,C3}`.
- **Isolation is structural**: every read/write API takes an `agent_id` and
  filters on it. There is no API that reads another agent's memory. Shared
  memory is a separate scope (`agent_id = 'shared'`), readable only by
  agents explicitly granted, writable only by validated promotion that
  preserves the origin agent in `provenance_source`.
- An `inferred` item never becomes `user`/`observed` without explicit
  confirmation; confirmation updates provenance and is audit-logged.
- Full-text search via SQLite FTS5 over `content`, always scoped to one
  agent. No embeddings in Phase 0.
- Export: all items of one agent as JSON (Markdown export Phase 1).

### Audit log
- Table `audit_log(id, ts, actor_kind, actor_id, action, target, details_json)`;
  `actor_kind ∈ {user, agent, plugin, system}`. Append-only: no update or
  delete API; a database trigger rejects UPDATE/DELETE.
- Logged at minimum: agent created/disabled/deleted, memory promoted or
  confirmed, secret set/deleted (never the value), plugin lifecycle
  transitions, job state transitions, delegation created/cancelled.

### Secrets
- Table `secrets(name, ciphertext, updated_at)`. Values encrypted with
  **age**; master key from `MYRIAS_MASTER_KEY` env var or a 0600 key file.
  Missing master key at startup = refuse to start, with a clear message,
  unless no secret exists yet and the operator passes an explicit
  generate-key flag (key written 0600, path printed, value never printed).
- `set_secret`/`get_secret`/`delete_secret`/`list_secret_names`. Values are
  never logged, never returned by list, never included in errors or Debug
  output (wrapper type with redacted `Debug`).
- Wrong master key: decryption fails with a typed error, no partial data.

## Edge cases and errors
- Duplicate agent name among permanent agents: refused (names are UI keys).
- Memory write for a non-existent or disabled agent: refused.
- FTS query with FTS5 syntax errors: return empty result + typed warning,
  never a panic, never unscoped results.
- Database file in a non-writable directory: startup error naming the path.
- Clock going backwards: audit order is by autoincrement id, not timestamp.

## Acceptance criteria
1. Fresh database → exactly one permanent main agent; restart → still one.
2. Agent A cannot read, search or export agent B's memory through any API.
3. Every memory item carries provenance and confidentiality; inferred items
   stay inferred until confirmed.
4. Audit log records the transitions above and rejects UPDATE/DELETE.
5. A stored secret's plaintext appears nowhere in the database file, logs,
   errors or Debug output; round-trip with the right key succeeds, wrong
   key fails cleanly.
6. Migrations are idempotent and a broken migration aborts startup safely.

## Tests to write
- `first_startup_creates_exactly_one_main_agent`
- `restart_does_not_create_a_second_main_agent`
- `agent_cannot_read_another_agents_memory`
- `fts_search_is_scoped_to_one_agent`
- `inferred_memory_stays_inferred_until_confirmed`
- `shared_memory_write_requires_promotion_and_keeps_origin`
- `audit_log_is_append_only`
- `secret_round_trip_and_plaintext_absent_from_db_file`
- `wrong_master_key_fails_without_leaking`
- `migrations_are_idempotent`
- `delete_agent_without_memory_fate_is_refused`

## Out of scope
Embeddings/vector search, memory summarisation, people/group cards,
Markdown export, multi-user auth, PostgreSQL.
