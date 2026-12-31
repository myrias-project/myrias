//! EX-PLUG-10 end-to-end integration test (specs 03, 05, 06):
//! Auth active, install via real HTTP route into `<data>/plugins/<id>/`,
//! source dir untouched, activate, call (WASM provider + subprocess harness),
//! survive full core + host restart with permissions & hash preserved,
//! disable, uninstall with keep_data / erase_data, and audit trail verified.
use axum::body::Body;
use axum::http::{Request, StatusCode};
use myrias_api::{router, AppState, CorePluginStore};
use myrias_core::Core;
use myrias_plugin_host::{PluginHost, PluginState};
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

async fn json_body(resp: axum::response::Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn ex_plug_10_fake_provider_and_harness_lifecycle() {
    let data_dir = std::env::temp_dir().join(format!(
        "myrias-explug10-data-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let _ = std::fs::remove_dir_all(&data_dir);
    std::fs::create_dir_all(&data_dir).unwrap();
    let db_path = data_dir.join("myrias.db");
    let plugins_root = data_dir.join("plugins");

    let provider_src = build_echo_provider_pkg();
    let harness_src = copy_echo_harness_pkg();

    let (provider_hash, harness_hash, token);
    // ---- First lifetime: install, activate, call, seed plugin data ----
    {
        let core = Arc::new(Core::open(&db_path, None).unwrap());
        token = core.ensure_api_token().unwrap().expect("generated token");
        let store = Arc::new(CorePluginStore(core.clone()));
        let plugins = Arc::new(PluginHost::open(plugins_root.clone(), store).unwrap());
        let app = router(AppState {
            core: core.clone(),
            plugins: plugins.clone(),
            api_token: None,
        });

        // Auth is strictly enforced on the install route.
        let unauth = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/install")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"path": provider_src.to_string_lossy()}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Install both via HTTP route from local source directories.
        let r_p = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/install")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"path": provider_src.to_string_lossy()}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_p.status(), StatusCode::CREATED);
        let p_info = json_body(r_p).await;
        assert_eq!(p_info["plugin"]["id"], "echo-provider");
        assert_eq!(p_info["plugin"]["state"], "installed");
        provider_hash = p_info["plugin"]["artefact_hash"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!provider_hash.is_empty());

        let r_h = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/install")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({"path": harness_src.to_string_lossy()}).to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_h.status(), StatusCode::CREATED);
        let h_info = json_body(r_h).await;
        assert_eq!(h_info["plugin"]["id"], "echo-harness");
        assert_eq!(h_info["plugin"]["state"], "installed");
        harness_hash = h_info["plugin"]["artefact_hash"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!harness_hash.is_empty());

        // Source directories must never receive plugin runtime data.
        assert!(!provider_src.join("data").exists());
        assert!(!harness_src.join("data").exists());
        assert!(plugins_root.join("echo-provider/data").is_dir());
        assert!(plugins_root.join("echo-harness/data").is_dir());

        // Activate both via HTTP API.
        for id in ["echo-provider", "echo-harness"] {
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

        // Call both via HTTP API.
        let r_call_p = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-provider/call")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "method": "complete",
                            "params": {"messages": [{"role": "user", "content": "ex-plug-10"}]}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_call_p.status(), StatusCode::OK);
        let p_out = json_body(r_call_p).await;
        assert_eq!(p_out["result"]["content"], "echo: ex-plug-10");

        let r_call_h = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-harness/call")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "method": "run",
                            "params": {"task": "ex-plug-10"}
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_call_h.status(), StatusCode::OK);
        let h_out = json_body(r_call_h).await;
        assert_eq!(h_out["result"]["status"], "done");
        assert!(h_out["result"]["summary"]
            .as_str()
            .unwrap()
            .contains("ex-plug-10"));

        // Seed plugin data strictly under `<data>/plugins/<id>/data/`.
        std::fs::write(plugins_root.join("echo-provider/data/state.txt"), "keep-me").unwrap();
        std::fs::write(plugins_root.join("echo-harness/data/state.txt"), "erase-me").unwrap();
    }

    // ---- Second lifetime: restart core + plugin host from disk ----
    {
        let core = Arc::new(Core::open(&db_path, None).unwrap());
        let store = Arc::new(CorePluginStore(core.clone()));
        let plugins = Arc::new(PluginHost::open(plugins_root.clone(), store).unwrap());
        let app = router(AppState {
            core: core.clone(),
            plugins: plugins.clone(),
            api_token: None,
        });

        // Both survived restart in `active` state with permissions and hash intact.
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
        let body = json_body(resp).await;
        let list = body["plugins"].as_array().unwrap();
        assert_eq!(list.len(), 2);
        let p = list.iter().find(|x| x["id"] == "echo-provider").unwrap();
        let h = list.iter().find(|x| x["id"] == "echo-harness").unwrap();
        assert_eq!(p["state"], "active");
        assert_eq!(p["artefact_hash"], provider_hash);
        assert!(p["permissions"].is_object());
        assert_eq!(h["state"], "active");
        assert_eq!(h["artefact_hash"], harness_hash);
        assert!(h["permissions"].is_object());

        // Calls still work immediately after restart.
        for (id, payload, expected_key, expected_val) in [
            (
                "echo-provider",
                serde_json::json!({
                    "method": "capabilities",
                    "params": {}
                }),
                "family",
                "model-provider",
            ),
            (
                "echo-harness",
                serde_json::json!({
                    "method": "capabilities",
                    "params": {}
                }),
                "family",
                "harness",
            ),
        ] {
            let r = app
                .clone()
                .oneshot(
                    Request::post(format!("/api/v1/plugins/{id}/call"))
                        .header("authorization", format!("Bearer {token}"))
                        .header("content-type", "application/json")
                        .body(Body::from(payload.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(r.status(), StatusCode::OK);
            let body = json_body(r).await;
            assert_eq!(body["result"][expected_key], expected_val);
        }

        // Disable both via HTTP API.
        for id in ["echo-provider", "echo-harness"] {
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

        // Uninstall: keep_data=true for provider, keep_data=false for harness.
        let r_up = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-provider/uninstall")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"keep_data":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_up.status(), StatusCode::OK);
        assert!(plugins_root.join("echo-provider/data/state.txt").exists());
        assert!(!plugins_root.join("echo-provider/plugin.toml").exists());

        let r_uh = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-harness/uninstall")
                    .header("authorization", format!("Bearer {token}"))
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"keep_data":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_uh.status(), StatusCode::OK);
        assert!(!plugins_root.join("echo-harness").exists());
    }

    // ---- Third lifetime: confirm uninstall persisted across restart ----
    {
        let core = Arc::new(Core::open(&db_path, None).unwrap());
        let store = Arc::new(CorePluginStore(core.clone()));
        let plugins = Arc::new(PluginHost::open(plugins_root.clone(), store).unwrap());
        assert!(plugins.list().is_empty());

        let audit = core.list_audit(100).unwrap();
        for (action, target) in [
            ("plugin.installed", "echo-provider"),
            ("plugin.installed", "echo-harness"),
            ("plugin.activated", "echo-provider"),
            ("plugin.activated", "echo-harness"),
            ("plugin.disabled", "echo-provider"),
            ("plugin.disabled", "echo-harness"),
            ("plugin.uninstalled", "echo-provider"),
            ("plugin.uninstalled", "echo-harness"),
        ] {
            assert!(
                audit
                    .iter()
                    .any(|e| e.action == action && e.target == target),
                "missing audit event {action} for {target}"
            );
        }
    }

    std::fs::remove_dir_all(&provider_src).ok();
    std::fs::remove_dir_all(&harness_src).ok();
    std::fs::remove_dir_all(&data_dir).ok();
}
