//! Interface text comes from `locales/*.json`: the UI sources hold keys, never words.

use std::path::{Path, PathBuf};

fn ui_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("ui")
}

fn read(name: &str) -> String {
    std::fs::read_to_string(ui_dir().join(name)).unwrap()
}

fn catalog(lang: &str) -> serde_json::Map<String, serde_json::Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../locales")
        .join(format!("{lang}.json"));
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

/// Text between a tag's `>` and the next `<` that reads like words, e.g. `>Save<`.
fn word_literals(line: &str) -> Vec<String> {
    let mut found = vec![];
    let mut rest = line;
    while let Some(open) = rest.find('>') {
        // `=>` is an arrow function and `->` a comment, not the end of a tag.
        let is_tag_end = open == 0 || !matches!(rest.as_bytes()[open - 1], b'=' | b'-');
        let after = &rest[open + 1..];
        let Some(close) = after.find('<') else { break };
        let text = &after[..close];
        let wordy = text
            .as_bytes()
            .windows(2)
            .any(|w| w[0].is_ascii_alphabetic() && w[1].is_ascii_alphabetic());
        if is_tag_end && wordy && !text.contains(['$', '{', '}', '(', ';', '=']) {
            found.push(text.trim().to_string());
        }
        rest = &after[close..];
    }
    found
}

/// Literal keys passed to `t('…')` and named in `data-i18n="…"`.
fn used_keys(text: &str) -> Vec<String> {
    let mut keys = vec![];
    for (start, end) in [("t('", "'"), ("data-i18n=\"", "\""), ("data-i18n-title=\"", "\"")] {
        let mut rest = text;
        while let Some(i) = rest.find(start) {
            // `t(` must be the function itself, not the end of a name such as `closest(`.
            let own_call = i == 0 || !matches!(rest.as_bytes()[i - 1], b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'_' | b'.');
            let after = &rest[i + start.len()..];
            let Some(j) = after.find(end) else { break };
            let key = &after[..j];
            if own_call && !key.is_empty() && !key.ends_with('.') {
                keys.push(key.to_string());
            }
            rest = &after[j..];
        }
    }
    keys
}

#[test]
fn no_ui_text_in_ui_sources() {
    let mut found = vec![];
    for name in ["index.html", "app.js"] {
        for (n, line) in read(name).lines().enumerate() {
            if line.chars().any(is_arabic) {
                found.push(format!("{name}:{}: Arabic text", n + 1));
            }
            for w in word_literals(line) {
                found.push(format!("{name}:{}: literal {w:?}", n + 1));
            }
        }
    }
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in ["main.rs", "commands.rs"] {
        let text = std::fs::read_to_string(src.join(name)).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.chars().any(is_arabic) {
                found.push(format!("src/{name}:{}: Arabic text", n + 1));
            }
        }
    }
    assert!(found.is_empty(), "text that belongs in locales/:\n{}", found.join("\n"));
}

#[test]
fn every_ui_key_exists_in_both_catalogs() {
    let (ar, en) = (catalog("ar"), catalog("en"));
    let mut missing = vec![];
    for name in ["index.html", "app.js"] {
        for key in used_keys(&read(name)) {
            if !ar.contains_key(&key) || !en.contains_key(&key) {
                missing.push(format!("{name}: {key}"));
            }
        }
    }
    let js = read("app.js");
    let sections = js.split("const SECTIONS = [").nth(1).unwrap().split(']').next().unwrap();
    let extra = js.split("const EXTRA = [").nth(1).unwrap().split(']').next().unwrap();
    for id in sections.split(',').chain(extra.split(',')) {
        let key = format!("section.{}", id.trim().trim_matches('\''));
        if !ar.contains_key(&key) || !en.contains_key(&key) {
            missing.push(key);
        }
    }
    assert!(missing.is_empty(), "missing keys: {missing:?}");
}

#[test]
fn literal_scan_catches_words_but_not_code() {
    assert_eq!(word_literals("<button>Save</button>"), vec!["Save"]);
    assert!(word_literals("<b>${esc(x)}</b>").is_empty());
    assert!(word_literals("const f = (x) => x < 3;").is_empty());
    assert_eq!(
        used_keys("t('ui.apply') <a data-i18n=\"app.name\">"),
        vec!["ui.apply", "app.name"]
    );
    assert!(used_keys("el.closest('.card'); split('+')").is_empty());
}
