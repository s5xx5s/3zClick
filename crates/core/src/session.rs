//! Builds a real (or dry-run) `Ctx` for the app and the CLI.
use crate::ctx::{Ctx, SysPaths};
use crate::dryreg::DryRegistry;
use crate::log::Logger;
use crate::registry::{KeyPath, RegData, Registry};
use crate::runner::{DryRunner, RealRunner, Runner};
use crate::store::UndoStore;
use crate::sys::{self, WinHiveLoader, WinNative};
use crate::users::{discover_users, expand_env, mount_all, Mounts, PROFILE_LIST};
use crate::winreg_impl::WinRegistry;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use zclick_i18n::Lang;

pub struct Session {
    pub base: PathBuf,
    pub dry: bool,
    pub log: Arc<Logger>,
    pub paths: SysPaths,
    pub data_dir: PathBuf,
    pub sid: String,
    pub os_build: u32,
    pub computer: String,
    lang: RwLock<Lang>,
}

fn env_path(var: &str, fallback: &str) -> PathBuf {
    PathBuf::from(std::env::var(var).unwrap_or_else(|_| fallback.into()))
}

pub fn sys_paths(reg: &dyn Registry) -> SysPaths {
    let users_root = match reg.get(&KeyPath::hklm(PROFILE_LIST), "ProfilesDirectory") {
        Ok(Some(RegData::ExpandSz(s))) | Ok(Some(RegData::Sz(s))) => PathBuf::from(expand_env(&s)),
        _ => PathBuf::from("C:\\Users"),
    };
    SysPaths {
        windows: env_path("SystemRoot", "C:\\Windows"),
        program_files: env_path("ProgramFiles", "C:\\Program Files"),
        program_data: env_path("ProgramData", "C:\\ProgramData"),
        users_root,
    }
}

impl Session {
    /// The language for messages; the app can switch it while running.
    pub fn lang(&self) -> Lang {
        *self.lang.read().unwrap()
    }

    pub fn set_lang(&self, lang: Lang) {
        *self.lang.write().unwrap() = lang;
    }

    pub fn new(base: &Path, dry: bool, lang: Lang) -> anyhow::Result<Self> {
        let reg = WinRegistry;
        let paths = sys_paths(&reg);
        let data_dir = paths.program_data.join("3zClick");
        let computer = sys::computer_name();
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let log = Arc::new(Logger::open(base, &data_dir, &computer, &stamp));
        log.line(&format!(
            "3zClick {} dry={dry} base={}",
            env!("CARGO_PKG_VERSION"),
            base.display()
        ));
        Ok(Session {
            base: base.to_path_buf(),
            dry,
            log,
            os_build: sys::os_build(&reg),
            sid: sys::current_sid()?,
            paths,
            data_dir,
            computer,
            lang: RwLock::new(lang),
        })
    }

    /// Unloads hives an interrupted earlier run left under HKEY_USERS (needs admin). Returns warnings.
    pub fn sweep_stale_mounts(&self) -> Vec<String> {
        use crate::users::{stale_mounts, HiveLoader};
        let names: Vec<String> = winreg::RegKey::predef(winreg::enums::HKEY_USERS)
            .enum_keys()
            .filter_map(Result::ok)
            .collect();
        let mut warnings = Vec::new();
        for n in stale_mounts(&names) {
            match WinHiveLoader.unload(&n) {
                Ok(()) => self.log.line(&format!("closed a hive left open by an earlier run: {n}")),
                Err(e) => warnings.push(zclick_i18n::tf(
                    self.lang(),
                    "warn.stale_mount",
                    &[("name", &n), ("error", &e.to_string())],
                )),
            }
        }
        warnings
    }

    /// Account labels without mounting anything.
    pub fn user_labels(&self) -> Vec<String> {
        discover_users(&WinRegistry, &self.sid, &self.paths.users_root, true, self.lang())
            .0
            .into_iter()
            .map(|e| e.label)
            .collect()
    }

    /// Dry runs use a separate store so they never mix pretend records into the real undo data.
    pub fn store(&self) -> (UndoStore, Option<String>) {
        if self.dry {
            return UndoStore::load(&self.data_dir.join("undo-dry.json"), None, self.lang());
        }
        let mirror = self.base.join("backups").join(&self.computer).join("undo.json");
        UndoStore::load(&self.data_dir.join("undo.json"), Some(&mirror), self.lang())
    }

    /// `all_users`: mount every profile (for apply/undo). Otherwise only the current user (for reads).
    /// Keep the returned `Mounts` alive while using the `Ctx`.
    pub fn ctx(&self, all_users: bool) -> (Ctx, Mounts, Vec<String>) {
        let real: Arc<dyn Registry> = Arc::new(WinRegistry);
        let (entries, mut warnings) = discover_users(&*real, &self.sid, &self.paths.users_root, all_users, self.lang());
        let (users, mounts, w2) = mount_all(&entries, Arc::new(WinHiveLoader), self.lang());
        warnings.extend(w2);
        for w in &warnings {
            self.log.line(&format!("warning: {w}"));
        }
        let (reg, run): (Arc<dyn Registry>, Arc<dyn Runner>) = if self.dry {
            (
                Arc::new(DryRegistry {
                    inner: real,
                    log: self.log.clone(),
                }),
                Arc::new(DryRunner {
                    inner: Arc::new(RealRunner(self.lang())),
                    log: self.log.clone(),
                }),
            )
        } else {
            (real, Arc::new(RealRunner(self.lang())))
        };
        let ctx = Ctx {
            reg,
            run,
            native: Arc::new(WinNative),
            log: self.log.clone(),
            base_dir: self.base.clone(),
            data_dir: self.data_dir.clone(),
            paths: self.paths.clone(),
            users,
            current_sid: self.sid.clone(),
            os_build: self.os_build,
            computer_name: self.computer.clone(),
            dry_run: self.dry,
            lang: self.lang(),
        };
        (ctx, mounts, warnings)
    }
}

/// Folder the tool runs from: `ZCLICK_BASE` if set, else the exe's folder.
pub fn base_dir() -> PathBuf {
    if let Ok(b) = std::env::var("ZCLICK_BASE") {
        return PathBuf::from(b);
    }
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}
