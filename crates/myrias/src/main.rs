//! Myrias binary: wires core + API, runs the job loop (specs 02, 06, 07).
use myrias_api::{router, AppState};
use myrias_core::Core;
use myrias_plugin_host::PluginHost;
use std::sync::Arc;

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "myrias — self-hosted personal AI agent platform\n\n\
            Environment:\n  MYRIAS_BIND        bind address (default 127.0.0.1:8787)\n  \
            MYRIAS_DATA_DIR    data directory (default ./data)\n  \
            MYRIAS_MASTER_KEY  master passphrase for secrets encryption\n  \
            MYRIAS_API_TOKEN   bearer token required on /api/v1 (recommended)"
        );
        return;
    }
    let data_dir = std::env::var("MYRIAS_DATA_DIR").unwrap_or_else(|_| "./data".into());
    std::fs::create_dir_all(&data_dir).expect("cannot create data directory");
    let db_path = std::path::Path::new(&data_dir).join("myrias.db");
    let core = Arc::new(
        Core::open(&db_path, std::env::var("MYRIAS_MASTER_KEY").ok())
            .expect("cannot open core database"),
    );
    // Job executor loop (spec 02).
    let jobs_core = core.clone();
    tokio::spawn(async move {
        loop {
            match jobs_core.run_next_job() {
                Ok(true) => continue,
                Ok(false) => tokio::time::sleep(std::time::Duration::from_millis(250)).await,
                Err(e) => {
                    eprintln!("job loop error: {e}");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
        }
    });
    let bind = std::env::var("MYRIAS_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let api_token = std::env::var("MYRIAS_API_TOKEN").ok();
    if api_token.is_none() {
        if let Ok(Some(generated)) = core.ensure_api_token() {
            println!("Generated local API token (shown once): {generated}");
        }
    }
    let plugins = Arc::new(PluginHost::new());
    let state = AppState {
        core,
        plugins,
        api_token,
    };
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| panic!("cannot bind {bind}: {e}"));
    println!("myrias listening on http://{bind}");
    axum::serve(listener, router(state))
        .await
        .expect("server error");
}
