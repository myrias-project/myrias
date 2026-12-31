//! Shared plugin types and manifest validation (spec 03).
use serde::{Deserialize, Serialize};

/// Plugin API version implemented by this core.
pub const PLUGIN_API_VERSION: &str = "0.1";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PluginFamily {
    ModelProvider,
    Harness,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Execution {
    Wasm,
    Subprocess,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Permissions {
    #[serde(default)]
    pub network_domains: Vec<String>,
    #[serde(default)]
    pub directories: Vec<String>,
    #[serde(default)]
    pub secrets: Vec<String>,
    #[serde(default)]
    pub tools: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub licence: String,
    pub family: PluginFamily,
    pub plugin_api: String,
    pub execution: Execution,
    pub entrypoint: String,
    #[serde(default)]
    pub permissions: Permissions,
}

#[derive(Debug, thiserror::Error)]
pub enum ManifestError {
    #[error("invalid manifest: {0}")]
    Invalid(String),
    #[error("incompatible plugin API version: {0}")]
    IncompatibleApi(String),
    #[error("permission violates core rules: {0}")]
    CoreRuleViolation(String),
}

fn is_safe_relative(p: &str) -> bool {
    !p.is_empty() && !p.starts_with('/') && !p.split('/').any(|s| s == ".." || s.is_empty())
}

/// Check whether a plugin API version is compatible with the core API version (spec 03).
///
/// - For `0.x`: strict `major.minor` equality (`plugin == core`).
/// - For `>= 1.0`: same major and `plugin.minor <= core.minor`.
pub fn is_compatible_api(plugin_api: &str, core_api: &str) -> bool {
    let parse = |s: &str| -> Option<(u64, u64)> {
        let mut parts = s.split('.');
        let major = parts.next()?.parse().ok()?;
        let minor = parts.next()?.parse().ok()?;
        if parts.next().is_some() {
            return None;
        }
        Some((major, minor))
    };
    match (parse(plugin_api), parse(core_api)) {
        (Some((0, pmin)), Some((0, cmin))) => pmin == cmin,
        (Some((pmaj, pmin)), Some((cmaj, cmin))) if cmaj >= 1 => pmaj == cmaj && pmin <= cmin,
        _ => false,
    }
}

impl Manifest {
    pub fn parse(toml_text: &str) -> Result<Self, ManifestError> {
        let m: Manifest =
            toml::from_str(toml_text).map_err(|e| ManifestError::Invalid(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }
    pub fn validate(&self) -> Result<(), ManifestError> {
        let bad = |s: &str| ManifestError::Invalid(s.to_string());
        if self.id.is_empty()
            || !self
                .id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        {
            return Err(bad("id must match [a-z0-9-]"));
        }
        for (f, v) in [
            ("name", &self.name),
            ("version", &self.version),
            ("author", &self.author),
            ("licence", &self.licence),
        ] {
            if v.trim().is_empty() {
                return Err(bad(&format!("{f} must not be empty")));
            }
        }
        if !is_compatible_api(&self.plugin_api, PLUGIN_API_VERSION) {
            return Err(ManifestError::IncompatibleApi(format!(
                "requested {}, core implements {} (0.x requires exact match; >=1.0 requires same major and plugin minor <= core minor)",
                self.plugin_api, PLUGIN_API_VERSION
            )));
        }
        if !is_safe_relative(&self.entrypoint) {
            return Err(bad("entrypoint must be a safe relative path"));
        }
        for d in &self.permissions.directories {
            if !is_safe_relative(d) {
                return Err(bad("permission directory must be a safe relative path"));
            }
        }
        for t in &self.permissions.tools {
            let t = t.to_ascii_lowercase();
            if t.contains("messaging.send")
                || t.contains("send_message")
                || t.contains("lower_confidentiality")
                || t.contains("widen_permissions")
            {
                return Err(ManifestError::CoreRuleViolation(t));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CapabilitySheet {
    pub family: PluginFamily,
    #[serde(default)]
    pub tool_calls: bool,
    #[serde(default)]
    pub streaming: bool,
    #[serde(default)]
    pub context_tokens: Option<u64>,
    #[serde(default)]
    pub cost_model: String,
    #[serde(default)]
    pub confidentiality: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    const GOOD: &str = r#"
id = "echo-harness"
name = "Echo Harness"
version = "0.1.0"
author = "Myrias contributors"
licence = "Apache-2.0"
family = "harness"
plugin_api = "0.1"
execution = "subprocess"
entrypoint = "echo_harness.py"
[permissions]
network_domains = []
directories = []
secrets = []
tools = []
"#;
    #[test]
    fn valid_manifest_parses() {
        assert!(Manifest::parse(GOOD).is_ok());
    }
    #[test]
    fn manifest_missing_field_refused() {
        assert!(Manifest::parse(&GOOD.replace("author = \"Myrias contributors\"\n", "")).is_err());
    }
    #[test]
    fn manifest_unknown_permission_refused() {
        assert!(
            Manifest::parse(&GOOD.replace("tools = []", "tools = []\nroot_access = true")).is_err()
        );
    }
    #[test]
    fn manifest_path_traversal_refused() {
        assert!(Manifest::parse(&GOOD.replace("echo_harness.py", "../escape.py")).is_err());
    }
    #[test]
    fn incompatible_plugin_api_refused() {
        assert!(matches!(
            Manifest::parse(&GOOD.replace("\"0.1\"", "\"9.9\"")),
            Err(ManifestError::IncompatibleApi(_))
        ));
        assert!(matches!(
            Manifest::parse(&GOOD.replace("\"0.1\"", "\"0.0\"")),
            Err(ManifestError::IncompatibleApi(_))
        ));
    }
    #[test]
    fn plugin_api_0x_requires_exact_minor() {
        assert!(Manifest::parse(GOOD).is_ok());
        for bad in ["0.0", "0.2", "0.99", "1.0", "9.9"] {
            assert!(
                matches!(
                    Manifest::parse(&GOOD.replace("\"0.1\"", &format!("\"{bad}\""))),
                    Err(ManifestError::IncompatibleApi(_))
                ),
                "expected {bad} to be refused on core API 0.1"
            );
        }
    }
    #[test]
    fn plugin_api_1x_allows_older_or_equal_minor_only() {
        assert!(is_compatible_api("1.0", "1.2"));
        assert!(is_compatible_api("1.1", "1.2"));
        assert!(is_compatible_api("1.2", "1.2"));
        assert!(!is_compatible_api("1.3", "1.2"));
        assert!(!is_compatible_api("0.9", "1.2"));
        assert!(!is_compatible_api("2.0", "1.2"));
        assert!(is_compatible_api("0.1", "0.1"));
        assert!(!is_compatible_api("0.2", "0.1"));
        assert!(!is_compatible_api("0.99", "0.1"));
    }
    #[test]
    fn core_rule_violating_permission_refused_at_install() {
        assert!(matches!(
            Manifest::parse(&GOOD.replace("tools = []", "tools = [\"messaging.send\"]")),
            Err(ManifestError::CoreRuleViolation(_))
        ));
    }
}
