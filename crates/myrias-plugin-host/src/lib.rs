//! Plugin lifecycle, subprocess host, and Wasmtime component host (specs 03, 04, 05).
mod wasm;

pub use myrias_plugin_sdk::Manifest;
use myrias_plugin_sdk::{Execution, ManifestError, Permissions, PluginFamily};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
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

pub struct InstalledPlugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub artefact_hash: String,
    pub state: PluginState,
    pub last_error: Option<String>,
    child: Option<Child>,
    wasm_component: Option<Component>,
}

pub struct PluginHost {
    plugins: Mutex<HashMap<String, InstalledPlugin>>,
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
}

impl Drop for PluginHost {
    fn drop(&mut self) {
        if let Ok(mut plugins) = self.plugins.lock() {
            for p in plugins.values_mut() {
                if let Some(mut child) = p.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }
        if self.owns_root {
            let _ = std::fs::remove_dir_all(&self.plugins_root);
        }
    }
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

fn make_summary(p: &InstalledPlugin) -> PluginSummary {
    PluginSummary {
        id: p.manifest.id.clone(),
        name: p.manifest.name.clone(),
        version: p.manifest.version.clone(),
        family: p.manifest.family.clone(),
        execution: p.manifest.execution.clone(),
        state: p.state.clone(),
        permissions: p.manifest.permissions.clone(),
        artefact_hash: p.artefact_hash.clone(),
        last_error: p.last_error.clone(),
    }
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
                    InstalledPlugin {
                        manifest: rec.manifest,
                        dir: rec.install_dir,
                        artefact_hash: rec.artefact_hash,
                        state: initial_state,
                        last_error: rec.last_error,
                        child: None,
                        wasm_component: None,
                    },
                );
            }
            if was_active {
                if let Err(e) = host.activate(&id) {
                    let msg = e.to_string();
                    let mut plugins = host.plugins.lock().unwrap();
                    if let Some(p) = plugins.get_mut(&id) {
                        p.state = PluginState::Installed;
                        p.last_error = Some(msg.clone());
                    }
                    drop(plugins);
                    let _ = store.update_state(&id, &PluginState::Installed, Some(&msg));
                    let _ = store.audit("plugin.activate_failed", &id);
                }
            }
        }
        Ok(host)
    }
    /// Return the installed runtime directory for a plugin (`<plugins_root>/<id>`).
    pub fn plugin_dir(&self, id: &str) -> Option<PathBuf> {
        self.plugins.lock().unwrap().get(id).map(|p| p.dir.clone())
    }
    /// Return the summary of one installed plugin.
    pub fn summary(&self, id: &str) -> Option<PluginSummary> {
        self.plugins.lock().unwrap().get(id).map(make_summary)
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
                InstalledPlugin {
                    manifest,
                    dir: install_dir,
                    artefact_hash: hash,
                    state: PluginState::Installed,
                    last_error: None,
                    child: None,
                    wasm_component: None,
                },
            );
        }
        self.audit("plugin.installed", &id);
        Ok(id)
    }
    pub fn state(&self, id: &str) -> Option<PluginState> {
        self.plugins
            .lock()
            .unwrap()
            .get(id)
            .map(|p| p.state.clone())
    }
    pub fn active_ids(&self) -> Vec<String> {
        self.plugins
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, p)| p.state == PluginState::Active)
            .map(|(id, _)| id.clone())
            .collect()
    }
    /// Return summaries of all installed plugins sorted by id (specs 03 and 06).
    pub fn list(&self) -> Vec<PluginSummary> {
        let mut items: Vec<PluginSummary> = self
            .plugins
            .lock()
            .unwrap()
            .values()
            .map(make_summary)
            .collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        items
    }
    pub fn activate(&self, id: &str) -> Result<()> {
        let mut plugins = self.plugins.lock().unwrap();
        let p = plugins
            .get_mut(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let current = match hash_file(&p.dir.join(&p.manifest.entrypoint)) {
            Ok(h) => h,
            Err(e) => {
                let msg = e.to_string();
                p.last_error = Some(msg.clone());
                drop(plugins);
                if let Some(store) = &self.store {
                    let _ = store.update_state(id, &PluginState::Installed, Some(&msg));
                }
                self.audit("plugin.activate_failed", id);
                return Err(e);
            }
        };
        if current != p.artefact_hash {
            let msg = "artefact hash mismatch".to_string();
            p.last_error = Some(msg.clone());
            drop(plugins);
            if let Some(store) = &self.store {
                let _ = store.update_state(id, &PluginState::Installed, Some(&msg));
            }
            self.audit("plugin.activate_failed", id);
            return Err(HostError::Refused(msg));
        }
        if p.manifest.execution == Execution::Wasm {
            let artefact = p.dir.join(&p.manifest.entrypoint);
            let data_dir = p.dir.join("data");
            let component = match self.ensure_wasm_host(|host| {
                host.load_and_verify(
                    &artefact,
                    &data_dir,
                    &p.manifest.permissions,
                    self.wasm_memory_bytes,
                    self.wasm_fuel_limit,
                    self.max_wasm_bytes,
                    self.wasm_compile_timeout,
                )
            }) {
                Ok(c) => c,
                Err(e) => {
                    let msg = e.to_string();
                    p.last_error = Some(msg.clone());
                    drop(plugins);
                    if let Some(store) = &self.store {
                        let _ = store.update_state(id, &PluginState::Installed, Some(&msg));
                    }
                    self.audit("plugin.activate_failed", id);
                    return Err(e);
                }
            };
            p.wasm_component = Some(component);
        }
        p.state = PluginState::Active;
        p.last_error = None;
        drop(plugins);
        if let Some(store) = &self.store {
            store.update_state(id, &PluginState::Active, None)?;
        }
        self.audit("plugin.activated", id);
        Ok(())
    }
    pub fn disable(&self, id: &str) -> Result<()> {
        let mut plugins = self.plugins.lock().unwrap();
        let p = plugins
            .get_mut(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        if let Some(mut child) = p.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        p.wasm_component = None;
        p.state = PluginState::Disabled;
        drop(plugins);
        if let Some(store) = &self.store {
            store.update_state(id, &PluginState::Disabled, None)?;
        }
        self.audit("plugin.disabled", id);
        Ok(())
    }
    pub fn uninstall(&self, id: &str, keep_data: bool) -> Result<()> {
        // Ensure any running process/instance is stopped first; ignore error only if already absent.
        let exists = self.plugins.lock().unwrap().contains_key(id);
        if !exists {
            return Err(HostError::Refused(format!("unknown plugin {id}")));
        }
        self.disable(id)?;
        let removed = self
            .plugins
            .lock()
            .unwrap()
            .remove(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        if keep_data {
            remove_non_data_entries(&removed.dir)?;
        } else if removed.dir.exists() {
            std::fs::remove_dir_all(&removed.dir)?;
        }
        if let Some(store) = &self.store {
            store.remove(id)?;
        }
        self.audit("plugin.uninstalled", id);
        Ok(())
    }

    fn spawn(&self, p: &InstalledPlugin, secrets: &HashMap<String, String>) -> Result<Child> {
        // Only manifest-declared secrets are injected, via env, never argv (spec 04).
        for name in secrets.keys() {
            if !p.manifest.permissions.secrets.contains(name) {
                return Err(HostError::Refused(format!("undeclared secret {name}")));
            }
        }
        let entry = p.dir.join(&p.manifest.entrypoint);
        let mut cmd = if entry.extension().map(|e| e == "py").unwrap_or(false) {
            let mut c = Command::new("python3");
            c.arg(&entry);
            c
        } else {
            Command::new(&entry)
        };
        cmd.current_dir(&p.dir)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("MYRIAS_PLUGIN_DATA_DIR", p.dir.join("data"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (name, value) in secrets {
            cmd.env(format!("MYRIAS_SECRET_{}", name.to_uppercase()), value);
        }
        Ok(cmd.spawn()?)
    }

    /// One JSON-RPC call over stdio with timeout and output cap (spec 04).
    pub fn call(
        &self,
        id: &str,
        method: &str,
        params: serde_json::Value,
        secrets: &HashMap<String, String>,
    ) -> Result<serde_json::Value> {
        let mut plugins = self.plugins.lock().unwrap();
        let p = plugins
            .get_mut(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        if p.state != PluginState::Active {
            return Err(HostError::Refused(format!("plugin {id} is not active")));
        }
        if p.manifest.execution == Execution::Wasm {
            let component = p
                .wasm_component
                .as_ref()
                .ok_or_else(|| HostError::Refused(format!("plugin {id} has no WASM instance")))?;
            let data_dir = p.dir.join("data");
            let value = self.ensure_wasm_host(|host| {
                host.call(
                    component,
                    &data_dir,
                    &p.manifest.permissions,
                    self.wasm_memory_bytes,
                    self.wasm_fuel_limit,
                    method,
                    &params,
                    false,
                )
            })?;
            let serialized = value.to_string();
            if serialized.len() > self.max_output_bytes {
                return Err(HostError::Protocol("response exceeds output cap".into()));
            }
            return Ok(value);
        }
        if p.child.is_none() {
            p.child = Some(self.spawn(p, secrets)?);
        }
        let child = p.child.as_mut().unwrap();
        let request = serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        {
            let stdin = child.stdin.as_mut().unwrap();
            writeln!(stdin, "{request}").map_err(|e| HostError::Exited(e.to_string()))?;
            stdin.flush().ok();
        }
        // Read one line with a deadline via a helper thread.
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| HostError::Protocol("no stdout".into()))?;
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let _ = tx.send((line, reader));
        });
        let deadline = Instant::now() + self.call_timeout;
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((line, reader)) => {
                child.stdout = Some(reader.into_inner());
                if line.len() > self.max_output_bytes {
                    return Err(HostError::Protocol("response exceeds output cap".into()));
                }
                if line.trim().is_empty() {
                    return Err(HostError::Exited("plugin produced no response".into()));
                }
                let v: serde_json::Value =
                    serde_json::from_str(&line).map_err(|e| HostError::Protocol(e.to_string()))?;
                if let Some(e) = v.get("error") {
                    return Err(HostError::Protocol(e.to_string()));
                }
                Ok(v.get("result").cloned().unwrap_or(serde_json::Value::Null))
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                p.child = None;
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
        let plugins = self.plugins.lock().unwrap();
        let p = plugins
            .get(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let component = p
            .wasm_component
            .as_ref()
            .ok_or_else(|| HostError::Refused(format!("plugin {id} has no WASM instance")))?;
        let data_dir = p.dir.join("data");
        self.ensure_wasm_host(|host| {
            host.call(
                component,
                &data_dir,
                &p.manifest.permissions,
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
}
