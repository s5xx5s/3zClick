use crate::ctx::Ctx;
use crate::runner::{first_line, ps};
use crate::tweak::{Applied, Needs, Params, Section, Text, Tweak, TweakInfo};
use crate::undo::UndoRecord;
use serde::Deserialize;
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zclick_i18n::{t, tf, Lang};

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    /// "winget", "msstore", or "local" (an installer file in the tool folder).
    pub source: String,
    /// For "local": path relative to the tool folder.
    #[serde(default)]
    pub file: Option<String>,
    /// For "local" .exe installers: silent-install arguments.
    #[serde(default)]
    pub args: Option<Vec<String>>,
}

pub type OnlineCheck = Arc<dyn Fn() -> bool + Send + Sync>;

/// TCP reachability of public DNS on 443, cached for 60 s so many installs don't each wait.
pub fn real_online() -> bool {
    static CACHE: OnceLock<Mutex<Option<(Instant, bool)>>> = OnceLock::new();
    let c = CACHE.get_or_init(|| Mutex::new(None));
    let mut g = c.lock().unwrap();
    if let Some((t, v)) = *g {
        if t.elapsed() < Duration::from_secs(60) {
            return v;
        }
    }
    let v = ["1.1.1.1:443", "8.8.8.8:443"]
        .iter()
        .any(|a| TcpStream::connect_timeout(&a.parse::<SocketAddr>().unwrap(), Duration::from_secs(3)).is_ok());
    *g = Some((Instant::now(), v));
    v
}

pub struct AppTweak {
    pub app: AppEntry,
    pub online: OnlineCheck,
}

fn winget(ctx: &Ctx, args: &[&str]) -> anyhow::Result<crate::runner::Output> {
    ctx.run.run("winget", &args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
}

fn ensure_winget(ctx: &Ctx) -> anyhow::Result<()> {
    if winget(ctx, &["--version"]).map(|o| o.code == 0).unwrap_or(false) {
        return Ok(());
    }
    // App Installer is usually present but not yet registered for a fresh account.
    let _ = ps(
        ctx,
        "Add-AppxPackage -RegisterByFamilyName -MainPackage Microsoft.DesktopAppInstaller_8wekyb3d8bbwe",
    );
    if winget(ctx, &["--version"]).map(|o| o.code == 0).unwrap_or(false) {
        return Ok(());
    }
    anyhow::bail!(ctx.t("err.winget_missing"))
}

fn install_failed(ctx: &Ctx, code: i32, message: &str) -> String {
    let text = ctx.tf("err.install_failed", &[("code", &code.to_string()), ("message", message)]);
    text.trim_end().to_string()
}

impl AppTweak {
    fn apply_store(&self, ctx: &Ctx, out: &mut Applied) -> anyhow::Result<()> {
        let (id, src) = (self.app.id.as_str(), self.app.source.as_str());
        if !(self.online)() {
            anyhow::bail!(ctx.t("err.no_internet"));
        }
        ensure_winget(ctx)?;
        if winget(
            ctx,
            &[
                "list",
                "--id",
                id,
                "-e",
                "--source",
                src,
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
        )?
        .code
            == 0
        {
            out.skipped = Some(ctx.t("skip.already_installed"));
            return Ok(());
        }
        let mut args = vec![
            "install",
            "--id",
            id,
            "-e",
            "--source",
            src,
            "--accept-package-agreements",
            "--accept-source-agreements",
            "--silent",
            "--disable-interactivity",
        ];
        out.undo.push(UndoRecord::cmd(
            "winget",
            &["uninstall", "--id", id, "-e", "--silent", "--disable-interactivity"],
        ));
        args.extend(["--scope", "machine"]);
        if winget(ctx, &args)?.code == 0 {
            return Ok(());
        }
        args.truncate(args.len() - 2);
        let o = winget(ctx, &args)?;
        if o.code == 0 {
            out.notes.push(ctx.t("note.installed_for_current_user"));
            return Ok(());
        }
        out.undo.pop();
        anyhow::bail!(install_failed(ctx, o.code, first_line(&o.stdout).unwrap_or("")))
    }

    fn apply_local(&self, ctx: &Ctx, out: &mut Applied) -> anyhow::Result<()> {
        let name = self.app.name.as_str();
        if winget(
            ctx,
            &[
                "list",
                "--name",
                name,
                "--accept-source-agreements",
                "--disable-interactivity",
            ],
        )
        .map(|o| o.code == 0)
        .unwrap_or(false)
        {
            out.skipped = Some(ctx.t("skip.already_installed"));
            return Ok(());
        }
        let rel = self.app.file.clone().unwrap_or_default();
        let path = ctx.base_dir.join(&rel);
        if rel.is_empty() || !path.is_file() {
            anyhow::bail!(ctx.tf("err.local_installer_missing", &[("name", name), ("path", &rel)]));
        }
        out.undo.push(UndoRecord::cmd(
            "winget",
            &["uninstall", "--name", name, "--silent", "--disable-interactivity"],
        ));
        let p = path.display().to_string();
        let is_msi = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("msi"));
        let o = if is_msi {
            ctx.run.run("msiexec", &["/i".into(), p, "/qn".into(), "/norestart".into()])?
        } else {
            ctx.run.run(&p, &self.app.args.clone().unwrap_or_default())?
        };
        match o.code {
            0 => Ok(()),
            3010 => {
                out.notes.push(ctx.t("note.restart_to_finish_install"));
                Ok(())
            }
            c => {
                out.undo.pop();
                anyhow::bail!(install_failed(ctx, c, ""))
            }
        }
    }
}

impl Tweak for AppTweak {
    fn info(&self) -> TweakInfo {
        let source = match self.app.source.as_str() {
            "msstore" => "msstore",
            "local" => "local",
            _ => "winget",
        };
        let name = self.app.name.as_str();
        TweakInfo::new(&format!("app.{}", self.app.id), Section::Apps, Needs::None).texts(
            Text::new("app.install.title").with("name", name),
            Text::new(format!("app.install.desc.{source}")).with("name", name),
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        if self.app.source == "local" {
            self.apply_local(ctx, out)
        } else {
            self.apply_store(ctx, out)
        }
    }
}

/// The app list in `config/apps.json`; the error is a warning in `lang`.
pub fn load_apps(base: &Path, lang: Lang) -> Result<Vec<AppEntry>, String> {
    let p = base.join("config").join("apps.json");
    let text = std::fs::read_to_string(&p).map_err(|_| t(lang, "warn.apps_json_missing"))?;
    serde_json::from_str(&text).map_err(|e| tf(lang, "warn.apps_json_invalid", &[("error", &e.to_string())]))
}

pub fn app_tweaks_with(base: &Path, online: OnlineCheck, lang: Lang) -> (Vec<Box<dyn Tweak>>, Option<String>) {
    match load_apps(base, lang) {
        Ok(list) => (
            list.into_iter()
                .map(|app| {
                    Box::new(AppTweak {
                        app,
                        online: online.clone(),
                    }) as Box<dyn Tweak>
                })
                .collect(),
            None,
        ),
        Err(w) => (vec![], Some(w)),
    }
}

pub fn app_tweaks(base: &Path, lang: Lang) -> (Vec<Box<dyn Tweak>>, Option<String>) {
    app_tweaks_with(base, Arc::new(real_online), lang)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::runner::Output;

    fn t(online: bool) -> AppTweak {
        AppTweak {
            app: AppEntry {
                id: "VideoLAN.VLC".into(),
                name: "VLC".into(),
                source: "winget".into(),
                file: None,
                args: None,
            },
            online: Arc::new(move || online),
        }
    }

    fn local(file: &str) -> AppTweak {
        AppTweak {
            app: AppEntry {
                id: "RustDesk".into(),
                name: "RustDesk".into(),
                source: "local".into(),
                file: Some(file.into()),
                args: None,
            },
            online: Arc::new(|| false),
        }
    }

    #[test]
    fn local_msi_installs_offline_from_tool_folder() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(1, ""));
        let dir = ctx.base_dir.join("assets").join("installers");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("rustdesk.msi"), "x").unwrap();
        let mut a = Applied::default();
        local("assets\\installers\\rustdesk.msi")
            .apply(&ctx, &Params::new(), &mut a)
            .unwrap();
        let line = f.run.lines().into_iter().find(|l| l.starts_with("msiexec")).unwrap();
        assert!(line.contains("/i") && line.contains("rustdesk.msi") && line.contains("/qn"));
        assert_eq!(
            a.undo,
            vec![UndoRecord::cmd(
                "winget",
                &["uninstall", "--name", "RustDesk", "--silent", "--disable-interactivity"]
            )]
        );
    }

    #[test]
    fn local_missing_file_explains_where_to_put_it() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(1, ""));
        let e = local("assets\\installers\\rustdesk.msi")
            .apply(&ctx, &Params::new(), &mut Applied::default())
            .unwrap_err();
        assert!(e.to_string().contains("assets\\installers\\rustdesk.msi"));
    }

    #[test]
    fn apps_fail_fast_offline() {
        let (ctx, f) = fake();
        let e = t(false).apply(&ctx, &Params::new(), &mut Applied::default()).unwrap_err();
        assert_eq!(e.to_string(), ctx.t("err.no_internet"));
        assert!(f.run.lines().is_empty());
    }

    #[test]
    fn installed_app_is_skipped() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::ok("VLC media player VideoLAN.VLC 3.0"));
        let mut a = Applied::default();
        t(true).apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.skipped, Some(ctx.t("skip.already_installed")));
        assert!(!f.run.lines().iter().any(|l| l.starts_with("winget install")));
    }

    #[test]
    fn install_records_uninstall() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(-1978335212, ""));
        let mut a = Applied::default();
        t(true).apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_none());
        assert_eq!(
            a.undo,
            vec![UndoRecord::cmd(
                "winget",
                &[
                    "uninstall",
                    "--id",
                    "VideoLAN.VLC",
                    "-e",
                    "--silent",
                    "--disable-interactivity"
                ]
            )]
        );
        let inst: Vec<String> = f
            .run
            .lines()
            .into_iter()
            .filter(|l| l.starts_with("winget install"))
            .collect();
        assert_eq!(inst.len(), 1);
        assert!(inst[0].contains("--id VideoLAN.VLC -e --source winget") && inst[0].ends_with("--scope machine"));
    }

    #[test]
    fn machine_scope_fallback_notes_current_user() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(1, ""));
        f.run
            .on("--scope machine", Output::fail(-1978335216, "No applicable installer"));
        let mut a = Applied::default();
        t(true).apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.notes, vec![ctx.t("note.installed_for_current_user")]);
        assert_eq!(f.run.lines().iter().filter(|l| l.starts_with("winget install")).count(), 2);
    }

    #[test]
    fn install_failure_reports_code() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(1, ""));
        f.run.on("winget install", Output::fail(5, "boom"));
        let e = t(true).apply(&ctx, &Params::new(), &mut Applied::default()).unwrap_err();
        assert_eq!(e.to_string(), install_failed(&ctx, 5, ""));
    }

    #[test]
    fn missing_winget_is_registered_then_fails_clearly() {
        let (ctx, f) = fake();
        f.run.on("winget --version", Output::fail(1, ""));
        let e = t(true).apply(&ctx, &Params::new(), &mut Applied::default()).unwrap_err();
        assert_eq!(e.to_string(), ctx.t("err.winget_missing"));
        assert!(f
            .run
            .lines()
            .iter()
            .any(|l| l.contains("Add-AppxPackage -RegisterByFamilyName")));
    }

    #[test]
    fn broken_apps_json_warns() {
        let d = tempfile::tempdir().unwrap();
        let (v, w) = app_tweaks_with(d.path(), Arc::new(|| true), Lang::En);
        assert!(v.is_empty());
        assert_eq!(w.unwrap(), zclick_i18n::t(Lang::En, "warn.apps_json_missing"));
        std::fs::create_dir_all(d.path().join("config")).unwrap();
        std::fs::write(d.path().join("config").join("apps.json"), "[{]").unwrap();
        let w = app_tweaks_with(d.path(), Arc::new(|| true), Lang::En).1.unwrap();
        assert!(w.starts_with("apps.json is not valid: "));
    }

    #[test]
    fn shipped_apps_json_loads() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let list = load_apps(&base, Lang::Ar).unwrap();
        assert_eq!(list.len(), 7);
        assert!(list.iter().any(|a| a.name == "WhatsApp" && a.source == "msstore"));
    }
}
