//! Deployment policy test (spec 07): `compose.yaml` must never contain
//! hard-coded secret values.
use std::path::Path;

#[test]
fn compose_file_has_no_secret_values() {
    let compose_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../compose.yaml");
    let content = std::fs::read_to_string(&compose_path).expect("cannot read compose.yaml");
    for (idx, raw_line) in content.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        for key in [
            "MYRIAS_MASTER_KEY",
            "MYRIAS_API_TOKEN",
            "API_KEY",
            "SECRET",
            "PASSWORD",
            "TOKEN",
        ] {
            if upper.starts_with(&format!("{key}:")) || upper.starts_with(&format!("{key}=")) {
                panic!(
                    "compose.yaml line {} sets sensitive variable {key}",
                    idx + 1
                );
            }
        }
    }
}
