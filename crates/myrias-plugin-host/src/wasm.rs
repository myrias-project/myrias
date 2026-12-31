//! Wasmtime component-model host for `model-provider` plugins (spec 05).
use crate::{HostError, Result};
use myrias_plugin_sdk::Permissions;
use std::path::Path;
use std::sync::mpsc;
use std::time::Duration;
use wasmtime::component::{Component, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::{FsPerms, WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    path: "../../wit/model-provider.wit",
    world: "model-provider-plugin",
});

use exports::myrias::plugin::model_provider::{CompletionOptions, Message};

pub const DEFAULT_WASM_MEMORY_BYTES: usize = 64 * 1024 * 1024;
pub const DEFAULT_WASM_FUEL_LIMIT: u64 = 10_000_000;
pub const DEFAULT_MAX_WASM_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_WASM_COMPILE_TIMEOUT: Duration = Duration::from_secs(30);

struct HostState {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
}

impl WasiView for HostState {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView {
            ctx: &mut self.wasi,
            table: &mut self.table,
        }
    }
}

pub(crate) struct WasmHost {
    engine: Engine,
    linker: Linker<HostState>,
}

/// Validate that a WASM plugin manifest only declares permissions the Phase 0
/// WASM host actually enforces (spec 05).
pub(crate) fn validate_wasm_permissions(permissions: &Permissions) -> Result<()> {
    if !permissions.network_domains.is_empty() {
        return Err(HostError::Refused(
            "unsupported_wasm_permission: network_domains is not granted by the Phase 0 WASM host"
                .into(),
        ));
    }
    if !permissions.secrets.is_empty() {
        return Err(HostError::Refused(
            "unsupported_wasm_permission: secrets is not granted by the Phase 0 WASM host".into(),
        ));
    }
    if !permissions.tools.is_empty() {
        return Err(HostError::Refused(
            "unsupported_wasm_permission: tools callbacks are not granted by the Phase 0 WASM host"
                .into(),
        ));
    }
    Ok(())
}

impl WasmHost {
    pub fn new() -> Result<Self> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.consume_fuel(true);
        let engine = Engine::new(&config).map_err(|e| HostError::WasmTrap(e.to_string()))?;
        let mut linker = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_sync(&mut linker)
            .map_err(|e| HostError::WasmTrap(e.to_string()))?;
        Ok(Self { engine, linker })
    }

    fn make_store(
        &self,
        data_dir: &Path,
        permissions: &Permissions,
        max_memory_bytes: usize,
        fuel_limit: u64,
        allow_network_for_test: bool,
    ) -> Result<Store<HostState>> {
        // Spec 05: only explicitly declared directories are preopened, and all
        // are confined under the plugin's own data directory.
        // No inherited env, no inherited stdio, no host filesystem, no network
        // (except explicit test-only control check).
        let mut builder = WasiCtxBuilder::new();
        if !permissions.directories.is_empty() {
            std::fs::create_dir_all(data_dir)?;
            let canonical_data = std::fs::canonicalize(data_dir)?;
            for dir in &permissions.directories {
                if dir == "data" {
                    builder
                        .preopened_dir(data_dir, ".", FsPerms::ReadWrite)
                        .map_err(|e| HostError::WasmTrap(format!("preopen failed: {e}")))?;
                } else {
                    let sub = data_dir.join(dir);
                    std::fs::create_dir_all(&sub)?;
                    let canonical_sub = std::fs::canonicalize(&sub)?;
                    if !canonical_sub.starts_with(&canonical_data) {
                        return Err(HostError::Refused(format!(
                            "permission directory escapes plugin data dir: {dir}"
                        )));
                    }
                    builder
                        .preopened_dir(&canonical_sub, dir, FsPerms::ReadWrite)
                        .map_err(|e| HostError::WasmTrap(format!("preopen failed: {e}")))?;
                }
            }
        }
        if allow_network_for_test {
            builder.inherit_network().allow_tcp(true);
        }
        let limits = StoreLimitsBuilder::new()
            .memory_size(max_memory_bytes)
            .build();
        let state = HostState {
            wasi: builder.build(),
            table: ResourceTable::new(),
            limits,
        };
        let mut store = Store::new(&self.engine, state);
        store.limiter(|s| &mut s.limits);
        store
            .set_fuel(fuel_limit)
            .map_err(|e| HostError::WasmTrap(e.to_string()))?;
        Ok(store)
    }

    /// Compile and validate a component against `myrias:plugin/model-provider@0.1.0`
    /// with manifest permission checks, size cap, and compilation timeout (spec 05).
    #[allow(clippy::too_many_arguments)]
    pub fn load_and_verify(
        &self,
        artefact: &Path,
        data_dir: &Path,
        permissions: &Permissions,
        max_memory_bytes: usize,
        fuel_limit: u64,
        max_wasm_bytes: u64,
        compile_timeout: Duration,
    ) -> Result<Component> {
        validate_wasm_permissions(permissions)?;
        let size = std::fs::metadata(artefact)?.len();
        if size > max_wasm_bytes {
            return Err(HostError::Refused(format!(
                "WASM artefact size {size} bytes exceeds maximum size {max_wasm_bytes} bytes"
            )));
        }
        let engine = self.engine.clone();
        let path = artefact.to_path_buf();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let res = Component::from_file(&engine, &path);
            let _ = tx.send(res);
        });
        let component = match rx.recv_timeout(compile_timeout) {
            Ok(Ok(c)) => c,
            Ok(Err(e)) => {
                return Err(HostError::Protocol(format!("invalid WASM component: {e}")));
            }
            Err(_) => {
                return Err(HostError::Timeout);
            }
        };
        let mut store =
            self.make_store(data_dir, permissions, max_memory_bytes, fuel_limit, false)?;
        ModelProviderPlugin::instantiate(&mut store, &component, &self.linker)
            .map_err(|e| HostError::Protocol(format!("incompatible WIT interface/version: {e}")))?;
        Ok(component)
    }

    fn is_out_of_fuel(err: &wasmtime::Error) -> bool {
        matches!(err.downcast_ref::<Trap>(), Some(Trap::OutOfFuel))
    }

    /// Call a `model-provider` method in a fresh sandboxed instance (spec 05).
    #[allow(clippy::too_many_arguments)]
    pub fn call(
        &self,
        component: &Component,
        data_dir: &Path,
        permissions: &Permissions,
        max_memory_bytes: usize,
        fuel_limit: u64,
        method: &str,
        params: &serde_json::Value,
        allow_network_for_test: bool,
    ) -> Result<serde_json::Value> {
        let mut store = self.make_store(
            data_dir,
            permissions,
            max_memory_bytes,
            fuel_limit,
            allow_network_for_test,
        )?;
        let instance = ModelProviderPlugin::instantiate(&mut store, component, &self.linker)
            .map_err(|e| HostError::Protocol(format!("incompatible WIT interface/version: {e}")))?;
        let iface = instance.myrias_plugin_model_provider();
        match method {
            "capabilities" => {
                let caps = iface.call_capabilities(&mut store).map_err(|e| {
                    if Self::is_out_of_fuel(&e) {
                        HostError::FuelExhausted
                    } else {
                        HostError::WasmTrap(e.to_string())
                    }
                })?;
                Ok(serde_json::json!({
                    "family": caps.family,
                    "tool_calls": caps.tool_calls,
                    "streaming": caps.streaming,
                    "context_tokens": caps.context_tokens,
                    "cost_model": caps.cost_model,
                    "confidentiality": caps.confidentiality,
                }))
            }
            "complete" => {
                let messages: Vec<Message> = params
                    .get("messages")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .map(|m| Message {
                                role: m
                                    .get("role")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("user")
                                    .to_string(),
                                content: m
                                    .get("content")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or_default()
                                    .to_string(),
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                let opts = params.get("options");
                let options = CompletionOptions {
                    model: opts
                        .and_then(|o| o.get("model"))
                        .and_then(|v| v.as_str())
                        .map(str::to_string),
                    max_tokens: opts
                        .and_then(|o| o.get("max_tokens"))
                        .and_then(|v| v.as_u64())
                        .and_then(|n| u32::try_from(n).ok()),
                    temperature: opts
                        .and_then(|o| o.get("temperature"))
                        .and_then(|v| v.as_f64())
                        .map(|f| f as f32),
                };
                let res = iface.call_complete(&mut store, &messages, &options);
                match res {
                    Ok(Ok(resp)) => Ok(serde_json::json!({
                        "content": resp.content,
                        "usage": {
                            "input_tokens": resp.usage.input_tokens,
                            "output_tokens": resp.usage.output_tokens,
                        }
                    })),
                    Ok(Err(plugin_err)) => Err(HostError::Protocol(plugin_err)),
                    Err(e) => {
                        if Self::is_out_of_fuel(&e) {
                            Err(HostError::FuelExhausted)
                        } else {
                            Err(HostError::WasmTrap(e.to_string()))
                        }
                    }
                }
            }
            other => Err(HostError::Protocol(format!("unknown WASM method {other}"))),
        }
    }
}
