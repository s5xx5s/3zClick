//! User-facing text belongs in `locales/*.json`, not in Rust sources.
//! The keyboard layout table is data, not UI text, so its entries are allowed.

use std::path::Path;

/// Code before the test module; tests may hold Arabic sample data.
fn non_test_code(text: &str) -> &str {
    text.find("#[cfg(test)]").map_or(text, |i| &text[..i])
}

/// A `(key, "letters")` entry of the layout table.
fn is_layout_entry(line: &str) -> bool {
    let l = line.trim();
    l.starts_with("('") && l.ends_with("\"),")
}

fn is_arabic(c: char) -> bool {
    matches!(c, '\u{0600}'..='\u{06FF}' | '\u{0750}'..='\u{077F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFF}')
}

#[test]
fn no_ui_text_in_rust_sources() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut found = vec![];
    for name in ["lib.rs", "main.rs"] {
        let text = std::fs::read_to_string(src.join(name)).unwrap();
        for (n, line) in non_test_code(&text).lines().enumerate() {
            if !is_layout_entry(line) && line.chars().any(is_arabic) {
                found.push(format!("{name}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(found.is_empty(), "text that belongs in locales/:\n{}", found.join("\n"));
}
