//! Privacy and cleanup: telemetry, preinstalled apps, ads, Bing, Copilot and temporary files.

use super::ADV;
use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::runner::{ps, ps_ok};
use crate::tweak::{dw, reg_tweak, Applied, Needs, Params, Section, Target::*, Tweak, TweakInfo};
use crate::undo::{set_value, UndoRecord};
use serde::Deserialize;
use std::path::Path;

const S: Section = Section::Privacy;
const CDM: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager";

pub struct Telemetry;

impl Tweak for Telemetry {
    fn info(&self) -> TweakInfo {
        TweakInfo::new("privacy.telemetry", S, Needs::Reboot)
    }

    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        // Pushed first so it runs last on undo, after the service start type is restored.
        out.undo.push(UndoRecord::cmd_lenient("sc", &["start", "DiagTrack"]));
        set_value(
            ctx,
            &RegLoc::machine("SOFTWARE\\Policies\\Microsoft\\Windows\\DataCollection"),
            "AllowTelemetry",
            RegData::Dword(0),
            &mut out.undo,
        )?;
        set_value(
            ctx,
            &RegLoc::machine("SYSTEM\\CurrentControlSet\\Services\\DiagTrack"),
            "Start",
            RegData::Dword(4),
            &mut out.undo,
        )?;
        let _ = ctx.run.run("sc", &["stop".into(), "DiagTrack".into()]);
        Ok(())
    }
}

/// One entry of `config/bloat.json`. `store_id` lets undo reinstall the app from the Store.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct BloatEntry {
    pub name: String,
    pub store_id: Option<String>,
}

pub struct Bloat;

/// Apps Windows marks as part of the system are left out: they can't be removed.
pub const LIST_APPX: &str =
    "Get-AppxPackage -AllUsers | Where-Object { -not $_.NonRemovable } | Select-Object -ExpandProperty Name -Unique";
pub const LIST_PROVISIONED: &str = "Get-AppxProvisionedPackage -Online | Select-Object -ExpandProperty DisplayName";

pub fn remove_script(name: &str) -> String {
    let n = name.replace('\'', "''");
    format!(
        "Get-AppxPackage -AllUsers -Name '{n}' | Remove-AppxPackage -AllUsers -ErrorAction Continue; \
         Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq '{n}' | Remove-AppxProvisionedPackage -Online -ErrorAction Continue | Out-Null"
    )
}

fn installed_packages(ctx: &Ctx) -> anyhow::Result<Vec<String>> {
    let mut names = Vec::new();
    for script in [LIST_APPX, LIST_PROVISIONED] {
        names.extend(
            ps_ok(ctx, script)?
                .lines()
                .map(|l| l.trim().to_lowercase())
                .filter(|l| !l.is_empty()),
        );
    }
    Ok(names)
}

fn reinstall_record(store_id: &str) -> UndoRecord {
    let args = [
        "install",
        "--id",
        store_id,
        "--source",
        "msstore",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--silent",
    ];
    UndoRecord::Command {
        program: "winget".into(),
        args: args.iter().map(|s| s.to_string()).collect(),
        ignore_failure: false,
    }
}

impl Tweak for Bloat {
    fn info(&self) -> TweakInfo {
        TweakInfo::new("privacy.bloat", S, Needs::None)
    }

    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let path = ctx.base_dir.join("config").join("bloat.json");
        let text = std::fs::read_to_string(&path).map_err(|_| anyhow::anyhow!(ctx.t("err.bloat_missing")))?;
        let list: Vec<BloatEntry> = serde_json::from_str(&text)
            .map_err(|e| anyhow::anyhow!(ctx.tf("err.bloat_invalid", &[("error", &e.to_string())])))?;

        let present = installed_packages(ctx)?;
        let targets: Vec<&BloatEntry> = list.iter().filter(|e| present.contains(&e.name.to_lowercase())).collect();
        if targets.is_empty() {
            out.skipped = Some(ctx.t("skip.nothing_to_remove"));
            return Ok(());
        }
        for e in &targets {
            if let Some(id) = &e.store_id {
                out.undo.push(reinstall_record(id));
            }
            // Errors don't stop the script, so success is checked below; Windows' reason goes to the log.
            let o = ps(ctx, &remove_script(&e.name))?;
            if let Some(reason) = crate::runner::first_line(&o.stderr) {
                ctx.log(&format!("removing {}: {reason}", e.name));
            }
        }

        let after = installed_packages(ctx)?;
        let mut removed = 0;
        let (mut failed, mut not_restorable) = (Vec::new(), Vec::new());
        for e in &targets {
            if after.contains(&e.name.to_lowercase()) {
                failed.push(e.name.as_str());
                if let Some(id) = &e.store_id {
                    let record = reinstall_record(id);
                    out.undo.retain(|x| x != &record);
                }
            } else {
                removed += 1;
                if e.store_id.is_none() {
                    not_restorable.push(e.name.as_str());
                }
            }
        }
        let sep = ctx.t("list.sep");
        if removed == 0 {
            // One message, without the notes repeating it.
            anyhow::bail!(ctx.tf("err.bloat_none_removed", &[("names", &failed.join(&sep))]));
        }
        out.notes
            .push(ctx.tf("note.bloat_removed", &[("count", &removed.to_string())]));
        // One line per kind of problem, however many apps it concerns.
        if !failed.is_empty() {
            out.notes.push(ctx.tf("note.bloat_failed", &[("names", &failed.join(&sep))]));
        }
        if !not_restorable.is_empty() {
            out.notes
                .push(ctx.tf("note.bloat_not_restorable", &[("names", &not_restorable.join(&sep))]));
        }
        Ok(())
    }
}

pub struct TempClean;

/// Deletes everything under `dir` except files in use and returns the bytes freed.
/// With `dry`, only counts. Links and junctions are removed, never followed.
pub fn clean_dir(dir: &Path, dry: bool) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut freed = 0;
    for entry in entries.filter_map(Result::ok) {
        let p = entry.path();
        let Ok(md) = std::fs::symlink_metadata(&p) else { continue };
        if md.file_type().is_symlink() {
            if !dry {
                let _ = std::fs::remove_dir(&p).or_else(|_| std::fs::remove_file(&p));
            }
        } else if md.is_dir() {
            freed += clean_dir(&p, dry);
            if !dry {
                let _ = std::fs::remove_dir(&p);
            }
        } else if dry || std::fs::remove_file(&p).is_ok() {
            freed += md.len();
        }
    }
    freed
}

impl Tweak for TempClean {
    fn info(&self) -> TweakInfo {
        TweakInfo::new("privacy.temp", S, Needs::None).irreversible()
    }

    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let mut dirs = vec![ctx.paths.windows.join("Temp")];
        if let Ok(profiles) = std::fs::read_dir(&ctx.paths.users_root) {
            dirs.extend(
                profiles
                    .filter_map(Result::ok)
                    .map(|e| e.path().join("AppData").join("Local").join("Temp")),
            );
        }
        let freed: u64 = dirs.iter().filter(|d| d.is_dir()).map(|d| clean_dir(d, ctx.dry_run)).sum();
        let mb = format!("{:.1}", freed as f64 / (1024.0 * 1024.0));
        out.notes.push(ctx.tf("note.freed_mb", &[("mb", &mb)]));
        Ok(())
    }
}

pub fn reg_tweaks() -> Vec<Box<dyn Tweak>> {
    let mut ads: Vec<_> = [
        "SubscribedContent-338388Enabled",
        "SubscribedContent-338389Enabled",
        "SubscribedContent-338393Enabled",
        "SubscribedContent-353694Enabled",
        "SubscribedContent-353696Enabled",
        "SubscribedContent-310093Enabled",
        "SystemPaneSuggestionsEnabled",
        "SilentInstalledAppsEnabled",
        "SoftLandingEnabled",
        "RotatingLockScreenOverlayEnabled",
    ]
    .into_iter()
    .map(|name| dw(AllUsers, CDM, name, 0))
    .collect();
    ads.extend([
        dw(AllUsers, ADV, "ShowSyncProviderNotifications", 0),
        dw(AllUsers, ADV, "Start_IrisRecommendations", 0),
        dw(
            AllUsers,
            "Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo",
            "Enabled",
            0,
        ),
        dw(
            Machine,
            "SOFTWARE\\Policies\\Microsoft\\Windows\\CloudContent",
            "DisableWindowsConsumerFeatures",
            1,
        ),
    ]);

    vec![
        reg_tweak(TweakInfo::new("privacy.ads", S, Needs::Logoff), ads),
        reg_tweak(
            TweakInfo::new("privacy.bing", S, Needs::Logoff),
            vec![
                dw(
                    AllUsers,
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Search",
                    "BingSearchEnabled",
                    0,
                ),
                dw(
                    AllUsers,
                    "Software\\Policies\\Microsoft\\Windows\\Explorer",
                    "DisableSearchBoxSuggestions",
                    1,
                ),
            ],
        ),
        reg_tweak(
            TweakInfo::new("privacy.copilot", S, Needs::Logoff),
            vec![
                dw(
                    AllUsers,
                    "Software\\Policies\\Microsoft\\Windows\\WindowsCopilot",
                    "TurnOffWindowsCopilot",
                    1,
                ),
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsCopilot",
                    "TurnOffWindowsCopilot",
                    1,
                ),
                dw(AllUsers, ADV, "ShowCopilotButton", 0),
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsAI",
                    "DisableAIDataAnalysis",
                    1,
                ),
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsAI",
                    "AllowRecallEnablement",
                    0,
                ),
                dw(
                    AllUsers,
                    "Software\\Policies\\Microsoft\\Windows\\WindowsAI",
                    "DisableAIDataAnalysis",
                    1,
                ),
            ],
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::runner::{ps_parse_errors, Output};
    use crate::undo::replay;
    use zclick_i18n::{tf, Lang};

    const DIAGTRACK: &str = "SYSTEM\\CurrentControlSet\\Services\\DiagTrack";

    #[test]
    fn telemetry_undo_order_restarts_service_last() {
        let (ctx, f) = fake();
        f.reg.set(&KeyPath::hklm(DIAGTRACK), "Start", &RegData::Dword(2)).unwrap();
        let mut a = Applied::default();
        Telemetry.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.undo[0], UndoRecord::cmd_lenient("sc", &["start", "DiagTrack"]));
        assert_eq!(
            f.reg.get(&KeyPath::hklm(DIAGTRACK), "Start").unwrap(),
            Some(RegData::Dword(4))
        );
        assert!(f.run.lines().contains(&"sc stop DiagTrack".to_string()));
        f.run.calls.lock().unwrap().clear();
        assert!(replay(&ctx, &a.undo).is_empty());
        assert_eq!(
            f.reg.get(&KeyPath::hklm(DIAGTRACK), "Start").unwrap(),
            Some(RegData::Dword(2))
        );
        assert_eq!(f.run.lines().last().unwrap(), "sc start DiagTrack");
    }

    fn write_bloat(ctx: &Ctx, json: &str) {
        let p = ctx.base_dir.join("config");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("bloat.json"), json).unwrap();
    }

    /// A package list that changes when the removal script runs, like the real system.
    struct Appx {
        present: std::sync::Mutex<Vec<String>>,
        stubborn: Vec<String>,
    }

    impl crate::runner::Runner for Appx {
        fn run(&self, _p: &str, args: &[String]) -> anyhow::Result<Output> {
            let script = args.last().cloned().unwrap_or_default();
            let mut present = self.present.lock().unwrap();
            if script.contains(LIST_APPX) {
                return Ok(Output::ok(present.join("\r\n")));
            }
            if script.contains(LIST_PROVISIONED) {
                return Ok(Output::ok(""));
            }
            if let Some(n) = present.clone().into_iter().find(|n| script.contains(&format!("-Name '{n}'"))) {
                if !self.stubborn.contains(&n) {
                    present.retain(|x| x != &n);
                }
            }
            Ok(Output::ok(""))
        }
    }

    #[test]
    fn bloat_records_reinstall_only_with_store_id() {
        let (mut ctx, _f) = fake();
        write_bloat(
            &ctx,
            r#"[{"name":"Microsoft.BingNews","store_id":"9WZDNCRFHVFW"},{"name":"Microsoft.People","store_id":null},{"name":"Not.Installed","store_id":"X"}]"#,
        );
        let appx = std::sync::Arc::new(Appx {
            present: std::sync::Mutex::new(vec![
                "Microsoft.BingNews".into(),
                "Microsoft.WindowsCalculator".into(),
                "Microsoft.People".into(),
            ]),
            stubborn: vec![],
        });
        ctx.run = appx.clone();
        let mut a = Applied::default();
        Bloat.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.undo.len(), 1);
        match &a.undo[0] {
            UndoRecord::Command { program, args, .. } => {
                assert_eq!(program, "winget");
                assert!(args.contains(&"9WZDNCRFHVFW".to_string()));
            }
            r => panic!("{r:?}"),
        }
        assert_eq!(a.notes[0], tf(Lang::Ar, "note.bloat_removed", &[("count", "2")]));
        assert!(a.notes.iter().any(|n| n.contains("Microsoft.People")));
        assert_eq!(*appx.present.lock().unwrap(), vec!["Microsoft.WindowsCalculator".to_string()]);
    }

    #[test]
    fn nothing_removed_is_one_message_without_repeated_notes() {
        let (mut ctx, _f) = fake();
        write_bloat(&ctx, r#"[{"name":"B.Two","store_id":null}]"#);
        ctx.run = std::sync::Arc::new(Appx {
            present: std::sync::Mutex::new(vec!["B.Two".into()]),
            stubborn: vec!["B.Two".into()],
        });
        let mut a = Applied::default();
        let e = Bloat.apply(&ctx, &Params::new(), &mut a).unwrap_err();
        assert_eq!(e.to_string(), tf(Lang::Ar, "err.bloat_none_removed", &[("names", "B.Two")]));
        assert!(a.notes.is_empty());
    }

    #[test]
    fn system_apps_are_not_listed_for_removal() {
        assert!(LIST_APPX.contains("NonRemovable"));
    }

    #[test]
    fn bloat_counts_only_packages_that_really_disappeared() {
        let (mut ctx, _f) = fake();
        write_bloat(
            &ctx,
            r#"[{"name":"A.One","store_id":"ID1"},{"name":"B.Two","store_id":"ID2"}]"#,
        );
        ctx.run = std::sync::Arc::new(Appx {
            present: std::sync::Mutex::new(vec!["A.One".into(), "B.Two".into()]),
            stubborn: vec!["B.Two".into()],
        });
        let mut a = Applied::default();
        Bloat.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.notes[0], tf(Lang::Ar, "note.bloat_removed", &[("count", "1")]));
        assert!(a.notes.contains(&tf(Lang::Ar, "note.bloat_failed", &[("names", "B.Two")])));
        assert_eq!(a.undo.len(), 1);
        match &a.undo[0] {
            UndoRecord::Command { args, .. } => assert!(args.contains(&"ID1".to_string())),
            r => panic!("{r:?}"),
        }
    }

    #[test]
    fn bloat_nothing_installed_is_skipped() {
        let (ctx, _f) = fake();
        write_bloat(&ctx, r#"[{"name":"Microsoft.BingNews","store_id":null}]"#);
        let mut a = Applied::default();
        Bloat.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
    }

    #[test]
    fn bloat_missing_config_fails() {
        let (ctx, _f) = fake();
        assert!(Bloat.apply(&ctx, &Params::new(), &mut Applied::default()).is_err());
    }

    #[test]
    fn temp_counts_freed_bytes_and_skips_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("sub")).unwrap();
        std::fs::write(d.path().join("a.tmp"), vec![0u8; 1000]).unwrap();
        std::fs::write(d.path().join("sub").join("b.tmp"), vec![0u8; 500]).unwrap();
        std::fs::write(d.path().join("locked.tmp"), vec![0u8; 7]).unwrap();
        let _lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(d.path().join("locked.tmp"))
            .unwrap();
        assert_eq!(clean_dir(d.path(), true), 1507);
        assert!(d.path().join("a.tmp").exists());
        assert_eq!(clean_dir(d.path(), false), 1500);
        assert!(!d.path().join("a.tmp").exists());
        assert!(!d.path().join("sub").exists());
        assert!(d.path().join("locked.tmp").exists());
    }

    #[test]
    fn temp_tweak_cleans_windows_and_profiles() {
        let (ctx, _f) = fake();
        let w = ctx.paths.windows.join("Temp");
        let u = ctx.paths.users_root.join("sara").join("AppData").join("Local").join("Temp");
        for d in [&w, &u] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("x"), vec![0u8; 2 * 1024 * 1024]).unwrap();
        }
        let mut a = Applied::default();
        TempClean.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(!w.join("x").exists() && !u.join("x").exists());
        assert_eq!(a.notes, vec![tf(Lang::Ar, "note.freed_mb", &[("mb", "4.0")])]);
    }

    #[test]
    fn scripts_parse() {
        assert_eq!(ps_parse_errors(LIST_APPX), 0);
        assert_eq!(ps_parse_errors(LIST_PROVISIONED), 0);
        assert_eq!(ps_parse_errors(&remove_script("Microsoft.Bing'News")), 0);
    }
}
