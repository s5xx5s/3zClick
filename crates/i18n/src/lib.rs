//! Arabic and English text catalogs for 3zClick.
//!
//! Every user-visible string lives in `locales/<lang>.json` as a flat `key -> text` map.
//! Placeholders are written as `{name}` and filled with [`tf`].

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    Ar,
    En,
}

impl Lang {
    pub const ALL: [Lang; 2] = [Lang::Ar, Lang::En];

    pub fn code(self) -> &'static str {
        match self {
            Lang::Ar => "ar",
            Lang::En => "en",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        match code.to_ascii_lowercase().as_str() {
            "ar" => Some(Lang::Ar),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    pub fn is_rtl(self) -> bool {
        self == Lang::Ar
    }
}

/// Maps a Windows LANGID to the closest supported language (Arabic for any Arabic locale).
pub fn lang_for_langid(langid: u16) -> Lang {
    const LANG_ARABIC: u16 = 0x01;
    if langid & 0x3FF == LANG_ARABIC {
        Lang::Ar
    } else {
        Lang::En
    }
}

/// The language of the Windows user interface.
pub fn system_lang() -> Lang {
    lang_for_langid(unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() })
}

/// The whole catalog of `lang`, for front ends that do their own lookups.
pub fn catalog(lang: Lang) -> &'static Map<String, Value> {
    static AR: OnceLock<Map<String, Value>> = OnceLock::new();
    static EN: OnceLock<Map<String, Value>> = OnceLock::new();
    let parse = |json: &str| serde_json::from_str(json).expect("locale files are valid JSON objects");
    match lang {
        Lang::Ar => AR.get_or_init(|| parse(include_str!("../../../locales/ar.json"))),
        Lang::En => EN.get_or_init(|| parse(include_str!("../../../locales/en.json"))),
    }
}

/// The text for `key`, if the catalog has it.
pub fn lookup(lang: Lang, key: &str) -> Option<&'static str> {
    catalog(lang).get(key).and_then(Value::as_str)
}

/// The text for `key`, or the key itself when it is missing.
pub fn t(lang: Lang, key: &str) -> String {
    lookup(lang, key).unwrap_or(key).to_string()
}

/// [`t`] with `{name}` placeholders replaced by `args`.
pub fn tf(lang: Lang, key: &str, args: &[(&str, &str)]) -> String {
    args.iter().fold(t(lang, key), |text, (name, value)| {
        text.replace(&format!("{{{name}}}"), value)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn placeholders(s: &str) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let mut rest = s;
        while let Some(i) = rest.find('{') {
            let Some(j) = rest[i..].find('}') else { break };
            out.insert(rest[i + 1..i + j].to_string());
            rest = &rest[i + j + 1..];
        }
        out
    }

    #[test]
    fn catalogs_have_identical_keys() {
        let ar: BTreeSet<&String> = catalog(Lang::Ar).keys().collect();
        let en: BTreeSet<&String> = catalog(Lang::En).keys().collect();
        assert!(!ar.is_empty());
        assert_eq!(
            ar.difference(&en).collect::<Vec<_>>(),
            Vec::<&&String>::new(),
            "missing in en"
        );
        assert_eq!(
            en.difference(&ar).collect::<Vec<_>>(),
            Vec::<&&String>::new(),
            "missing in ar"
        );
    }

    #[test]
    fn placeholders_match_between_languages() {
        for (k, v) in catalog(Lang::Ar) {
            let en = catalog(Lang::En)[k].as_str().unwrap();
            assert_eq!(placeholders(v.as_str().unwrap()), placeholders(en), "{k}");
        }
    }

    #[test]
    fn every_value_is_non_empty_text() {
        for lang in Lang::ALL {
            for (k, v) in catalog(lang) {
                assert!(v.as_str().is_some_and(|s| !s.trim().is_empty()), "{k} ({})", lang.code());
            }
        }
    }

    #[test]
    fn tf_replaces_named_args() {
        assert_eq!(tf(Lang::En, "app.install.title", &[("name", "VLC")]), "Install VLC");
        assert_eq!(tf(Lang::Ar, "app.install.title", &[("name", "VLC")]), "تثبيت VLC");
    }

    /// UTF-8 read as Windows-1256 and saved again turns Arabic into these sequences.
    #[test]
    fn arabic_catalog_is_not_double_encoded() {
        for (key, value) in catalog(Lang::Ar) {
            let text = value.as_str().unwrap_or_default();
            for bad in ["ط§ظ„", "ظ‚ظ„", "ظ…", "ط¨"] {
                assert!(!text.contains(bad), "double-encoded Arabic in {key}");
            }
        }
        assert_eq!(t(Lang::Ar, "keyflip.name"), "قلب النص");
        assert_eq!(t(Lang::Ar, "keyflip.menu.exit"), "خروج");
    }

    #[test]
    fn missing_key_returns_key() {
        assert_eq!(t(Lang::Ar, "no.such.key"), "no.such.key");
    }

    #[test]
    fn langid_mapping() {
        assert_eq!(lang_for_langid(0x0401), Lang::Ar);
        assert_eq!(lang_for_langid(0x0C01), Lang::Ar);
        assert_eq!(lang_for_langid(0x0409), Lang::En);
        assert_eq!(lang_for_langid(0x040C), Lang::En);
    }

    #[test]
    fn codes_roundtrip() {
        for l in Lang::ALL {
            assert_eq!(Lang::from_code(l.code()), Some(l));
        }
        assert_eq!(Lang::from_code("AR"), Some(Lang::Ar));
        assert_eq!(Lang::from_code("fr"), None);
    }
}
