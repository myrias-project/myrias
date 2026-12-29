//! Axum HTTP API (spec 06). Handlers translate HTTP <-> core, no business rules.
use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{Html, IntoResponse},
    routing::get,
    Json, Router,
};
use myrias_core::Core;
use serde::Deserialize;
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub core: Arc<Core>,
    pub api_token: Option<String>,
}

fn err(status: StatusCode, code: &str, message: &str) -> impl IntoResponse {
    (
        status,
        Json(serde_json::json!({"error":{"code":code,"message":message}})),
    )
}
fn authorised(state: &AppState, headers: &HeaderMap) -> bool {
    match &state.api_token {
        None => true,
        Some(token) => headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|v| v == format!("Bearer {token}"))
            .unwrap_or(false),
    }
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
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        )
        .into_response(),
    }
}
async fn agent_memory(
    State(s): State<AppState>,
    h: HeaderMap,
    Path(id): Path<String>,
) -> axum::response::Response {
    auth!(s, h);
    match s.core.list_memory(&id, 200) {
        Ok(m) => Json(serde_json::json!({"memory": m})).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        )
        .into_response(),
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
    Json(body): Json<CreateJob>,
) -> axum::response::Response {
    auth!(s, h);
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
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        )
        .into_response(),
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
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        )
        .into_response(),
    }
}
async fn list_audit(State(s): State<AppState>, h: HeaderMap) -> axum::response::Response {
    auth!(s, h);
    match s.core.list_audit(200) {
        Ok(a) => Json(serde_json::json!({"audit": a})).into_response(),
        Err(e) => err(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            &e.to_string(),
        )
        .into_response(),
    }
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/", get(index))
        .route("/api/v1/agents", get(list_agents))
        .route("/api/v1/agents/{id}/memory", get(agent_memory))
        .route("/api/v1/jobs", get(list_jobs).post(create_job))
        .route("/api/v1/jobs/{id}", get(get_job))
        .route("/api/v1/audit", get(list_audit))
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
        router(AppState {
            core,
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
    async fn create_and_follow_echo_job_via_api() {
        let core = Arc::new(Core::open_in_memory(None).unwrap());
        let router = router(AppState {
            core: core.clone(),
            api_token: None,
        });
        let resp = router
            .clone()
            .oneshot(
                Request::post("/api/v1/jobs")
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
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(body_text(resp).await.contains("\"done\""));
    }
    #[tokio::test]
    async fn errors_are_json_with_codes() {
        let resp = app(None)
            .oneshot(
                Request::get("/api/v1/jobs/nope")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
        assert!(body_text(resp).await.contains("job_not_found"));
    }
}
