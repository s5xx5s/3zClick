//! Arabic (101) ⇄ US keyboard text conversion by key position, plus KeyFlip's config.
use serde::{Deserialize, Serialize};
use std::path::Path;
use zclick_i18n::Lang;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    ToArabic,
    ToEnglish,
}

/// (character on the US layout, what the same key types on Arabic 101).
pub const PAIRS: &[(char, &str)] = &[
    ('`', "ذ"),
    ('q', "ض"),
    ('w', "ص"),
    ('e', "ث"),
    ('r', "ق"),
    ('t', "ف"),
    ('y', "غ"),
    ('u', "ع"),
    ('i', "ه"),
    ('o', "خ"),
    ('p', "ح"),
    ('[', "ج"),
    (']', "د"),
    ('a', "ش"),
    ('s', "س"),
    ('d', "ي"),
    ('f', "ب"),
    ('g', "ل"),
    ('h', "ا"),
    ('j', "ت"),
    ('k', "ن"),
    ('l', "م"),
    (';', "ك"),
    ('\'', "ط"),
    ('z', "ئ"),
    ('x', "ء"),
    ('c', "ؤ"),
    ('v', "ر"),
    ('b', "لا"),
    ('n', "ى"),
    ('m', "ة"),
    (',', "و"),
    ('.', "ز"),
    ('/', "ظ"),
    ('~', "\u{0651}"),
    ('Q', "\u{064E}"),
    ('W', "\u{064B}"),
    ('E', "\u{064F}"),
    ('R', "\u{064C}"),
    ('T', "لإ"),
    ('Y', "إ"),
    ('U', "\u{2018}"),
    ('I', "÷"),
    ('O', "×"),
    ('P', "؛"),
    ('{', "<"),
    ('}', ">"),
    ('A', "\u{0650}"),
    ('S', "\u{064D}"),
    ('D', "]"),
    ('F', "["),
    ('G', "لأ"),
    ('H', "أ"),
    ('J', "ـ"),
    ('K', "،"),
    ('L', "/"),
    ('Z', "~"),
    ('X', "\u{0652}"),
    ('C', "}"),
    ('V', "{"),
    ('B', "لآ"),
    ('N', "آ"),
    ('M', "\u{2019}"),
    ('<', ","),
    ('>', "."),
    ('?', "؟"),
];

fn is_arabic(c: char) -> bool {
    ('\u{0600}'..='\u{06FF}').contains(&c)
}

pub fn detect(s: &str) -> Option<Dir> {
    let arabic = s.chars().filter(|&c| is_arabic(c)).count();
    let latin = s.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if arabic > latin {
        Some(Dir::ToEnglish)
    } else if latin > 0 {
        Some(Dir::ToArabic)
    } else {
        None
    }
}

pub fn convert(s: &str, d: Dir) -> String {
    // All capitals and no lowercase = typed with Caps Lock, which Arabic letters ignore: use the plain keys.
    // (A single capital is ambiguous, so it keeps its Shift meaning.)
    let caps_lock = s.chars().filter(|c| c.is_ascii_uppercase()).count() >= 2 && !s.chars().any(|c| c.is_ascii_lowercase());
    let lowered;
    let s = if d == Dir::ToArabic && caps_lock {
        lowered = s.to_ascii_lowercase();
        lowered.as_str()
    } else {
        s
    };
    match d {
        Dir::ToArabic => s
            .chars()
            .map(|c| {
                PAIRS
                    .iter()
                    .find(|(us, _)| *us == c)
                    .map(|(_, ar)| ar.to_string())
                    .unwrap_or_else(|| c.to_string())
            })
            .collect(),
        Dir::ToEnglish => {
            // Longest match first, so the two-character lam-alef forms win over lam + alef.
            let mut by_len: Vec<&(char, &str)> = PAIRS.iter().collect();
            by_len.sort_by_key(|(_, ar)| std::cmp::Reverse(ar.chars().count()));
            let mut out = String::new();
            let mut rest = s;
            'outer: while let Some(c) = rest.chars().next() {
                for (us, ar) in &by_len {
                    if rest.starts_with(*ar) {
                        out.push(*us);
                        rest = &rest[ar.len()..];
                        continue 'outer;
                    }
                }
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
            out
        }
    }
}

/// A user-chosen shortcut, written like "Ctrl+Alt+Space".
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    pub vk: u32,
}

pub const DEFAULT_HOTKEY: &str = "Ctrl+Shift+Space";

/// (canonical name, virtual-key code). Letters, digits and F-keys are generated in `key_vk`/`key_name`.
const NAMED_KEYS: &[(&str, u32)] = &[
    ("Space", 0x20),
    ("Pause", 0x13),
    ("Insert", 0x2D),
    ("Delete", 0x2E),
    ("Home", 0x24),
    ("End", 0x23),
    ("PageUp", 0x21),
    ("PageDown", 0x22),
    ("Left", 0x25),
    ("Up", 0x26),
    ("Right", 0x27),
    ("Down", 0x28),
    ("Tab", 0x09),
    ("Enter", 0x0D),
    ("Esc", 0x1B),
    ("Backspace", 0x08),
    ("ScrollLock", 0x91),
    ("Apps", 0x5D),
    ("`", 0xC0),
    ("-", 0xBD),
    ("=", 0xBB),
    ("[", 0xDB),
    ("]", 0xDD),
    ("\\", 0xDC),
    (";", 0xBA),
    ("'", 0xDE),
    (",", 0xBC),
    (".", 0xBE),
    ("/", 0xBF),
];
const ALIASES: &[(&str, &str)] = &[
    ("escape", "Esc"),
    ("return", "Enter"),
    ("del", "Delete"),
    ("ins", "Insert"),
    ("pgup", "PageUp"),
    ("pgdn", "PageDown"),
    ("menu", "Apps"),
    ("scroll", "ScrollLock"),
];

pub fn key_vk(name: &str) -> Option<u32> {
    let n = name.trim();
    let lower = n.to_lowercase();
    let mut chars = lower.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        if c.is_ascii_lowercase() {
            return Some(c as u32 - 'a' as u32 + 0x41);
        }
        if c.is_ascii_digit() {
            return Some(c as u32 - '0' as u32 + 0x30);
        }
    }
    if let Some(num) = lower.strip_prefix('f').and_then(|d| d.parse::<u32>().ok()) {
        return (1..=24).contains(&num).then_some(0x70 + num - 1);
    }
    let canon = ALIASES.iter().find(|(a, _)| *a == lower).map(|(_, c)| *c).unwrap_or(n);
    NAMED_KEYS
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(canon))
        .map(|(_, v)| *v)
}

pub fn key_name(vk: u32) -> Option<String> {
    match vk {
        0x41..=0x5A | 0x30..=0x39 => Some(char::from_u32(vk)?.to_string()),
        0x70..=0x87 => Some(format!("F{}", vk - 0x70 + 1)),
        _ => NAMED_KEYS.iter().find(|(_, v)| *v == vk).map(|(k, _)| k.to_string()),
    }
}

/// Keys that never type a character, so they are safe without Ctrl/Alt/Win.
fn non_typing(vk: u32) -> bool {
    matches!(vk, 0x70..=0x87 | 0x13 | 0x91 | 0x2D | 0x5D)
}

/// Why a shortcut was refused: a catalog key and the text it refers to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HotkeyError {
    pub key: &'static str,
    pub input: String,
}

impl HotkeyError {
    fn new(key: &'static str, input: &str) -> Self {
        HotkeyError {
            key,
            input: input.into(),
        }
    }

    pub fn message(&self, lang: Lang) -> String {
        zclick_i18n::tf(lang, self.key, &[("input", &self.input)])
    }
}

impl Hotkey {
    /// Parses and checks that the shortcut can't fire during normal typing.
    pub fn parse(s: &str) -> Result<Hotkey, HotkeyError> {
        let mut h = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        if s.trim().is_empty() {
            return Err(HotkeyError::new("keyflip.err.empty", s));
        }
        for part in s.split('+') {
            let t = part.trim();
            match t.to_lowercase().as_str() {
                "" => return Err(HotkeyError::new("keyflip.err.invalid", s)),
                "ctrl" | "control" => h.ctrl = true,
                "alt" => h.alt = true,
                "shift" => h.shift = true,
                "win" | "windows" | "meta" => h.win = true,
                _ => {
                    let vk = key_vk(t).ok_or_else(|| HotkeyError::new("keyflip.err.unknown_key", t))?;
                    if h.vk != 0 {
                        return Err(HotkeyError::new("keyflip.err.one_key", s));
                    }
                    h.vk = vk;
                }
            }
        }
        if h.vk == 0 {
            return Err(HotkeyError::new("keyflip.err.need_key", s));
        }
        if !(h.ctrl || h.alt || h.win) && !non_typing(h.vk) {
            return Err(HotkeyError::new("keyflip.err.types_text", s));
        }
        if h.ctrl && !h.alt && !h.shift && !h.win && (h.vk == 0x43 || h.vk == 0x56) {
            return Err(HotkeyError::new("keyflip.err.copy_paste", s));
        }
        Ok(h)
    }
}

impl Hotkey {
    /// Catalog key of a warning for a shortcut that is allowed but misbehaves on some machines.
    pub fn warning(&self) -> Option<&'static str> {
        (0x70..=0x7B).contains(&self.vk).then_some("keyflip.warn.fkey")
    }
}

impl std::fmt::Display for Hotkey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut parts: Vec<String> = Vec::new();
        for (on, name) in [
            (self.ctrl, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
            (self.win, "Win"),
        ] {
            if on {
                parts.push(name.into());
            }
        }
        parts.push(key_name(self.vk).unwrap_or_else(|| format!("0x{:02X}", self.vk)));
        write!(f, "{}", parts.join("+"))
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct Config {
    /// e.g. "Ctrl+Alt+Space"; see `Hotkey::parse`.
    pub hotkey: String,
    pub paused: bool,
    /// Menu and message language; `None` follows Windows.
    pub language: Option<Lang>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            hotkey: DEFAULT_HOTKEY.into(),
            paused: false,
            language: None,
        }
    }
}

impl Config {
    /// The configured shortcut, or the default when the stored one is invalid.
    pub fn hotkey(&self) -> Hotkey {
        Hotkey::parse(&self.hotkey).unwrap_or_else(|_| Hotkey::parse(DEFAULT_HOTKEY).unwrap())
    }
}

impl Config {
    /// Defaults, then the machine file written by 3zClick, then each field the user changed
    /// from the tray. An unreadable file, or a field of the wrong type, is ignored.
    pub fn load(machine: &Path, user: &Path) -> Config {
        let mut merged = serde_json::to_value(Config::default()).unwrap();
        for path in [machine, user] {
            let Some(fields) = read_object(path) else { continue };
            let mut next = merged.clone();
            next.as_object_mut().unwrap().extend(fields);
            if serde_json::from_value::<Config>(next.clone()).is_ok() {
                merged = next;
            }
        }
        serde_json::from_value(merged).unwrap_or_default()
    }

    /// The language to show: the saved choice, or the Windows display language.
    pub fn lang(&self) -> Lang {
        self.language.unwrap_or_else(zclick_i18n::system_lang)
    }
    /// Records one field the user changed, so the rest keeps following the machine file.
    pub fn save_user_field(user: &Path, key: &str, value: serde_json::Value) -> anyhow::Result<()> {
        let mut fields = read_object(user).unwrap_or_default();
        fields.insert(key.into(), value);
        if let Some(d) = user.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(user, serde_json::to_string_pretty(&fields)?)?;
        Ok(())
    }
}

fn read_object(path: &Path) -> Option<serde_json::Map<String, serde_json::Value>> {
    match serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()? {
        serde_json::Value::Object(m) => Some(m),
        _ => None,
    }
}

/// One typed unit: a UTF-16 code unit sent as a Unicode key press, or Enter for a line break.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeUnit {
    Unicode(u16),
    Enter,
}

/// How to type `text` without the clipboard. `\r\n` and `\n` become Enter.
pub fn typing_units(text: &str) -> Vec<TypeUnit> {
    let mut out = Vec::new();
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\n' => out.push(TypeUnit::Enter),
            '\r' => {}
            _ => {
                let mut buf = [0u16; 2];
                out.extend(c.encode_utf16(&mut buf).iter().map(|u| TypeUnit::Unicode(*u)));
            }
        }
    }
    out
}

// ---------- last word (no selection needed) ----------

/// What a key types on the US layout. Positions are what matter: the same keys typed on
/// Arabic 101 give `convert(us, Dir::ToArabic)`.
pub fn us_char(vk: u32, shift: bool) -> Option<char> {
    const OEM: &[(u32, char, char)] = &[
        (0xC0, '`', '~'),
        (0xBD, '-', '_'),
        (0xBB, '=', '+'),
        (0xDB, '[', '{'),
        (0xDD, ']', '}'),
        (0xDC, '\\', '|'),
        (0xBA, ';', ':'),
        (0xDE, '\'', '"'),
        (0xBC, ',', '<'),
        (0xBE, '.', '>'),
        (0xBF, '/', '?'),
    ];
    match vk {
        0x41..=0x5A => {
            let c = char::from_u32(vk)?;
            Some(if shift { c } else { c.to_ascii_lowercase() })
        }
        0x30..=0x39 => Some(if shift {
            ")!@#$%^&*(".chars().nth((vk - 0x30) as usize)?
        } else {
            char::from_u32(vk)?
        }),
        VK_SPACE => Some(' '),
        _ => OEM
            .iter()
            .find(|(v, _, _)| *v == vk)
            .map(|(_, n, s)| if shift { *s } else { *n }),
    }
}

/// The keys of the word being typed, plus spaces typed right after it.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct WordBuffer {
    keys: Vec<(u32, bool)>,
    trailing_spaces: usize,
}

pub const VK_BACK: u32 = 0x08;
pub const VK_SPACE: u32 = 0x20;

/// Keys that never break a word on their own (modifiers, lock keys).
fn is_modifier(vk: u32) -> bool {
    matches!(vk, 0x10 | 0x11 | 0x12 | 0xA0..=0xA5 | 0x14 | 0x5B | 0x5C | 0x90 | 0x91)
}

impl WordBuffer {
    /// Feed every real (non-injected) key press. `chord` = Ctrl, Alt or Win is held.
    pub fn on_key(&mut self, vk: u32, shift: bool, chord: bool) {
        if is_modifier(vk) {
            return;
        }
        if chord {
            return self.clear(); // a shortcut, not typing
        }
        match vk {
            VK_BACK => {
                if self.trailing_spaces > 0 {
                    self.trailing_spaces -= 1;
                } else {
                    self.keys.pop();
                }
            }
            VK_SPACE => {
                if !self.keys.is_empty() {
                    self.trailing_spaces += 1;
                }
            }
            _ if us_char(vk, shift).is_some() => {
                if self.trailing_spaces > 0 {
                    self.clear(); // a new word starts
                }
                self.keys.push((vk, shift));
            }
            _ => self.clear(), // Enter, Tab, arrows, Esc, Delete...: the caret may have moved
        }
    }
    pub fn clear(&mut self) {
        *self = WordBuffer::default();
    }
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }
    /// What is on screen now and what should replace it, given the layout the word was typed in.
    /// Both include the trailing spaces.
    pub fn texts(&self, typed_in_arabic: bool) -> (String, String) {
        let us: String = self.keys.iter().filter_map(|(vk, s)| us_char(*vk, *s)).collect();
        let ar = convert(&us, Dir::ToArabic);
        let sp = " ".repeat(self.trailing_spaces);
        if typed_in_arabic {
            (ar + &sp, us + &sp)
        } else {
            (us + &sp, ar + &sp)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(keys: &str) -> WordBuffer {
        // helper: type US characters as key presses
        let mut b = WordBuffer::default();
        for c in keys.chars() {
            let (vk, shift) = match c {
                'a'..='z' => (c.to_ascii_uppercase() as u32, false),
                'A'..='Z' => (c as u32, true),
                ' ' => (VK_SPACE, false),
                ';' => (0xBA, false),
                ',' => (0xBC, false),
                _ => panic!("{c}"),
            };
            b.on_key(vk, shift, false);
        }
        b
    }

    #[test]
    fn us_chars_for_every_table_key() {
        assert_eq!(us_char(0x48, false), Some('h'));
        assert_eq!(us_char(0x48, true), Some('H'));
        assert_eq!(us_char(0x31, true), Some('!'));
        assert_eq!(us_char(0x30, false), Some('0'));
        assert_eq!(us_char(0xC0, true), Some('~'));
        assert_eq!(us_char(0xDE, false), Some('\''));
        assert_eq!(us_char(0xBF, true), Some('?'));
        assert_eq!(us_char(VK_SPACE, false), Some(' '));
        assert_eq!(us_char(0x70, false), None); // F1
                                                // every key in the conversion table is reachable
        for (us, _) in PAIRS {
            let found = (0u32..256).any(|vk| us_char(vk, false) == Some(*us) || us_char(vk, true) == Some(*us));
            assert!(found, "{us}");
        }
    }

    #[test]
    fn last_word_english_typed_on_arabic() {
        // keys h e l l o pressed while Arabic was active
        let (shown, fixed) = typed("hello").texts(true);
        assert_eq!((shown.as_str(), fixed.as_str()), ("اثممخ", "hello"));
    }

    #[test]
    fn last_word_arabic_typed_on_english() {
        let (shown, fixed) = typed("high").texts(false);
        assert_eq!((shown.as_str(), fixed.as_str()), ("high", "اهلا"));
    }

    #[test]
    fn space_ends_word_but_keeps_it_until_next_word() {
        let b = typed("hello  ");
        assert_eq!(b.texts(true), ("اثممخ  ".to_string(), "hello  ".to_string()));
        let b = typed("hello world");
        assert_eq!(b.texts(false).0, "world");
    }

    #[test]
    fn backspace_edits_the_word_then_the_spaces() {
        let mut b = typed("helo");
        b.on_key(VK_BACK, false, false);
        b.on_key(0x4C, false, false); // l
        b.on_key(0x4F, false, false); // o
        assert_eq!(b.texts(false).0, "hello");
        let mut b = typed("hi ");
        b.on_key(VK_BACK, false, false);
        assert_eq!(b.texts(false).0, "hi");
    }

    #[test]
    fn shortcuts_and_navigation_start_over() {
        let mut b = typed("abc");
        b.on_key(0x43, false, true); // Ctrl+C
        assert!(b.is_empty());
        let mut b = typed("abc");
        b.on_key(0x25, false, false); // Left arrow
        assert!(b.is_empty());
        let mut b = typed("abc");
        b.on_key(0x0D, false, false); // Enter
        assert!(b.is_empty());
        let mut b = typed("abc");
        b.on_key(0xA0, true, false); // Shift alone doesn't break the word
        b.on_key(0x14, false, false); // Caps Lock neither
        assert_eq!(b.texts(false).0, "abc");
    }

    #[test]
    fn typing_units_cover_lines_arabic_and_surrogates() {
        use TypeUnit::*;
        assert_eq!(
            typing_units("a\r\nب\nc"),
            vec![Unicode(0x61), Enter, Unicode(0x628), Enter, Unicode(0x63)]
        );
        assert_eq!(typing_units("😀"), vec![Unicode(0xD83D), Unicode(0xDE00)]);
        assert!(typing_units("").is_empty());
    }

    #[test]
    fn spaces_alone_are_not_a_word() {
        let b = typed("   ");
        assert!(b.is_empty());
    }

    #[test]
    fn arabic_typed_on_english() {
        // ا=h ه=i ل=g ا=h
        assert_eq!(convert("high", Dir::ToArabic), "اهلا");
    }
    #[test]
    fn english_typed_on_arabic() {
        assert_eq!(convert("اثممخ صخقمي", Dir::ToEnglish), "hello world");
    }
    #[test]
    fn shift_letters() {
        assert_eq!(convert("Hello", Dir::ToArabic), "أثممخ");
        assert_eq!(convert("أثممخ", Dir::ToEnglish), "Hello");
    }
    #[test]
    fn caps_lock_text_converts_like_lowercase() {
        assert_eq!(
            convert("HGSGHL UGD;L ,VPLM HGGI ,FV;HJI", Dir::ToArabic),
            "السلام عليكم ورحمة الله وبركاته"
        );
        assert_eq!(detect("HGSGHL UGD;L"), Some(Dir::ToArabic));
        // mixed case still means Shift
        assert_eq!(convert("Hello", Dir::ToArabic), "أثممخ");
    }

    #[test]
    fn lam_alef_becomes_b() {
        assert_eq!(convert("لا", Dir::ToEnglish), "b");
        assert_eq!(convert("b", Dir::ToArabic), "لا");
    }
    #[test]
    fn ligatures_with_hamza() {
        assert_eq!(convert("لأ لإ لآ", Dir::ToEnglish), "G T B");
    }
    #[test]
    fn passthrough() {
        assert_eq!(convert("123 !\n", Dir::ToArabic), "123 !\n");
        assert_eq!(convert("123 !\n", Dir::ToEnglish), "123 !\n");
    }
    #[test]
    fn roundtrip_every_pair() {
        for (us, _) in PAIRS {
            let s = us.to_string();
            assert_eq!(convert(&convert(&s, Dir::ToArabic), Dir::ToEnglish), s, "{us}");
        }
    }
    #[test]
    fn arabic_outputs_unique() {
        let mut seen = std::collections::HashSet::new();
        for (_, ar) in PAIRS {
            assert!(seen.insert(*ar), "duplicate {ar}");
        }
    }
    #[test]
    fn detect_cases() {
        assert_eq!(detect("high"), Some(Dir::ToArabic));
        assert_eq!(detect("اثممخ"), Some(Dir::ToEnglish));
        assert_eq!(detect("123 !"), None);
        assert_eq!(detect("hello مرحبا world"), Some(Dir::ToArabic));
    }
    #[test]
    fn config_user_overrides_machine_and_bad_file_ignored() {
        let d = tempfile::tempdir().unwrap();
        let m = d.path().join("m.json");
        let u = d.path().join("u").join("k.json");
        assert_eq!(Config::load(&m, &u), Config::default());
        std::fs::write(&m, r#"{"hotkey":"Pause","combo":"CtrlShift"}"#).unwrap();
        let c = Config::load(&m, &u);
        assert_eq!((c.hotkey.as_str(), c.paused), ("Pause", false));
        Config::save_user_field(&u, "hotkey", "Ctrl+Shift+Q".into()).unwrap();
        assert_eq!(Config::load(&m, &u).hotkey, "Ctrl+Shift+Q");
        std::fs::write(&u, "{bad").unwrap();
        assert_eq!(Config::load(&m, &u).hotkey, "Pause");
    }

    fn hk(ctrl: bool, alt: bool, shift: bool, win: bool, vk: u32) -> Hotkey {
        Hotkey {
            ctrl,
            alt,
            shift,
            win,
            vk,
        }
    }

    #[test]
    fn parses_any_combination() {
        assert_eq!(Hotkey::parse("Ctrl+Alt+Space"), Ok(hk(true, true, false, false, 0x20)));
        assert_eq!(Hotkey::parse("shift + win + k"), Ok(hk(false, false, true, true, 0x4B)));
        assert_eq!(Hotkey::parse("Control+Alt+F12"), Ok(hk(true, true, false, false, 0x7B)));
        assert_eq!(Hotkey::parse("Ctrl+Shift+/"), Ok(hk(true, false, true, false, 0xBF)));
        assert_eq!(Hotkey::parse("Ctrl+7"), Ok(hk(true, false, false, false, 0x37)));
        assert_eq!(Hotkey::parse("Alt+PgDn"), Ok(hk(false, true, false, false, 0x22)));
        assert_eq!(Hotkey::parse("Pause"), Ok(hk(false, false, false, false, 0x13)));
        assert_eq!(Hotkey::parse("F9"), Ok(hk(false, false, false, false, 0x78)));
        assert_eq!(Hotkey::parse("Insert"), Ok(hk(false, false, false, false, 0x2D)));
    }

    #[test]
    fn display_is_canonical_and_roundtrips() {
        for s in ["Ctrl+Alt+Space", "Ctrl+Shift+Win+F24", "Alt+'", "Win+Q", "Pause", "Ctrl+Left"] {
            let h = Hotkey::parse(s).unwrap();
            assert_eq!(h.to_string(), s);
            assert_eq!(Hotkey::parse(&h.to_string()), Ok(h));
        }
        assert_eq!(Hotkey::parse("alt+ctrl+space").unwrap().to_string(), "Ctrl+Alt+Space");
    }

    #[test]
    fn rejects_shortcuts_that_fire_while_typing() {
        for bad in [
            "A",
            "Space",
            "Shift+A",
            "Shift+1",
            "Shift+Space",
            "Enter",
            "Ctrl+C",
            "Ctrl+V",
            "",
        ] {
            assert!(Hotkey::parse(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn rejects_malformed() {
        for bad in ["Ctrl+Alt", "Ctrl+A+B", "Ctrl+Nope", "Ctrl++"] {
            let e = Hotkey::parse(bad).unwrap_err();
            assert!(!e.message(Lang::En).is_empty(), "{bad}");
        }
    }

    #[test]
    fn function_keys_get_a_warning_not_a_block() {
        for s in ["Ctrl+F1", "F9", "Ctrl+Shift+F12"] {
            let h = Hotkey::parse(s).unwrap();
            assert_eq!(h.warning(), Some("keyflip.warn.fkey"), "{s}");
        }
        for s in ["Ctrl+Shift+Space", "Ctrl+F13", "Pause", "Alt+Win+K"] {
            assert_eq!(Hotkey::parse(s).unwrap().warning(), None, "{s}");
        }
    }

    #[test]
    fn config_language_roundtrip() {
        let d = tempfile::tempdir().unwrap();
        let m = d.path().join("m.json");
        let u = d.path().join("u").join("k.json");
        std::fs::write(&m, r#"{"hotkey":"Pause","language":"en"}"#).unwrap();
        assert_eq!(Config::load(&m, &u).language, Some(Lang::En));
        // a user file without a language keeps the machine's choice
        std::fs::create_dir_all(u.parent().unwrap()).unwrap();
        std::fs::write(&u, r#"{"hotkey":"Ctrl+Shift+Q"}"#).unwrap();
        let c = Config::load(&m, &u);
        assert_eq!((c.hotkey.as_str(), c.language), ("Ctrl+Shift+Q", Some(Lang::En)));
        // the user's own choice wins and survives a save
        Config::save_user_field(&u, "language", serde_json::to_value(Lang::Ar).unwrap()).unwrap();
        assert_eq!(Config::load(&m, &u).lang(), Lang::Ar);
    }

    #[test]
    fn reinstall_changes_what_the_user_did_not_change() {
        let d = tempfile::tempdir().unwrap();
        let m = d.path().join("m.json");
        let u = d.path().join("u").join("k.json");
        std::fs::write(&m, r#"{"hotkey":"Ctrl+Shift+Space"}"#).unwrap();
        Config::save_user_field(&u, "paused", true.into()).unwrap();
        // 3zClick installs again with another shortcut: it applies, the pause stays
        std::fs::write(&m, r#"{"hotkey":"Ctrl+Alt+K"}"#).unwrap();
        let c = Config::load(&m, &u);
        assert_eq!((c.hotkey.as_str(), c.paused), ("Ctrl+Alt+K", true));
        // a field of the wrong type is ignored, the rest still loads
        std::fs::write(&u, r#"{"paused":"yes","language":"en"}"#).unwrap();
        let c = Config::load(&m, &u);
        assert_eq!((c.paused, c.language), (false, None));
    }

    #[test]
    fn hotkey_errors_are_catalog_keys() {
        let bad = ["", "Ctrl++", "Ctrl+Nope", "Ctrl+A+B", "Ctrl+Alt", "A", "Ctrl+C"];
        let mut seen = std::collections::BTreeSet::new();
        for s in bad {
            let e = Hotkey::parse(s).unwrap_err();
            for lang in Lang::ALL {
                assert!(zclick_i18n::lookup(lang, e.key).is_some(), "{} missing for {s:?}", e.key);
            }
            seen.insert(e.key);
        }
        assert_eq!(seen.len(), bad.len(), "each case should have its own message");
        let w = Hotkey::parse("F9").unwrap().warning().unwrap();
        assert!(Lang::ALL.iter().all(|&l| zclick_i18n::lookup(l, w).is_some()));
        let e = Hotkey::parse("Ctrl+Nope").unwrap_err();
        assert_eq!(e.message(Lang::En), "Unknown key: Nope");
    }

    #[test]
    fn default_hotkey_is_ctrl_shift_space() {
        assert_eq!(Config::default().hotkey, "Ctrl+Shift+Space");
        assert_eq!(Config::default().hotkey(), Hotkey::parse("Ctrl+Shift+Space").unwrap());
        assert_eq!(Hotkey::parse(DEFAULT_HOTKEY).unwrap().warning(), None);
    }

    #[test]
    fn config_falls_back_to_default_hotkey() {
        let c = Config {
            hotkey: "A".into(),
            ..Default::default()
        };
        assert_eq!(c.hotkey(), Hotkey::parse(DEFAULT_HOTKEY).unwrap());
    }
}
