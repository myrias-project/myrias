//! Myrias core domain: agents, scoped memory, audit, secrets, jobs.
//! Implements specs 01 and 02. No HTTP, no plugin host.
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Mutex;

pub const MIGRATION_0001: &str = include_str!("../../../migrations/0001_init.sql");
pub const MIGRATION_0002: &str = include_str!("../../../migrations/0002_api_token.sql");
pub const MIGRATION_0003: &str = include_str!("../../../migrations/0003_plugins_registry.sql");
pub const SHARED_SCOPE: &str = "shared";
pub const MAX_DELEGATION_DEPTH: u32 = 3;
pub const MAX_CONCURRENT_TEMPORARY: u32 = 8;

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Db(#[from] rusqlite::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("refused: {0}")]
    Refused(String),
    #[error("secret error: {0}")]
    Secret(String),
    #[error("invalid input: {0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, CoreError>;

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Agent {
    pub id: String,
    pub kind: String,
    pub name: String,
    pub role: String,
    pub charter: String,
    pub mascot_colour: String,
    pub created_at: String,
    pub disabled_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryItem {
    pub id: String,
    pub agent_id: String,
    pub layer: String,
    pub content: String,
    pub provenance_kind: String,
    pub provenance_source: String,
    pub confidentiality: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub kind: String,
    pub payload_json: String,
    pub state: String,
    pub failure_reason: Option<String>,
    pub agent_id: Option<String>,
    pub parent_job_id: Option<String>,
    pub budget_json: String,
    pub deadline_at: Option<String>,
    pub result_json: Option<String>,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditEntry {
    pub id: i64,
    pub ts: String,
    pub actor_kind: String,
    pub actor_id: String,
    pub action: String,
    pub target: String,
}

/// Persisted plugin registry row (spec 03).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginRecord {
    pub id: String,
    pub version: String,
    pub family: String,
    pub manifest_json: String,
    pub permissions_json: String,
    pub state: String,
    pub artefact_hash: String,
    pub install_dir: String,
    pub last_error: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Secret value wrapper: Debug never shows the value (spec 01).
pub struct SecretValue(pub String);
impl std::fmt::Debug for SecretValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretValue(<redacted>)")
    }
}

pub struct Core {
    conn: Mutex<Connection>,
    master_passphrase: Option<String>,
}

impl Core {
    /// Open (or create) the database, apply migrations, ensure main agent,
    /// recover interrupted jobs. Specs 01 and 02.
    pub fn open<P: AsRef<Path>>(path: P, master_passphrase: Option<String>) -> Result<Self> {
        let conn = Connection::open(path)?;
        Self::from_connection(conn, master_passphrase)
    }
    pub fn open_in_memory(master_passphrase: Option<String>) -> Result<Self> {
        Self::from_connection(Connection::open_in_memory()?, master_passphrase)
    }
    fn from_connection(conn: Connection, master_passphrase: Option<String>) -> Result<Self> {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
        let core = Core {
            conn: Mutex::new(conn),
            master_passphrase,
        };
        core.migrate()?;
        core.ensure_main_agent()?;
        core.recover_jobs()?;
        Ok(core)
    }
    fn migrate(&self) -> Result<()> {
        let mut conn = self.conn.lock().unwrap();
        // Ensure schema_version exists before checking applied versions.
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY);",
        )?;
        let migrations: [(i64, &str); 3] = [
            (1, MIGRATION_0001),
            (2, MIGRATION_0002),
            (3, MIGRATION_0003),
        ];
        for (version, sql) in migrations {
            let applied: i64 = conn.query_row(
                "SELECT COUNT(*) FROM schema_version WHERE version=?1",
                params![version],
                |r| r.get(0),
            )?;
            if applied > 0 {
                continue;
            }
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_version(version) VALUES (?1)",
                params![version],
            )?;
            tx.commit()?;
        }
        Ok(())
    }
    pub fn schema_version(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COALESCE(MAX(version),0) FROM schema_version",
            [],
            |r| r.get(0),
        )?)
    }

    pub fn audit(
        &self,
        actor_kind: &str,
        actor_id: &str,
        action: &str,
        target: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO audit_log(ts,actor_kind,actor_id,action,target) VALUES (?1,?2,?3,?4,?5)",
            params![now(), actor_kind, actor_id, action, target],
        )?;
        Ok(())
    }
    pub fn list_audit(&self, limit: i64) -> Result<Vec<AuditEntry>> {
        self.list_audit_paged(limit, 0)
    }
    /// Paginated read-only audit log query (spec 06).
    pub fn list_audit_paged(&self, limit: i64, offset: i64) -> Result<Vec<AuditEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,ts,actor_kind,actor_id,action,target FROM audit_log ORDER BY id DESC LIMIT ?1 OFFSET ?2",
        )?;
        let rows = stmt.query_map(params![limit, offset], |r| {
            Ok(AuditEntry {
                id: r.get(0)?,
                ts: r.get(1)?,
                actor_kind: r.get(2)?,
                actor_id: r.get(3)?,
                action: r.get(4)?,
                target: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    fn ensure_main_agent(&self) -> Result<()> {
        let count: i64 = {
            let conn = self.conn.lock().unwrap();
            conn.query_row(
                "SELECT COUNT(*) FROM agents WHERE kind='permanent'",
                [],
                |r| r.get(0),
            )?
        };
        if count == 0 {
            self.create_agent(
                "permanent",
                "Main",
                "main",
                "Main permanent agent",
                "indigo",
            )?;
        }
        Ok(())
    }
    pub fn create_agent(
        &self,
        kind: &str,
        name: &str,
        role: &str,
        charter: &str,
        colour: &str,
    ) -> Result<Agent> {
        if kind != "permanent" && kind != "temporary" {
            return Err(CoreError::Invalid(format!("unknown agent kind {kind}")));
        }
        let id = new_id();
        let ts = now();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("INSERT INTO agents(id,kind,name,role,charter,mascot_colour,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![id, kind, name, role, charter, colour, ts])
            .map_err(|e| CoreError::Refused(format!("cannot create agent: {e}")))?;
        }
        self.audit("system", "", "agent.created", &id)?;
        self.get_agent(&id)
    }
    pub fn get_agent(&self, id: &str) -> Result<Agent> {
        let conn = self.conn.lock().unwrap();
        conn.query_row("SELECT id,kind,name,role,charter,mascot_colour,created_at,disabled_at FROM agents WHERE id=?1",
            params![id], |r| Ok(Agent { id: r.get(0)?, kind: r.get(1)?, name: r.get(2)?,
                role: r.get(3)?, charter: r.get(4)?, mascot_colour: r.get(5)?,
                created_at: r.get(6)?, disabled_at: r.get(7)? }))
            .optional()?.ok_or_else(|| CoreError::NotFound(format!("agent {id}")))
    }
    pub fn list_agents(&self) -> Result<Vec<Agent>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT id,kind,name,role,charter,mascot_colour,created_at,disabled_at FROM agents ORDER BY created_at")?;
        let rows = stmt.query_map([], |r| {
            Ok(Agent {
                id: r.get(0)?,
                kind: r.get(1)?,
                name: r.get(2)?,
                role: r.get(3)?,
                charter: r.get(4)?,
                mascot_colour: r.get(5)?,
                created_at: r.get(6)?,
                disabled_at: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
    pub fn main_agent(&self) -> Result<Agent> {
        self.list_agents()?
            .into_iter()
            .find(|a| a.kind == "permanent")
            .ok_or_else(|| CoreError::NotFound("main agent".into()))
    }
    pub fn disable_agent(&self, id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let n = conn.execute(
                "UPDATE agents SET disabled_at=?1 WHERE id=?2",
                params![now(), id],
            )?;
            if n == 0 {
                return Err(CoreError::NotFound(format!("agent {id}")));
            }
        }
        self.audit("user", "", "agent.disabled", id)
    }
    /// Delete with explicit memory fate (spec 01): archive|erase|merge_into:<id>.
    pub fn delete_agent(&self, id: &str, memory_fate: Option<&str>) -> Result<()> {
        let fate = memory_fate.ok_or_else(|| {
            CoreError::Refused(
                "memory fate required: archive, erase or merge_into:<agent_id>".into(),
            )
        })?;
        let conn = self.conn.lock().unwrap();
        if let Some(target) = fate.strip_prefix("merge_into:") {
            conn.execute(
                "UPDATE memory_items SET agent_id=?1 WHERE agent_id=?2",
                params![target, id],
            )?;
            conn.execute(
                "UPDATE memory_fts SET agent_id=?1 WHERE agent_id=?2",
                params![target, id],
            )?;
        } else if fate == "erase" || fate == "archive" {
            if fate == "erase" {
                conn.execute("DELETE FROM memory_items WHERE agent_id=?1", params![id])?;
                conn.execute("DELETE FROM memory_fts WHERE agent_id=?1", params![id])?;
            }
        } else {
            return Err(CoreError::Invalid(format!("unknown memory fate {fate}")));
        }
        let n = conn.execute("DELETE FROM agents WHERE id=?1", params![id])?;
        if n == 0 {
            return Err(CoreError::NotFound(format!("agent {id}")));
        }
        drop(conn);
        self.audit("user", "", "agent.deleted", id)
    }

    pub fn add_memory(
        &self,
        agent_id: &str,
        layer: &str,
        content: &str,
        provenance_kind: &str,
        provenance_source: &str,
        confidentiality: &str,
    ) -> Result<MemoryItem> {
        if agent_id != SHARED_SCOPE {
            let a = self.get_agent(agent_id)?;
            if a.disabled_at.is_some() {
                return Err(CoreError::Refused("agent is disabled".into()));
            }
        }
        let id = new_id();
        let ts = now();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("INSERT INTO memory_items(id,agent_id,layer,content,provenance_kind,provenance_source,confidentiality,created_at,updated_at) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?8)",
            params![id, agent_id, layer, content, provenance_kind, provenance_source, confidentiality, ts])?;
            conn.execute(
                "INSERT INTO memory_fts(content,item_id,agent_id) VALUES (?1,?2,?3)",
                params![content, id, agent_id],
            )?;
        }
        Ok(MemoryItem {
            id,
            agent_id: agent_id.into(),
            layer: layer.into(),
            content: content.into(),
            provenance_kind: provenance_kind.into(),
            provenance_source: provenance_source.into(),
            confidentiality: confidentiality.into(),
            created_at: ts,
        })
    }
    /// Scoped read: only ever returns items of `agent_id` (spec 01).
    pub fn list_memory(&self, agent_id: &str, limit: i64) -> Result<Vec<MemoryItem>> {
        self.list_memory_paged(agent_id, limit, 0)
    }
    /// Paginated scoped memory read (specs 01 and 06).
    pub fn list_memory_paged(
        &self,
        agent_id: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<MemoryItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,agent_id,layer,content,provenance_kind,provenance_source,confidentiality,created_at FROM memory_items WHERE agent_id=?1 ORDER BY created_at LIMIT ?2 OFFSET ?3",
        )?;
        let rows = stmt.query_map(params![agent_id, limit, offset], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                agent_id: r.get(1)?,
                layer: r.get(2)?,
                content: r.get(3)?,
                provenance_kind: r.get(4)?,
                provenance_source: r.get(5)?,
                confidentiality: r.get(6)?,
                created_at: r.get(7)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
    pub fn search_memory(&self, agent_id: &str, query: &str) -> Result<Vec<MemoryItem>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT m.id,m.agent_id,m.layer,m.content,m.provenance_kind,m.provenance_source,m.confidentiality,m.created_at \
             FROM memory_fts f JOIN memory_items m ON m.id=f.item_id \
             WHERE f.agent_id=?1 AND memory_fts MATCH ?2")?;
        let rows = stmt.query_map(params![agent_id, query], |r| {
            Ok(MemoryItem {
                id: r.get(0)?,
                agent_id: r.get(1)?,
                layer: r.get(2)?,
                content: r.get(3)?,
                provenance_kind: r.get(4)?,
                provenance_source: r.get(5)?,
                confidentiality: r.get(6)?,
                created_at: r.get(7)?,
            })
        });
        match rows {
            Ok(rows) => Ok(rows
                .collect::<std::result::Result<_, _>>()
                .unwrap_or_default()),
            Err(_) => Ok(Vec::new()), // FTS syntax error: empty, never unscoped (spec 01)
        }
    }
    pub fn confirm_memory(&self, agent_id: &str, item_id: &str) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            let n = conn.execute("UPDATE memory_items SET provenance_kind='user',updated_at=?1 WHERE id=?2 AND agent_id=?3 AND provenance_kind='inferred'",
            params![now(), item_id, agent_id])?;
            if n == 0 {
                return Err(CoreError::NotFound("inferred memory item".into()));
            }
        }
        self.audit("user", "", "memory.confirmed", item_id)
    }
    /// Promote an item to shared scope, keeping origin (spec 01).
    pub fn promote_to_shared(&self, agent_id: &str, item_id: &str) -> Result<MemoryItem> {
        let item = self
            .list_memory(agent_id, 10000)?
            .into_iter()
            .find(|i| i.id == item_id)
            .ok_or_else(|| CoreError::NotFound("memory item".into()))?;
        let promoted = self.add_memory(
            SHARED_SCOPE,
            &item.layer,
            &item.content,
            &item.provenance_kind,
            &format!("promoted_from:{agent_id}"),
            &item.confidentiality,
        )?;
        self.audit("agent", agent_id, "memory.promoted_shared", item_id)?;
        Ok(promoted)
    }

    fn passphrase(&self) -> Result<age::secrecy::SecretString> {
        self.master_passphrase
            .clone()
            .map(age::secrecy::SecretString::from)
            .ok_or_else(|| {
                CoreError::Secret("master key not configured (MYRIAS_MASTER_KEY)".into())
            })
    }
    pub fn set_secret(&self, name: &str, value: &str) -> Result<()> {
        let encryptor = age::Encryptor::with_user_passphrase(self.passphrase()?);
        let mut out = Vec::new();
        {
            let mut writer = encryptor
                .wrap_output(&mut out)
                .map_err(|e| CoreError::Secret(e.to_string()))?;
            writer
                .write_all(value.as_bytes())
                .map_err(|e| CoreError::Secret(e.to_string()))?;
            writer
                .finish()
                .map_err(|e| CoreError::Secret(e.to_string()))?;
        }
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("INSERT INTO secrets(name,ciphertext,updated_at) VALUES (?1,?2,?3) \
                        ON CONFLICT(name) DO UPDATE SET ciphertext=excluded.ciphertext,updated_at=excluded.updated_at",
            params![name, out, now()])?;
        }
        self.audit("user", "", "secret.set", name)
    }
    pub fn get_secret(&self, name: &str) -> Result<SecretValue> {
        let ciphertext: Vec<u8> = {
            let conn = self.conn.lock().unwrap();
            conn.query_row(
                "SELECT ciphertext FROM secrets WHERE name=?1",
                params![name],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| CoreError::NotFound(format!("secret {name}")))?
        };
        let decryptor =
            age::Decryptor::new(&ciphertext[..]).map_err(|e| CoreError::Secret(e.to_string()))?;
        let mut reader = decryptor
            .decrypt(std::iter::once(
                &age::scrypt::Identity::new(self.passphrase()?) as _,
            ))
            .map_err(|_| CoreError::Secret("decryption failed (wrong master key?)".into()))?;
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .map_err(|_| CoreError::Secret("decryption failed (wrong master key?)".into()))?;
        Ok(SecretValue(text))
    }
    pub fn list_secret_names(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT name FROM secrets ORDER BY name")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    // ---- Local API bearer token (spec 06, EX-SEC-2) ----
    fn hash_token_bytes(token: &str) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(token.as_bytes());
        hasher.finalize().into()
    }
    fn hash_token(token: &str) -> String {
        let digest = Self::hash_token_bytes(token);
        let mut out = String::with_capacity(digest.len() * 2);
        for b in digest {
            out.push_str(&format!("{b:02x}"));
        }
        out
    }
    /// Generate and store a hashed local bearer token once (spec 06).
    /// Returns `Ok(Some(plaintext))` only on first creation, `Ok(None)` thereafter.
    pub fn ensure_api_token(&self) -> Result<Option<String>> {
        if self.has_api_token()? {
            return Ok(None);
        }
        let token = format!(
            "{}{}",
            uuid::Uuid::new_v4().simple(),
            uuid::Uuid::new_v4().simple()
        );
        let digest = Self::hash_token(&token);
        let id = new_id();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO api_tokens(id,token_hash,created_at) VALUES (?1,?2,?3)",
                params![id, digest, now()],
            )?;
        }
        self.audit("system", "", "auth.token_generated", &id)?;
        Ok(Some(token))
    }
    pub fn has_api_token(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM api_tokens", [], |r| r.get(0))?;
        Ok(count > 0)
    }
    pub fn verify_api_token(&self, candidate: &str) -> Result<bool> {
        use subtle::{Choice, ConstantTimeEq};
        let digest = Self::hash_token(candidate);
        let stored: Vec<String> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare("SELECT token_hash FROM api_tokens")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        let mut matched = Choice::from(0u8);
        for hash in stored {
            matched |= digest.as_bytes().ct_eq(hash.as_bytes());
        }
        Ok(bool::from(matched))
    }

    // ---- Persisted plugin registry (spec 03) ----
    /// Insert a newly installed plugin record into the registry.
    pub fn insert_plugin(&self, rec: &PluginRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let ts = now();
        conn.execute(
            "INSERT INTO plugins(id,version,family,manifest_json,permissions_json,state,artefact_hash,install_dir,last_error,created_at,updated_at) \
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                rec.id,
                rec.version,
                rec.family,
                rec.manifest_json,
                rec.permissions_json,
                rec.state,
                rec.artefact_hash,
                rec.install_dir,
                rec.last_error,
                ts,
                ts
            ],
        )
        .map_err(|e| CoreError::Refused(format!("cannot insert plugin {}: {e}", rec.id)))?;
        Ok(())
    }
    /// Fetch one plugin registry record by id.
    pub fn get_plugin_record(&self, id: &str) -> Result<PluginRecord> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id,version,family,manifest_json,permissions_json,state,artefact_hash,install_dir,last_error,created_at,updated_at FROM plugins WHERE id=?1",
            params![id],
            |r| {
                Ok(PluginRecord {
                    id: r.get(0)?,
                    version: r.get(1)?,
                    family: r.get(2)?,
                    manifest_json: r.get(3)?,
                    permissions_json: r.get(4)?,
                    state: r.get(5)?,
                    artefact_hash: r.get(6)?,
                    install_dir: r.get(7)?,
                    last_error: r.get(8)?,
                    created_at: r.get(9)?,
                    updated_at: r.get(10)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| CoreError::NotFound(format!("plugin {id}")))
    }
    /// List all persisted plugin registry records ordered by id.
    pub fn list_plugin_records(&self) -> Result<Vec<PluginRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,version,family,manifest_json,permissions_json,state,artefact_hash,install_dir,last_error,created_at,updated_at FROM plugins ORDER BY id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(PluginRecord {
                id: r.get(0)?,
                version: r.get(1)?,
                family: r.get(2)?,
                manifest_json: r.get(3)?,
                permissions_json: r.get(4)?,
                state: r.get(5)?,
                artefact_hash: r.get(6)?,
                install_dir: r.get(7)?,
                last_error: r.get(8)?,
                created_at: r.get(9)?,
                updated_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
    /// Update a persisted plugin's state and optional last_error.
    pub fn update_plugin_state(
        &self,
        id: &str,
        state: &str,
        last_error: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE plugins SET state=?1,last_error=?2,updated_at=?3 WHERE id=?4",
            params![state, last_error, now(), id],
        )?;
        if n == 0 {
            return Err(CoreError::NotFound(format!("plugin {id}")));
        }
        Ok(())
    }
    /// Remove a plugin record from the registry.
    pub fn delete_plugin_record(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM plugins WHERE id=?1", params![id])?;
        if n == 0 {
            return Err(CoreError::NotFound(format!("plugin {id}")));
        }
        Ok(())
    }
}

/// Compare two bearer tokens in constant time by comparing their SHA-256 digests (spec 06, EX-SEC-2).
pub fn constant_time_token_eq(a: &str, b: &str) -> bool {
    use subtle::ConstantTimeEq;
    let ha = Core::hash_token_bytes(a);
    let hb = Core::hash_token_bytes(b);
    bool::from(ha.ct_eq(&hb))
}

impl Core {
    // ---- Jobs and delegation (spec 02) ----
    pub fn enqueue_job(
        &self,
        kind: &str,
        payload_json: &str,
        agent_id: Option<&str>,
        parent_job_id: Option<&str>,
    ) -> Result<Job> {
        self.enqueue_job_with_options(kind, payload_json, agent_id, parent_job_id, None, None)
    }
    /// Enqueue a job with optional budget JSON and RFC 3339 deadline (spec 02).
    pub fn enqueue_job_with_options(
        &self,
        kind: &str,
        payload_json: &str,
        agent_id: Option<&str>,
        parent_job_id: Option<&str>,
        budget_json: Option<&str>,
        deadline_at: Option<&str>,
    ) -> Result<Job> {
        let id = new_id();
        let budget = budget_json.unwrap_or("{}");
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO jobs(id,kind,payload_json,state,agent_id,parent_job_id,budget_json,deadline_at,created_at) VALUES (?1,?2,?3,'pending',?4,?5,?6,?7,?8)",
                params![id, kind, payload_json, agent_id, parent_job_id, budget, deadline_at, now()],
            )?;
        }
        self.audit("agent", agent_id.unwrap_or(""), "job.enqueued", &id)?;
        self.get_job(&id)
    }
    pub fn get_job(&self, id: &str) -> Result<Job> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id,kind,payload_json,state,failure_reason,agent_id,parent_job_id,budget_json,deadline_at,result_json,created_at FROM jobs WHERE id=?1",
            params![id],
            |r| {
                Ok(Job {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    payload_json: r.get(2)?,
                    state: r.get(3)?,
                    failure_reason: r.get(4)?,
                    agent_id: r.get(5)?,
                    parent_job_id: r.get(6)?,
                    budget_json: r.get(7)?,
                    deadline_at: r.get(8)?,
                    result_json: r.get(9)?,
                    created_at: r.get(10)?,
                })
            },
        )
        .optional()?
        .ok_or_else(|| CoreError::NotFound(format!("job {id}")))
    }
    pub fn list_jobs(&self, limit: i64) -> Result<Vec<Job>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id,kind,payload_json,state,failure_reason,agent_id,parent_job_id,budget_json,deadline_at,result_json,created_at FROM jobs ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit], |r| {
            Ok(Job {
                id: r.get(0)?,
                kind: r.get(1)?,
                payload_json: r.get(2)?,
                state: r.get(3)?,
                failure_reason: r.get(4)?,
                agent_id: r.get(5)?,
                parent_job_id: r.get(6)?,
                budget_json: r.get(7)?,
                deadline_at: r.get(8)?,
                result_json: r.get(9)?,
                created_at: r.get(10)?,
            })
        })?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }
    fn set_job_state(
        &self,
        id: &str,
        state: &str,
        reason: Option<&str>,
        result: Option<&str>,
    ) -> Result<()> {
        {
            let conn = self.conn.lock().unwrap();
            conn.execute("UPDATE jobs SET state=?1,failure_reason=?2,result_json=COALESCE(?3,result_json),finished_at=?4 WHERE id=?5",
            params![state, reason, result, now(), id])?;
        }
        self.audit("system", "", &format!("job.{state}"), id)
    }
    /// Restart recovery (spec 02): idempotent kinds requeue, others fail.
    pub fn recover_jobs(&self) -> Result<()> {
        let running: Vec<Job> = self
            .list_jobs(10000)?
            .into_iter()
            .filter(|j| j.state == "running")
            .collect();
        for job in running {
            if job.kind == "echo" {
                self.set_job_state(&job.id, "pending", None, None)?;
            } else {
                self.set_job_state(&job.id, "failed", Some("interrupted_by_restart"), None)?;
            }
        }
        Ok(())
    }
    pub fn cancel_job(&self, id: &str) -> Result<()> {
        self.set_job_state(id, "cancelled", Some("cancelled_by_user"), None)?;
        // Cascade to descendants (spec 02).
        let children: Vec<Job> = self
            .list_jobs(10000)?
            .into_iter()
            .filter(|j| {
                j.parent_job_id.as_deref() == Some(id)
                    && (j.state == "pending" || j.state == "running")
            })
            .collect();
        for child in children {
            self.cancel_job(&child.id)?;
        }
        Ok(())
    }
    fn deadline_exceeded(deadline_at: &Option<String>) -> bool {
        if let Some(ts) = deadline_at {
            if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(ts) {
                return dt.with_timezone(&chrono::Utc) <= chrono::Utc::now();
            }
        }
        false
    }
    fn budget_exceeded(budget_json: &str) -> bool {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(budget_json) else {
            return false;
        };
        let used_calls = v.get("used_calls").and_then(|x| x.as_u64()).unwrap_or(0);
        if let Some(max_calls) = v.get("max_calls").and_then(|x| x.as_u64()) {
            if used_calls >= max_calls {
                return true;
            }
        }
        let used_cost = v
            .get("used_cost_cents")
            .and_then(|x| x.as_u64())
            .unwrap_or(0);
        if let Some(max_cost) = v.get("max_cost_cents").and_then(|x| x.as_u64()) {
            if used_cost >= max_cost {
                return true;
            }
        }
        false
    }
    /// Run one pending job synchronously. Returns true if a job ran.
    /// The binary wraps this in a Tokio loop; tests call it directly.
    pub fn run_next_job(&self) -> Result<bool> {
        let job = match self
            .list_jobs(10000)?
            .into_iter()
            .rev()
            .find(|j| j.state == "pending")
        {
            Some(j) => j,
            None => return Ok(false),
        };
        if Self::deadline_exceeded(&job.deadline_at) {
            self.set_job_state(&job.id, "cancelled", Some("deadline_exceeded"), None)?;
            return Ok(true);
        }
        if Self::budget_exceeded(&job.budget_json) {
            self.set_job_state(
                &job.id,
                "failed",
                Some("budget_exceeded"),
                Some(r#"{"status":"partial","reason":"budget_exceeded"}"#),
            )?;
            return Ok(true);
        }
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE jobs SET state='running',started_at=?1 WHERE id=?2",
                params![now(), job.id],
            )?;
        }
        let outcome: Result<String> = match job.kind.as_str() {
            "echo" => Ok(serde_json::json!({"status":"done","echo": job.payload_json}).to_string()),
            "delegate" => self.run_delegate(&job),
            other => Err(CoreError::Refused(format!("unknown job kind {other}"))),
        };
        match outcome {
            Ok(result) => self.set_job_state(&job.id, "done", None, Some(&result))?,
            Err(e) => self.set_job_state(&job.id, "failed", Some(&e.to_string()), None)?,
        }
        Ok(true)
    }
    fn delegation_depth(&self, job: &Job) -> u32 {
        let mut depth = 0;
        let mut cur = job.parent_job_id.clone();
        while let Some(pid) = cur {
            depth += 1;
            cur = self.get_job(&pid).ok().and_then(|j| j.parent_job_id);
            if depth > MAX_DELEGATION_DEPTH + 1 {
                break;
            }
        }
        depth
    }
    fn has_delegation_loop(&self, job: &Job, creator: &str, objective: &str) -> bool {
        let mut visited = std::collections::HashSet::new();
        let mut cur = job.parent_job_id.clone();
        while let Some(pid) = cur {
            if !visited.insert(pid.clone()) {
                return true;
            }
            let Ok(ancestor) = self.get_job(&pid) else {
                break;
            };
            if ancestor.kind == "delegate" && ancestor.agent_id.as_deref() == Some(creator) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&ancestor.payload_json) {
                    if v.get("objective").and_then(|x| x.as_str()).unwrap_or("") == objective {
                        return true;
                    }
                }
            }
            cur = ancestor.parent_job_id;
        }
        false
    }
    fn run_delegate(&self, job: &Job) -> Result<String> {
        if self.delegation_depth(job) >= MAX_DELEGATION_DEPTH {
            return Err(CoreError::Refused("delegation_depth_exceeded".into()));
        }
        if self.count_temporary_agents()? >= MAX_CONCURRENT_TEMPORARY as i64 {
            return Err(CoreError::Refused(
                "max_concurrent_temporary_exceeded".into(),
            ));
        }
        let payload: serde_json::Value = serde_json::from_str(&job.payload_json)
            .map_err(|e| CoreError::Invalid(e.to_string()))?;
        let objective = payload
            .get("objective")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let creator = job.agent_id.clone().unwrap_or_default();
        if self.has_delegation_loop(job, &creator, objective) {
            return Err(CoreError::Refused("delegation_loop_detected".into()));
        }
        let memory_fate = payload
            .get("memory_fate")
            .and_then(|v| v.as_str())
            .unwrap_or("erase");
        let temp = self.create_agent(
            "temporary",
            &format!("temp-{}", &new_id()[..8]),
            "temporary",
            objective,
            "amber",
        )?;
        self.add_memory(
            &temp.id,
            "conversation",
            objective,
            "observed",
            "delegation",
            "C1",
        )?;
        if memory_fate == "promote_to_creator" && !creator.is_empty() {
            let items = self.list_memory(&temp.id, 10000)?;
            for item in items {
                self.add_memory(
                    &creator,
                    &item.layer,
                    &item.content,
                    &item.provenance_kind,
                    &format!("promoted_from:{}", temp.id),
                    &item.confidentiality,
                )?;
            }
            self.audit("agent", &creator, "memory.promoted", &temp.id)?;
        } else if memory_fate == "archive" {
            self.audit("agent", &creator, "delegation.archived", &temp.id)?;
        }
        let result = serde_json::json!({
            "status": "done", "summary": format!("completed: {objective}"),
            "temporary_agent": temp.id })
        .to_string();
        // Typed message back to creator (spec 02), then ephemeral memory erased and temp disabled.
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO agent_messages(id,sender_id,recipient_id,kind,confidentiality,content,created_at) VALUES (?1,?2,?3,'response','C1',?4,?5)",
                params![new_id(), temp.id, creator, result, now()],
            )?;
            conn.execute(
                "DELETE FROM memory_items WHERE agent_id=?1",
                params![temp.id],
            )?;
            conn.execute("DELETE FROM memory_fts WHERE agent_id=?1", params![temp.id])?;
            conn.execute(
                "UPDATE agents SET disabled_at=?1 WHERE id=?2",
                params![now(), temp.id],
            )?;
        }
        self.audit("agent", &creator, "delegation.completed", &temp.id)?;
        Ok(result)
    }
    /// Promote a temporary agent to permanent, keeping identity and memory (spec 02).
    pub fn promote_temporary_agent(&self, id: &str, new_name: Option<&str>) -> Result<Agent> {
        let agent = self.get_agent(id)?;
        if agent.kind != "temporary" {
            return Err(CoreError::Refused(
                "only temporary agents can be promoted".into(),
            ));
        }
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "UPDATE agents SET kind='permanent',disabled_at=NULL,name=COALESCE(?1,name) WHERE id=?2",
                params![new_name, id],
            )?;
        }
        self.audit("user", "", "agent.promoted", id)?;
        self.get_agent(id)
    }
    fn confidentiality_rank(level: &str) -> Result<u8> {
        match level {
            "C0" => Ok(0),
            "C1" => Ok(1),
            "C2" => Ok(2),
            "C3" => Ok(3),
            other => Err(CoreError::Invalid(format!(
                "unknown confidentiality level {other}"
            ))),
        }
    }
    /// Send a typed agent message enforcing max confidentiality (spec 02).
    pub fn send_agent_message(
        &self,
        sender_id: &str,
        recipient_id: &str,
        kind: &str,
        confidentiality: &str,
        max_confidentiality: &str,
        content: &str,
    ) -> Result<String> {
        if !matches!(kind, "request" | "response" | "delegation" | "notification") {
            return Err(CoreError::Invalid(format!("unknown message kind {kind}")));
        }
        let msg_rank = Self::confidentiality_rank(confidentiality)?;
        let max_rank = Self::confidentiality_rank(max_confidentiality)?;
        if msg_rank > max_rank {
            self.audit(
                "agent",
                sender_id,
                "message.refused_confidentiality",
                recipient_id,
            )?;
            return Err(CoreError::Refused("confidentiality_exceeded".into()));
        }
        let id = new_id();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO agent_messages(id,sender_id,recipient_id,kind,confidentiality,content,created_at) VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![id, sender_id, recipient_id, kind, confidentiality, content, now()],
        )?;
        Ok(id)
    }
    pub fn count_temporary_agents(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.query_row(
            "SELECT COUNT(*) FROM agents WHERE kind='temporary' AND disabled_at IS NULL",
            [],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn core() -> Core {
        Core::open_in_memory(Some("test-only-not-a-secret".into())).unwrap()
    }

    #[test]
    fn first_startup_creates_exactly_one_main_agent() {
        let c = core();
        let permanents: Vec<_> = c
            .list_agents()
            .unwrap()
            .into_iter()
            .filter(|a| a.kind == "permanent")
            .collect();
        assert_eq!(permanents.len(), 1);
        assert_eq!(permanents[0].name, "Main");
    }
    #[test]
    fn restart_does_not_create_a_second_main_agent() {
        let dir = std::env::temp_dir().join(format!("myrias-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("myrias.db");
        {
            let c = Core::open(&db, None).unwrap();
            assert_eq!(c.list_agents().unwrap().len(), 1);
        }
        {
            let c = Core::open(&db, None).unwrap();
            assert_eq!(c.list_agents().unwrap().len(), 1);
        }
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn agent_cannot_read_another_agents_memory() {
        let c = core();
        let a = c.main_agent().unwrap();
        let b = c
            .create_agent("permanent", "Other", "other", "", "amber")
            .unwrap();
        c.add_memory(
            &a.id,
            "durable",
            "secret fact about main",
            "user",
            "test",
            "C2",
        )
        .unwrap();
        assert!(c.list_memory(&b.id, 100).unwrap().is_empty());
        assert!(c.search_memory(&b.id, "secret").unwrap().is_empty());
        assert_eq!(c.list_memory(&a.id, 100).unwrap().len(), 1);
    }
    #[test]
    fn fts_search_is_scoped_to_one_agent() {
        let c = core();
        let a = c.main_agent().unwrap();
        c.add_memory(
            &a.id,
            "durable",
            "likes psytrance festivals",
            "user",
            "test",
            "C1",
        )
        .unwrap();
        assert_eq!(c.search_memory(&a.id, "psytrance").unwrap().len(), 1);
        assert!(c
            .search_memory(&a.id, "nonexistentterm")
            .unwrap()
            .is_empty());
    }
    #[test]
    fn inferred_memory_stays_inferred_until_confirmed() {
        let c = core();
        let a = c.main_agent().unwrap();
        let item = c
            .add_memory(
                &a.id,
                "durable",
                "maybe likes tea",
                "inferred",
                "model",
                "C1",
            )
            .unwrap();
        assert_eq!(
            c.list_memory(&a.id, 10).unwrap()[0].provenance_kind,
            "inferred"
        );
        c.confirm_memory(&a.id, &item.id).unwrap();
        assert_eq!(c.list_memory(&a.id, 10).unwrap()[0].provenance_kind, "user");
    }
    #[test]
    fn shared_memory_write_requires_promotion_and_keeps_origin() {
        let c = core();
        let a = c.main_agent().unwrap();
        let item = c
            .add_memory(&a.id, "durable", "shared fact", "user", "test", "C1")
            .unwrap();
        let promoted = c.promote_to_shared(&a.id, &item.id).unwrap();
        assert!(promoted.provenance_source.contains(&a.id));
        assert_eq!(c.list_memory(SHARED_SCOPE, 10).unwrap().len(), 1);
    }
    #[test]
    fn audit_log_is_append_only() {
        let c = core();
        assert!(!c.list_audit(10).unwrap().is_empty());
        let conn = c.conn.lock().unwrap();
        assert!(conn.execute("UPDATE audit_log SET action='x'", []).is_err());
        assert!(conn.execute("DELETE FROM audit_log", []).is_err());
    }
    #[test]
    fn secret_round_trip_and_plaintext_absent_from_db_file() {
        let dir = std::env::temp_dir().join(format!("myrias-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("myrias.db");
        let c = Core::open(&db, Some("test-only-not-a-secret".into())).unwrap();
        c.set_secret("provider_key", "sk-test-plaintext-marker")
            .unwrap();
        assert_eq!(
            c.get_secret("provider_key").unwrap().0,
            "sk-test-plaintext-marker"
        );
        assert_eq!(
            c.list_secret_names().unwrap(),
            vec!["provider_key".to_string()]
        );
        drop(c);
        let bytes = std::fs::read(&db).unwrap();
        assert!(!bytes.windows(10).any(|w| w == b"sk-test-pl"));
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn wrong_master_key_fails_without_leaking() {
        let dir = std::env::temp_dir().join(format!("myrias-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("myrias.db");
        {
            let c = Core::open(&db, Some("right-key".into())).unwrap();
            c.set_secret("k", "value-marker").unwrap();
        }
        let c = Core::open(&db, Some("wrong-key".into())).unwrap();
        let err = c.get_secret("k").unwrap_err().to_string();
        assert!(!err.contains("value-marker"));
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn migrations_are_idempotent() {
        let c = core();
        assert_eq!(c.schema_version().unwrap(), 3);
        c.migrate().unwrap();
        assert_eq!(c.schema_version().unwrap(), 3);
    }
    #[test]
    fn delete_agent_without_memory_fate_is_refused() {
        let c = core();
        let b = c
            .create_agent("permanent", "Temp", "t", "", "amber")
            .unwrap();
        assert!(c.delete_agent(&b.id, None).is_err());
        assert!(c.delete_agent(&b.id, Some("erase")).is_ok());
    }
    #[test]
    fn fake_task_traverses_queue_and_survives_restart() {
        let dir = std::env::temp_dir().join(format!("myrias-test-{}", new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("myrias.db");
        let job_id = {
            let c = Core::open(&db, None).unwrap();
            let main = c.main_agent().unwrap();
            let job = c
                .enqueue_job(
                    "delegate",
                    r#"{"objective":"summarise the fake task"}"#,
                    Some(&main.id),
                    None,
                )
                .unwrap();
            assert!(c.run_next_job().unwrap());
            let done = c.get_job(&job.id).unwrap();
            assert_eq!(done.state, "done");
            assert!(done
                .result_json
                .unwrap()
                .contains("summarise the fake task"));
            job.id
        };
        let c = Core::open(&db, None).unwrap();
        assert_eq!(c.get_job(&job_id).unwrap().state, "done");
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn running_job_recovers_on_restart_by_kind() {
        let c = core();
        let echo = c.enqueue_job("echo", "{}", None, None).unwrap();
        let other = c.enqueue_job("delegate", "{}", None, None).unwrap();
        {
            let conn = c.conn.lock().unwrap();
            conn.execute("UPDATE jobs SET state='running'", []).unwrap();
        }
        c.recover_jobs().unwrap();
        assert_eq!(c.get_job(&echo.id).unwrap().state, "pending");
        let failed = c.get_job(&other.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(
            failed.failure_reason.as_deref(),
            Some("interrupted_by_restart")
        );
    }
    #[test]
    fn failed_job_records_step_and_reason() {
        let c = core();
        let job = c.enqueue_job("nope", "{}", None, None).unwrap();
        assert!(c.run_next_job().unwrap());
        let failed = c.get_job(&job.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert!(failed.failure_reason.unwrap().contains("unknown job kind"));
    }
    #[test]
    fn temporary_agent_memory_erased_by_default() {
        let c = core();
        let main = c.main_agent().unwrap();
        let job = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"do a thing"}"#,
                Some(&main.id),
                None,
            )
            .unwrap();
        c.run_next_job().unwrap();
        let result: serde_json::Value =
            serde_json::from_str(&c.get_job(&job.id).unwrap().result_json.unwrap()).unwrap();
        let temp_id = result["temporary_agent"].as_str().unwrap();
        assert!(c.list_memory(temp_id, 100).unwrap().is_empty());
    }
    #[test]
    fn cascade_cancellation_reaches_descendants() {
        let c = core();
        let parent = c.enqueue_job("echo", "{}", None, None).unwrap();
        let child = c.enqueue_job("echo", "{}", None, Some(&parent.id)).unwrap();
        let grandchild = c.enqueue_job("echo", "{}", None, Some(&child.id)).unwrap();
        c.cancel_job(&parent.id).unwrap();
        assert_eq!(c.get_job(&child.id).unwrap().state, "cancelled");
        assert_eq!(c.get_job(&grandchild.id).unwrap().state, "cancelled");
    }
    #[test]
    fn promotion_to_creator_memory_is_explicit_and_audited() {
        let c = core();
        let main = c.main_agent().unwrap();
        let job = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"keep this finding","memory_fate":"promote_to_creator"}"#,
                Some(&main.id),
                None,
            )
            .unwrap();
        c.run_next_job().unwrap();
        let result: serde_json::Value =
            serde_json::from_str(&c.get_job(&job.id).unwrap().result_json.unwrap()).unwrap();
        let temp_id = result["temporary_agent"].as_str().unwrap();
        assert!(c.list_memory(temp_id, 100).unwrap().is_empty());
        let main_mem = c.list_memory(&main.id, 100).unwrap();
        assert_eq!(main_mem.len(), 1);
        assert_eq!(main_mem[0].content, "keep this finding");
        assert!(main_mem[0].provenance_source.contains(temp_id));
        assert!(c
            .list_audit(100)
            .unwrap()
            .iter()
            .any(|e| e.action == "memory.promoted" && e.target == temp_id));
    }
    #[test]
    fn delegation_depth_limit_refused() {
        let c = core();
        let main = c.main_agent().unwrap();
        let mut parent = None;
        for i in 0..MAX_DELEGATION_DEPTH {
            let j = c
                .enqueue_job(
                    "delegate",
                    &format!(r#"{{"objective":"level {i}"}}"#),
                    Some(&main.id),
                    parent.as_deref(),
                )
                .unwrap();
            parent = Some(j.id);
        }
        let too_deep = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"too deep"}"#,
                Some(&main.id),
                parent.as_deref(),
            )
            .unwrap();
        let conn = c.conn.lock().unwrap();
        conn.execute(
            "UPDATE jobs SET state='done' WHERE id != ?1",
            params![too_deep.id],
        )
        .unwrap();
        drop(conn);
        c.run_next_job().unwrap();
        let failed = c.get_job(&too_deep.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert!(failed
            .failure_reason
            .unwrap()
            .contains("delegation_depth_exceeded"));
    }
    #[test]
    fn delegation_concurrency_limit_refused() {
        let c = core();
        let main = c.main_agent().unwrap();
        for i in 0..MAX_CONCURRENT_TEMPORARY {
            c.create_agent("temporary", &format!("t-{i}"), "tmp", "", "amber")
                .unwrap();
        }
        let job = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"overflow"}"#,
                Some(&main.id),
                None,
            )
            .unwrap();
        c.run_next_job().unwrap();
        let failed = c.get_job(&job.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert!(failed
            .failure_reason
            .unwrap()
            .contains("max_concurrent_temporary_exceeded"));
    }
    #[test]
    fn delegation_loop_detected_and_refused() {
        let c = core();
        let main = c.main_agent().unwrap();
        let first = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"repeat me"}"#,
                Some(&main.id),
                None,
            )
            .unwrap();
        let second = c
            .enqueue_job(
                "delegate",
                r#"{"objective":"repeat me"}"#,
                Some(&main.id),
                Some(&first.id),
            )
            .unwrap();
        c.run_next_job().unwrap();
        c.run_next_job().unwrap();
        let failed = c.get_job(&second.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert!(failed
            .failure_reason
            .unwrap()
            .contains("delegation_loop_detected"));
    }
    #[test]
    fn job_deadline_exceeded_is_cancelled() {
        let c = core();
        let past = (chrono::Utc::now() - chrono::Duration::seconds(10)).to_rfc3339();
        let job = c
            .enqueue_job_with_options("echo", "{}", None, None, None, Some(&past))
            .unwrap();
        assert!(c.run_next_job().unwrap());
        let done = c.get_job(&job.id).unwrap();
        assert_eq!(done.state, "cancelled");
        assert_eq!(done.failure_reason.as_deref(), Some("deadline_exceeded"));
    }
    #[test]
    fn job_budget_exceeded_fails_with_reason() {
        let c = core();
        let job = c
            .enqueue_job_with_options(
                "echo",
                "{}",
                None,
                None,
                Some(r#"{"max_calls":1,"used_calls":1}"#),
                None,
            )
            .unwrap();
        assert!(c.run_next_job().unwrap());
        let failed = c.get_job(&job.id).unwrap();
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.failure_reason.as_deref(), Some("budget_exceeded"));
        assert!(failed.result_json.unwrap().contains("partial"));
    }
    #[test]
    fn temporary_agent_promoted_to_permanent_keeps_id_and_is_audited() {
        let c = core();
        let temp = c
            .create_agent("temporary", "tmp-helper", "helper", "help", "amber")
            .unwrap();
        c.add_memory(&temp.id, "durable", "kept fact", "user", "test", "C1")
            .unwrap();
        c.disable_agent(&temp.id).unwrap();
        let promoted = c.promote_temporary_agent(&temp.id, Some("Helper")).unwrap();
        assert_eq!(promoted.id, temp.id);
        assert_eq!(promoted.kind, "permanent");
        assert_eq!(promoted.name, "Helper");
        assert!(promoted.disabled_at.is_none());
        assert_eq!(c.list_memory(&promoted.id, 10).unwrap().len(), 1);
        assert!(c
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|e| e.action == "agent.promoted" && e.target == temp.id));
    }
    #[test]
    fn message_above_max_confidentiality_refused() {
        let c = core();
        let main = c.main_agent().unwrap();
        let err = c
            .send_agent_message(&main.id, &main.id, "request", "C3", "C1", "top-secret-data")
            .unwrap_err();
        assert!(err.to_string().contains("confidentiality_exceeded"));
        let count: i64 = {
            let conn = c.conn.lock().unwrap();
            conn.query_row("SELECT COUNT(*) FROM agent_messages", [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count, 0);
        assert!(c
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|e| e.action == "message.refused_confidentiality"));
        let msg_id = c
            .send_agent_message(&main.id, &main.id, "notification", "C1", "C2", "ok-data")
            .unwrap();
        assert!(!msg_id.is_empty());
    }
}
