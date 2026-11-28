use crate::ctx::Ctx;
use crate::runner::{first_line, ps};
use crate::tweak::{Applied, Needs, Params, Section, Text, Tweak, TweakInfo};
use crate::undo::UndoRecord;
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use zclick_i18n::{t, tf, Lang};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    /// "winget", "msstore", or "local" (an installer file in the tool folder).
    pub source: String,
    /// For "local": path relative to the tool folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// For "local" .exe installers: silent-install arguments.
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
        // Isolated so a name like "Notepad++" keeps its own direction inside Arabic text.
        let name = format!("\u{2068}{}\u{2069}", self.app.name);
        let name = name.as_str();
        TweakInfo::new(&format!("app.{}", self.app.id), Section::Apps, Needs::None)
            .texts(
                Text::new("app.install.title").with("name", name),
                Text::new(format!("app.install.desc.{source}")).with("name", name),
            )
            .subject(self.app.name.as_str())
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

/// One row of `winget search`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppHit {
    pub name: String,
    pub id: String,
    pub version: String,
    /// "winget" or "msstore".
    pub source: String,
}

/// Reads winget's table. Columns start where the header words start (the header is the line above
/// the dashed separator), so localized headers work too. The last column is the source.
pub fn parse_winget_table(out: &str) -> Vec<AppHit> {
    // Progress spinners are redrawn with `\r`; only what follows the last one is on screen.
    let lines: Vec<Vec<char>> = out
        .lines()
        .map(|l| l.rsplit('\r').next().unwrap_or("").chars().collect())
        .collect();
    let Some(sep) = lines.iter().position(|l| l.len() > 10 && l.iter().all(|&c| c == '-')) else {
        return vec![];
    };
    let Some(header) = sep.checked_sub(1).map(|i| &lines[i]) else {
        return vec![];
    };
    let starts: Vec<usize> = (0..header.len())
        .filter(|&i| !header[i].is_whitespace() && (i == 0 || header[i - 1].is_whitespace()))
        .collect();
    if starts.len() < 4 {
        return vec![];
    }
    let cell = |row: &[char], col: usize| -> String {
        let from = starts[col].min(row.len());
        let to = starts.get(col + 1).copied().unwrap_or(row.len()).min(row.len());
        row[from..to].iter().collect::<String>().trim().to_string()
    };
    let last = starts.len() - 1;
    lines[sep + 1..]
        .iter()
        .filter_map(|row| {
            let hit = AppHit {
                name: cell(row, 0),
                id: cell(row, 1),
                version: cell(row, 2),
                source: cell(row, last),
            };
            let usable = !hit.name.is_empty()
                && !hit.id.is_empty()
                && !hit.id.ends_with('…')
                && matches!(hit.source.as_str(), "winget" | "msstore");
            usable.then_some(hit)
        })
        .collect()
}

/// Searches winget and the Microsoft Store. No match is an empty list, not an error.
pub fn search_with(ctx: &Ctx, query: &str, online: &OnlineCheck) -> anyhow::Result<Vec<AppHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(vec![]);
    }
    if !online() {
        anyhow::bail!(ctx.t("err.no_internet"));
    }
    ensure_winget(ctx)?;
    let o = winget(
        ctx,
        &["search", query, "--accept-source-agreements", "--disable-interactivity"],
    )?;
    let hits = parse_winget_table(&o.stdout);
    if hits.is_empty() && o.code != 0 && o.code != NO_APPLICATIONS_FOUND {
        let message = first_line(&o.stdout).or(first_line(&o.stderr)).unwrap_or("");
        anyhow::bail!(ctx.tf("err.search_failed", &[("message", message)]));
    }
    Ok(hits)
}

pub fn search(ctx: &Ctx, query: &str) -> anyhow::Result<Vec<AppHit>> {
    search_with(ctx, query, &(Arc::new(real_online) as OnlineCheck))
}

/// winget's exit code when a search finds nothing (APPINSTALLER_CLI_ERROR_NO_APPLICATIONS_FOUND).
const NO_APPLICATIONS_FOUND: i32 = 0x8A15_0014_u32 as i32;

fn apps_path(base: &Path) -> std::path::PathBuf {
    base.join("config").join("apps.json")
}

/// The list as it is on disk; a missing file is an empty list, a broken one an error.
fn read_list(base: &Path) -> anyhow::Result<Vec<AppEntry>> {
    match std::fs::read_to_string(apps_path(base)) {
        Ok(text) => Ok(serde_json::from_str(&text)?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.into()),
    }
}

/// One app per line, so the file stays easy to read and edit by hand.
fn write_list(base: &Path, list: &[AppEntry]) -> anyhow::Result<()> {
    let path = apps_path(base);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let rows: Vec<String> = list
        .iter()
        .map(|a| serde_json::to_string(a).map(|j| format!("  {j}")))
        .collect::<Result<_, _>>()?;
    let text = format!("[\n{}\n]\n", rows.join(",\n"));
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Adds an app to `config/apps.json`. Returns false when its id is already listed.
pub fn add_app(base: &Path, app: AppEntry) -> anyhow::Result<bool> {
    let mut list = read_list(base)?;
    if list.iter().any(|a| a.id.eq_ignore_ascii_case(&app.id)) {
        return Ok(false);
    }
    list.push(app);
    write_list(base, &list)?;
    Ok(true)
}

/// Removes an app from `config/apps.json`. Returns false when it was not listed.
pub fn remove_app(base: &Path, id: &str) -> anyhow::Result<bool> {
    let mut list = read_list(base)?;
    let before = list.len();
    list.retain(|a| !a.id.eq_ignore_ascii_case(id));
    if list.len() == before {
        return Ok(false);
    }
    write_list(base, &list)?;
    Ok(true)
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
                id: "ExampleApp".into(),
                name: "ExampleApp".into(),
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
        std::fs::write(dir.join("example.msi"), "x").unwrap();
        let mut a = Applied::default();
        local("assets\\installers\\example.msi")
            .apply(&ctx, &Params::new(), &mut a)
            .unwrap();
        let line = f.run.lines().into_iter().find(|l| l.starts_with("msiexec")).unwrap();
        assert!(line.contains("/i") && line.contains("example.msi") && line.contains("/qn"));
        assert_eq!(
            a.undo,
            vec![UndoRecord::cmd(
                "winget",
                &["uninstall", "--name", "ExampleApp", "--silent", "--disable-interactivity"]
            )]
        );
    }

    #[test]
    fn local_missing_file_explains_where_to_put_it() {
        let (ctx, f) = fake();
        f.run.on("winget list", Output::fail(1, ""));
        let e = local("assets\\installers\\example.msi")
            .apply(&ctx, &Params::new(), &mut Applied::default())
            .unwrap_err();
        assert!(e.to_string().contains("assets\\installers\\example.msi"));
    }

    #[test]
    fn app_tweak_names_its_app() {
        let info = t(true).info();
        assert_eq!(info.subject.as_deref(), Some("VLC"));
        assert_eq!(info.view(Lang::En, None).subject.as_deref(), Some("VLC"));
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
        assert_eq!(list.len(), 8);
        assert!(list.iter().any(|a| a.name == "WhatsApp" && a.source == "msstore"));
    }

    const VLC_TABLE: &str = "Name                       Id                         Version    Match        Source\r
-------------------------------------------------------------------------------------\r
VLC                        XPDM1ZW6815MQM             Unknown                 msstore\r
VLC media player           VideoLAN.VLC               3.0.24     Moniker: vlc winget\r
wcap                       mmozeiko.wcap              2025.11.27 Tag: vlc     winget\r
";

    fn hit(name: &str, id: &str, version: &str, source: &str) -> AppHit {
        AppHit {
            name: name.into(),
            id: id.into(),
            version: version.into(),
            source: source.into(),
        }
    }

    #[test]
    fn parses_english_table() {
        let spinner = "   - \r   \\ \r";
        let hits = parse_winget_table(&format!("{spinner}{VLC_TABLE}"));
        assert_eq!(
            hits,
            vec![
                hit("VLC", "XPDM1ZW6815MQM", "Unknown", "msstore"),
                hit("VLC media player", "VideoLAN.VLC", "3.0.24", "winget"),
                hit("wcap", "mmozeiko.wcap", "2025.11.27", "winget"),
            ]
        );
    }

    #[test]
    fn parses_arabic_headers_and_truncation() {
        let out = "الاسم                    المعرف                       الإصدار  المصدر
--------------------------------------------------------------------------
Visual Studio Code Insi… Microsoft.VisualStudioCode.… 1.96.0   winget
Visual Studio Code       Microsoft.VisualStudioCode   1.95.3   winget
";
        assert_eq!(
            parse_winget_table(out),
            vec![hit("Visual Studio Code", "Microsoft.VisualStudioCode", "1.95.3", "winget")]
        );
        let out = out.replace("Microsoft.VisualStudioCode.…", "Microsoft.VSCode.Insiders   ");
        assert_eq!(parse_winget_table(&out)[0].name, "Visual Studio Code Insi…");
    }

    #[test]
    fn empty_or_no_results_is_empty() {
        assert!(parse_winget_table("").is_empty());
        assert!(parse_winget_table("No package found matching input criteria.\r\n").is_empty());
        let (ctx, f) = fake();
        f.run.on("winget search", Output::fail(NO_APPLICATIONS_FOUND, ""));
        assert!(search_with(&ctx, "zzzz", &(Arc::new(|| true) as OnlineCheck))
            .unwrap()
            .is_empty());
        assert!(search_with(&ctx, "  ", &(Arc::new(|| true) as OnlineCheck))
            .unwrap()
            .is_empty());
    }

    #[test]
    fn search_runs_winget_with_the_query_as_one_argument() {
        let (ctx, f) = fake();
        f.run.on("winget search", Output::ok(VLC_TABLE));
        let hits = search_with(&ctx, "vlc player", &(Arc::new(|| true) as OnlineCheck)).unwrap();
        assert_eq!(hits.len(), 3);
        let calls = f.run.calls.lock().unwrap();
        let (_, args) = calls.iter().find(|(p, a)| p == "winget" && a[0] == "search").unwrap();
        assert_eq!(args[1], "vlc player");
    }

    #[test]
    fn search_offline_fails_with_catalog_text() {
        let (ctx, f) = fake();
        let e = search_with(&ctx, "vlc", &(Arc::new(|| false) as OnlineCheck)).unwrap_err();
        assert_eq!(e.to_string(), ctx.t("err.no_internet"));
        assert!(f.run.lines().is_empty());
    }

    #[test]
    fn search_failure_explains_itself() {
        let (ctx, f) = fake();
        f.run.on("winget search", Output::fail(5, "source broken"));
        let e = search_with(&ctx, "vlc", &(Arc::new(|| true) as OnlineCheck)).unwrap_err();
        assert_eq!(e.to_string(), ctx.tf("err.search_failed", &[("message", "source broken")]));
    }

    fn entry(id: &str) -> AppEntry {
        AppEntry {
            id: id.into(),
            name: id.into(),
            source: "winget".into(),
            file: None,
            args: None,
        }
    }

    #[test]
    fn add_app_is_idempotent() {
        let d = tempfile::tempdir().unwrap();
        assert!(add_app(d.path(), entry("VideoLAN.VLC")).unwrap());
        assert!(!add_app(d.path(), entry("videolan.vlc")).unwrap());
        assert_eq!(load_apps(d.path(), Lang::En).unwrap(), vec![entry("VideoLAN.VLC")]);
        let text = std::fs::read_to_string(apps_path(d.path())).unwrap();
        assert!(!text.contains("file"), "empty fields are not written: {text}");
    }

    #[test]
    fn remove_app_removes_only_that_id() {
        let d = tempfile::tempdir().unwrap();
        for id in ["A.One", "B.Two", "C.Three"] {
            add_app(d.path(), entry(id)).unwrap();
        }
        assert!(remove_app(d.path(), "b.two").unwrap());
        assert!(!remove_app(d.path(), "B.Two").unwrap());
        let ids: Vec<String> = load_apps(d.path(), Lang::En).unwrap().into_iter().map(|a| a.id).collect();
        assert_eq!(ids, vec!["A.One", "C.Three"]);
    }

    #[test]
    fn broken_list_is_never_overwritten() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("config")).unwrap();
        std::fs::write(apps_path(d.path()), "[{oops").unwrap();
        assert!(add_app(d.path(), entry("A.One")).is_err());
        assert_eq!(std::fs::read_to_string(apps_path(d.path())).unwrap(), "[{oops");
    }
}
