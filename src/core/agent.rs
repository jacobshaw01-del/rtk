//! Explicit, local command-output limits. Never inject response instructions.
use crate::core::{config, user_dirs, user_env};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub exact_pipelines: bool,
    pub use_codex_default: bool,
    pub models: BTreeMap<String, Limits>,
}

impl Settings {
    pub fn empty(&self) -> bool {
        self.models.is_empty() && !self.use_codex_default && !self.exact_pipelines
    }
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Limits {
    pub grep_max_results: Option<usize>,
    pub grep_max_per_file: Option<usize>,
    pub reuse_min_bytes: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Profile {
    model: Option<String>,
    source: &'static str,
    matched: bool,
    pub grep_max_results: usize,
    pub grep_max_per_file: usize,
    pub reuse_min_bytes: usize,
    exact_pipelines: bool,
}

fn selector(settings: &Settings) -> (Option<String>, &'static str) {
    for key in ["RTK_MODEL", "CODEX_MODEL", "CLAUDE_CODE_MODEL"] {
        if let Some(model) = user_env::var(key).filter(|v| !v.trim().is_empty()) {
            return (Some(model), key);
        }
    }
    // The configured default is a hint, never an assertion about a per-turn override.
    if settings.use_codex_default
        && user_env::var("CODEX_THREAD_ID").is_some()
        && let Some(root) = user_dirs::env_path("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| user_dirs::home().map(|h| h.join(".codex")))
        && let Ok(text) = std::fs::read_to_string(root.join("config.toml"))
        && let Ok(value) = toml::from_str::<toml::Value>(&text)
        && let Some(model) = value.get("model").and_then(toml::Value::as_str)
    {
        return (Some(model.to_owned()), "codex-config-default");
    }
    (None, "defaults")
}

pub(crate) fn resolve(config: &config::Config) -> Profile {
    let (model, source) = selector(&config.agent);
    let matched = model.as_ref().and_then(|key| config.agent.models.get(key));
    let defaults = Limits::default();
    let limits = matched.unwrap_or(&defaults);
    Profile {
        model,
        source,
        matched: matched.is_some(),
        grep_max_results: limits
            .grep_max_results
            .filter(|n| *n > 0)
            .unwrap_or(config.limits.grep_max_results),
        grep_max_per_file: limits
            .grep_max_per_file
            .filter(|n| *n > 0)
            .unwrap_or(config.limits.grep_max_per_file),
        reuse_min_bytes: limits.reuse_min_bytes.unwrap_or(1024).max(256),
        exact_pipelines: config.agent.exact_pipelines,
    }
}

pub fn profile() -> Profile {
    resolve(&config::cached_config())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profile_exact_match_only_and_unknown_models_keep_defaults() {
        let mut cfg = config::Config::default();
        cfg.agent.models.insert(
            "example".into(),
            Limits {
                grep_max_results: Some(300),
                grep_max_per_file: Some(45),
                reuse_min_bytes: Some(700),
            },
        );
        user_env::with_vars(
            &[
                ("CODEX_MODEL", Some("example")),
                ("RTK_MODEL", Some("example-old")),
            ],
            || {
                let p = resolve(&cfg);
                assert!(!p.matched);
                assert_eq!(p.grep_max_results, cfg.limits.grep_max_results);
            },
        );
        user_env::with_vars(&[("RTK_MODEL", Some("example"))], || {
            let p = resolve(&cfg);
            assert!(p.matched);
            assert_eq!(
                (p.grep_max_results, p.grep_max_per_file, p.reuse_min_bytes),
                (300, 45, 700)
            );
        });
    }
}
