//! EX-PLUG-10 integration test (spec 03 & spec 05):
//! Fake `model-provider` (WASM) and fake `harness` (subprocess) install,
//! activate, serve calls, disable, and uninstall without touching the core
//! or restarting.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use myrias_api::{router, AppState};
use myrias_core::Core;
use myrias_plugin_host::{PluginHost, PluginState};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use tower::ServiceExt;

fn build_echo_provider_pkg() -> PathBuf {
    let plugin_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/echo-provider");
    let target_dir = std::env::temp_dir().join("myrias-wasm-fixtures-target");
    let status = Command::new("cargo")
        .args([
            "build",
            "--release",
            "--target",
            "wasm32-wasip2",
            "--manifest-path",
        ])
        .arg(plugin_dir.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target_dir)
        .status()
        .expect("cargo build echo-provider failed to start");
    assert!(status.success(), "failed to build echo-provider WASM");
    let pkg = std::env::temp_dir().join(format!("myrias-explug10-provider-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&pkg);
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(plugin_dir.join("plugin.toml"), pkg.join("plugin.toml")).unwrap();
    std::fs::copy(
        target_dir.join("wasm32-wasip2/release/echo_provider.wasm"),
        pkg.join("echo_provider.wasm"),
    )
    .unwrap();
    pkg
}

fn copy_echo_harness_pkg() -> PathBuf {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/echo-harness");
    let pkg = std::env::temp_dir().join(format!("myrias-explug10-harness-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&pkg);
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::copy(src.join("plugin.toml"), pkg.join("plugin.toml")).unwrap();
    std::fs::copy(src.join("echo_harness.py"), pkg.join("echo_harness.py")).unwrap();
    pkg
}

#[tokio::test]
async fn ex_plug_10_fake_provider_and_harness_lifecycle() {
    let core = Arc::new(Core::open_in_memory(None).unwrap());
    let plugins = Arc::new(PluginHost::new());
    let token = "test-only-ex-plug-10-token";
    let app = router(AppState {
        core: core.clone(),
        plugins: plugins.clone(),
        api_token: Some(token.into()),
    });

    let provider_dir = build_echo_provider_pkg();
    let harness_dir = copy_echo_harness_pkg();

    // Install both without restarting core.
    let provider_id = plugins.install(&provider_dir).unwrap();
    let harness_id = plugins.install(&harness_dir).unwrap();
    assert_eq!(provider_id, "echo-provider");
    assert_eq!(harness_id, "echo-harness");
    assert!(plugins.active_ids().is_empty());

    // Activate both via HTTP API.
    for id in [&provider_id, &harness_id] {
        let resp = app
            .clone()
            .oneshot(
                Request::post(format!("/api/v1/plugins/{id}/activate"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "failed to activate {id}");
    }

    // List via HTTP API confirms both active.
    let resp = app
        .clone()
        .oneshot(
            Request::get("/api/v1/plugins")
                .header("authorization", format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let list = body["plugins"].as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|p| p["state"] == "active"));

    // Call capabilities & family-specific methods.
    let p_caps = plugins
        .call(
            &provider_id,
            "capabilities",
            serde_json::json!({}),
            &HashMap::new(),
        )
        .unwrap();
    assert_eq!(p_caps["family"], "model-provider");
    let p_out = plugins
        .call(
            &provider_id,
            "complete",
            serde_json::json!({"messages": [{"role": "user", "content": "ex-plug-10"}]}),
            &HashMap::new(),
        )
        .unwrap();
    assert_eq!(p_out["content"], "echo: ex-plug-10");

    let h_caps = plugins
        .call(
            &harness_id,
            "capabilities",
            serde_json::json!({}),
            &HashMap::new(),
        )
        .unwrap();
    assert_eq!(h_caps["family"], "harness");
    let h_out = plugins
        .call(
            &harness_id,
            "run",
            serde_json::json!({"task": "ex-plug-10"}),
            &HashMap::new(),
        )
        .unwrap();
    assert_eq!(h_out["status"], "done");
    assert!(h_out["summary"].as_str().unwrap().contains("ex-plug-10"));

    // Seed plugin data directories to verify keep_data / erase_data behaviour.
    std::fs::create_dir_all(provider_dir.join("data")).unwrap();
    std::fs::write(provider_dir.join("data/state.txt"), "keep-me").unwrap();
    std::fs::create_dir_all(harness_dir.join("data")).unwrap();
    std::fs::write(harness_dir.join("data/state.txt"), "erase-me").unwrap();

    // Disable both via HTTP API.
    for id in [&provider_id, &harness_id] {
        let resp = app
            .clone()
            .oneshot(
                Request::post(format!("/api/v1/plugins/{id}/disable"))
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(plugins.state(id), Some(PluginState::Disabled));
    }
    assert!(plugins.active_ids().is_empty());
    assert!(plugins
        .call(
            &provider_id,
            "capabilities",
            serde_json::json!({}),
            &HashMap::new()
        )
        .is_err());
    assert!(provider_dir.join("data/state.txt").exists());
    assert!(harness_dir.join("data/state.txt").exists());

    // Uninstall: keep_data=true on provider, keep_data=false on harness.
    plugins.uninstall(&provider_id, true).unwrap();
    assert!(plugins.state(&provider_id).is_none());
    assert!(provider_dir.join("data/state.txt").exists());

    plugins.uninstall(&harness_id, false).unwrap();
    assert!(plugins.state(&harness_id).is_none());
    assert!(!harness_dir.join("data").exists());

    // Audit log captured activation & deactivation transitions.
    let audit = core.list_audit(50).unwrap();
    assert!(audit
        .iter()
        .any(|e| e.action == "plugin.activated" && e.target == provider_id));
    assert!(audit
        .iter()
        .any(|e| e.action == "plugin.activated" && e.target == harness_id));
    assert!(audit
        .iter()
        .any(|e| e.action == "plugin.disabled" && e.target == provider_id));
    assert!(audit
        .iter()
        .any(|e| e.action == "plugin.disabled" && e.target == harness_id));

    std::fs::remove_dir_all(&provider_dir).ok();
    std::fs::remove_dir_all(&harness_dir).ok();
}
