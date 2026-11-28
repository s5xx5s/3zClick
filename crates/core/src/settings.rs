//! App preferences kept next to the tool in `config/settings.json`, so they travel with it.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zclick_i18n::Lang;

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Settings {
    /// `None` follows the Windows display language.
    pub language: Option<Lang>,
}

impl Settings {
    pub fn lang(&self) -> Lang {
        self.language.unwrap_or_else(zclick_i18n::system_lang)
    }
}

pub fn settings_path(base: &Path) -> PathBuf {
    base.join("config").join("settings.json")
}

/// A missing or unreadable file gives the defaults.
pub fn load_settings(base: &Path) -> Settings {
    std::fs::read_to_string(settings_path(base))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(base: &Path, s: &Settings) -> anyhow::Result<()> {
    let path = settings_path(base);
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(path, serde_json::to_string_pretty(s)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_fallback_to_system_language() {
        let d = tempfile::tempdir().unwrap();
        let missing = load_settings(d.path());
        assert_eq!(missing, Settings::default());
        assert_eq!(missing.lang(), zclick_i18n::system_lang());
        std::fs::create_dir_all(d.path().join("config")).unwrap();
        std::fs::write(settings_path(d.path()), "{oops").unwrap();
        assert_eq!(load_settings(d.path()).lang(), zclick_i18n::system_lang());
        std::fs::write(settings_path(d.path()), r#"{"language":"fr"}"#).unwrap();
        assert_eq!(load_settings(d.path()), Settings::default());
    }

    #[test]
    fn settings_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let s = Settings {
            language: Some(Lang::En),
        };
        save_settings(d.path(), &s).unwrap();
        assert_eq!(load_settings(d.path()), s);
        assert_eq!(load_settings(d.path()).lang(), Lang::En);
    }
}
