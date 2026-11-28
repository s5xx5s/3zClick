use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::runner::{ps_ok, run_ok};
use crate::tweak::{param, target_locs, Applied, Needs, ParamSpec, Params, Section, Target, Tweak, TweakInfo};
use crate::undo::{set_value, UndoRecord};
use std::path::{Path, PathBuf};

const S: Section = Section::Carry;

pub fn wifi_dir(base: &Path) -> PathBuf {
    base.join("assets").join("wifi")
}

/// Text of the first `<name>` element.
pub fn xml_name(xml: &str) -> Option<String> {
    let start = xml.find("<name>")? + "<name>".len();
    let end = xml[start..].find("</name>")? + start;
    Some(xml[start..end].trim().to_string()).filter(|s| !s.is_empty())
}

fn files_with_ext(dir: &Path, exts: &[&str]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.is_file() && p.extension().is_some_and(|e| exts.iter().any(|x| e.eq_ignore_ascii_case(x))))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    v
}

/// Names of Wi-Fi profiles already on this machine.
pub fn existing_wifi(ctx: &Ctx) -> Vec<String> {
    let root = ctx
        .paths
        .program_data
        .join("Microsoft")
        .join("Wlansvc")
        .join("Profiles")
        .join("Interfaces");
    let Ok(rd) = std::fs::read_dir(root) else { return vec![] };
    rd.filter_map(Result::ok)
        .flat_map(|iface| files_with_ext(&iface.path(), &["xml"]))
        .filter_map(|f| std::fs::read_to_string(f).ok().and_then(|x| xml_name(&x)))
        .map(|n| n.to_lowercase())
        .collect()
}

/// Saves this machine's Wi-Fi profiles (with passwords) to the USB. Returns how many files are there.
pub fn export_wifi(ctx: &Ctx) -> anyhow::Result<usize> {
    let dir = wifi_dir(&ctx.base_dir);
    std::fs::create_dir_all(&dir)?;
    run_ok(
        ctx,
        "netsh",
        &["wlan", "export", "profile", "key=clear", &format!("folder={}", dir.display())],
    )?;
    Ok(files_with_ext(&dir, &["xml"]).len())
}

pub struct WifiImport;

impl Tweak for WifiImport {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "carry.wifi",
            S,
            "إضافة شبكات Wi-Fi من الفلاش",
            "يضيف الشبكات المحفوظة في الفلاش لكل المستخدمين، فيتصل الجهاز بها تلقائياً.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let files = files_with_ext(&wifi_dir(&ctx.base_dir), &["xml"]);
        if files.is_empty() {
            out.skipped = Some("لا توجد شبكات محفوظة في الفلاش".into());
            return Ok(());
        }
        let existing = existing_wifi(ctx);
        let mut added = 0;
        for f in files {
            let Some(name) = std::fs::read_to_string(&f).ok().and_then(|x| xml_name(&x)) else {
                out.notes.push(format!("ملف غير صالح: {}", f.display()));
                continue;
            };
            if existing.contains(&name.to_lowercase()) {
                continue;
            }
            out.undo.push(UndoRecord::cmd_lenient(
                "netsh",
                &["wlan", "delete", "profile", &format!("name={name}")],
            ));
            if let Err(e) = run_ok(
                ctx,
                "netsh",
                &["wlan", "add", "profile", &format!("filename={}", f.display()), "user=all"],
            ) {
                out.undo.pop();
                return Err(e);
            }
            added += 1;
        }
        if added == 0 {
            out.skipped = Some("كل الشبكات موجودة مسبقاً".into());
        } else {
            out.notes.push(format!("أُضيفت {added} شبكة"));
        }
        Ok(())
    }
}

pub struct Fonts;

impl Tweak for Fonts {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "carry.fonts",
            S,
            "تثبيت الخطوط من الفلاش",
            "يثبّت كل الخطوط الموجودة في مجلد assets\\fonts لكل المستخدمين.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let src = files_with_ext(&ctx.base_dir.join("assets").join("fonts"), &["ttf", "otf", "ttc"]);
        if src.is_empty() {
            out.skipped = Some("لا توجد خطوط في الفلاش".into());
            return Ok(());
        }
        let fonts_dir = ctx.paths.windows.join("Fonts");
        let reg = RegLoc::machine("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts");
        let mut added = 0;
        for f in src {
            let file = f.file_name().unwrap().to_string_lossy().to_string();
            let dst = fonts_dir.join(&file);
            if dst.exists() {
                continue;
            }
            let stem = f.file_stem().unwrap().to_string_lossy().to_string();
            let kind = if f.extension().is_some_and(|e| e.eq_ignore_ascii_case("otf")) {
                "OpenType"
            } else {
                "TrueType"
            };
            if ctx.dry_run {
                ctx.log(&format!("DRY: install font {file}"));
                added += 1;
                continue;
            }
            out.undo.push(UndoRecord::FontAdded { path: dst.clone() });
            std::fs::create_dir_all(&fonts_dir)?;
            std::fs::copy(&f, &dst)?;
            set_value(
                ctx,
                &reg,
                &format!("{stem} ({kind})"),
                RegData::Sz(file.clone()),
                &mut out.undo,
            )?;
            if let Err(e) = ctx.native.add_font(&dst) {
                out.notes.push(format!("{e}"));
            }
            added += 1;
        }
        if added == 0 {
            out.skipped = Some("الخطوط مثبتة مسبقاً".into());
        } else {
            if !ctx.dry_run {
                ctx.native.font_change_broadcast();
            }
            out.notes.push(format!("ثُبّت {added} خط"));
        }
        Ok(())
    }
}

pub struct Wallpaper;

impl Tweak for Wallpaper {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "carry.wallpaper",
            S,
            "وضع الخلفية من الفلاش",
            "يضع أول صورة في مجلد assets\\wallpaper خلفيةً لكل المستخدمين.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let Some(img) = files_with_ext(&ctx.base_dir.join("assets").join("wallpaper"), &["jpg", "jpeg", "png", "bmp"])
            .into_iter()
            .next()
        else {
            out.skipped = Some("لا توجد صورة في مجلد الخلفية".into());
            return Ok(());
        };
        let ext = img.extension().unwrap().to_string_lossy().to_lowercase();
        let dest = ctx.data_dir.join(format!("wallpaper.{ext}"));
        let desk = "Control Panel\\Desktop";
        let previous = match ctx.current_user() {
            Some(u) => match ctx.reg.get(&ctx.key(&RegLoc::user(u.user_ref.clone(), desk))?, "Wallpaper")? {
                Some(RegData::Sz(s)) | Some(RegData::ExpandSz(s)) => s,
                _ => String::new(),
            },
            None => String::new(),
        };
        if !ctx.dry_run {
            if !dest.exists() {
                out.undo.push(UndoRecord::FileCreated { path: dest.clone() });
            }
            std::fs::create_dir_all(&ctx.data_dir)?;
            std::fs::copy(&img, &dest)?;
        }
        let path = dest.display().to_string();
        for loc in target_locs(ctx, Target::AllUsers, desk) {
            set_value(ctx, &loc, "Wallpaper", RegData::Sz(path.clone()), &mut out.undo)?;
            set_value(ctx, &loc, "WallpaperStyle", RegData::Sz("10".into()), &mut out.undo)?;
            set_value(ctx, &loc, "TileWallpaper", RegData::Sz("0".into()), &mut out.undo)?;
        }
        if !ctx.dry_run {
            out.undo.push(UndoRecord::WallpaperSet { previous });
            ctx.native.set_wallpaper(&path)?;
        }
        Ok(())
    }
}

pub fn valid_pc_name(s: &str) -> bool {
    (1..=15).contains(&s.len())
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !s.chars().all(|c| c.is_ascii_digit())
        && !s.starts_with('-')
        && !s.ends_with('-')
}

pub struct Rename;

impl Tweak for Rename {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "carry.rename",
            S,
            "تغيير اسم الجهاز",
            "يغيّر اسم الجهاز كما يظهر في الشبكة. يحتاج إعادة تشغيل.",
            Needs::Reboot,
        )
        .param(ParamSpec::text("name", "الاسم الجديد", ""))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let want = param(&info, p, "name").trim().to_string();
        if want.is_empty() || want.eq_ignore_ascii_case(&ctx.computer_name) {
            out.skipped = Some("الاسم مطابق للاسم الحالي".into());
            return Ok(());
        }
        if !valid_pc_name(&want) {
            anyhow::bail!("اسم غير صالح: استخدم حروفاً إنجليزية وأرقاماً و- فقط، بحد أقصى 15 حرفاً");
        }
        let script = |n: &str| format!("Rename-Computer -NewName '{n}' -Force");
        out.undo.push(UndoRecord::Command {
            program: "powershell.exe".into(),
            args: crate::runner::ps_args(&script(&ctx.computer_name)),
            ignore_failure: false,
        });
        ps_ok(ctx, &script(&want))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::{fake, CUR, OTHER};
    use crate::registry::{KeyPath, Registry};
    use crate::runner::Output;
    use crate::undo::replay;

    fn profile_xml(name: &str) -> String {
        format!("\u{feff}<?xml version=\"1.0\"?><WLANProfile><name>{name}</name><SSIDConfig><SSID><name>{name}</name></SSID></SSIDConfig></WLANProfile>")
    }

    #[test]
    fn reads_xml_name() {
        assert_eq!(xml_name(&profile_xml("Home 5G")).as_deref(), Some("Home 5G"));
        assert_eq!(xml_name("<x/>"), None);
    }

    #[test]
    fn wifi_skips_existing_profiles() {
        let (ctx, f) = fake();
        let usb = wifi_dir(&ctx.base_dir);
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(usb.join("Wi-Fi-Home.xml"), profile_xml("Home")).unwrap();
        std::fs::write(usb.join("Wi-Fi-Work.xml"), profile_xml("Work")).unwrap();
        let sys = ctx.paths.program_data.join("Microsoft\\Wlansvc\\Profiles\\Interfaces\\{X}");
        std::fs::create_dir_all(&sys).unwrap();
        std::fs::write(sys.join("{1}.xml"), profile_xml("Home")).unwrap();
        let mut a = Applied::default();
        WifiImport.apply(&ctx, &Params::new(), &mut a).unwrap();
        let adds: Vec<String> = f
            .run
            .lines()
            .into_iter()
            .filter(|l| l.starts_with("netsh wlan add"))
            .collect();
        assert_eq!(adds.len(), 1);
        assert!(adds[0].contains("Wi-Fi-Work.xml") && adds[0].ends_with("user=all"));
        assert_eq!(
            a.undo,
            vec![UndoRecord::cmd_lenient("netsh", &["wlan", "delete", "profile", "name=Work"])]
        );
    }

    #[test]
    fn wifi_no_files_skipped() {
        let (ctx, _f) = fake();
        let mut a = Applied::default();
        WifiImport.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.skipped.as_deref(), Some("لا توجد شبكات محفوظة في الفلاش"));
    }

    #[test]
    fn wifi_add_failure_reports_netsh_error() {
        let (ctx, f) = fake();
        let usb = wifi_dir(&ctx.base_dir);
        std::fs::create_dir_all(&usb).unwrap();
        std::fs::write(usb.join("a.xml"), profile_xml("A")).unwrap();
        f.run.on(
            "netsh wlan add",
            Output {
                code: 1,
                stdout: "The Wireless AutoConfig Service (wlansvc) is not running.".into(),
                stderr: String::new(),
            },
        );
        let e = WifiImport.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap_err();
        assert!(e.to_string().contains("wlansvc"));
    }

    #[test]
    fn export_wifi_runs_netsh_to_usb() {
        let (ctx, f) = fake();
        let n = export_wifi(&ctx).unwrap();
        assert_eq!(n, 0);
        let l = f.run.lines();
        assert!(l[0].starts_with("netsh wlan export profile key=clear folder="));
        assert!(wifi_dir(&ctx.base_dir).is_dir());
    }

    #[test]
    fn fonts_skip_existing_and_record_new() {
        let (ctx, f) = fake();
        let src = ctx.base_dir.join("assets").join("fonts");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("Amiri.ttf"), "a").unwrap();
        std::fs::write(src.join("Cairo.otf"), "c").unwrap();
        std::fs::write(src.join("readme.txt"), "x").unwrap();
        let dst = ctx.paths.windows.join("Fonts");
        std::fs::create_dir_all(&dst).unwrap();
        std::fs::write(dst.join("Amiri.ttf"), "old").unwrap();
        let mut a = Applied::default();
        Fonts.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(std::fs::read_to_string(dst.join("Amiri.ttf")).unwrap(), "old");
        assert!(dst.join("Cairo.otf").exists());
        let k = KeyPath::hklm("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Fonts");
        assert_eq!(
            f.reg.get(&k, "Cairo (OpenType)").unwrap(),
            Some(RegData::Sz("Cairo.otf".into()))
        );
        assert!(a.undo.contains(&UndoRecord::FontAdded {
            path: dst.join("Cairo.otf")
        }));
        let calls = f.native.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![format!("add_font {}", dst.join("Cairo.otf").display()), "font_change".into()]
        );
        replay(&ctx, &a.undo);
        assert!(!dst.join("Cairo.otf").exists());
        assert_eq!(f.reg.get(&k, "Cairo (OpenType)").unwrap(), None);
    }

    #[test]
    fn fonts_none_skipped() {
        let (ctx, _f) = fake();
        let mut a = Applied::default();
        Fonts.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
    }

    #[test]
    fn wallpaper_picks_first_by_name() {
        let (ctx, f) = fake();
        let src = ctx.base_dir.join("assets").join("wallpaper");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("b.png"), "b").unwrap();
        std::fs::write(src.join("A.jpg"), "a").unwrap();
        f.reg
            .set(
                &KeyPath::hku(CUR, "Control Panel\\Desktop"),
                "Wallpaper",
                &RegData::Sz("C:\\old.jpg".into()),
            )
            .unwrap();
        let mut a = Applied::default();
        Wallpaper.apply(&ctx, &Params::new(), &mut a).unwrap();
        let dest = ctx.data_dir.join("wallpaper.jpg");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "a");
        let want = RegData::Sz(dest.display().to_string());
        for hive in [CUR.to_string(), format!("3zClick_{OTHER}"), "3zClick_Default".into()] {
            assert_eq!(
                f.reg.get(&KeyPath::hku(hive, "Control Panel\\Desktop"), "Wallpaper").unwrap(),
                Some(want.clone())
            );
        }
        assert!(a.undo.contains(&UndoRecord::WallpaperSet {
            previous: "C:\\old.jpg".into()
        }));
        assert_eq!(
            f.native.calls.lock().unwrap().clone(),
            vec![format!("set_wallpaper {}", dest.display())]
        );
    }

    #[test]
    fn rename_validation() {
        assert!(valid_pc_name("PC-1"));
        assert!(valid_pc_name("Office"));
        for bad in ["", "1234", "-a", "a-", "abcdefghijklmnop", "a b", "حاسوب"] {
            assert!(!valid_pc_name(bad), "{bad}");
        }
    }

    #[test]
    fn rename_same_name_skipped_and_invalid_fails() {
        let (ctx, f) = fake();
        let mut a = Applied::default();
        let p: Params = [("name".to_string(), "testpc".to_string())].into();
        Rename.apply(&ctx, &p, &mut a).unwrap();
        assert!(a.skipped.is_some());
        let mut a = Applied::default();
        Rename.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
        let p: Params = [("name".to_string(), "a b".to_string())].into();
        assert!(Rename.apply(&ctx, &p, &mut Applied::default()).is_err());
        assert!(f.run.lines().is_empty());
    }

    #[test]
    fn rename_records_old_name() {
        let (ctx, f) = fake();
        let p: Params = [("name".to_string(), "Office-PC".to_string())].into();
        let mut a = Applied::default();
        Rename.apply(&ctx, &p, &mut a).unwrap();
        assert!(f.run.lines()[0].contains("Rename-Computer -NewName 'Office-PC' -Force"));
        match &a.undo[0] {
            UndoRecord::Command { args, .. } => assert!(args.last().unwrap().contains("-NewName 'TESTPC'")),
            r => panic!("{r:?}"),
        }
    }
}
