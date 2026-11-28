use crate::ctx::{UserKind, UserRef, UserTarget};
use crate::registry::{KeyPath, RegData, Registry};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zclick_i18n::{t, tf, Lang};

pub const PROFILE_LIST: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileList";

#[derive(Clone, Debug, PartialEq)]
pub struct ProfileEntry {
    pub sid: Option<String>,
    pub label: String,
    pub ntuser: PathBuf,
    pub loaded: bool,
    pub kind: UserKind,
}

pub trait HiveLoader: Send + Sync {
    fn load(&self, name: &str, file: &Path) -> anyhow::Result<()>;
    fn unload(&self, name: &str) -> anyhow::Result<()>;
}

/// Unloads every hive it mounted when dropped.
pub struct Mounts {
    loader: Arc<dyn HiveLoader>,
    names: Vec<String>,
    lang: Lang,
}

impl Mounts {
    pub fn none(loader: Arc<dyn HiveLoader>, lang: Lang) -> Self {
        Mounts {
            loader,
            names: vec![],
            lang,
        }
    }
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// Unloads every hive now, retrying briefly; returns a warning per hive left loaded.
    pub fn release(mut self) -> Vec<String> {
        self.unload_all()
    }

    fn unload_all(&mut self) -> Vec<String> {
        let mut warnings = Vec::new();
        for n in self.names.drain(..).rev().collect::<Vec<_>>() {
            let mut last = None;
            for attempt in 0..4 {
                match self.loader.unload(&n) {
                    Ok(()) => {
                        last = None;
                        break;
                    }
                    Err(e) => last = Some(e),
                }
                if attempt < 3 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
            }
            if let Some(e) = last {
                warnings.push(tf(
                    self.lang,
                    "warn.hive_unload_failed",
                    &[("name", &n), ("error", &e.to_string())],
                ));
            }
        }
        warnings
    }
}

/// Hive names under HKEY_USERS that an earlier, interrupted run left mounted.
pub fn stale_mounts(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| n.to_lowercase().starts_with("3zclick_"))
        .cloned()
        .collect()
}

impl Drop for Mounts {
    fn drop(&mut self) {
        let _ = self.unload_all();
    }
}

pub fn expand_env(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) => {
                let var = &after[..end];
                out.push_str(&std::env::var(var).unwrap_or_else(|_| format!("%{var}%")));
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[start..]);
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Finds the accounts to configure. With `include_others == false` only the current user is returned.
pub fn discover_users(
    reg: &dyn Registry,
    current_sid: &str,
    users_root: &Path,
    include_others: bool,
    lang: Lang,
) -> (Vec<ProfileEntry>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut current = None;
    let mut others = Vec::new();
    let list = KeyPath::hklm(PROFILE_LIST);
    let sids = reg.subkeys(&list).unwrap_or_default();
    for sid in sids {
        if !sid.starts_with("S-1-5-21-") {
            continue;
        }
        let is_current = sid.eq_ignore_ascii_case(current_sid);
        if !is_current && !include_others {
            continue;
        }
        let key = KeyPath::hklm(format!("{PROFILE_LIST}\\{sid}"));
        let image = match reg.get(&key, "ProfileImagePath") {
            Ok(Some(RegData::ExpandSz(s))) | Ok(Some(RegData::Sz(s))) => expand_env(&s),
            _ => continue,
        };
        let dir = PathBuf::from(&image);
        let label = dir
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| sid.clone());
        let ntuser = dir.join("NTUSER.DAT");
        let loaded = reg.key_exists(&KeyPath::hku(sid.clone(), "")).unwrap_or(false);
        let kind = if is_current { UserKind::Current } else { UserKind::Other };
        if !loaded && !ntuser.exists() {
            warnings.push(tf(lang, "warn.user_skipped_no_file", &[("name", &label)]));
            continue;
        }
        let e = ProfileEntry {
            sid: Some(sid.clone()),
            label,
            ntuser,
            loaded,
            kind,
        };
        if is_current {
            current = Some(e);
        } else {
            others.push(e);
        }
    }
    let mut out = vec![current.unwrap_or_else(|| ProfileEntry {
        sid: Some(current_sid.to_string()),
        label: t(lang, "user.current"),
        ntuser: PathBuf::new(),
        loaded: true,
        kind: UserKind::Current,
    })];
    if include_others {
        out.extend(others);
        let def = users_root.join("Default").join("NTUSER.DAT");
        if def.exists() {
            out.push(ProfileEntry {
                sid: None,
                label: t(lang, "user.default"),
                ntuser: def,
                loaded: false,
                kind: UserKind::Default,
            });
        } else {
            warnings.push(t(lang, "warn.no_default_profile"));
        }
        out.push(ProfileEntry {
            sid: None,
            label: t(lang, "user.welcome"),
            ntuser: PathBuf::new(),
            loaded: true,
            kind: UserKind::WelcomeScreen,
        });
    }
    (out, warnings)
}

pub fn mount_all(entries: &[ProfileEntry], loader: Arc<dyn HiveLoader>, lang: Lang) -> (Vec<UserTarget>, Mounts, Vec<String>) {
    let mut mounts = Mounts::none(loader.clone(), lang);
    let mut targets = Vec::new();
    let mut warnings = Vec::new();
    for e in entries {
        let user_ref = match (e.kind, &e.sid) {
            (UserKind::Default, _) => UserRef::Default,
            (UserKind::WelcomeScreen, _) => UserRef::WelcomeScreen,
            (_, Some(s)) => UserRef::Sid(s.clone()),
            (_, None) => continue,
        };
        let hive_name = match (&user_ref, e.loaded) {
            (UserRef::WelcomeScreen, _) => ".DEFAULT".to_string(),
            (UserRef::Sid(s), true) => s.clone(),
            (UserRef::Sid(s), false) => format!("3zClick_{s}"),
            (UserRef::Default, _) => "3zClick_Default".to_string(),
        };
        if !e.loaded || user_ref == UserRef::Default {
            if let Err(err) = loader.load(&hive_name, &e.ntuser) {
                warnings.push(tf(
                    lang,
                    "warn.hive_load_failed",
                    &[("name", &e.label), ("error", &err.to_string())],
                ));
                continue;
            }
            mounts.names.push(hive_name.clone());
        }
        targets.push(UserTarget {
            kind: e.kind,
            label: e.label.clone(),
            user_ref,
            hive_name,
        });
    }
    (targets, mounts, warnings)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::FakeRegistry;
    use std::sync::Mutex;

    const CUR: &str = "S-1-5-21-9-1001";
    const OTH: &str = "S-1-5-21-9-1002";

    #[derive(Default)]
    struct FakeLoader {
        fail: Vec<String>,
        loaded: Mutex<Vec<String>>,
        unloaded: Mutex<Vec<String>>,
    }
    impl HiveLoader for FakeLoader {
        fn load(&self, name: &str, _file: &Path) -> anyhow::Result<()> {
            if self.fail.iter().any(|f| name.contains(f.as_str())) {
                anyhow::bail!("locked");
            }
            self.loaded.lock().unwrap().push(name.into());
            Ok(())
        }
        fn unload(&self, name: &str) -> anyhow::Result<()> {
            self.unloaded.lock().unwrap().push(name.into());
            Ok(())
        }
    }

    fn setup() -> (FakeRegistry, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let r = FakeRegistry::new();
        for (sid, name) in [(CUR, "me"), (OTH, "sara"), ("S-1-5-18", "systemprofile")] {
            let p = dir.path().join(name);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("NTUSER.DAT"), "x").unwrap();
            r.set(
                &KeyPath::hklm(format!("{PROFILE_LIST}\\{sid}")),
                "ProfileImagePath",
                &RegData::ExpandSz(p.display().to_string()),
            )
            .unwrap();
        }
        std::fs::create_dir_all(dir.path().join("Default")).unwrap();
        std::fs::write(dir.path().join("Default").join("NTUSER.DAT"), "x").unwrap();
        // current user's hive is loaded
        r.create_key(&KeyPath::hku(CUR, "Software"));
        (r, dir)
    }

    #[test]
    fn discovers_current_other_default_welcome() {
        let (r, dir) = setup();
        let (e, w) = discover_users(&r, CUR, dir.path(), true, Lang::Ar);
        assert!(w.is_empty(), "{w:?}");
        let kinds: Vec<UserKind> = e.iter().map(|x| x.kind).collect();
        assert_eq!(
            kinds,
            vec![UserKind::Current, UserKind::Other, UserKind::Default, UserKind::WelcomeScreen]
        );
        assert!(e[0].loaded);
        assert!(!e[1].loaded);
        assert_eq!(e[1].label, "sara");
        assert_eq!(e[1].ntuser, dir.path().join("sara").join("NTUSER.DAT"));
    }

    #[test]
    fn current_user_only_mode() {
        let (r, dir) = setup();
        let (e, _) = discover_users(&r, CUR, dir.path(), false, Lang::Ar);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].kind, UserKind::Current);
    }

    #[test]
    fn missing_ntuser_is_warning() {
        let (r, dir) = setup();
        std::fs::remove_file(dir.path().join("sara").join("NTUSER.DAT")).unwrap();
        let (e, w) = discover_users(&r, CUR, dir.path(), true, Lang::Ar);
        assert!(e.iter().all(|x| x.label != "sara"));
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("sara"));
    }

    #[test]
    fn mount_failure_is_warning_not_abort() {
        let (r, dir) = setup();
        let (e, _) = discover_users(&r, CUR, dir.path(), true, Lang::Ar);
        let loader = Arc::new(FakeLoader {
            fail: vec![OTH.into()],
            ..Default::default()
        });
        let (targets, mounts, w) = mount_all(&e, loader.clone(), Lang::Ar);
        assert_eq!(targets.len(), 3);
        assert!(targets.iter().all(|t| t.label != "sara"));
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("sara"));
        assert_eq!(mounts.names(), &["3zClick_Default".to_string()]);
        let cur = &targets[0];
        assert_eq!(
            (cur.kind, cur.hive_name.as_str(), &cur.user_ref),
            (UserKind::Current, CUR, &UserRef::Sid(CUR.into()))
        );
        assert_eq!(targets[2].hive_name, ".DEFAULT");
    }

    #[derive(Default)]
    struct StickyLoader {
        fail_unloads: std::sync::atomic::AtomicUsize,
        unloaded: Mutex<Vec<String>>,
    }
    impl HiveLoader for StickyLoader {
        fn load(&self, _name: &str, _file: &Path) -> anyhow::Result<()> {
            Ok(())
        }
        fn unload(&self, name: &str) -> anyhow::Result<()> {
            if self.fail_unloads.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                self.fail_unloads.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                anyhow::bail!("access denied");
            }
            self.unloaded.lock().unwrap().push(name.into());
            Ok(())
        }
    }

    #[test]
    fn release_retries_and_reports_unload_failures() {
        let (r, dir) = setup();
        let (e, _) = discover_users(&r, CUR, dir.path(), true, Lang::Ar);
        // first two unload attempts fail, then it works: retry succeeds, no warning
        let l = Arc::new(StickyLoader {
            fail_unloads: 2.into(),
            ..Default::default()
        });
        let (_t, m, _) = mount_all(&e, l.clone(), Lang::Ar);
        assert!(m.release().is_empty());
        assert_eq!(l.unloaded.lock().unwrap().len(), 2);
        // never works: one warning per hive
        let l = Arc::new(StickyLoader {
            fail_unloads: 1000.into(),
            ..Default::default()
        });
        let (_t, m, _) = mount_all(&e, l.clone(), Lang::Ar);
        let w = m.release();
        assert_eq!(w.len(), 2);
        let expected = tf(Lang::Ar, "warn.hive_unload_failed", &[("name", ""), ("error", "")]);
        assert!(w[0].starts_with(expected.split('(').next().unwrap()));
    }

    #[test]
    fn stale_mounts_are_only_ours() {
        let names = vec![
            "S-1-5-21-1".into(),
            "3zClick_S-1-5-21-2".into(),
            "3zclick_default".into(),
            ".DEFAULT".into(),
        ];
        assert_eq!(
            stale_mounts(&names),
            vec!["3zClick_S-1-5-21-2".to_string(), "3zclick_default".to_string()]
        );
    }

    #[test]
    fn mounts_unload_on_drop() {
        let (r, dir) = setup();
        let (e, _) = discover_users(&r, CUR, dir.path(), true, Lang::Ar);
        let loader = Arc::new(FakeLoader::default());
        let l2 = loader.clone();
        let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
            let (_t, _m, _w) = mount_all(&e, l2, Lang::Ar);
            panic!("boom");
        }));
        assert!(res.is_err());
        let mut loaded = loader.loaded.lock().unwrap().clone();
        let mut unloaded = loader.unloaded.lock().unwrap().clone();
        loaded.sort();
        unloaded.sort();
        assert_eq!(loaded, vec!["3zClick_Default".to_string(), format!("3zClick_{OTH}")]);
        assert_eq!(unloaded, loaded);
    }
}
