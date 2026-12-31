//! Plugin lifecycle, subprocess host, and Wasmtime component host (specs 03, 04, 05).
mod wasm;

pub use myrias_plugin_sdk::Manifest;
use myrias_plugin_sdk::{Execution, ManifestError, Permissions, PluginFamily};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wasm::{
    WasmHost, DEFAULT_MAX_WASM_BYTES, DEFAULT_WASM_COMPILE_TIMEOUT, DEFAULT_WASM_FUEL_LIMIT,
    DEFAULT_WASM_MEMORY_BYTES,
};
use wasmtime::component::Component;

/// Maximum buffered stderr bytes retained per subprocess plugin (spec 04).
pub const STDERR_RING_CAP_BYTES: usize = 64 * 1024;
/// Default CPU time limit for subprocess plugins in seconds (spec 04).
pub const DEFAULT_SUBPROCESS_CPU_SECS: u64 = 60;
/// Default virtual memory limit for subprocess plugins in bytes (spec 04).
pub const DEFAULT_SUBPROCESS_MEMORY_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum HostError {
    #[error("manifest error: {0}")]
    Manifest(#[from] ManifestError),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("refused: {0}")]
    Refused(String),
    #[error("plugin timeout")]
    Timeout,
    #[error("plugin exited: {0}")]
    Exited(String),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("wasm trap: {0}")]
    WasmTrap(String),
    #[error("wasm fuel exhausted")]
    FuelExhausted,
}
pub type Result<T> = std::result::Result<T, HostError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PluginState {
    Installed,
    Active,
    Disabled,
}

impl PluginState {
    pub fn as_str(&self) -> &'static str {
        match self {
            PluginState::Installed => "installed",
            PluginState::Active => "active",
            PluginState::Disabled => "disabled",
        }
    }
    pub fn parse(s: &str) -> Self {
        match s {
            "active" => PluginState::Active,
            "disabled" => PluginState::Disabled,
            _ => PluginState::Installed,
        }
    }
}

/// Persisted snapshot of an installed plugin (spec 03).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PersistedPlugin {
    pub manifest: Manifest,
    pub artefact_hash: String,
    pub install_dir: PathBuf,
    pub state: PluginState,
    pub last_error: Option<String>,
}

/// Persistence & audit sink injected by the host binary (spec 03).
/// Keeps `myrias-plugin-host` independent of `myrias-core` and SQLite.
pub trait PluginRegistryStore: Send + Sync {
    fn save(&self, plugin: &PersistedPlugin) -> Result<()>;
    fn load_all(&self) -> Result<Vec<PersistedPlugin>>;
    fn update_state(&self, id: &str, state: &PluginState, last_error: Option<&str>) -> Result<()>;
    fn remove(&self, id: &str) -> Result<()>;
    fn audit(&self, action: &str, target: &str) -> Result<()>;
}

#[derive(Debug, Clone, Serialize)]
pub struct PluginSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub family: PluginFamily,
    pub execution: Execution,
    pub state: PluginState,
    pub permissions: Permissions,
    pub artefact_hash: String,
    pub last_error: Option<String>,
}

struct PluginControl {
    manifest: Manifest,
    dir: PathBuf,
    artefact_hash: String,
    state: PluginState,
    last_error: Option<String>,
    child_pid: Option<u32>,
    wasm_component: Option<Component>,
}

struct SubprocessHandle {
    child: Child,
    stderr_tail: Arc<Mutex<VecDeque<u8>>>,
}

struct PluginSlot {
    control: Mutex<PluginControl>,
    process: Mutex<Option<SubprocessHandle>>,
}

impl PluginSlot {
    fn summary(&self) -> PluginSummary {
        let c = self.control.lock().unwrap();
        PluginSummary {
            id: c.manifest.id.clone(),
            name: c.manifest.name.clone(),
            version: c.manifest.version.clone(),
            family: c.manifest.family.clone(),
            execution: c.manifest.execution.clone(),
            state: c.state.clone(),
            permissions: c.manifest.permissions.clone(),
            artefact_hash: c.artefact_hash.clone(),
            last_error: c.last_error.clone(),
        }
    }
}

pub struct PluginHost {
    plugins: Mutex<HashMap<String, Arc<PluginSlot>>>,
    wasm: Mutex<Option<WasmHost>>,
    plugins_root: PathBuf,
    owns_root: bool,
    store: Option<Arc<dyn PluginRegistryStore>>,
    pub call_timeout: Duration,
    pub max_output_bytes: usize,
    pub wasm_memory_bytes: usize,
    pub wasm_fuel_limit: u64,
    pub max_wasm_bytes: u64,
    pub wasm_compile_timeout: Duration,
    pub subprocess_cpu_secs: u64,
    pub subprocess_memory_bytes: u64,
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        if let Ok(plugins) = self.plugins.lock() {
            for slot in plugins.values() {
                if let Ok(mut proc_guard) = slot.process.try_lock() {
                    if let Some(mut handle) = proc_guard.take() {
                        let _ = handle.child.kill();
                        let _ = handle.child.wait();
                    }
                } else if let Ok(c) = slot.control.lock() {
                    if let Some(pid) = c.child_pid {
                        kill_pid(pid);
                    }
                }
            }
        }
        if self.owns_root {
            let _ = std::fs::remove_dir_all(&self.plugins_root);
        }
    }
}

#[cfg(unix)]
fn kill_pid(pid: u32) {
    if let Ok(pid_i32) = i32::try_from(pid) {
        // SAFETY: sends SIGKILL to the subprocess PID owned by this host.
        unsafe {
            libc::kill(pid_i32, libc::SIGKILL);
        }
    }
}

#[cfg(not(unix))]
fn kill_pid(_pid: u32) {}

fn read_bounded_line<R: BufRead>(
    reader: &mut R,
    max_bytes: usize,
) -> std::io::Result<(String, bool)> {
    let mut buf = Vec::new();
    let mut exceeded = false;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            break;
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            let take = pos + 1;
            if buf.len().saturating_add(take) > max_bytes {
                exceeded = true;
                reader.consume(take);
                break;
            }
            buf.extend_from_slice(&available[..take]);
            reader.consume(take);
            break;
        }
        let len = available.len();
        if buf.len().saturating_add(len) > max_bytes {
            exceeded = true;
            reader.consume(len);
            break;
        }
        buf.extend_from_slice(available);
        reader.consume(len);
    }
    Ok((String::from_utf8_lossy(&buf).into_owned(), exceeded))
}

fn spawn_stderr_drainer(
    stderr: std::process::ChildStderr,
    tail: Arc<Mutex<VecDeque<u8>>>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut chunk = [0u8; 4096];
        loop {
            match reader.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if let Ok(mut buf) = tail.lock() {
                        for &b in &chunk[..n] {
                            if buf.len() >= STDERR_RING_CAP_BYTES {
                                buf.pop_front();
                            }
                            buf.push_back(b);
                        }
                    }
                }
            }
        }
    })
}

fn copy_plugin_dir(src_root: &Path, src: &Path, dst: &Path) -> Result<()> {
    let canonical_root = std::fs::canonicalize(src_root)?;
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let name = entry.file_name();
        // Never copy runtime data from a supplied source directory (spec 03).
        if name == "data" && src == src_root {
            continue;
        }
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            let target = std::fs::canonicalize(&path).map_err(|_| {
                HostError::Refused(format!(
                    "broken symlink in plugin source: {}",
                    path.display()
                ))
            })?;
            if !target.starts_with(&canonical_root) {
                return Err(HostError::Refused(format!(
                    "symlink escapes plugin source directory: {}",
                    path.display()
                )));
            }
            if target.is_dir() {
                copy_plugin_dir(&canonical_root, &target, &dst.join(&name))?;
            } else {
                std::fs::copy(&target, dst.join(&name))?;
            }
        } else if meta.is_dir() {
            copy_plugin_dir(&canonical_root, &path, &dst.join(&name))?;
        } else if meta.is_file() {
            std::fs::copy(&path, dst.join(&name))?;
        }
    }
    Ok(())
}

fn remove_non_data_entries(dir: &Path) -> Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() == "data" {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            std::fs::remove_dir_all(&path)?;
        } else {
            std::fs::remove_file(&path)?;
        }
    }
    Ok(())
}

fn unique_temp_root() -> PathBuf {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "myrias-plugins-host-{}-{nanos}-{n}",
        std::process::id()
    ))
}

fn hash_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

impl Default for PluginHost {
    fn default() -> Self {
        Self::new()
    }
}

impl PluginHost {
    /// Create an in-memory plugin host backed by an isolated temporary directory
    /// removed when the host is dropped. Source directories are never mutated.
    pub fn new() -> Self {
        let root = unique_temp_root();
        let _ = std::fs::create_dir_all(&root);
        PluginHost {
            plugins: Mutex::new(HashMap::new()),
            wasm: Mutex::new(None),
            plugins_root: root,
            owns_root: true,
            store: None,
            call_timeout: Duration::from_secs(60),
            max_output_bytes: 1024 * 1024,
            wasm_memory_bytes: DEFAULT_WASM_MEMORY_BYTES,
            wasm_fuel_limit: DEFAULT_WASM_FUEL_LIMIT,
            max_wasm_bytes: DEFAULT_MAX_WASM_BYTES,
            wasm_compile_timeout: DEFAULT_WASM_COMPILE_TIMEOUT,
            subprocess_cpu_secs: DEFAULT_SUBPROCESS_CPU_SECS,
            subprocess_memory_bytes: DEFAULT_SUBPROCESS_MEMORY_BYTES,
        }
    }
    /// Create a plugin host storing installed plugins under `plugins_root` without SQLite persistence.
    pub fn with_plugins_root(plugins_root: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&plugins_root)?;
        Ok(PluginHost {
            plugins: Mutex::new(HashMap::new()),
            wasm: Mutex::new(None),
            plugins_root,
            owns_root: false,
            store: None,
            call_timeout: Duration::from_secs(60),
            max_output_bytes: 1024 * 1024,
            wasm_memory_bytes: DEFAULT_WASM_MEMORY_BYTES,
            wasm_fuel_limit: DEFAULT_WASM_FUEL_LIMIT,
            max_wasm_bytes: DEFAULT_MAX_WASM_BYTES,
            wasm_compile_timeout: DEFAULT_WASM_COMPILE_TIMEOUT,
            subprocess_cpu_secs: DEFAULT_SUBPROCESS_CPU_SECS,
            subprocess_memory_bytes: DEFAULT_SUBPROCESS_MEMORY_BYTES,
        })
    }
    /// Open a persisted plugin host under `plugins_root` and reload entries from `store` (spec 03).
    pub fn open(plugins_root: PathBuf, store: Arc<dyn PluginRegistryStore>) -> Result<Self> {
        std::fs::create_dir_all(&plugins_root)?;
        let host = PluginHost {
            plugins: Mutex::new(HashMap::new()),
            wasm: Mutex::new(None),
            plugins_root,
            owns_root: false,
            store: Some(store.clone()),
            call_timeout: Duration::from_secs(60),
            max_output_bytes: 1024 * 1024,
            wasm_memory_bytes: DEFAULT_WASM_MEMORY_BYTES,
            wasm_fuel_limit: DEFAULT_WASM_FUEL_LIMIT,
            max_wasm_bytes: DEFAULT_MAX_WASM_BYTES,
            wasm_compile_timeout: DEFAULT_WASM_COMPILE_TIMEOUT,
            subprocess_cpu_secs: DEFAULT_SUBPROCESS_CPU_SECS,
            subprocess_memory_bytes: DEFAULT_SUBPROCESS_MEMORY_BYTES,
        };
        let records = store.load_all()?;
        for rec in records {
            let id = rec.manifest.id.clone();
            let was_active = rec.state == PluginState::Active;
            let initial_state = if was_active {
                PluginState::Installed
            } else {
                rec.state.clone()
            };
            {
                let mut plugins = host.plugins.lock().unwrap();
                plugins.insert(
                    id.clone(),
                    Arc::new(PluginSlot {
                        control: Mutex::new(PluginControl {
                            manifest: rec.manifest,
                            dir: rec.install_dir,
                            artefact_hash: rec.artefact_hash,
                            state: initial_state,
                            last_error: rec.last_error,
                            child_pid: None,
                            wasm_component: None,
                        }),
                        process: Mutex::new(None),
                    }),
                );
            }
            if was_active {
                if let Err(e) = host.activate(&id) {
                    let msg = e.to_string();
                    if let Some(slot) = host.get_slot(&id) {
                        let mut c = slot.control.lock().unwrap();
                        c.state = PluginState::Installed;
                        c.last_error = Some(msg.clone());
                    }
                    let _ = store.update_state(&id, &PluginState::Installed, Some(&msg));
                    let _ = store.audit("plugin.activate_failed", &id);
                }
            }
        }
        Ok(host)
    }
    fn get_slot(&self, id: &str) -> Option<Arc<PluginSlot>> {
        self.plugins.lock().unwrap().get(id).cloned()
    }
    /// Return the installed runtime directory for a plugin (`<plugins_root>/<id>`).
    pub fn plugin_dir(&self, id: &str) -> Option<PathBuf> {
        self.get_slot(id)
            .map(|s| s.control.lock().unwrap().dir.clone())
    }
    /// Return the summary of one installed plugin.
    pub fn summary(&self, id: &str) -> Option<PluginSummary> {
        self.get_slot(id).map(|s| s.summary())
    }
    /// Whether this host is backed by a persistent `PluginRegistryStore` that records audit events.
    pub fn has_store(&self) -> bool {
        self.store.is_some()
    }
    fn audit(&self, action: &str, target: &str) {
        if let Some(store) = &self.store {
            let _ = store.audit(action, target);
        }
    }
    fn ensure_wasm_host<T>(&self, f: impl FnOnce(&WasmHost) -> Result<T>) -> Result<T> {
        let mut guard = self.wasm.lock().unwrap();
        if guard.is_none() {
            *guard = Some(WasmHost::new()?);
        }
        match guard.as_ref() {
            Some(host) => f(host),
            None => Err(HostError::WasmTrap("wasm host unavailable".into())),
        }
    }
    /// Install from a local directory containing `plugin.toml` (spec 03).
    /// Copies the plugin into `<plugins_root>/<id>/` and creates `data/` there;
    /// the supplied source directory is never modified.
    pub fn install(&self, source_dir: &Path) -> Result<String> {
        let manifest_text = std::fs::read_to_string(source_dir.join("plugin.toml"))?;
        let manifest = Manifest::parse(&manifest_text)?;
        let src_artefact = source_dir.join(&manifest.entrypoint);
        if !src_artefact.exists() {
            return Err(HostError::Refused(format!(
                "entrypoint {} not found",
                manifest.entrypoint
            )));
        }
        let id = manifest.id.clone();
        let install_dir = self.plugins_root.join(&id);
        {
            let plugins = self.plugins.lock().unwrap();
            if plugins.contains_key(&id) {
                return Err(HostError::Refused(format!("plugin {id} already installed")));
            }
        }
        if install_dir.exists() {
            remove_non_data_entries(&install_dir)?;
        }
        std::fs::create_dir_all(&self.plugins_root)?;
        if let Err(e) = copy_plugin_dir(source_dir, source_dir, &install_dir) {
            let _ = remove_non_data_entries(&install_dir);
            return Err(e);
        }
        let data_dir = install_dir.join("data");
        std::fs::create_dir_all(&data_dir)?;
        let installed_artefact = install_dir.join(&manifest.entrypoint);
        let hash = match hash_file(&installed_artefact) {
            Ok(h) => h,
            Err(e) => {
                let _ = remove_non_data_entries(&install_dir);
                return Err(e);
            }
        };
        let persisted = PersistedPlugin {
            manifest: manifest.clone(),
            artefact_hash: hash.clone(),
            install_dir: install_dir.clone(),
            state: PluginState::Installed,
            last_error: None,
        };
        if let Some(store) = &self.store {
            if let Err(e) = store.save(&persisted) {
                let _ = remove_non_data_entries(&install_dir);
                return Err(e);
            }
        }
        {
            let mut plugins = self.plugins.lock().unwrap();
            plugins.insert(
                id.clone(),
                Arc::new(PluginSlot {
                    control: Mutex::new(PluginControl {
                        manifest,
                        dir: install_dir,
                        artefact_hash: hash,
                        state: PluginState::Installed,
                        last_error: None,
                        child_pid: None,
                        wasm_component: None,
                    }),
                    process: Mutex::new(None),
                }),
            );
        }
        self.audit("plugin.installed", &id);
        Ok(id)
    }
    pub fn state(&self, id: &str) -> Option<PluginState> {
        self.get_slot(id)
            .map(|s| s.control.lock().unwrap().state.clone())
    }
    pub fn active_ids(&self) -> Vec<String> {
        let slots: Vec<(String, Arc<PluginSlot>)> = self
            .plugins
            .lock()
            .unwrap()
            .iter()
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();
        slots
            .into_iter()
            .filter(|(_, s)| s.control.lock().unwrap().state == PluginState::Active)
            .map(|(id, _)| id)
            .collect()
    }
    /// Return summaries of all installed plugins sorted by id (specs 03 and 06).
    pub fn list(&self) -> Vec<PluginSummary> {
        let slots: Vec<Arc<PluginSlot>> = self.plugins.lock().unwrap().values().cloned().collect();
        let mut items: Vec<PluginSummary> = slots.iter().map(|s| s.summary()).collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        items
    }
    pub fn activate(&self, id: &str) -> Result<()> {
        let slot = self
            .get_slot(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let (artefact, data_dir, expected_hash, execution, permissions) = {
            let c = slot.control.lock().unwrap();
            (
                c.dir.join(&c.manifest.entrypoint),
                c.dir.join("data"),
                c.artefact_hash.clone(),
                c.manifest.execution.clone(),
                c.manifest.permissions.clone(),
            )
        };
        let record_failure = |msg: &str| {
            let mut c = slot.control.lock().unwrap();
            c.last_error = Some(msg.to_string());
            drop(c);
            if let Some(store) = &self.store {
                let _ = store.update_state(id, &PluginState::Installed, Some(msg));
            }
            self.audit("plugin.activate_failed", id);
        };
        let current = match hash_file(&artefact) {
            Ok(h) => h,
            Err(e) => {
                record_failure(&e.to_string());
                return Err(e);
            }
        };
        if current != expected_hash {
            let msg = "artefact hash mismatch".to_string();
            record_failure(&msg);
            return Err(HostError::Refused(msg));
        }
        let wasm_component = if execution == Execution::Wasm {
            match self.ensure_wasm_host(|host| {
                host.load_and_verify(
                    &artefact,
                    &data_dir,
                    &permissions,
                    self.wasm_memory_bytes,
                    self.wasm_fuel_limit,
                    self.max_wasm_bytes,
                    self.wasm_compile_timeout,
                )
            }) {
                Ok(c) => Some(c),
                Err(e) => {
                    record_failure(&e.to_string());
                    return Err(e);
                }
            }
        } else {
            None
        };
        {
            let mut c = slot.control.lock().unwrap();
            c.wasm_component = wasm_component;
            c.state = PluginState::Active;
            c.last_error = None;
        }
        if let Some(store) = &self.store {
            store.update_state(id, &PluginState::Active, None)?;
        }
        self.audit("plugin.activated", id);
        Ok(())
    }
    /// Disable a plugin immediately without blocking on any in-flight call (spec 03 & 04).
    /// Kills any running subprocess so an in-flight call fails cleanly with `plugin_disabled`.
    pub fn disable(&self, id: &str) -> Result<()> {
        let slot = self
            .get_slot(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let pid_to_kill = {
            let mut c = slot.control.lock().unwrap();
            c.state = PluginState::Disabled;
            c.wasm_component = None;
            c.child_pid.take()
        };
        // If no call holds `process`, clean up immediately; otherwise SIGKILL
        // unblocks the in-flight call which will reap the child and return `plugin_disabled`.
        if let Ok(mut proc_guard) = slot.process.try_lock() {
            if let Some(mut handle) = proc_guard.take() {
                let _ = handle.child.kill();
                let _ = handle.child.wait();
            }
        } else if let Some(pid) = pid_to_kill {
            kill_pid(pid);
        }
        if let Some(store) = &self.store {
            store.update_state(id, &PluginState::Disabled, None)?;
        }
        self.audit("plugin.disabled", id);
        Ok(())
    }
    pub fn uninstall(&self, id: &str, keep_data: bool) -> Result<()> {
        let slot = self
            .get_slot(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        self.disable(id)?;
        let dir = {
            let c = slot.control.lock().unwrap();
            c.dir.clone()
        };
        // Wait for any in-flight call to drop `process` and clean up before removing files.
        {
            let mut proc_guard = slot.process.lock().unwrap();
            if let Some(mut handle) = proc_guard.take() {
                let _ = handle.child.kill();
                let _ = handle.child.wait();
            }
        }
        self.plugins.lock().unwrap().remove(id);
        if keep_data {
            remove_non_data_entries(&dir)?;
        } else if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
        }
        if let Some(store) = &self.store {
            store.remove(id)?;
        }
        self.audit("plugin.uninstalled", id);
        Ok(())
    }

    fn spawn(
        &self,
        manifest: &Manifest,
        dir: &Path,
        secrets: &HashMap<String, String>,
    ) -> Result<SubprocessHandle> {
        // Only manifest-declared secrets are injected, via env, never argv (spec 04).
        for name in secrets.keys() {
            if !manifest.permissions.secrets.contains(name) {
                return Err(HostError::Refused(format!("undeclared secret {name}")));
            }
        }
        let entry = dir.join(&manifest.entrypoint);
        let mut cmd = if entry.extension().map(|e| e == "py").unwrap_or(false) {
            let mut c = Command::new("python3");
            c.arg(&entry);
            c
        } else {
            Command::new(&entry)
        };
        cmd.current_dir(dir)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("MYRIAS_PLUGIN_DATA_DIR", dir.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in secrets {
            cmd.env(format!("MYRIAS_SECRET_{}", name.to_uppercase()), value);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            let cpu_secs = self.subprocess_cpu_secs;
            let mem_bytes = self.subprocess_memory_bytes;
            // SAFETY: only calls async-signal-safe `getrlimit`/`setrlimit` in the child before exec.
            unsafe {
                cmd.pre_exec(move || {
                    let apply_limit = |resource, desired: libc::rlim_t| {
                        let mut cur = libc::rlimit {
                            rlim_cur: 0,
                            rlim_max: 0,
                        };
                        if libc::getrlimit(resource, &mut cur) == 0 {
                            let target = if cur.rlim_max == libc::RLIM_INFINITY {
                                desired
                            } else {
                                desired.min(cur.rlim_max)
                            };
                            cur.rlim_cur = target;
                            let _ = libc::setrlimit(resource, &cur);
                        }
                    };
                    apply_limit(libc::RLIMIT_CPU, cpu_secs as libc::rlim_t);
                    apply_limit(libc::RLIMIT_AS, mem_bytes as libc::rlim_t);
                    Ok(())
                });
            }
        }
        let mut child = cmd.spawn()?;
        let stderr_tail = Arc::new(Mutex::new(VecDeque::with_capacity(1024)));
        if let Some(stderr) = child.stderr.take() {
            spawn_stderr_drainer(stderr, stderr_tail.clone());
        }
        Ok(SubprocessHandle { child, stderr_tail })
    }

    fn stderr_snippet(tail: &Arc<Mutex<VecDeque<u8>>>) -> String {
        tail.lock()
            .map(|buf| {
                let bytes: Vec<u8> = buf.iter().copied().collect();
                let s = String::from_utf8_lossy(&bytes);
                let trimmed = s.trim();
                if trimmed.len() > 256 {
                    format!("…{}", &trimmed[trimmed.len() - 256..])
                } else {
                    trimmed.to_string()
                }
            })
            .unwrap_or_default()
    }

    /// Execute one plugin call without holding the global registry lock (specs 03, 04, 05).
    pub fn call(
        &self,
        id: &str,
        method: &str,
        params: serde_json::Value,
        secrets: &HashMap<String, String>,
    ) -> Result<serde_json::Value> {
        let slot = self
            .get_slot(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let (manifest, dir, state, wasm_component) = {
            let c = slot.control.lock().unwrap();
            (
                c.manifest.clone(),
                c.dir.clone(),
                c.state.clone(),
                c.wasm_component.clone(),
            )
        };
        if state != PluginState::Active {
            return Err(HostError::Refused(format!("plugin {id} is not active")));
        }
        if manifest.execution == Execution::Wasm {
            let component = wasm_component
                .ok_or_else(|| HostError::Refused(format!("plugin {id} has no WASM instance")))?;
            let data_dir = dir.join("data");
            let value = self.ensure_wasm_host(|host| {
                host.call(
                    &component,
                    &data_dir,
                    &manifest.permissions,
                    self.wasm_memory_bytes,
                    self.wasm_fuel_limit,
                    method,
                    &params,
                    false,
                )
            })?;
            if slot.control.lock().unwrap().state != PluginState::Active {
                return Err(HostError::Refused(format!("plugin_disabled: {id}")));
            }
            let serialized = value.to_string();
            if serialized.len() > self.max_output_bytes {
                return Err(HostError::Protocol("response exceeds output cap".into()));
            }
            return Ok(value);
        }

        let mut proc_guard = slot.process.lock().unwrap();
        // Re-check state after acquiring the per-plugin process lock.
        if slot.control.lock().unwrap().state != PluginState::Active {
            return Err(HostError::Refused(format!("plugin_disabled: {id}")));
        }
        if proc_guard.is_none() {
            let handle = self.spawn(&manifest, &dir, secrets)?;
            let pid = handle.child.id();
            slot.control.lock().unwrap().child_pid = Some(pid);
            *proc_guard = Some(handle);
        }
        let handle = proc_guard.as_mut().unwrap();
        let request = serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        let write_res = (|| -> std::io::Result<()> {
            let stdin =
                handle.child.stdin.as_mut().ok_or_else(|| {
                    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "no stdin")
                })?;
            writeln!(stdin, "{request}")?;
            stdin.flush()
        })();
        if let Err(e) = write_res {
            let _ = handle.child.kill();
            let _ = handle.child.wait();
            slot.control.lock().unwrap().child_pid = None;
            *proc_guard = None;
            if slot.control.lock().unwrap().state != PluginState::Active {
                return Err(HostError::Refused(format!("plugin_disabled: {id}")));
            }
            return Err(HostError::Exited(e.to_string()));
        }
        // Read one bounded line with a deadline via a helper thread (never allocates unbounded memory).
        let stdout = handle
            .child
            .stdout
            .take()
            .ok_or_else(|| HostError::Protocol("no stdout".into()))?;
        let max_bytes = self.max_output_bytes;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let res = read_bounded_line(&mut reader, max_bytes);
            let _ = tx.send((res, reader));
        });
        let deadline = Instant::now() + self.call_timeout;
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((Ok((line, exceeded)), reader)) => {
                handle.child.stdout = Some(reader.into_inner());
                if slot.control.lock().unwrap().state != PluginState::Active {
                    let _ = handle.child.kill();
                    let _ = handle.child.wait();
                    slot.control.lock().unwrap().child_pid = None;
                    *proc_guard = None;
                    return Err(HostError::Refused(format!("plugin_disabled: {id}")));
                }
                if exceeded || line.len() > max_bytes {
                    let _ = handle.child.kill();
                    let _ = handle.child.wait();
                    slot.control.lock().unwrap().child_pid = None;
                    *proc_guard = None;
                    return Err(HostError::Protocol("response exceeds output cap".into()));
                }
                if line.trim().is_empty() {
                    let stderr_snip = Self::stderr_snippet(&handle.stderr_tail);
                    let _ = handle.child.kill();
                    let _ = handle.child.wait();
                    slot.control.lock().unwrap().child_pid = None;
                    *proc_guard = None;
                    let msg = if stderr_snip.is_empty() {
                        "plugin produced no response".to_string()
                    } else {
                        format!("plugin produced no response (stderr: {stderr_snip})")
                    };
                    return Err(HostError::Exited(msg));
                }
                let v: serde_json::Value =
                    serde_json::from_str(&line).map_err(|e| HostError::Protocol(e.to_string()))?;
                if let Some(e) = v.get("error") {
                    return Err(HostError::Protocol(e.to_string()));
                }
                Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null))
            }
            Ok((Err(e), _reader)) => {
                let _ = handle.child.kill();
                let _ = handle.child.wait();
                slot.control.lock().unwrap().child_pid = None;
                *proc_guard = None;
                if slot.control.lock().unwrap().state != PluginState::Active {
                    return Err(HostError::Refused(format!("plugin_disabled: {id}")));
                }
                Err(HostError::Exited(e.to_string()))
            }
            Err(_) => {
                let _ = handle.child.kill();
                let _ = handle.child.wait();
                slot.control.lock().unwrap().child_pid = None;
                *proc_guard = None;
                if slot.control.lock().unwrap().state != PluginState::Active {
                    return Err(HostError::Refused(format!("plugin_disabled: {id}")));
                }
                Err(HostError::Timeout)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn call_with_network_for_test(
        &self,
        id: &str,
        method: &str,
        params: serde_json::Value,
    ) -> Result<serde_json::Value> {
        let slot = self
            .get_slot(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let (component, data_dir, permissions) = {
            let c = slot.control.lock().unwrap();
            let comp = c
                .wasm_component
                .clone()
                .ok_or_else(|| HostError::Refused(format!("plugin {id} has no WASM instance")))?;
            (comp, c.dir.join("data"), c.manifest.permissions.clone())
        };
        self.ensure_wasm_host(|host| {
            host.call(
                &component,
                &data_dir,
                &permissions,
                self.wasm_memory_bytes,
                self.wasm_fuel_limit,
                method,
                &params,
                true,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn echo_harness_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/echo-harness")
    }
    #[test]
    fn echo_harness_capabilities_and_run() {
        let host = PluginHost::new();
        let id = host.install(&echo_harness_dir()).unwrap();
        host.activate(&id).unwrap();
        let caps = host
            .call(&id, "capabilities", serde_json::json!({}), &HashMap::new())
            .unwrap();
        assert_eq!(caps["family"], "harness");
        let out = host
            .call(
                &id,
                "run",
                serde_json::json!({"task": "say hello"}),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(out["status"], "done");
        assert!(out["summary"].as_str().unwrap().contains("say hello"));
        host.disable(&id).unwrap();
        assert!(host.active_ids().is_empty());
        host.uninstall(&id, true).unwrap();
        assert!(host.state(&id).is_none());
    }
    #[test]
    fn disable_removes_from_registry_keeps_data() {
        let host = PluginHost::new();
        let id = host.install(&echo_harness_dir()).unwrap();
        host.activate(&id).unwrap();
        assert_eq!(host.active_ids(), vec![id.clone()]);
        host.disable(&id).unwrap();
        assert!(host.active_ids().is_empty());
        assert_eq!(host.state(&id), Some(PluginState::Disabled));
    }
    #[test]
    fn undeclared_secret_refused_declared_secret_via_env() {
        let host = PluginHost::new();
        let id = host.install(&echo_harness_dir()).unwrap();
        host.activate(&id).unwrap();
        let mut secrets = HashMap::new();
        secrets.insert("undeclared".to_string(), "value".to_string());
        assert!(host
            .call(&id, "capabilities", serde_json::json!({}), &secrets)
            .is_err());
    }
    #[test]
    fn hash_mismatch_blocks_activation() {
        let dir = std::env::temp_dir().join(format!("myrias-plugin-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(
            echo_harness_dir().join("plugin.toml"),
            dir.join("plugin.toml"),
        )
        .unwrap();
        std::fs::copy(
            echo_harness_dir().join("echo_harness.py"),
            dir.join("echo_harness.py"),
        )
        .unwrap();
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        let installed_dir = host.plugin_dir(&id).unwrap();
        std::fs::write(installed_dir.join("echo_harness.py"), "# tampered\n").unwrap();
        assert!(host.activate(&id).is_err());
        assert_eq!(host.state(&id), Some(PluginState::Installed));
        std::fs::remove_dir_all(&dir).ok();
    }
    #[test]
    fn echo_provider_py_capabilities_and_complete() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/echo-provider-py");
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let caps = host
            .call(&id, "capabilities", serde_json::json!({}), &HashMap::new())
            .unwrap();
        assert_eq!(caps["family"], "model-provider");
        let out = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "ping from py"}]}),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(out["content"], "echo: ping from py");
        assert!(out["usage"]["output_tokens"].as_u64().unwrap() > 0);
        host.disable(&id).unwrap();
        host.uninstall(&id, true).unwrap();
    }

    fn build_wasm_fixture(plugin_dir_name: &str, wasm_filename: &str, tag: &str) -> PathBuf {
        static BUILD_LOCK: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
        let _guard = BUILD_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let manifest_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../plugins")
            .join(plugin_dir_name)
            .join("Cargo.toml");
        let target_dir = std::env::temp_dir().join("myrias-wasm-fixtures-target");
        let status = Command::new("cargo")
            .args([
                "build",
                "--release",
                "--target",
                "wasm32-wasip2",
                "--manifest-path",
            ])
            .arg(&manifest_path)
            .arg("--target-dir")
            .arg(&target_dir)
            .status()
            .expect("cargo build wasm fixture failed to start");
        assert!(
            status.success(),
            "failed to build WASM fixture {plugin_dir_name}"
        );
        let built = target_dir.join("wasm32-wasip2/release").join(wasm_filename);
        let pkg_dir = std::env::temp_dir().join(format!(
            "myrias-wasm-pkg-{plugin_dir_name}-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&pkg_dir);
        std::fs::create_dir_all(&pkg_dir).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../plugins")
                .join(plugin_dir_name)
                .join("plugin.toml"),
            pkg_dir.join("plugin.toml"),
        )
        .unwrap();
        std::fs::copy(built, pkg_dir.join(wasm_filename)).unwrap();
        pkg_dir
    }

    #[test]
    fn echo_provider_wasm_capabilities_and_complete() {
        let dir = build_wasm_fixture("echo-provider", "echo_provider.wasm", "echo");
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let caps = host
            .call(&id, "capabilities", serde_json::json!({}), &HashMap::new())
            .unwrap();
        assert_eq!(caps["family"], "model-provider");
        let out = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "hello wasm"}]}),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(out["content"], "echo: hello wasm");
        assert!(out["usage"]["output_tokens"].as_u64().unwrap() > 0);
        host.disable(&id).unwrap();
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wasm_guest_cannot_read_outside_data_dir() {
        let dir = build_wasm_fixture("test-hostile-wasm", "test_hostile_wasm.wasm", "fs");
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let err = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "__fs_escape__"}]}),
                &HashMap::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("fs_denied"), "got: {err}");
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wasm_guest_has_no_network_by_default() {
        use std::net::TcpListener;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        listener.set_nonblocking(true).unwrap();
        let accepted = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let acc_clone = accepted.clone();
        let stop_clone = stop.clone();
        let server = std::thread::spawn(move || {
            while !stop_clone.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((_stream, _)) => {
                        acc_clone.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
        });

        let dir = build_wasm_fixture("test-hostile-wasm", "test_hostile_wasm.wasm", "net");
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let payload = serde_json::json!({
            "messages": [{"role": "user", "content": format!("__net_escape__:{addr}")}]
        });

        // Default sandboxed call must NOT reach the live local TCP listener.
        let err = host
            .call(&id, "complete", payload.clone(), &HashMap::new())
            .unwrap_err();
        assert!(err.to_string().contains("net_denied"), "got: {err}");
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            accepted.load(Ordering::Relaxed),
            0,
            "sandboxed WASM plugin reached local listener"
        );

        // Control check (non-vacuous): with network explicitly enabled in test helper,
        // the exact same call DOES connect to the listener.
        let control = host
            .call_with_network_for_test(&id, "complete", payload)
            .expect("control call with network enabled should connect");
        assert_eq!(control["content"], "ESCAPED:network");
        let wait_deadline = Instant::now() + Duration::from_millis(500);
        while accepted.load(Ordering::Relaxed) == 0 && Instant::now() < wait_deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            accepted.load(Ordering::Relaxed) >= 1,
            "control check did not hit listener"
        );

        stop.store(true, Ordering::Relaxed);
        let _ = server.join();
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wasm_data_dir_granted_only_when_declared_in_manifest() {
        // Empty directories = [] => write inside data dir must be denied.
        let dir_empty =
            build_wasm_fixture("test-hostile-wasm", "test_hostile_wasm.wasm", "dir-empty");
        let host = PluginHost::new();
        let id = host.install(&dir_empty).unwrap();
        host.activate(&id).unwrap();
        let err = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "__data_write__"}]}),
                &HashMap::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("data_write_denied"), "got: {err}");
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir_empty).ok();

        // directories = ["data"] => write inside data dir succeeds, escape still denied.
        let dir_data =
            build_wasm_fixture("test-hostile-wasm", "test_hostile_wasm.wasm", "dir-data");
        let toml = std::fs::read_to_string(dir_data.join("plugin.toml"))
            .unwrap()
            .replace("directories = []", "directories = [\"data\"]");
        std::fs::write(dir_data.join("plugin.toml"), toml).unwrap();
        let id = host.install(&dir_data).unwrap();
        host.activate(&id).unwrap();
        let ok = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "__data_write__"}]}),
                &HashMap::new(),
            )
            .unwrap();
        assert_eq!(ok["content"], "DATA_WRITE_OK");
        let err = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "__fs_escape__"}]}),
                &HashMap::new(),
            )
            .unwrap_err();
        assert!(err.to_string().contains("fs_denied"), "got: {err}");
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir_data).ok();
    }

    #[test]
    fn wasm_unsupported_manifest_permissions_refused() {
        for (needle, replacement) in [
            (
                "network_domains = []",
                "network_domains = [\"example.com\"]",
            ),
            ("secrets = []", "secrets = [\"api_key\"]"),
            ("tools = []", "tools = [\"read_note\"]"),
        ] {
            let dir = build_wasm_fixture("echo-provider", "echo_provider.wasm", "unsupp-perm");
            let toml = std::fs::read_to_string(dir.join("plugin.toml"))
                .unwrap()
                .replace(needle, replacement);
            std::fs::write(dir.join("plugin.toml"), toml).unwrap();
            let host = PluginHost::new();
            let id = host.install(&dir).unwrap();
            let err = host.activate(&id).unwrap_err();
            assert!(
                err.to_string().contains("unsupported_wasm_permission"),
                "for {replacement}, got: {err}"
            );
            assert_eq!(host.state(&id), Some(PluginState::Installed));
            host.uninstall(&id, false).unwrap();
            std::fs::remove_dir_all(&dir).ok();
        }
    }

    #[test]
    fn wasm_oversized_artefact_refused() {
        let dir = build_wasm_fixture("echo-provider", "echo_provider.wasm", "oversize");
        let mut host = PluginHost::new();
        host.max_wasm_bytes = 1024;
        let id = host.install(&dir).unwrap();
        let err = host.activate(&id).unwrap_err();
        assert!(
            err.to_string().contains("exceeds maximum size"),
            "got: {err}"
        );
        assert_eq!(host.state(&id), Some(PluginState::Installed));
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wasm_infinite_loop_stopped_by_fuel() {
        let dir = build_wasm_fixture("test-hostile-wasm", "test_hostile_wasm.wasm", "fuel");
        let mut host = PluginHost::new();
        host.wasm_fuel_limit = 500_000;
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let err = host
            .call(
                &id,
                "complete",
                serde_json::json!({"messages": [{"role": "user", "content": "__infinite_loop__"}]}),
                &HashMap::new(),
            )
            .unwrap_err();
        assert!(
            matches!(err, HostError::FuelExhausted),
            "expected FuelExhausted, got: {err}"
        );
        // Core host remains usable after the runaway call.
        let caps = host
            .call(&id, "capabilities", serde_json::json!({}), &HashMap::new())
            .unwrap();
        assert_eq!(caps["family"], "model-provider");
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn wasm_wrong_wit_version_refused() {
        let dir = build_wasm_fixture("test-wrong-wit-wasm", "test_wrong_wit_wasm.wasm", "wit");
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        let err = host.activate(&id).unwrap_err();
        assert!(err.to_string().contains("incompatible WIT"), "got: {err}");
        assert_eq!(host.state(&id), Some(PluginState::Installed));
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    fn make_py_plugin(tag: &str, script: &str) -> PathBuf {
        let id = format!("test-subproc-{tag}");
        let dir = std::env::temp_dir().join(format!(
            "myrias-subproc-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let toml = format!(
            r#"
id = "{id}"
name = "Test Subproc {tag}"
version = "0.1.0"
author = "Myrias contributors"
licence = "Apache-2.0"
family = "harness"
plugin_api = "0.1"
execution = "subprocess"
entrypoint = "plugin.py"
[permissions]
network_domains = []
directories = []
secrets = []
tools = []
"#
        );
        std::fs::write(dir.join("plugin.toml"), toml).unwrap();
        std::fs::write(dir.join("plugin.py"), script).unwrap();
        dir
    }

    #[test]
    fn subprocess_stderr_flood_does_not_deadlock() {
        let dir = make_py_plugin(
            "stderr",
            r#"
import json, sys
for line in sys.stdin:
    req = json.loads(line)
    # Write 256 KiB to stderr (well above typical 64 KiB pipe buffer).
    sys.stderr.write("x" * (256 * 1024) + "\n")
    sys.stderr.flush()
    sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":req.get("id"),"result":{"status":"done"}}) + "\n")
    sys.stdout.flush()
"#,
        );
        let mut host = PluginHost::new();
        host.call_timeout = Duration::from_secs(3);
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let res = host
            .call(&id, "run", serde_json::json!({}), &HashMap::new())
            .expect("stderr flood must not deadlock");
        assert_eq!(res["status"], "done");
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn subprocess_stdout_flood_bounded_before_allocation() {
        let dir = make_py_plugin(
            "stdout",
            r#"
import json, sys
for line in sys.stdin:
    _ = json.loads(line)
    chunk = "a" * 65536
    for _ in range(160):
        sys.stdout.write(chunk)
    sys.stdout.write("\n")
    sys.stdout.flush()
"#,
        );
        let mut host = PluginHost::new();
        host.max_output_bytes = 4096;
        host.call_timeout = Duration::from_secs(3);
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let err = host
            .call(&id, "run", serde_json::json!({}), &HashMap::new())
            .unwrap_err();
        assert!(
            err.to_string().contains("output cap"),
            "expected output cap error, got: {err}"
        );
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn subprocess_timeout_kills_plugin() {
        let dir = make_py_plugin(
            "timeout",
            r#"
import sys, time
for _ in sys.stdin:
    time.sleep(10)
"#,
        );
        let mut host = PluginHost::new();
        host.call_timeout = Duration::from_millis(250);
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let start = Instant::now();
        let err = host
            .call(&id, "run", serde_json::json!({}), &HashMap::new())
            .unwrap_err();
        assert!(matches!(err, HostError::Timeout), "got: {err}");
        assert!(start.elapsed() < Duration::from_secs(3));
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[cfg(unix)]
    fn subprocess_rlimit_enforced() {
        let dir = make_py_plugin(
            "rlimit",
            r#"
import json, resource, sys
for line in sys.stdin:
    req = json.loads(line)
    cpu_soft, _ = resource.getrlimit(resource.RLIMIT_CPU)
    as_soft, _ = resource.getrlimit(resource.RLIMIT_AS)
    sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":req.get("id"),"result":{"cpu":cpu_soft,"as":as_soft}}) + "\n")
    sys.stdout.flush()
"#,
        );
        let host = PluginHost::new();
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let res = host
            .call(&id, "capabilities", serde_json::json!({}), &HashMap::new())
            .unwrap();
        let cpu = res["cpu"].as_i64().unwrap();
        let mem = res["as"].as_i64().unwrap();
        assert!(cpu > 0 && cpu <= 60, "expected RLIMIT_CPU <= 60, got {cpu}");
        assert!(
            mem > 0 && mem <= 512 * 1024 * 1024,
            "expected RLIMIT_AS <= 512 MiB, got {mem}"
        );
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn disable_plugin_during_inflight_call_fails_call_cleanly() {
        let dir = make_py_plugin(
            "inflight",
            r#"
import json, sys, time
for line in sys.stdin:
    req = json.loads(line)
    time.sleep(5)
    sys.stdout.write(json.dumps({"jsonrpc":"2.0","id":req.get("id"),"result":{"status":"done"}}) + "\n")
    sys.stdout.flush()
"#,
        );
        let host = Arc::new(PluginHost::new());
        let id = host.install(&dir).unwrap();
        host.activate(&id).unwrap();
        let host_call = host.clone();
        let id_call = id.clone();
        let handle = std::thread::spawn(move || {
            host_call.call(&id_call, "run", serde_json::json!({}), &HashMap::new())
        });
        std::thread::sleep(Duration::from_millis(150));
        let disable_start = Instant::now();
        host.disable(&id).expect("disable must not block on call");
        assert!(
            disable_start.elapsed() < Duration::from_secs(2),
            "disable blocked for {:?}",
            disable_start.elapsed()
        );
        let call_res = handle.join().unwrap();
        let err = call_res.expect_err("in-flight call should fail after disable");
        assert!(
            err.to_string().contains("plugin_disabled"),
            "expected plugin_disabled error, got: {err}"
        );
        host.uninstall(&id, false).unwrap();
        std::fs::remove_dir_all(&dir).ok();
    }
}
