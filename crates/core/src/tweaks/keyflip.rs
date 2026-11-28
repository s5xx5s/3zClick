use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::tweak::{param, Applied, Needs, ParamSpec, Params, Section, Tweak, TweakInfo};
use crate::undo::{set_value, UndoRecord};
use zclick_i18n::Lang;
use zclick_keyflip::HotkeyError;

pub const RUN_KEY: &str = "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Run";
pub const RUN_VALUE: &str = "3zClickKeyFlip";

pub struct KeyFlipInstall;

/// The machine config `zclick_keyflip::Config` reads. The shortcut is checked with KeyFlip's own
/// rules, so both programs accept the same shortcuts. `lang` is written only when the user chose
/// one in 3zClick; otherwise KeyFlip follows each account's Windows language.
pub fn config_json(hotkey: &str, lang: Option<Lang>) -> Result<String, HotkeyError> {
    let hotkey = match hotkey.trim() {
        "" => zclick_keyflip::DEFAULT_HOTKEY,
        other => other,
    };
    let hotkey = zclick_keyflip::Hotkey::parse(hotkey)?.to_string();
    let mut cfg = serde_json::json!({ "hotkey": hotkey, "paused": false });
    if let Some(lang) = lang {
        cfg["language"] = serde_json::to_value(lang).unwrap();
    }
    Ok(cfg.to_string())
}

fn installed_exe(ctx: &Ctx) -> std::path::PathBuf {
    ctx.paths
        .program_files
        .join("3zClick")
        .join("KeyFlip")
        .join("3zClick-KeyFlip.exe")
}

/// Copied to Program Files and started with Windows.
fn installed(ctx: &Ctx) -> anyhow::Result<bool> {
    let exe = installed_exe(ctx);
    let run = ctx.reg.get(&ctx.key(&RegLoc::machine(RUN_KEY))?, RUN_VALUE)?;
    Ok(exe.is_file() && run == Some(RegData::Sz(format!("\"{}\"", exe.display()))))
}

impl Tweak for KeyFlipInstall {
    fn info(&self) -> TweakInfo {
        TweakInfo::new("lang.keyflip", Section::Language, Needs::None)
            .param(ParamSpec::hotkey("hotkey", zclick_keyflip::DEFAULT_HOTKEY))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let src = ctx.base_dir.join("3zClick-KeyFlip.exe");
        if !src.is_file() {
            anyhow::bail!(ctx.t("err.keyflip_missing"));
        }
        let chosen = crate::settings::load_settings(&ctx.base_dir).language;
        let json = config_json(param(&info, p, "hotkey"), chosen)
            .map_err(|e| anyhow::anyhow!(ctx.tf("err.keyflip_hotkey", &[("error", &e.message(ctx.lang))])))?;
        if let Some(w) = zclick_keyflip::Hotkey::parse(param(&info, p, "hotkey"))
            .ok()
            .and_then(|h| h.warning())
        {
            out.notes.push(ctx.t(w));
        }
        let _ = ctx
            .run
            .run("taskkill", &["/IM".into(), "3zClick-KeyFlip.exe".into(), "/F".into()]);
        let dest = installed_exe(ctx);
        let dir = dest.parent().unwrap().to_path_buf();
        let cfg = ctx.data_dir.join("keyflip.json");
        if ctx.dry_run {
            ctx.log(&format!(
                "DRY: copy {} -> {}; write {}",
                src.display(),
                dest.display(),
                cfg.display()
            ));
        } else {
            if !dest.exists() {
                out.undo.push(UndoRecord::FileCreated { path: dest.clone() });
            }
            std::fs::create_dir_all(&dir)?;
            std::fs::copy(&src, &dest)?;
            out.undo.push(UndoRecord::FileWritten {
                path: cfg.clone(),
                previous: std::fs::read_to_string(&cfg).ok(),
            });
            std::fs::create_dir_all(&ctx.data_dir)?;
            std::fs::write(&cfg, json)?;
        }
        set_value(
            ctx,
            &RegLoc::machine(RUN_KEY),
            RUN_VALUE,
            RegData::Sz(format!("\"{}\"", dest.display())),
            &mut out.undo,
        )?;
        // Last record = first undo step: stop the process before its files are removed.
        out.undo
            .push(UndoRecord::cmd_lenient("taskkill", &["/IM", "3zClick-KeyFlip.exe", "/F"]));
        // explorer.exe launches it un-elevated in the signed-in user's session.
        let _ = ctx.run.run("explorer.exe", &[dest.display().to_string()]);
        Ok(())
    }

    fn is_applied(&self, ctx: &Ctx) -> anyhow::Result<Option<bool>> {
        Ok(Some(installed(ctx)?))
    }

    /// Installed from this same program file, with the same shortcut and language.
    fn is_applied_with(&self, ctx: &Ctx, p: &Params) -> anyhow::Result<Option<bool>> {
        if !installed(ctx)? {
            return Ok(Some(false));
        }
        let same_exe = match (
            std::fs::read(ctx.base_dir.join("3zClick-KeyFlip.exe")),
            std::fs::read(installed_exe(ctx)),
        ) {
            (Ok(a), Ok(b)) => a == b,
            _ => false,
        };
        let chosen = crate::settings::load_settings(&ctx.base_dir).language;
        let wanted = config_json(param(&self.info(), p, "hotkey"), chosen)
            .ok()
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok());
        let current = std::fs::read_to_string(ctx.data_dir.join("keyflip.json"))
            .ok()
            .and_then(|j| serde_json::from_str::<serde_json::Value>(&j).ok());
        Ok(Some(same_exe && wanted.is_some() && wanted == current))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::undo::replay;

    fn with_exe(ctx: &Ctx) {
        std::fs::write(ctx.base_dir.join("3zClick-KeyFlip.exe"), "exe").unwrap();
    }

    #[test]
    fn keyflip_missing_exe_fails() {
        let (ctx, _f) = fake();
        let e = KeyFlipInstall
            .apply(&ctx, &Params::new(), &mut Applied::default())
            .unwrap_err();
        assert_eq!(e.to_string(), ctx.t("err.keyflip_missing"));
    }

    #[test]
    fn keyflip_install_records_kill_last() {
        let (ctx, f) = fake();
        with_exe(&ctx);
        let mut a = Applied::default();
        KeyFlipInstall.apply(&ctx, &Params::new(), &mut a).unwrap();
        let dest = ctx
            .paths
            .program_files
            .join("3zClick")
            .join("KeyFlip")
            .join("3zClick-KeyFlip.exe");
        assert!(dest.exists());
        assert_eq!(a.undo.first(), Some(&UndoRecord::FileCreated { path: dest.clone() }));
        assert_eq!(
            a.undo.last(),
            Some(&UndoRecord::cmd_lenient("taskkill", &["/IM", "3zClick-KeyFlip.exe", "/F"]))
        );
        let run = f.reg.get(&KeyPath::hklm(RUN_KEY), RUN_VALUE).unwrap();
        assert_eq!(run, Some(RegData::Sz(format!("\"{}\"", dest.display()))));
        let lines = f.run.lines();
        assert_eq!(lines[0], "taskkill /IM 3zClick-KeyFlip.exe /F");
        assert_eq!(lines.last().unwrap(), &format!("explorer.exe {}", dest.display()));
        f.run.calls.lock().unwrap().clear();
        assert!(replay(&ctx, &a.undo).is_empty());
        assert_eq!(f.run.lines()[0], "taskkill /IM 3zClick-KeyFlip.exe /F");
        assert!(!dest.exists());
        assert!(!ctx.data_dir.join("keyflip.json").exists());
        assert_eq!(f.reg.get(&KeyPath::hklm(RUN_KEY), RUN_VALUE).unwrap(), None);
    }

    #[test]
    fn keyflip_knows_it_is_installed_and_with_which_shortcut() {
        let (ctx, _f) = fake();
        with_exe(&ctx);
        assert_eq!(KeyFlipInstall.is_applied(&ctx).unwrap(), Some(false));
        KeyFlipInstall.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        assert_eq!(KeyFlipInstall.is_applied(&ctx).unwrap(), Some(true));
        assert_eq!(KeyFlipInstall.is_applied_with(&ctx, &Params::new()).unwrap(), Some(true));
        let other: Params = [("hotkey".to_string(), "Ctrl+Alt+K".to_string())].into();
        assert_eq!(KeyFlipInstall.is_applied_with(&ctx, &other).unwrap(), Some(false));
        // a newer program file next to 3zClick means it should be installed again
        std::fs::write(ctx.base_dir.join("3zClick-KeyFlip.exe"), "newer exe").unwrap();
        assert_eq!(KeyFlipInstall.is_applied_with(&ctx, &Params::new()).unwrap(), Some(false));
    }

    #[test]
    fn keyflip_writes_any_valid_hotkey() {
        let (ctx, _f) = fake();
        with_exe(&ctx);
        let p: Params = [("hotkey".to_string(), "alt + win + k".to_string())].into();
        KeyFlipInstall.apply(&ctx, &p, &mut Applied::default()).unwrap();
        let v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(ctx.data_dir.join("keyflip.json")).unwrap()).unwrap();
        assert_eq!(v["hotkey"], "Alt+Win+K");
        assert_eq!(v["paused"], false);
        // and the KeyFlip side reads it back
        let cfg: zclick_keyflip::Config = serde_json::from_value(v).unwrap();
        assert_eq!(cfg.hotkey().to_string(), "Alt+Win+K");
    }

    #[test]
    fn function_key_hotkey_is_applied_with_a_note() {
        let (ctx, _f) = fake();
        with_exe(&ctx);
        let p: Params = [("hotkey".to_string(), "Ctrl+F1".to_string())].into();
        let mut a = Applied::default();
        KeyFlipInstall.apply(&ctx, &p, &mut a).unwrap();
        assert!(a.notes.iter().any(|n| n.contains("F1 إلى F12")));
    }

    #[test]
    fn keyflip_rejects_unsafe_hotkey_before_changing_anything() {
        let (ctx, f) = fake();
        with_exe(&ctx);
        let p: Params = [("hotkey".to_string(), "A".to_string())].into();
        let e = KeyFlipInstall.apply(&ctx, &p, &mut Applied::default()).unwrap_err();
        assert!(e.to_string().contains("الكتابة"));
        assert!(f.run.lines().is_empty());
        assert!(!ctx.data_dir.join("keyflip.json").exists());
    }

    #[test]
    fn config_json_defaults() {
        let v: serde_json::Value = serde_json::from_str(&config_json("", Some(Lang::En)).unwrap()).unwrap();
        assert_eq!(v["hotkey"], "Ctrl+Shift+Space");
        assert_eq!(v["language"], "en");
        let v: serde_json::Value = serde_json::from_str(&config_json("", None).unwrap()).unwrap();
        assert!(v.get("language").is_none(), "no choice: each account follows Windows");
    }

    #[test]
    fn hotkey_param_is_free_form() {
        let info = KeyFlipInstall.info();
        assert!(matches!(&info.params[0].kind, crate::tweak::ParamKind::Hotkey { default } if default == "Ctrl+Shift+Space"));
    }
}
