use super::ADV;
use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::runner::{ps, ps_ok};
use crate::tweak::{dw, reg_tweak, Applied, Needs, Params, Section, Target::*, Tweak, TweakInfo};
use crate::undo::{set_value, UndoRecord};
use serde::Deserialize;
use std::path::Path;

pub struct Telemetry;

impl Tweak for Telemetry {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "privacy.telemetry",
            S,
            "تقليل التتبع",
            "يخفّض البيانات التي يرسلها ويندوز إلى Microsoft لأدنى مستوى، ويوقف خدمة التتبع.",
            Needs::Reboot,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        // First record = last undo step: restart the service after its start type is restored.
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

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct BloatEntry {
    pub name: String,
    pub store_id: Option<String>,
}

pub struct Bloat;

pub const LIST_APPX: &str = "Get-AppxPackage -AllUsers | Select-Object -ExpandProperty Name -Unique";
pub const LIST_PROVISIONED: &str = "Get-AppxProvisionedPackage -Online | Select-Object -ExpandProperty DisplayName";

pub fn remove_script(name: &str) -> String {
    let n = name.replace('\'', "''");
    format!(
        "Get-AppxPackage -AllUsers -Name '{n}' | Remove-AppxPackage -AllUsers -ErrorAction SilentlyContinue; \
         Get-AppxProvisionedPackage -Online | Where-Object DisplayName -eq '{n}' | Remove-AppxProvisionedPackage -Online -ErrorAction SilentlyContinue | Out-Null"
    )
}

impl Tweak for Bloat {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "privacy.bloat",
            S,
            "إزالة البرامج المثبتة مسبقاً",
            "يزيل برامج مثل الألعاب وClipchamp والأخبار والطقس لكل المستخدمين. لا يلمس المتجر والآلة الحاسبة والصور.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let path = ctx.base_dir.join("config").join("bloat.json");
        let text =
            std::fs::read_to_string(&path).map_err(|_| anyhow::anyhow!("ملف config\\bloat.json غير موجود بجانب البرنامج"))?;
        let list: Vec<BloatEntry> = serde_json::from_str(&text).map_err(|e| anyhow::anyhow!("ملف bloat.json غير صالح: {e}"))?;
        let mut present: Vec<String> = Vec::new();
        for script in [LIST_APPX, LIST_PROVISIONED] {
            present.extend(
                ps_ok(ctx, script)?
                    .lines()
                    .map(|l| l.trim().to_lowercase())
                    .filter(|l| !l.is_empty()),
            );
        }
        let targets: Vec<&BloatEntry> = list.iter().filter(|e| present.contains(&e.name.to_lowercase())).collect();
        if targets.is_empty() {
            out.skipped = Some("لا توجد برامج لإزالتها".into());
            return Ok(());
        }
        let reinstall = |id: &str| UndoRecord::Command {
            program: "winget".into(),
            args: [
                "install",
                "--id",
                id,
                "--source",
                "msstore",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--silent",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            ignore_failure: false,
        };
        for e in &targets {
            if let Some(id) = &e.store_id {
                out.undo.push(reinstall(id));
            }
            let _ = ps(ctx, &remove_script(&e.name))?; // exits 0 even on failure (SilentlyContinue)
        }
        // Trust only what is actually gone.
        let mut after: Vec<String> = Vec::new();
        for script in [LIST_APPX, LIST_PROVISIONED] {
            after.extend(
                ps_ok(ctx, script)?
                    .lines()
                    .map(|l| l.trim().to_lowercase())
                    .filter(|l| !l.is_empty()),
            );
        }
        let mut removed = 0;
        let mut notes = Vec::new();
        for e in &targets {
            if after.contains(&e.name.to_lowercase()) {
                notes.push(format!("تعذّرت إزالة {}", e.name));
                if let Some(id) = &e.store_id {
                    let r = reinstall(id);
                    out.undo.retain(|x| x != &r);
                }
            } else {
                removed += 1;
                if e.store_id.is_none() {
                    notes.push(format!("لا يمكن استرجاع {} تلقائياً", e.name));
                }
            }
        }
        out.notes.push(format!("تمت إزالة {removed} برنامج"));
        out.notes.extend(notes);
        if removed == 0 {
            anyhow::bail!("لم يُزَل أي برنامج: {}", out.notes[1..].join("، "));
        }
        Ok(())
    }
}

pub struct TempClean;

/// Deletes everything under `dir`, skipping files in use. Returns bytes freed.
/// With `dry`, only counts what would be freed. Never follows links or junctions.
pub fn clean_dir(dir: &Path, dry: bool) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    let mut freed = 0;
    for entry in rd.filter_map(Result::ok) {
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
        TweakInfo::new(
            "privacy.temp",
            S,
            "تنظيف الملفات المؤقتة",
            "يحذف الملفات المؤقتة لويندوز وكل المستخدمين. الملفات المستخدمة الآن تُترك.",
            Needs::None,
        )
        .irreversible()
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let mut dirs = vec![ctx.paths.windows.join("Temp")];
        if let Ok(rd) = std::fs::read_dir(&ctx.paths.users_root) {
            dirs.extend(
                rd.filter_map(Result::ok)
                    .map(|e| e.path().join("AppData").join("Local").join("Temp")),
            );
        }
        let freed: u64 = dirs.iter().filter(|d| d.is_dir()).map(|d| clean_dir(d, ctx.dry_run)).sum();
        out.notes
            .push(format!("تم تحرير {:.1} ميغابايت", freed as f64 / (1024.0 * 1024.0)));
        Ok(())
    }
}

const S: Section = Section::Privacy;
const CDM: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\ContentDeliveryManager";

pub fn reg_tweaks() -> Vec<Box<dyn Tweak>> {
    let mut ads = vec![];
    for n in [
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
    ] {
        ads.push(dw(AllUsers, CDM, n, 0));
    }
    ads.push(dw(AllUsers, ADV, "ShowSyncProviderNotifications", 0));
    ads.push(dw(AllUsers, ADV, "Start_IrisRecommendations", 0));
    ads.push(dw(
        AllUsers,
        "Software\\Microsoft\\Windows\\CurrentVersion\\AdvertisingInfo",
        "Enabled",
        0,
    ));
    ads.push(dw(
        Machine,
        "SOFTWARE\\Policies\\Microsoft\\Windows\\CloudContent",
        "DisableWindowsConsumerFeatures",
        1,
    ));

    vec![
        reg_tweak(
            TweakInfo::new(
                "privacy.ads",
                S,
                "إيقاف الإعلانات والاقتراحات",
                "يوقف الاقتراحات والإعلانات في قائمة ابدأ وشاشة القفل والإعدادات، ويمنع تثبيت التطبيقات المقترحة تلقائياً.",
                Needs::Logoff,
            ),
            ads,
        ),
        reg_tweak(
            TweakInfo::new(
                "privacy.bing",
                S,
                "إزالة نتائج Bing من البحث",
                "يجعل بحث قائمة ابدأ يبحث في جهازك فقط.",
                Needs::Logoff,
            ),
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
            TweakInfo::new(
                "privacy.copilot",
                S,
                "إيقاف Copilot وRecall",
                "يوقف مساعد Copilot وميزة Recall التي تلتقط صوراً لشاشتك.",
                Needs::Logoff,
            ),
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
mod cmd_tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::runner::{ps_parse_errors, Output};
    use crate::undo::replay;

    #[test]
    fn telemetry_undo_order_restarts_service_last() {
        let (ctx, f) = fake();
        f.reg
            .set(
                &KeyPath::hklm("SYSTEM\\CurrentControlSet\\Services\\DiagTrack"),
                "Start",
                &RegData::Dword(2),
            )
            .unwrap();
        let mut a = Applied::default();
        Telemetry.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.undo[0], UndoRecord::cmd_lenient("sc", &["start", "DiagTrack"]));
        assert_eq!(
            f.reg
                .get(&KeyPath::hklm("SYSTEM\\CurrentControlSet\\Services\\DiagTrack"), "Start")
                .unwrap(),
            Some(RegData::Dword(4))
        );
        assert!(f.run.lines().contains(&"sc stop DiagTrack".to_string()));
        f.run.calls.lock().unwrap().clear();
        assert!(replay(&ctx, &a.undo).is_empty());
        assert_eq!(
            f.reg
                .get(&KeyPath::hklm("SYSTEM\\CurrentControlSet\\Services\\DiagTrack"), "Start")
                .unwrap(),
            Some(RegData::Dword(2))
        );
        assert_eq!(f.run.lines().last().unwrap(), "sc start DiagTrack");
    }

    fn write_bloat(ctx: &Ctx, json: &str) {
        let p = ctx.base_dir.join("config");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("bloat.json"), json).unwrap();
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
        assert_eq!(a.notes[0], "تمت إزالة 2 برنامج");
        assert!(a.notes.iter().any(|n| n.contains("Microsoft.People")));
        assert_eq!(*appx.present.lock().unwrap(), vec!["Microsoft.WindowsCalculator".to_string()]);
    }

    /// Package list that changes when the removal script runs, like the real system.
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
            Ok(Output::ok("")) // SilentlyContinue: always exit 0
        }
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
        assert_eq!(a.notes[0], "تمت إزالة 1 برنامج");
        assert!(a.notes.iter().any(|n| n.contains("تعذّرت إزالة B.Two")));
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
        let _h = std::fs::OpenOptions::new()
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
        assert!(d.path().exists());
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
        assert_eq!(a.notes, vec!["تم تحرير 4.0 ميغابايت".to_string()]);
    }

    #[test]
    fn scripts_parse() {
        assert_eq!(ps_parse_errors(LIST_APPX), 0);
        assert_eq!(ps_parse_errors(LIST_PROVISIONED), 0);
        assert_eq!(ps_parse_errors(&remove_script("Microsoft.Bing'News")), 0);
    }
}
