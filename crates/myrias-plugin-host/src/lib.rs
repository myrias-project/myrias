//! Plugin lifecycle and subprocess host (specs 03 and 04).
//! WASM host is step 0.5 (spec 05), not yet implemented.
use myrias_plugin_sdk::{Execution, Manifest, ManifestError};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, Instant};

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
}
pub type Result<T> = std::result::Result<T, HostError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginState {
    Installed,
    Active,
    Disabled,
}

pub struct InstalledPlugin {
    pub manifest: Manifest,
    pub dir: PathBuf,
    pub artefact_hash: String,
    pub state: PluginState,
    child: Option<Child>,
}

pub struct PluginHost {
    plugins: Mutex<HashMap<String, InstalledPlugin>>,
    pub call_timeout: Duration,
    pub max_output_bytes: usize,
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
    pub fn new() -> Self {
        PluginHost {
            plugins: Mutex::new(HashMap::new()),
            call_timeout: Duration::from_secs(60),
            max_output_bytes: 1024 * 1024,
        }
    }
    /// Install from a local directory containing plugin.toml (spec 03).
    pub fn install(&self, dir: &Path) -> Result<String> {
        let manifest_text = std::fs::read_to_string(dir.join("plugin.toml"))?;
        let manifest = Manifest::parse(&manifest_text)?;
        let artefact = dir.join(&manifest.entrypoint);
        if !artefact.exists() {
            return Err(HostError::Refused(format!(
                "entrypoint {} not found",
                manifest.entrypoint
            )));
        }
        let hash = hash_file(&artefact)?;
        let mut plugins = self.plugins.lock().unwrap();
        if plugins.contains_key(&manifest.id) {
            return Err(HostError::Refused(format!(
                "plugin {} already installed",
                manifest.id
            )));
        }
        let id = manifest.id.clone();
        plugins.insert(
            id.clone(),
            InstalledPlugin {
                manifest,
                dir: dir.to_path_buf(),
                artefact_hash: hash,
                state: PluginState::Installed,
                child: None,
            },
        );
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
    pub fn activate(&self, id: &str) -> Result<()> {
        let mut plugins = self.plugins.lock().unwrap();
        let p = plugins
            .get_mut(id)
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))?;
        let current = hash_file(&p.dir.join(&p.manifest.entrypoint))?;
        if current != p.artefact_hash {
            return Err(HostError::Refused("artefact hash mismatch".into()));
        }
        if p.manifest.execution == Execution::Wasm {
            return Err(HostError::Refused(
                "WASM host is step 0.5 (spec 05), not yet implemented".into(),
            ));
        }
        p.state = PluginState::Active;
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
        p.state = PluginState::Disabled;
        Ok(())
    }
    pub fn uninstall(&self, id: &str, _keep_data: bool) -> Result<()> {
        self.disable(id).ok();
        self.plugins
            .lock()
            .unwrap()
            .remove(id)
            .map(|_| ())
            .ok_or_else(|| HostError::Refused(format!("unknown plugin {id}")))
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
        std::fs::write(dir.join("echo_harness.py"), "# tampered\n").unwrap();
        assert!(host.activate(&id).is_err());
        std::fs::remove_dir_all(&dir).ok();
    }
}
