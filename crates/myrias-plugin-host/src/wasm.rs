//! Wasmtime component-model host for `model-provider` plugins (spec 05).
use crate::{HostError, Result};
use std::path::Path;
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
        max_memory_bytes: usize,
        fuel_limit: u64,
    ) -> Result<Store<HostState>> {
        std::fs::create_dir_all(data_dir)?;
        // Spec 05: only the plugin's own data directory is preopened.
        // No network, no inherited env, no inherited stdio, no host filesystem.
        let mut builder = WasiCtxBuilder::new();
        builder
            .preopened_dir(data_dir, ".", FsPerms::ReadWrite)
            .map_err(|e| HostError::WasmTrap(format!("preopen failed: {e}")))?;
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

    /// Compile and validate a component against `myrias:plugin/model-provider@0.1.0`.
    pub fn load_and_verify(
        &self,
        artefact: &Path,
        data_dir: &Path,
        max_memory_bytes: usize,
        fuel_limit: u64,
    ) -> Result<Component> {
        let component = Component::from_file(&self.engine, artefact)
            .map_err(|e| HostError::Protocol(format!("invalid WASM component: {e}")))?;
        let mut store = self.make_store(data_dir, max_memory_bytes, fuel_limit)?;
        ModelProviderPlugin::instantiate(&mut store, &component, &self.linker)
            .map_err(|e| HostError::Protocol(format!("incompatible WIT interface/version: {e}")))?;
        Ok(component)
    }

    fn is_out_of_fuel(err: &wasmtime::Error) -> bool {
        matches!(err.downcast_ref::<Trap>(), Some(Trap::OutOfFuel))
    }

    /// Call a `model-provider` method in a fresh sandboxed instance (spec 05).
    pub fn call(
        &self,
        component: &Component,
        data_dir: &Path,
        max_memory_bytes: usize,
        fuel_limit: u64,
        method: &str,
        params: &serde_json::Value,
    ) -> Result<serde_json::Value> {
        let mut store = self.make_store(data_dir, max_memory_bytes, fuel_limit)?;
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
