//! Myrias binary: wires core + API, runs the job loop (specs 02, 06, 07).
use myrias_api::{router, AppState, CorePluginStore};
use myrias_core::Core;
use myrias_plugin_host::PluginHost;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

fn run_healthcheck() -> i32 {
    let bind = std::env::var("MYRIAS_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let port = bind.rsplit(':').next().unwrap_or("8787");
    let addr = format!("127.0.0.1:{port}");
    let Ok(sock_addr) = addr.parse() else {
        return 1;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&sock_addr, Duration::from_secs(2)) else {
        return 1;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(b"GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .is_err()
    {
        return 1;
    }
    let mut buf = [0u8; 256];
    let Ok(n) = stream.read(&mut buf) else {
        return 1;
    };
    let head = String::from_utf8_lossy(&buf[..n]);
    if head.starts_with("HTTP/1.1 200") || head.starts_with("HTTP/1.0 200") {
        0
    } else {
        1
    }
}

fn write_token_file(path: &std::path::Path, token: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(path)?
    };
    #[cfg(not(unix))]
    let mut file = std::fs::File::create(path)?;
    file.write_all(token.as_bytes())?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--healthcheck") {
        std::process::exit(run_healthcheck());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "myrias — self-hosted personal AI agent platform\n\n\
            Options:\n  --healthcheck      probe local GET /health and exit 0 on HTTP 200\n\n\
            Environment:\n  MYRIAS_BIND        bind address (default 127.0.0.1:8787)\n  \
            MYRIAS_DATA_DIR    data directory (default ./data)\n  \
            MYRIAS_MASTER_KEY  master passphrase for secrets encryption\n  \
            MYRIAS_API_TOKEN   bearer token required on /api/v1 (recommended)"
        );
        return;
    }
    let data_dir = std::env::var("MYRIAS_DATA_DIR").unwrap_or_else(|_| "./data".into());
    let data_path = std::path::Path::new(&data_dir);
    if let Err(e) = std::fs::create_dir_all(data_path) {
        eprintln!("cannot create data directory {}: {e}", data_path.display());
        std::process::exit(1);
    }
    let db_path = data_path.join("myrias.db");
    let core = Arc::new(
        Core::open(&db_path, std::env::var("MYRIAS_MASTER_KEY").ok()).unwrap_or_else(|e| {
            eprintln!("cannot open core database {}: {e}", db_path.display());
            std::process::exit(1);
        }),
    );

    // Auth init must succeed before binding any port (spec 06, EX-SEC-2).
    let api_token = match std::env::var("MYRIAS_API_TOKEN") {
        Ok(tok) => {
            if tok.trim().is_empty() {
                eprintln!("MYRIAS_API_TOKEN is set but empty; refusing to start unauthenticated");
                std::process::exit(1);
            }
            Some(tok)
        }
        Err(_) => {
            let generated = match core.ensure_api_token() {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("cannot initialise local API token: {e}");
                    std::process::exit(1);
                }
            };
            if let Some(token) = generated {
                let token_path = data_path.join("api.token");
                if let Err(e) = write_token_file(&token_path, &token) {
                    eprintln!(
                        "cannot write generated API token to {}: {e}",
                        token_path.display()
                    );
                    std::process::exit(1);
                }
                println!(
                    "Generated local API token written to {} (mode 0600)",
                    token_path.display()
                );
            }
            match core.has_api_token() {
                Ok(true) => None,
                Ok(false) => {
                    eprintln!("no API token configured after init; refusing to start");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("cannot verify API token state: {e}");
                    std::process::exit(1);
                }
            }
        }
    };

    let bind = std::env::var("MYRIAS_BIND").unwrap_or_else(|_| "127.0.0.1:8787".into());
    let plugins_root = data_path.join("plugins");
    let plugins = Arc::new(
        PluginHost::open(
            plugins_root.clone(),
            Arc::new(CorePluginStore(core.clone())),
        )
        .unwrap_or_else(|e| {
            eprintln!(
                "cannot initialise plugin registry at {}: {e}",
                plugins_root.display()
            );
            std::process::exit(1);
        }),
    );
    let state = AppState {
        core: core.clone(),
        plugins,
        api_token,
    };
    let listener = tokio::net::TcpListener::bind(&bind)
        .await
        .unwrap_or_else(|e| {
            eprintln!("cannot bind {bind}: {e}");
            std::process::exit(1);
        });
    // Job executor loop (spec 02).
    let jobs_core = core;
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
    println!("myrias listening on http://{bind}");
    axum::serve(listener, router(state))
        .await
        .expect("server error");
}
