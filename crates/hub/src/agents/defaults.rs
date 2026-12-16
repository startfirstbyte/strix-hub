//! The model and effort a provider's own CLI uses when Strix passes none.
//! They come from the CLI's settings file, so the UI can name what "Default" means.

use std::path::PathBuf;

use serde_json::Value;

use super::Provider;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct CliDefaults {
    pub(crate) model: Option<String>,
    pub(crate) effort: Option<String>,
}

pub(crate) fn read(provider: Provider) -> CliDefaults {
    match provider {
        Provider::Claude => claude(),
        Provider::Codex => codex(),
        // `agy` keeps no default in a file Strix can read.
        Provider::Antigravity => CliDefaults::default(),
    }
}

fn claude() -> CliDefaults {
    let dir = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".claude")));
    let settings = dir
        .and_then(|dir| std::fs::read(dir.join("settings.json")).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let from_settings = |key: &str| {
        settings
            .as_ref()
            .and_then(|settings| settings[key].as_str())
            .map(str::to_owned)
    };
    CliDefaults {
        model: non_empty(std::env::var("ANTHROPIC_MODEL").ok()).or_else(|| from_settings("model")),
        effort: from_settings("effortLevel"),
    }
}

fn codex() -> CliDefaults {
    let home = std::env::var_os("CODEX_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(dirs::home_dir()?.join(".codex")));
    home.and_then(|home| std::fs::read_to_string(home.join("config.toml")).ok())
        .map(|config| parse_codex_config(&config))
        .unwrap_or_default()
}

/// Reads the two top-level keys; a table such as `[profiles.x]` ends the top level.
fn parse_codex_config(config: &str) -> CliDefaults {
    let mut defaults = CliDefaults::default();
    for line in config.lines().map(str::trim) {
        if line.starts_with('[') {
            break;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value
            .split('#')
            .next()
            .unwrap_or("")
            .trim()
            .trim_matches('"');
        match key.trim() {
            "model" => defaults.model = non_empty(Some(value.to_owned())),
            "model_reasoning_effort" => defaults.effort = non_empty(Some(value.to_owned())),
            _ => {}
        }
    }
    defaults
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_top_level_codex_keys_only() {
        let defaults = parse_codex_config(
            "model = \"gpt-6.3-astra\" # chosen\nmodel_reasoning_effort = \"low\"\n\n[profiles.fast]\nmodel = \"other\"\n",
        );
        assert_eq!(defaults.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(defaults.effort.as_deref(), Some("low"));
        assert_eq!(parse_codex_config("model = \"\"\n"), CliDefaults::default());
    }
}
