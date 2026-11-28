use crate::log::Logger;
use crate::registry::{Hive, KeyPath, Registry};
use crate::runner::Runner;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use zclick_i18n::Lang;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UserRef {
    Sid(String),
    Default,
    WelcomeScreen,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scope {
    Machine,
    User(UserRef),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegLoc {
    pub scope: Scope,
    pub path: String,
}

impl RegLoc {
    pub fn machine(path: impl Into<String>) -> Self {
        RegLoc {
            scope: Scope::Machine,
            path: path.into(),
        }
    }
    pub fn user(u: UserRef, path: impl Into<String>) -> Self {
        RegLoc {
            scope: Scope::User(u),
            path: path.into(),
        }
    }
    pub fn with_path(&self, path: impl Into<String>) -> Self {
        RegLoc {
            scope: self.scope.clone(),
            path: path.into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UserKind {
    Current,
    Other,
    Default,
    WelcomeScreen,
}

#[derive(Clone, Debug)]
pub struct UserTarget {
    pub kind: UserKind,
    pub label: String,
    pub user_ref: UserRef,
    /// Subkey name under HKEY_USERS while mounted.
    pub hive_name: String,
}

#[derive(Clone, Debug)]
pub struct SysPaths {
    pub windows: PathBuf,
    pub program_files: PathBuf,
    pub program_data: PathBuf,
    pub users_root: PathBuf,
}

/// Win32 side effects that are neither registry writes nor process launches.
pub trait Native: Send + Sync {
    fn add_font(&self, path: &Path) -> anyhow::Result<()>;
    fn remove_font(&self, path: &Path) -> anyhow::Result<()>;
    fn font_change_broadcast(&self);
    fn set_wallpaper(&self, path: &str) -> anyhow::Result<()>;
}

#[derive(Default)]
pub struct FakeNative {
    pub calls: Mutex<Vec<String>>,
}

impl Native for FakeNative {
    fn add_font(&self, path: &Path) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("add_font {}", path.display()));
        Ok(())
    }
    fn remove_font(&self, path: &Path) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("remove_font {}", path.display()));
        Ok(())
    }
    fn font_change_broadcast(&self) {
        self.calls.lock().unwrap().push("font_change".into());
    }
    fn set_wallpaper(&self, path: &str) -> anyhow::Result<()> {
        self.calls.lock().unwrap().push(format!("set_wallpaper {path}"));
        Ok(())
    }
}

/// Everything a tweak may touch, so tests and dry runs can swap each part.
pub struct Ctx {
    pub lang: Lang,
    pub reg: Arc<dyn Registry>,
    pub run: Arc<dyn Runner>,
    pub native: Arc<dyn Native>,
    pub log: Arc<Logger>,
    pub base_dir: PathBuf,
    /// `<program_data>\3zClick`
    pub data_dir: PathBuf,
    pub paths: SysPaths,
    pub users: Vec<UserTarget>,
    pub current_sid: String,
    pub os_build: u32,
    pub computer_name: String,
    pub dry_run: bool,
}

impl Ctx {
    pub fn key(&self, loc: &RegLoc) -> anyhow::Result<KeyPath> {
        match &loc.scope {
            Scope::Machine => Ok(KeyPath::new(Hive::Hklm, loc.path.clone())),
            Scope::User(u) => {
                let t = self
                    .users
                    .iter()
                    .find(|t| &t.user_ref == u)
                    .ok_or_else(|| anyhow::anyhow!(self.tf("err.user_unavailable", &[("user", &format!("{u:?}"))])))?;
                Ok(KeyPath::new(Hive::Hku(t.hive_name.clone()), loc.path.clone()))
            }
        }
    }

    pub fn current_user(&self) -> Option<&UserTarget> {
        self.users.iter().find(|u| u.kind == UserKind::Current)
    }

    pub fn users_of(&self, kinds: &[UserKind]) -> Vec<&UserTarget> {
        self.users.iter().filter(|u| kinds.contains(&u.kind)).collect()
    }

    pub fn log(&self, s: &str) {
        self.log.line(s);
    }

    /// Catalog text in the session language.
    pub fn t(&self, key: &str) -> String {
        zclick_i18n::t(self.lang, key)
    }

    /// Catalog text with `{name}` placeholders filled in.
    pub fn tf(&self, key: &str, args: &[(&str, &str)]) -> String {
        zclick_i18n::tf(self.lang, key, args)
    }
}

#[cfg(test)]
pub mod testutil {
    use super::*;
    use crate::registry::FakeRegistry;
    use crate::runner::FakeRunner;

    pub const CUR: &str = "S-1-5-21-100-1001";
    pub const OTHER: &str = "S-1-5-21-100-1002";

    pub struct Fakes {
        pub reg: Arc<FakeRegistry>,
        pub run: Arc<FakeRunner>,
        pub native: Arc<FakeNative>,
        pub dir: tempfile::TempDir,
    }

    pub fn users() -> Vec<UserTarget> {
        vec![
            UserTarget {
                kind: UserKind::Current,
                label: "me".into(),
                user_ref: UserRef::Sid(CUR.into()),
                hive_name: CUR.into(),
            },
            UserTarget {
                kind: UserKind::Other,
                label: "other".into(),
                user_ref: UserRef::Sid(OTHER.into()),
                hive_name: format!("3zClick_{OTHER}"),
            },
            UserTarget {
                kind: UserKind::Default,
                label: "Default".into(),
                user_ref: UserRef::Default,
                hive_name: "3zClick_Default".into(),
            },
            UserTarget {
                kind: UserKind::WelcomeScreen,
                label: "Welcome screen".into(),
                user_ref: UserRef::WelcomeScreen,
                hive_name: ".DEFAULT".into(),
            },
        ]
    }

    pub fn fake() -> (Ctx, Fakes) {
        let reg = Arc::new(FakeRegistry::new());
        let run = Arc::new(FakeRunner::new());
        let native = Arc::new(FakeNative::default());
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let paths = SysPaths {
            windows: root.join("Windows"),
            program_files: root.join("Program Files"),
            program_data: root.join("ProgramData"),
            users_root: root.join("Users"),
        };
        for p in [&paths.windows, &paths.program_files, &paths.program_data, &paths.users_root] {
            std::fs::create_dir_all(p).unwrap();
        }
        let base = root.join("tool");
        std::fs::create_dir_all(&base).unwrap();
        let ctx = Ctx {
            lang: Lang::Ar,
            reg: reg.clone(),
            run: run.clone(),
            native: native.clone(),
            log: Arc::new(Logger::memory()),
            base_dir: base,
            data_dir: paths.program_data.join("3zClick"),
            paths,
            users: users(),
            current_sid: CUR.into(),
            os_build: 22631,
            computer_name: "TESTPC".into(),
            dry_run: false,
        };
        (ctx, Fakes { reg, run, native, dir })
    }
}
