//! Axum HTTP API (spec 06). Handlers translate HTTP <-> core, no business rules.
use axum::{
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use myrias_core::{Core, PluginRecord};
use myrias_plugin_host::{
    HostError, Manifest, PersistedPlugin, PluginHost, PluginRegistryStore, PluginState,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Maximum accepted JSON request body size (spec 06: oversized -> 413).
pub const MAX_REQUEST_BODY_BYTES: usize = 64 * 1024;
const DEFAULT_PAGE_LIMIT: i64 = 200;
const MAX_PAGE_LIMIT: i64 = 500;

#[derive(Deserialize)]
struct PageParams {
    limit: Option<i64>,
    offset: Option<i64>,
}
impl PageParams {
    fn resolved(&self) -> (i64, i64) {
        let limit = self
            .limit
            .unwrap_or(DEFAULT_PAGE_LIMIT)
            .clamp(1, MAX_PAGE_LIMIT);
        let offset = self.offset.unwrap_or(0).max(0);
        (limit, offset)
    }
}

#[derive(Clone)]
pub struct AppState {
    pub core: Arc<Core>,
    pub plugins: Arc<PluginHost>,
    pub api_token: Option<String>,
}

fn err(status: StatusCode, code: &str, message: &str) -> impl IntoResponse {
    (
        status,
        Json(serde_json::json!({"error":{"code":code,"message":message}})),
    )
}
fn internal_err(context: &str, detail: impl std::fmt::Display) -> impl IntoResponse {
    eprintln!("internal error ({context}): {detail}");
    err(
        StatusCode::INTERNAL_SERVER_ERROR,
        "internal",
        "internal server error",
    )
}
fn authorised(state: &AppState, headers: &HeaderMap) -> bool {
    let Some(bearer) = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|v| !v.is_empty())
    else {
        return false;
    };
    if let Some(token) = &state.api_token {
        return !token.trim().is_empty() && myrias_core::constant_time_token_eq(bearer, token);
    }
    if state.core.has_api_token().unwrap_or(false) {
        return state.core.verify_api_token(bearer).unwrap_or(false);
    }
    // Fail-closed (spec 06, EX-SEC-2): never serve /api/v1 without a configured token.
    false
}
macro_rules! auth {
    ($state:expr, $headers:expr) => {
        if !authorised(&$state, &$headers) {
            return err(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "missing or wrong bearer token",
            )
            .into_response();
        }
    };
}

async fn health() -> impl IntoResponse {
    Json(serde_json::json!({"status":"ok","version":env!("CARGO_PKG_VERSION")}))
}
async fn index() -> impl IntoResponse {
    Html(include_str!("../../../ui/index.html"))
}

async fn list_agents(State(s): State<AppState>, h: HeaderMap) -> axum::response::Response {
    auth!(s, h);
    match s.core.list_agents() {
        Ok(a) => Json(serde_json::json!({"agents": a})).into_response(),
        Err(e) => internal_err("list_agents", e).into_response(),
    }
}
async fn agent_memory(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
    page: Result<Query<PageParams>, axum::extract::rejection::QueryRejection>,
) -> axum::response::Response {
    auth!(s, h);
    let Query(page) = match page {
        Ok(q) => q,
        Err(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "invalid query parameters",
            )
            .into_response();
        }
    };
    let (limit, offset) = page.resolved();
    match s.core.list_memory_paged(&id, limit, offset) {
        Ok(m) => {
            Json(serde_json::json!({"memory": m, "limit": limit, "offset": offset})).into_response()
        }
        Err(e) => internal_err("agent_memory", e).into_response(),
    }
}
#[derive(Deserialize)]
struct CreateJob {
    kind: String,
    #[serde(default)]
    payload: serde_json::Value,
    agent_id: Option<String>,
}
async fn create_job(
    State(s): State<AppState>,
    h: HeaderMap,
    body: Body,
) -> axum::response::Response {
    auth!(s, h);
    let raw: Bytes = match axum::body::to_bytes(body, MAX_REQUEST_BODY_BYTES).await {
        Ok(b) => b,
        Err(_) => {
            return err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "request body exceeds maximum allowed size",
            )
            .into_response();
        }
    };
    let body: CreateJob = match serde_json::from_slice(&raw) {
        Ok(v) => v,
        Err(e) => {
            return err(
                StatusCode::BAD_REQUEST,
                "bad_json",
                &format!("malformed JSON: {e}"),
            )
            .into_response();
        }
    };
    if let Some(agent_id) = &body.agent_id {
        match s.core.get_agent(agent_id) {
            Ok(a) if a.disabled_at.is_some() => {
                return err(StatusCode::CONFLICT, "agent_disabled", "agent is disabled")
                    .into_response()
            }
            Ok(_) => {}
            Err(_) => {
                return err(StatusCode::NOT_FOUND, "agent_not_found", "unknown agent")
                    .into_response()
            }
        }
    }
    match s.core.enqueue_job(
        &body.kind,
        &body.payload.to_string(),
        body.agent_id.as_deref(),
        None,
    ) {
        Ok(job) => (StatusCode::CREATED, Json(serde_json::json!({"job": job}))).into_response(),
        Err(e) => internal_err("create_job", e).into_response(),
    }
}
async fn get_job(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    auth!(s, h);
    match s.core.get_job(&id) {
        Ok(job) => Json(serde_json::json!({"job": job})).into_response(),
        Err(_) => err(StatusCode::NOT_FOUND, "job_not_found", "unknown job").into_response(),
    }
}
async fn list_jobs(State(s): State<AppState>, h: HeaderMap) -> axum::response::Response {
    auth!(s, h);
    match s.core.list_jobs(100) {
        Ok(j) => Json(serde_json::json!({"jobs": j})).into_response(),
        Err(e) => internal_err("list_jobs", e).into_response(),
    }
}
async fn list_audit(
    State(s): State<AppState>,
    h: HeaderMap,
    page: Result<Query<PageParams>, axum::extract::rejection::QueryRejection>,
) -> axum::response::Response {
    auth!(s, h);
    let Query(page) = match page {
        Ok(q) => q,
        Err(_) => {
            return err(
                StatusCode::BAD_REQUEST,
                "invalid_query",
                "invalid query parameters",
            )
            .into_response();
        }
    };
    let (limit, offset) = page.resolved();
    match s.core.list_audit_paged(limit, offset) {
        Ok(a) => {
            Json(serde_json::json!({"audit": a, "limit": limit, "offset": offset})).into_response()
        }
        Err(e) => internal_err("list_audit", e).into_response(),
    }
}
/// Adapter persisting `PluginHost` state and lifecycle audit events into `Core` SQLite (spec 03).
pub struct CorePluginStore(pub Arc<Core>);

impl PluginRegistryStore for CorePluginStore {
    fn save(&self, plugin: &PersistedPlugin) -> myrias_plugin_host::Result<()> {
        let manifest_json = serde_json::to_string(&plugin.manifest)
            .map_err(|e| HostError::Protocol(format!("serialize manifest: {e}")))?;
        let permissions_json = serde_json::to_string(&plugin.manifest.permissions)
            .map_err(|e| HostError::Protocol(format!("serialize permissions: {e}")))?;
        let family = serde_json::to_value(&plugin.manifest.family)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let rec = PluginRecord {
            id: plugin.manifest.id.clone(),
            version: plugin.manifest.version.clone(),
            family,
            manifest_json,
            permissions_json,
            state: plugin.state.as_str().to_string(),
            artefact_hash: plugin.artefact_hash.clone(),
            install_dir: plugin.install_dir.to_string_lossy().into_owned(),
            last_error: plugin.last_error.clone(),
            created_at: String::new(),
            updated_at: String::new(),
        };
        self.0
            .insert_plugin(&rec)
            .map_err(|e| HostError::Refused(e.to_string()))
    }

    fn load_all(&self) -> myrias_plugin_host::Result<Vec<PersistedPlugin>> {
        let records = self
            .0
            .list_plugin_records()
            .map_err(|e| HostError::Refused(e.to_string()))?;
        let mut out = Vec::with_capacity(records.len());
        for rec in records {
            let manifest: Manifest = serde_json::from_str(&rec.manifest_json).map_err(|e| {
                HostError::Protocol(format!("corrupt persisted manifest for {}: {e}", rec.id))
            })?;
            out.push(PersistedPlugin {
                manifest,
                artefact_hash: rec.artefact_hash,
                install_dir: PathBuf::from(rec.install_dir),
                state: PluginState::parse(&rec.state),
                last_error: rec.last_error,
            });
        }
        Ok(out)
    }

    fn update_state(
        &self,
        id: &str,
        state: &PluginState,
        last_error: Option<&str>,
    ) -> myrias_plugin_host::Result<()> {
        self.0
            .update_plugin_state(id, state.as_str(), last_error)
            .map_err(|e| HostError::Refused(e.to_string()))
    }

    fn remove(&self, id: &str) -> myrias_plugin_host::Result<()> {
        self.0
            .delete_plugin_record(id)
            .map_err(|e| HostError::Refused(e.to_string()))
    }

    fn audit(&self, action: &str, target: &str) -> myrias_plugin_host::Result<()> {
        self.0
            .audit("user", "", action, target)
            .map_err(|e| HostError::Refused(e.to_string()))
    }
}

async fn read_json_body<T: serde::de::DeserializeOwned>(
    body: Body,
) -> Result<T, axum::response::Response> {
    let raw: Bytes = axum::body::to_bytes(body, MAX_REQUEST_BODY_BYTES)
        .await
        .map_err(|_| {
            err(
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "request body exceeds maximum allowed size",
            )
            .into_response()
        })?;
    serde_json::from_slice(&raw).map_err(|e| {
        err(
            StatusCode::BAD_REQUEST,
            "bad_json",
            &format!("malformed JSON: {e}"),
        )
        .into_response()
    })
}

#[derive(Deserialize)]
struct InstallPluginReq {
    path: String,
}
async fn install_plugin(
    State(s): State<AppState>,
    h: HeaderMap,
    body: Body,
) -> axum::response::Response {
    auth!(s, h);
    let req: InstallPluginReq = match read_json_body(body).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let path = req.path.trim();
    if path.is_empty() {
        return err(StatusCode::BAD_REQUEST, "invalid_path", "path is required").into_response();
    }
    let dir = PathBuf::from(path);
    match s.plugins.install(&dir) {
        Ok(id) => {
            if !s.plugins.has_store() {
                let _ = s.core.audit("user", "", "plugin.installed", &id);
            }
            let summary = s.plugins.summary(&id);
            (
                StatusCode::CREATED,
                Json(serde_json::json!({"plugin": summary})),
            )
                .into_response()
        }
        Err(HostError::Refused(msg)) if msg.contains("already installed") => {
            err(StatusCode::CONFLICT, "plugin_already_installed", &msg).into_response()
        }
        Err(HostError::Manifest(e)) => {
            err(StatusCode::BAD_REQUEST, "invalid_manifest", &e.to_string()).into_response()
        }
        Err(HostError::Refused(msg)) => {
            err(StatusCode::BAD_REQUEST, "plugin_install_refused", &msg).into_response()
        }
        Err(HostError::Io(e)) => {
            err(StatusCode::BAD_REQUEST, "plugin_install_io", &e.to_string()).into_response()
        }
        Err(e) => internal_err("install_plugin", e).into_response(),
    }
}

#[derive(Deserialize)]
struct CallPluginReq {
    method: String,
    #[serde(default)]
    params: serde_json::Value,
}
async fn call_plugin(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> axum::response::Response {
    auth!(s, h);
    let req: CallPluginReq = match read_json_body(body).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    let plugins = s.plugins.clone();
    let call_id = id.clone();
    let method = req.method;
    let params = req.params;
    let res = tokio::task::spawn_blocking(move || {
        plugins.call(&call_id, &method, params, &HashMap::new())
    })
    .await;
    match res {
        Ok(Ok(result)) => {
            let _ = s.core.audit("user", "", "plugin.called", &id);
            Json(serde_json::json!({"id": id, "result": result})).into_response()
        }
        Ok(Err(HostError::Refused(msg))) if msg.starts_with("unknown plugin ") => {
            err(StatusCode::NOT_FOUND, "plugin_not_found", &msg).into_response()
        }
        Ok(Err(HostError::Refused(msg))) => {
            err(StatusCode::CONFLICT, "plugin_call_refused", &msg).into_response()
        }
        Ok(Err(e)) => {
            let _ = s.core.audit("user", "", "plugin.call_failed", &id);
            err(
                StatusCode::BAD_GATEWAY,
                "plugin_call_failed",
                &e.to_string(),
            )
            .into_response()
        }
        Err(_) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal server error",
        )
        .into_response(),
    }
}

#[derive(Deserialize)]
struct UninstallPluginReq {
    keep_data: bool,
}
async fn uninstall_plugin(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
    body: Body,
) -> axum::response::Response {
    auth!(s, h);
    let req: UninstallPluginReq = match read_json_body(body).await {
        Ok(v) => v,
        Err(resp) => return resp,
    };
    match s.plugins.uninstall(&id, req.keep_data) {
        Ok(()) => {
            if !s.plugins.has_store() {
                let _ = s.core.audit("user", "", "plugin.uninstalled", &id);
            }
            Json(serde_json::json!({
                "id": id,
                "state": "uninstalled",
                "keep_data": req.keep_data,
            }))
            .into_response()
        }
        Err(HostError::Refused(msg)) if msg.starts_with("unknown plugin ") => {
            err(StatusCode::NOT_FOUND, "plugin_not_found", &msg).into_response()
        }
        Err(e) => internal_err("uninstall_plugin", e).into_response(),
    }
}

async fn list_plugins(State(s): State<AppState>, h: HeaderMap) -> axum::response::Response {
    auth!(s, h);
    Json(serde_json::json!({"plugins": s.plugins.list()})).into_response()
}
async fn activate_plugin(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    auth!(s, h);
    match s.plugins.activate(&id) {
        Ok(()) => {
            if !s.plugins.has_store() {
                let _ = s.core.audit("user", "", "plugin.activated", &id);
            }
            Json(serde_json::json!({"id": id, "state": "active"})).into_response()
        }
        Err(HostError::Refused(msg)) if msg.starts_with("unknown plugin ") => {
            err(StatusCode::NOT_FOUND, "plugin_not_found", &msg).into_response()
        }
        Err(e) => {
            if !s.plugins.has_store() {
                let _ = s.core.audit("user", "", "plugin.activate_failed", &id);
            }
            err(
                StatusCode::CONFLICT,
                "plugin_activate_failed",
                &e.to_string(),
            )
            .into_response()
        }
    }
}
async fn disable_plugin(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    auth!(s, h);
    match s.plugins.disable(&id) {
        Ok(()) => {
            if !s.plugins.has_store() {
                let _ = s.core.audit("user", "", "plugin.disabled", &id);
            }
            Json(serde_json::json!({"id": id, "state": "disabled"})).into_response()
        }
        Err(HostError::Refused(msg)) if msg.starts_with("unknown plugin ") => {
            err(StatusCode::NOT_FOUND, "plugin_not_found", &msg).into_response()
        }
        Err(e) => internal_err("disable_plugin", e).into_response(),
    }
}
async fn not_found() -> impl IntoResponse {
    err(StatusCode::NOT_FOUND, "not_found", "route not found")
}
async fn method_not_allowed() -> impl IntoResponse {
    err(
        StatusCode::METHOD_NOT_ALLOWED,
        "method_not_allowed",
        "method not allowed",
    )
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/", get(index))
        .route("/api/v1/agents", get(list_agents))
        .route("/api/v1/agents/{id}/memory", get(agent_memory))
        .route("/api/v1/jobs", get(list_jobs).post(create_job))
        .route("/api/v1/jobs/{id}", get(get_job))
        .route("/api/v1/plugins", get(list_plugins))
        .route("/api/v1/plugins/install", post(install_plugin))
        .route("/api/v1/plugins/{id}/activate", post(activate_plugin))
        .route("/api/v1/plugins/{id}/disable", post(disable_plugin))
        .route("/api/v1/plugins/{id}/call", post(call_plugin))
        .route("/api/v1/plugins/{id}/uninstall", post(uninstall_plugin))
        .route("/api/v1/audit", get(list_audit))
        .method_not_allowed_fallback(method_not_allowed)
        .fallback(not_found)
        .with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app(token: Option<String>) -> Router {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let plugins = Arc::new(PluginHost::new());
        router(AppState {
            core,
            plugins,
            api_token: token,
        })
    }
    async fn body_text(resp: axum::response::Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }
    #[tokio::test]
    async fn health_endpoint_returns_ok() {
        let resp = app(None)
            .oneshot(Request::get("/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(body_text(resp).await.contains("\"ok\""));
    }
    #[tokio::test]
    async fn api_requires_bearer_token() {
        let resp = app(Some("test-token".into()))
            .oneshot(Request::get("/api/v1/agents").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::get("/api/v1/agents")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
    #[tokio::test]
    async fn api_fails_closed_without_any_token_configured() {
        let resp = app(None)
            .oneshot(Request::get("/api/v1/agents").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = app(None)
            .oneshot(
                Request::get("/api/v1/agents")
                    .header("authorization", "Bearer arbitrary")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    }
    #[test]
    fn ui_does_not_use_local_storage() {
        let html = include_str!("../../../ui/index.html");
        assert!(!html.contains("localStorage"));
    }
    #[tokio::test]
    async fn generated_api_token_is_stored_hashed_and_required() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let token = core.ensure_api_token().unwrap().expect("token generated");
        assert!(core.ensure_api_token().unwrap().is_none());
        let plugins = Arc::new(PluginHost::new());
        let app = router(AppState {
            core,
            plugins,
            api_token: None,
        });
        let resp = app
            .clone()
            .oneshot(Request::get("/api/v1/agents").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = app
            .clone()
            .oneshot(
                Request::get("/api/v1/agents")
                    .header("authorization", "Bearer wrong")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
        let resp = app
            .oneshot(
                Request::get("/api/v1/agents")
                    .header("authorization", format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }
    #[tokio::test]
    async fn memory_route_is_scoped_to_agent() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let main = core.main_agent().unwrap();
        let other = core
            .create_agent("permanent", "Other", "other", "", "amber")
            .unwrap();
        core.add_memory(&main.id, "durable", "main secret", "user", "test", "C1")
            .unwrap();
        let plugins = Arc::new(PluginHost::new());
        let app = router(AppState {
            core,
            plugins,
            api_token: Some("test-token".into()),
        });
        let resp = app
            .clone()
            .oneshot(
                Request::get(format!("/api/v1/agents/{}/memory", other.id))
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(!body_text(resp).await.contains("main secret"));
        let resp = app
            .oneshot(
                Request::get(format!("/api/v1/agents/{}/memory", main.id))
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(body_text(resp).await.contains("main secret"));
    }
    #[tokio::test]
    async fn unknown_route_returns_json_404() {
        let resp = app(None)
            .oneshot(Request::get("/does-not-exist").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(body_text(resp).await.contains("\"not_found\""));
    }
    #[tokio::test]
    async fn method_not_allowed_returns_json_405() {
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::delete("/api/v1/agents")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
        assert!(body_text(resp).await.contains("\"method_not_allowed\""));
    }
    #[tokio::test]
    async fn invalid_query_params_returns_json_400() {
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::get("/api/v1/audit?limit=not-a-number")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(resp).await.contains("\"invalid_query\""));
    }
    #[tokio::test]
    async fn internal_error_never_leaks_details() {
        let resp = internal_err("test", "sqlite path /secret/leak.db failed").into_response();
        assert_eq!(resp.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let text = body_text(resp).await;
        assert!(!text.contains("/secret/leak.db"));
        assert!(text.contains("internal server error"));
    }
    #[tokio::test]
    async fn plugins_routes_list_activate_and_disable() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let plugins = Arc::new(PluginHost::new());
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/echo-harness");
        plugins.install(&dir).unwrap();
        let app = router(AppState {
            core: core.clone(),
            plugins: plugins.clone(),
            api_token: Some("test-token".into()),
        });
        let resp = app
            .clone()
            .oneshot(
                Request::get("/api/v1/plugins")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let text = body_text(resp).await;
        assert!(text.contains("echo-harness"));
        assert!(text.contains("installed"));

        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-harness/activate")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(plugins.active_ids(), vec!["echo-harness".to_string()]);

        let resp = app
            .clone()
            .oneshot(
                Request::post("/api/v1/plugins/echo-harness/disable")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert!(plugins.active_ids().is_empty());

        let resp = app
            .oneshot(
                Request::post("/api/v1/plugins/missing/activate")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(core
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|e| e.action == "plugin.activated"));
        assert!(core
            .list_audit(50)
            .unwrap()
            .iter()
            .any(|e| e.action == "plugin.disabled"));
    }
    #[tokio::test]
    async fn create_and_follow_echo_job_via_api() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let plugins = Arc::new(PluginHost::new());
        let router = router(AppState {
            core: core.clone(),
            plugins,
            api_token: Some("test-token".into()),
        });
        let resp = router
            .clone()
            .oneshot(
                Request::post("/api/v1/jobs")
                    .header("authorization", "Bearer test-token")
                    .header("content-type", "application/json")
                    .body(Body::from(r#"{"kind":"echo","payload":{"hello":"world"}}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::CREATED);
        let text = body_text(resp).await;
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        let id = v["job"]["id"].as_str().unwrap().to_string();
        assert!(core.run_next_job().unwrap());
        let resp = router
            .oneshot(
                Request::get(format!("/api/v1/jobs/{id}"))
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(body_text(resp).await.contains("\"done\""));
    }
    #[tokio::test]
    async fn errors_are_json_with_codes() {
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::get("/api/v1/jobs/nope")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(body_text(resp).await.contains("job_not_found"));
    }
    #[tokio::test]
    async fn malformed_json_returns_json_400() {
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::post("/api/v1/jobs")
                    .header("authorization", "Bearer test-token")
                    .header("content-type", "application/json")
                    .body(Body::from("{not-valid-json"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
        assert!(body_text(resp).await.contains("\"bad_json\""));
    }
    #[tokio::test]
    async fn oversized_body_returns_json_413() {
        let huge = "a".repeat(MAX_REQUEST_BODY_BYTES + 128);
        let resp = app(Some("test-token".into()))
            .oneshot(
                Request::post("/api/v1/jobs")
                    .header("authorization", "Bearer test-token")
                    .header("content-type", "application/json")
                    .body(Body::from(format!(
                        r#"{{"kind":"echo","payload":"{huge}"}}"#
                    )))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
        assert!(body_text(resp).await.contains("\"payload_too_large\""));
    }
    #[tokio::test]
    async fn memory_and_audit_routes_support_pagination() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let main = core.main_agent().unwrap();
        for i in 0..5 {
            core.add_memory(
                &main.id,
                "durable",
                &format!("fact-{i}"),
                "user",
                "test",
                "C1",
            )
            .unwrap();
            core.audit("user", "", "test.event", &format!("t-{i}"))
                .unwrap();
        }
        let app = router(AppState {
            core,
            plugins: Arc::new(PluginHost::new()),
            api_token: Some("test-token".into()),
        });
        let resp = app
            .clone()
            .oneshot(
                Request::get(format!(
                    "/api/v1/agents/{}/memory?limit=2&offset=1",
                    main.id
                ))
                .header("authorization", "Bearer test-token")
                .body(Body::empty())
                .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
        assert_eq!(v["memory"].as_array().unwrap().len(), 2);
        assert_eq!(v["limit"], 2);
        assert_eq!(v["offset"], 1);

        let resp = app
            .oneshot(
                Request::get("/api/v1/audit?limit=3&offset=1")
                    .header("authorization", "Bearer test-token")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let v: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
        assert_eq!(v["audit"].as_array().unwrap().len(), 3);
        assert_eq!(v["limit"], 3);
        assert_eq!(v["offset"], 1);
    }
}
