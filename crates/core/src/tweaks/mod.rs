use crate::tweak::Tweak;
use std::path::Path;
use zclick_i18n::Lang;

pub mod appearance;
pub mod apps;
pub mod carry;
pub mod fixes;
pub mod keyflip;
pub mod language;
pub mod performance;
pub mod privacy;
pub mod region;
pub mod rightalt;
pub mod typing;
pub mod updates;

pub const ADV: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced";

/// Every tweak in UI section order, plus warnings in `lang` (such as a broken apps.json).
pub fn all(base_dir: &Path, lang: Lang) -> (Vec<Box<dyn Tweak>>, Vec<String>) {
    let (apps, apps_warning) = apps::app_tweaks(base_dir, lang);
    let mut v: Vec<Box<dyn Tweak>> = vec![
        Box::new(language::AddArabic),
        Box::new(language::SwitchHotkey),
        Box::new(rightalt::RightAltFix),
        Box::new(keyflip::KeyFlipInstall),
    ];
    v.extend(appearance::tweaks());
    v.extend(apps);
    v.push(Box::new(privacy::Bloat));
    v.push(Box::new(privacy::Telemetry));
    v.extend(privacy::reg_tweaks());
    v.push(Box::new(privacy::TempClean));
    v.push(Box::new(performance::PowerPlan));
    v.push(Box::new(performance::HibernateOff));
    v.push(Box::new(performance::Dns));
    v.extend(typing::tweaks());
    v.push(Box::new(region::RegionFormat));
    v.push(Box::new(region::TimeZone));
    v.extend(region::reg_tweaks());
    v.push(Box::new(carry::WifiImport));
    v.push(Box::new(carry::Fonts));
    v.push(Box::new(carry::Wallpaper));
    v.push(Box::new(carry::Rename));
    v.extend(updates::tweaks());
    (v, apps_warning.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::{fake, CUR};
    use crate::registry::{KeyPath, RegData, Registry};
    use crate::tweak::{target_locs, Applied, Params, Target};
    use crate::undo::replay;

    const REG_IDS: &[&str] = &[
        "look.dark",
        "look.extensions",
        "look.hidden",
        "look.classic_menu",
        "look.taskbar_left",
        "look.hide_widgets",
        "look.hide_taskview",
        "look.hide_search",
        "look.explorer_thispc",
        "look.desktop_thispc",
        "privacy.ads",
        "privacy.bing",
        "privacy.copilot",
        "type.clipboard",
        "type.sticky",
        "type.mouse_accel",
        "region.seconds",
        "upd.no_auto_reboot",
        "upd.defer_feature",
        "upd.fast_startup_off",
    ];

    #[test]
    fn registry_tweaks_exist() {
        let d = tempfile::tempdir().unwrap();
        let (all, _) = all(d.path(), Lang::Ar);
        for id in REG_IDS {
            let t = all
                .iter()
                .find(|t| t.info().id == *id)
                .unwrap_or_else(|| panic!("missing {id}"));
            assert!(t.reg_values().is_some_and(|v| !v.is_empty()), "{id} has no values");
        }
    }

    #[test]
    fn every_tweak_has_title_and_desc_in_both_languages() {
        use crate::tweak::ParamKind;
        use zclick_i18n::lookup;
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let (all, warnings) = all(&base, Lang::Ar);
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut missing = vec![];
        for lang in Lang::ALL {
            let mut need = |key: String| {
                if lookup(lang, &key).is_none() {
                    missing.push(format!("{}:{key}", lang.code()));
                }
            };
            for t in &all {
                let info = t.info();
                need(info.title.key.clone());
                need(info.desc.key.clone());
                for p in &info.params {
                    need(format!("param.{}.{}", info.id, p.key));
                    if let ParamKind::Choice { options, .. } = &p.kind {
                        for o in options {
                            need(format!("opt.{}.{}.{o}", info.id, p.key));
                        }
                    }
                }
            }
            for f in fixes::all_fixes() {
                need(format!("{}.title", f.id));
                need(format!("{}.desc", f.id));
            }
        }
        assert!(missing.is_empty(), "missing keys: {missing:?}");
    }

    #[test]
    fn registry_tweaks_apply_and_undo_cleanly() {
        let d = tempfile::tempdir().unwrap();
        let (all, _) = all(d.path(), Lang::Ar);
        for t in all.iter().filter(|t| t.reg_values().is_some()) {
            let (ctx, f) = fake();
            // realistic seed: Explorer key exists with a non-default value for the current user
            f.reg.set(&KeyPath::hku(CUR, ADV), "HideFileExt", &RegData::Dword(1)).unwrap();
            f.reg.create_key(&KeyPath::hklm("SOFTWARE\\Policies\\Microsoft\\Windows"));
            let seed = f.reg.snapshot();
            let mut a = Applied::default();
            t.apply(&ctx, &Params::new(), &mut a).unwrap();
            for v in t.reg_values().unwrap() {
                let locs = target_locs(&ctx, v.target, v.path);
                assert_eq!(locs.len(), if v.target == Target::Machine { 1 } else { 3 });
                for loc in locs {
                    assert_eq!(
                        f.reg.get(&ctx.key(&loc).unwrap(), v.name).unwrap(),
                        Some(v.data.clone()),
                        "{}",
                        t.info().id
                    );
                }
            }
            assert_eq!(t.is_applied(&ctx).unwrap(), Some(true), "{}", t.info().id);
            assert!(replay(&ctx, &a.undo).is_empty());
            assert_eq!(f.reg.snapshot(), seed, "{} did not undo cleanly", t.info().id);
        }
    }

    #[test]
    fn classic_menu_undo_removes_clsid_key() {
        let d = tempfile::tempdir().unwrap();
        let (all, _) = all(d.path(), Lang::Ar);
        let t = all.iter().find(|t| t.info().id == "look.classic_menu").unwrap();
        let (ctx, f) = fake();
        f.reg.create_key(&KeyPath::hku(CUR, "Software\\Classes\\CLSID"));
        let k = KeyPath::hku(CUR, "Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}");
        let mut a = Applied::default();
        t.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(f.reg.key_exists(&k).unwrap());
        assert_eq!(
            f.reg
                .get(&KeyPath::hku(CUR, format!("{}\\InprocServer32", k.path)), "")
                .unwrap(),
            Some(RegData::Sz(String::new()))
        );
        replay(&ctx, &a.undo);
        assert!(!f.reg.key_exists(&k).unwrap());
        assert!(f.reg.key_exists(&KeyPath::hku(CUR, "Software\\Classes\\CLSID")).unwrap());
    }
}
