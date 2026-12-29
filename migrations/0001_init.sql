CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY);
CREATE TABLE IF NOT EXISTS agents (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL CHECK(kind IN ('permanent','temporary')),
  name TEXT NOT NULL, role TEXT NOT NULL DEFAULT '', charter TEXT NOT NULL DEFAULT '',
  mascot_colour TEXT NOT NULL DEFAULT 'indigo', settings_json TEXT NOT NULL DEFAULT '{}',
  created_at TEXT NOT NULL, disabled_at TEXT);
CREATE UNIQUE INDEX IF NOT EXISTS agents_permanent_name
  ON agents(name) WHERE kind='permanent' AND disabled_at IS NULL;
CREATE TABLE IF NOT EXISTS memory_items (
  id TEXT PRIMARY KEY, agent_id TEXT NOT NULL, layer TEXT NOT NULL,
  content TEXT NOT NULL, provenance_kind TEXT NOT NULL,
  provenance_source TEXT NOT NULL DEFAULT '', confidentiality TEXT NOT NULL DEFAULT 'C1',
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS memory_agent ON memory_items(agent_id);
CREATE VIRTUAL TABLE IF NOT EXISTS memory_fts USING fts5(content, item_id UNINDEXED, agent_id UNINDEXED);
CREATE TABLE IF NOT EXISTS audit_log (
  id INTEGER PRIMARY KEY AUTOINCREMENT, ts TEXT NOT NULL, actor_kind TEXT NOT NULL,
  actor_id TEXT NOT NULL DEFAULT '', action TEXT NOT NULL, target TEXT NOT NULL DEFAULT '',
  details_json TEXT NOT NULL DEFAULT '{}');
CREATE TRIGGER IF NOT EXISTS audit_no_update BEFORE UPDATE ON audit_log
  BEGIN SELECT RAISE(ABORT,'audit_log is append-only'); END;
CREATE TRIGGER IF NOT EXISTS audit_no_delete BEFORE DELETE ON audit_log
  BEGIN SELECT RAISE(ABORT,'audit_log is append-only'); END;
CREATE TABLE IF NOT EXISTS secrets (
  name TEXT PRIMARY KEY, ciphertext BLOB NOT NULL, updated_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS jobs (
  id TEXT PRIMARY KEY, kind TEXT NOT NULL, payload_json TEXT NOT NULL DEFAULT '{}',
  state TEXT NOT NULL DEFAULT 'pending', failure_reason TEXT,
  agent_id TEXT, parent_job_id TEXT, budget_json TEXT NOT NULL DEFAULT '{}',
  deadline_at TEXT, result_json TEXT, created_at TEXT NOT NULL,
  started_at TEXT, finished_at TEXT);
CREATE TABLE IF NOT EXISTS agent_messages (
  id TEXT PRIMARY KEY, sender_id TEXT NOT NULL, recipient_id TEXT NOT NULL,
  kind TEXT NOT NULL, confidentiality TEXT NOT NULL DEFAULT 'C1',
  content TEXT NOT NULL, created_at TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS plugins (
  id TEXT PRIMARY KEY, version TEXT NOT NULL, family TEXT NOT NULL,
  manifest_json TEXT NOT NULL, state TEXT NOT NULL DEFAULT 'installed',
  artefact_hash TEXT NOT NULL, install_dir TEXT NOT NULL,
  created_at TEXT NOT NULL, updated_at TEXT NOT NULL);
