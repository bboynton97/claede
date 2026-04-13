use anyhow::Result;
use serde::Deserialize;
use std::path::PathBuf;

/// Claede's config dir — XDG-style on every platform (never `~/Library/...`),
/// because that's what `docs/DESIGN.md` and muscle memory assume.
pub fn config_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CONFIG_HOME") {
        return PathBuf::from(xdg).join("claede");
    }
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("claede")
}

#[derive(Debug, Deserialize)]
pub struct Settings {
    #[serde(default)]
    pub general: GeneralSettings,
}

#[derive(Debug, Deserialize)]
pub struct GeneralSettings {
    #[serde(default = "default_theme")]
    pub theme: String,

    /// Advisory font hint — not consumed yet, reserved for future font
    /// detection / capability fallback logic.
    #[serde(default)]
    #[allow(dead_code)]
    pub font: Option<String>,

    #[serde(default)]
    pub extra_theme_dirs: Vec<String>,
}

impl Default for GeneralSettings {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            font: None,
            extra_theme_dirs: vec![],
        }
    }
}

fn default_theme() -> String {
    "random".into()
}

impl Settings {
    pub fn load() -> Result<Self> {
        let config_path = Self::config_path();

        if config_path.exists() {
            let content = std::fs::read_to_string(&config_path)?;
            let settings: Settings = toml::from_str(&content)?;
            Ok(settings)
        } else {
            Ok(Self::default())
        }
    }

    pub fn config_path() -> PathBuf {
        config_dir().join("config.toml")
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            general: GeneralSettings::default(),
        }
    }
}
