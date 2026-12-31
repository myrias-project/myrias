//! Fail-closed startup and token file tests (spec 06, EX-SEC-2).
use myrias_core::Core;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

fn temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "myrias-auth-{label}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn http_get(port: u16, path: &str, bearer: Option<&str>) -> std::io::Result<String> {
    let mut stream = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_millis(500),
    )?;
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let auth_header = bearer
        .map(|t| format!("Authorization: Bearer {t}\r\n"))
        .unwrap_or_default();
    let req = format!(
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth_header}Connection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes())?;
    let mut out = String::new();
    stream.read_to_string(&mut out)?;
    Ok(out)
}

#[test]
fn startup_fails_closed_when_token_cannot_be_generated() {
    let dir = temp_dir("ro");
    let db = dir.join("myrias.db");
    // Pre-create DB with schema & main agent, but without any API token row.
    {
        let _core = Core::open(&db, None).expect("init db");
    }
    // Make database and directory read-only so token generation cannot write.
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o444)).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();

    let port = free_port();
    let bin = env!("CARGO_BIN_EXE_myrias");
    let output = Command::new(bin)
        .env("MYRIAS_DATA_DIR", &dir)
        .env("MYRIAS_BIND", format!("127.0.0.1:{port}"))
        .env_remove("MYRIAS_API_TOKEN")
        .output()
        .expect("spawn myrias");

    // Verify no listener was opened on the requested port.
    let connected = TcpStream::connect_timeout(
        &format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_millis(200),
    )
    .is_ok();

    // Restore permissions before cleanup/asserts.
    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755));
    let _ = std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o644));
    let _ = std::fs::remove_dir_all(&dir);

    assert!(
        !output.status.success(),
        "expected non-zero exit when token cannot be generated; stdout={}, stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        !connected,
        "expected no port open when startup fails closed"
    );
}

#[test]
fn generated_token_written_0600_not_logged_and_required_on_api() {
    let dir = temp_dir("gen");
    let port = free_port();
    let bin = env!("CARGO_BIN_EXE_myrias");
    let mut child = Command::new(bin)
        .env("MYRIAS_DATA_DIR", &dir)
        .env("MYRIAS_BIND", format!("127.0.0.1:{port}"))
        .env_remove("MYRIAS_API_TOKEN")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn myrias");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut healthy = false;
    while Instant::now() < deadline {
        if let Ok(resp) = http_get(port, "/health", None) {
            if resp.starts_with("HTTP/1.1 200") || resp.starts_with("HTTP/1.0 200") {
                healthy = true;
                break;
            }
        }
        if child.try_wait().unwrap().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }

    let token_path = dir.join("api.token");
    let token_exists = token_path.exists();
    let token_mode =
        token_exists.then(|| std::fs::metadata(&token_path).unwrap().permissions().mode() & 0o777);
    let token = if token_exists {
        std::fs::read_to_string(&token_path)
            .unwrap()
            .trim()
            .to_string()
    } else {
        String::new()
    };

    let unauth_resp = http_get(port, "/api/v1/agents", None).unwrap_or_default();
    let auth_resp = if !token.is_empty() {
        http_get(port, "/api/v1/agents", Some(&token)).unwrap_or_default()
    } else {
        String::new()
    };

    let _ = child.kill();
    let output = child.wait_with_output().expect("collect child output");
    let logs = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let _ = std::fs::remove_dir_all(&dir);

    assert!(healthy, "binary did not become healthy; logs={logs}");
    assert!(
        token_exists,
        "expected api.token file at {}; logs={logs}",
        token_path.display()
    );
    assert_eq!(token_mode, Some(0o600), "api.token must have mode 0600");
    assert!(
        unauth_resp.starts_with("HTTP/1.1 401") || unauth_resp.starts_with("HTTP/1.0 401"),
        "expected 401 without token, got: {unauth_resp}"
    );
    assert!(
        auth_resp.starts_with("HTTP/1.1 200") || auth_resp.starts_with("HTTP/1.0 200"),
        "expected 200 with generated token, got: {auth_resp}"
    );
    assert!(
        logs.contains("api.token"),
        "expected logs to mention api.token path; logs={logs}"
    );
    assert!(
        !logs.contains(&token),
        "token plaintext must never appear in logs; logs={logs}"
    );
}
