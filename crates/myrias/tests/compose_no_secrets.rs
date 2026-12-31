//! Deployment policy test (spec 07): `compose.yaml` must never contain
//! hard-coded secret values (mapping or YAML list forms).
use std::path::Path;

const SENSITIVE_KEYS: &[&str] = &[
    "MYRIAS_MASTER_KEY",
    "MYRIAS_API_TOKEN",
    "API_KEY",
    "SECRET",
    "PASSWORD",
    "TOKEN",
];

fn check_compose_content(content: &str) -> Result<(), String> {
    for (idx, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        // Strip leading YAML list marker (`- `) and optional surrounding quotes.
        let candidate = line.strip_prefix('-').map(str::trim_start).unwrap_or(line);
        let candidate = candidate
            .strip_prefix('"')
            .or_else(|| candidate.strip_prefix('\''))
            .unwrap_or(candidate);
        let upper = candidate.to_ascii_uppercase();
        for key in SENSITIVE_KEYS {
            if upper.starts_with(&format!("{key}:")) || upper.starts_with(&format!("{key}=")) {
                return Err(format!(
                    "compose.yaml line {} sets sensitive variable {key}",
                    idx + 1
                ));
            }
        }
    }
    Ok(())
}

#[test]
fn compose_file_has_no_secret_values() {
    let compose_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../compose.yaml");
    let content = std::fs::read_to_string(&compose_path).expect("cannot read compose.yaml");
    if let Err(msg) = check_compose_content(&content) {
        panic!("{msg}");
    }
}

#[test]
fn compose_check_catches_list_and_quoted_secret_forms() {
    assert!(check_compose_content("environment:\n  MYRIAS_API_TOKEN: \"abc\"\n").is_err());
    assert!(check_compose_content("environment:\n  - MYRIAS_API_TOKEN=abc\n").is_err());
    assert!(check_compose_content("environment:\n  - \"MYRIAS_API_TOKEN=abc\"\n").is_err());
    assert!(check_compose_content("environment:\n  - 'MYRIAS_MASTER_KEY=abc'\n").is_err());
    assert!(check_compose_content("environment:\n  # MYRIAS_API_TOKEN=comment\n").is_ok());
    assert!(check_compose_content("environment:\n  - MYRIAS_BIND=0.0.0.0:8787\n").is_ok());
}
