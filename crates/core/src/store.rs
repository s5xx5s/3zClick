//! Persistent undo data in `C:\ProgramData\3zClick\undo.json`, mirrored next to the tool.
use crate::tweak::Text;
use crate::undo::UndoRecord;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use zclick_i18n::{t, Lang};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct UndoEntry {
    pub tweak_id: String,
    /// Kept as a key so the title follows the language the app is shown in.
    pub title: Text,
    pub applied_at: String,
    pub records: Vec<UndoRecord>,
}

pub struct UndoStore {
    pub entries: Vec<UndoEntry>,
    path: PathBuf,
    mirror: Option<PathBuf>,
    lang: Lang,
    /// Set when the existing file could not be read: saving would destroy it.
    readonly: bool,
}

/// Two records with the same identity touch the same thing; only the first (oldest) is kept.
fn identity(r: &UndoRecord) -> String {
    match r {
        UndoRecord::RegValue { loc, name, .. } => {
            format!("v|{:?}|{}|{}", loc.scope, loc.path.to_lowercase(), name.to_lowercase())
        }
        UndoRecord::RegKeyCreated { loc } => format!("k|{:?}|{}", loc.scope, loc.path.to_lowercase()),
        UndoRecord::Command { program, args, .. } => format!("c|{}|{}", program.to_lowercase(), args.join("\u{1}")),
        UndoRecord::FileCreated { path } | UndoRecord::FileWritten { path, .. } | UndoRecord::FontAdded { path } => {
            format!("f|{}", path.display().to_string().to_lowercase())
        }
        UndoRecord::WallpaperSet { .. } => "w".into(),
    }
}

pub fn now_stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

impl UndoStore {
    pub fn empty(path: &Path, mirror: Option<&Path>, lang: Lang) -> Self {
        UndoStore {
            entries: vec![],
            path: path.to_path_buf(),
            mirror: mirror.map(Path::to_path_buf),
            lang,
            readonly: false,
        }
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// The warning is kept as a key so it can be shown in whatever language is current.
    pub fn load(path: &Path, mirror: Option<&Path>, lang: Lang) -> (Self, Option<Text>) {
        let mut s = Self::empty(path, mirror, lang);
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                // Primary gone (e.g. ProgramData cleaned): fall back to this PC's copy in the tool folder.
                let recovered = mirror
                    .and_then(|m| std::fs::read_to_string(m).ok())
                    .and_then(|t| serde_json::from_str::<Vec<UndoEntry>>(&t).ok())
                    .filter(|v| !v.is_empty());
                return match recovered {
                    Some(entries) => {
                        s.entries = entries;
                        (s, Some(Text::new("warn.store_from_mirror")))
                    }
                    None => (s, None),
                };
            }
            Err(e) => {
                s.readonly = true;
                return (s, Some(Text::new("warn.store_unreadable").with("error", e.to_string())));
            }
        };
        let parsed = std::str::from_utf8(&bytes)
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<UndoEntry>>(t).ok());
        match parsed {
            Some(entries) => {
                s.entries = entries;
                (s, None)
            }
            None => {
                let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
                let bad = path.with_file_name(format!("undo.json.bad-{stamp}"));
                if std::fs::rename(path, &bad).is_err() {
                    s.readonly = true;
                    return (s, Some(Text::new("warn.store_corrupt_locked")));
                }
                (s, Some(Text::new("warn.store_corrupt")))
            }
        }
    }

    pub fn merge(&mut self, tweak_id: &str, title: &Text, records: Vec<UndoRecord>) {
        if records.is_empty() {
            return;
        }
        match self.entries.iter_mut().find(|e| e.tweak_id == tweak_id) {
            Some(e) => {
                for r in records {
                    let id = identity(&r);
                    if !e.records.iter().any(|x| identity(x) == id) {
                        e.records.push(r);
                    }
                }
            }
            None => self.entries.push(UndoEntry {
                tweak_id: tweak_id.into(),
                title: title.clone(),
                applied_at: now_stamp(),
                records,
            }),
        }
    }

    pub fn take(&mut self, tweak_id: &str) -> Option<UndoEntry> {
        let i = self.entries.iter().position(|e| e.tweak_id == tweak_id)?;
        Some(self.entries.remove(i))
    }

    /// Writes atomically (temp file + rename). The mirror is best-effort.
    pub fn save(&self) -> anyhow::Result<()> {
        if self.readonly {
            anyhow::bail!(t(self.lang, "err.store_readonly"));
        }
        let text = serde_json::to_string_pretty(&self.entries)?;
        write_atomic(&self.path, &text)?;
        if let Some(m) = &self.mirror {
            let _ = write_atomic(m, &text);
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

fn write_atomic(path: &Path, text: &str) -> anyhow::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

impl UndoStore {
    pub fn get(&self, tweak_id: &str) -> Option<&UndoEntry> {
        self.entries.iter().find(|e| e.tweak_id == tweak_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::RegLoc;
    use crate::registry::RegData;

    fn title() -> Text {
        Text::new("tweak.t.title")
    }

    fn rv(name: &str, prev: u32) -> UndoRecord {
        UndoRecord::RegValue {
            loc: RegLoc::machine("A"),
            name: name.into(),
            previous: Some(RegData::Dword(prev)),
        }
    }

    #[test]
    fn merge_keeps_oldest_record_per_identity() {
        let d = tempfile::tempdir().unwrap();
        let mut s = UndoStore::empty(&d.path().join("undo.json"), None, Lang::Ar);
        s.merge("t", &title(), vec![rv("x", 1)]);
        let first_at = s.entries[0].applied_at.clone();
        s.merge("t", &title(), vec![rv("x", 0), rv("y", 5)]);
        assert_eq!(s.entries.len(), 1);
        assert_eq!(s.entries[0].records, vec![rv("x", 1), rv("y", 5)]);
        assert_eq!(s.entries[0].applied_at, first_at);
    }

    #[test]
    fn save_and_load_roundtrip_with_mirror() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pd").join("undo.json");
        let m = d.path().join("tool").join("backups").join("PC").join("undo.json");
        let mut s = UndoStore::empty(&p, Some(&m), Lang::Ar);
        s.merge("t", &title(), vec![rv("x", 1)]);
        s.save().unwrap();
        assert!(m.exists());
        let (l, w) = UndoStore::load(&p, Some(&m), Lang::Ar);
        assert!(w.is_none());
        assert_eq!(l.entries, s.entries);
    }

    #[test]
    fn missing_store_is_empty_without_warning() {
        let d = tempfile::tempdir().unwrap();
        let (l, w) = UndoStore::load(&d.path().join("undo.json"), None, Lang::Ar);
        assert!(l.entries.is_empty());
        assert!(w.is_none());
    }

    #[test]
    fn corrupt_store_is_backed_up() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("undo.json");
        std::fs::write(&p, "{oops").unwrap();
        let (l, w) = UndoStore::load(&p, None, Lang::Ar);
        assert!(l.entries.is_empty());
        assert!(w.is_some());
        let backups: Vec<_> = std::fs::read_dir(d.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with("undo.json.bad-"))
            .collect();
        assert_eq!(backups.len(), 1);
        assert!(!p.exists());
    }

    #[test]
    fn locked_store_warns_and_refuses_to_save() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("undo.json");
        let mut s = UndoStore::empty(&p, None, Lang::Ar);
        s.merge("t", &title(), vec![rv("x", 1)]);
        s.save().unwrap();
        let before = std::fs::read(&p).unwrap();
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let (mut l, w) = UndoStore::load(&p, None, Lang::Ar);
        assert!(w.is_some());
        assert!(l.is_readonly());
        l.merge("u", &title(), vec![rv("y", 2)]);
        assert!(l.save().is_err());
        drop(lock);
        assert_eq!(std::fs::read(&p).unwrap(), before);
    }

    #[test]
    fn invalid_utf8_store_is_backed_up_like_corrupt_json() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("undo.json");
        std::fs::write(&p, [0xff, 0xfe, 0x00, 0x41]).unwrap();
        let (l, w) = UndoStore::load(&p, None, Lang::Ar);
        assert!(w.is_some() && l.entries.is_empty() && !l.is_readonly());
        assert!(!p.exists());
    }

    #[test]
    fn missing_primary_recovers_from_mirror() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("pd").join("undo.json");
        let m = d.path().join("tool").join("undo.json");
        let mut s = UndoStore::empty(&d.path().join("other.json"), Some(&m), Lang::Ar);
        s.merge("t", &title(), vec![rv("x", 1)]);
        s.save().unwrap();
        let (l, w) = UndoStore::load(&p, Some(&m), Lang::Ar);
        assert_eq!(l.entries.len(), 1);
        let w = w.unwrap();
        assert_eq!(w.render(Lang::Ar), t(Lang::Ar, "warn.store_from_mirror"));
        assert_eq!(w.render(Lang::En), t(Lang::En, "warn.store_from_mirror"));
    }

    #[test]
    fn mirror_failure_does_not_fail_save() {
        let d = tempfile::tempdir().unwrap();
        let blocker = d.path().join("file");
        std::fs::write(&blocker, "x").unwrap();
        let s = UndoStore::empty(
            &d.path().join("undo.json"),
            Some(&blocker.join("sub").join("undo.json")),
            Lang::Ar,
        );
        s.save().unwrap();
    }
}
