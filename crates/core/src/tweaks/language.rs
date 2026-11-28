use crate::ctx::{Ctx, RegLoc, UserKind};
use crate::registry::RegData;
use crate::runner::ps_ok;
use crate::tweak::{param, Applied, Needs, ParamSpec, Params, Section, Tweak, TweakInfo, ALL_USERS_AND_WELCOME};
use crate::undo::{set_if_diff, set_value, UndoRecord};
use serde::Deserialize;

pub const ARABIC_TIP: &str = "0401:00000401";
pub const ARABIC_KLID: &str = "00000401";
const UP: &str = "Control Panel\\International\\User Profile";
const PRELOAD: &str = "Keyboard Layout\\Preload";
const TOGGLE: &str = "Keyboard Layout\\Toggle";

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct LangEntry {
    #[serde(rename = "LanguageTag")]
    pub tag: String,
    #[serde(rename = "Tips", default)]
    pub tips: String,
}

/// `ForEach-Object { $_ }` unrolls the list (the cmdlet emits it as one object), and `-InputObject @()`
/// keeps a JSON array even for a single language.
pub const READ_LIST: &str = "ConvertTo-Json -Compress -InputObject @(Get-WinUserLanguageList | ForEach-Object { $_ } | \
    Select-Object LanguageTag, @{n='Tips';e={$_.InputMethodTips -join ','}})";

pub fn parse_lang_list(json: &str) -> anyhow::Result<Vec<LangEntry>> {
    let v: serde_json::Value = serde_json::from_str(json.trim())?;
    Ok(match v {
        serde_json::Value::Array(_) => serde_json::from_value(v)?,
        _ => vec![serde_json::from_value(v)?],
    })
}

/// PowerShell that rebuilds exactly this language list.
pub fn restore_script(list: &[LangEntry]) -> String {
    let q = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let mut s = String::from("$items = @(); ");
    for e in list {
        let mut parts = vec![q(&e.tag)];
        parts.extend(e.tips.split(',').map(str::trim).filter(|t| !t.is_empty()).map(q));
        s.push_str(&format!("$items += ,@({}); ", parts.join(",")));
    }
    s.push_str(
        "$l = New-WinUserLanguageList 'en-US'; $l.Clear(); \
         foreach ($e in $items) { $x = New-Object Microsoft.InternationalSettings.Commands.WinUserLanguage $e[0]; \
         if ($e.Count -gt 1) { $x.InputMethodTips.Clear(); foreach ($k in $e[1..($e.Count-1)]) { $x.InputMethodTips.Add($k) } }; \
         $l.Add($x) }; Set-WinUserLanguageList $l -Force",
    );
    s
}

const ADD_ARABIC: &str = "$l = Get-WinUserLanguageList; $a = $l | Where-Object LanguageTag -eq 'ar-SA'; \
    if (-not $a) { $l.Add('ar-SA'); $a = $l | Where-Object LanguageTag -eq 'ar-SA' }; \
    if ($a.InputMethodTips -notcontains '0401:00000401') { $a.InputMethodTips.Add('0401:00000401') }; \
    Set-WinUserLanguageList $l -Force";

fn klid(tip: &str) -> Option<String> {
    tip.split(':')
        .nth(1)
        .map(|s| s.trim().to_uppercase())
        .filter(|s| s.len() == 8)
}

pub struct AddArabic;

impl Tweak for AddArabic {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "lang.arabic",
            Section::Language,
            "إضافة لوحة المفاتيح العربية",
            "يضيف لوحة المفاتيح العربية (101) بجانب الإنجليزية، دون تغيير لغة عرض ويندوز.",
            Needs::Logoff,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let list = parse_lang_list(&ps_ok(ctx, READ_LIST)?)?;
        let has_arabic = list
            .iter()
            .any(|e| e.tag.eq_ignore_ascii_case("ar-SA") && e.tips.to_uppercase().contains(ARABIC_TIP));
        let mut new_list = list.clone();
        if !has_arabic {
            out.undo.push(UndoRecord::Command {
                program: "powershell.exe".into(),
                args: crate::runner::ps_args(&restore_script(&list)),
                ignore_failure: false,
            });
            ps_ok(ctx, ADD_ARABIC)?;
            match new_list.iter_mut().find(|e| e.tag.eq_ignore_ascii_case("ar-SA")) {
                Some(e) => e.tips = format!("{},{ARABIC_TIP}", e.tips),
                None => new_list.push(LangEntry {
                    tag: "ar-SA".into(),
                    tips: ARABIC_TIP.into(),
                }),
            }
        }

        for u in ctx.users_of(&[UserKind::Other, UserKind::Default, UserKind::WelcomeScreen]) {
            let up = RegLoc::user(u.user_ref.clone(), UP);
            match ctx.reg.get(&ctx.key(&up)?, "Languages")? {
                Some(RegData::MultiSz(mut tags)) => {
                    if !tags.iter().any(|t| t.eq_ignore_ascii_case("ar-SA")) {
                        tags.push("ar-SA".into());
                        set_value(ctx, &up, "Languages", RegData::MultiSz(tags), &mut out.undo)?;
                    }
                }
                _ => {
                    let tags = new_list.iter().map(|e| e.tag.clone()).collect();
                    set_value(ctx, &up, "Languages", RegData::MultiSz(tags), &mut out.undo)?;
                    for e in &new_list {
                        for tip in e.tips.split(',').map(str::trim).filter(|t| !t.is_empty()) {
                            set_if_diff(
                                ctx,
                                &up.with_path(format!("{UP}\\{}", e.tag)),
                                tip,
                                RegData::Dword(1),
                                &mut out.undo,
                            )?;
                        }
                    }
                }
            }
            set_if_diff(
                ctx,
                &up.with_path(format!("{UP}\\ar-SA")),
                ARABIC_TIP,
                RegData::Dword(1),
                &mut out.undo,
            )?;

            let pre = up.with_path(PRELOAD);
            let values = ctx.reg.values(&ctx.key(&pre)?)?;
            if values
                .iter()
                .any(|(_, d)| matches!(d, RegData::Sz(s) if s.eq_ignore_ascii_case(ARABIC_KLID)))
            {
                continue;
            }
            if values.is_empty() {
                let mut klids: Vec<String> = new_list
                    .iter()
                    .flat_map(|e| e.tips.split(',').filter_map(klid).collect::<Vec<_>>())
                    .collect();
                klids.dedup();
                if !klids.iter().any(|k| k == ARABIC_KLID) {
                    klids.push(ARABIC_KLID.into());
                }
                for (i, k) in klids.into_iter().enumerate() {
                    set_value(ctx, &pre, &(i + 1).to_string(), RegData::Sz(k), &mut out.undo)?;
                }
            } else {
                let next = values.iter().filter_map(|(n, _)| n.parse::<u32>().ok()).max().unwrap_or(0) + 1;
                set_value(ctx, &pre, &next.to_string(), RegData::Sz(ARABIC_KLID.into()), &mut out.undo)?;
            }
        }
        Ok(())
    }
}

pub struct SwitchHotkey;

impl Tweak for SwitchHotkey {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "lang.hotkey",
            Section::Language,
            "اختصار تغيير اللغة",
            "يضبط الاختصار الذي يغيّر لغة الكيبورد. لتعمل الجهة اليمنى أيضاً فعّل «إصلاح Alt+Shift من الجهة اليمنى».",
            Needs::Logoff,
        )
        .param(ParamSpec::choice(
            "combo",
            "الاختصار",
            &[("alt_shift", "Alt+Shift"), ("ctrl_shift", "Ctrl+Shift")],
            "alt_shift",
        ))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let v = if param(&info, p, "combo") == "ctrl_shift" { "2" } else { "1" };
        for u in ctx.users_of(ALL_USERS_AND_WELCOME) {
            let loc = RegLoc::user(u.user_ref.clone(), TOGGLE);
            set_value(ctx, &loc, "Hotkey", RegData::Sz(v.into()), &mut out.undo)?;
            set_value(ctx, &loc, "Language Hotkey", RegData::Sz(v.into()), &mut out.undo)?;
            set_value(ctx, &loc, "Layout Hotkey", RegData::Sz("3".into()), &mut out.undo)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::{fake, CUR, OTHER};
    use crate::registry::{KeyPath, Registry};
    use crate::runner::Output;

    const LIST: &str = r#"[{"LanguageTag":"en-US","Tips":"0409:00000409"}]"#;

    #[test]
    fn parses_single_and_array() {
        assert_eq!(
            parse_lang_list(r#"{"LanguageTag":"en-US","Tips":"0409:00000409"}"#)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            parse_lang_list(r#"[{"LanguageTag":"en-US","Tips":"a"},{"LanguageTag":"ar-SA","Tips":"b"}]"#)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn restore_script_rebuilds_list() {
        let s = restore_script(&[
            LangEntry {
                tag: "en-US".into(),
                tips: "0409:00000409".into(),
            },
            LangEntry {
                tag: "fr-FR".into(),
                tips: "040C:0000040C,040C:00000409".into(),
            },
        ]);
        assert!(s.contains("Set-WinUserLanguageList"));
        assert!(s.contains("'fr-FR'"));
        assert!(s.contains("'040C:00000409'"));
    }

    #[test]
    fn arabic_records_language_list_restore_command() {
        let (ctx, f) = fake();
        f.run.on("Get-WinUserLanguageList |", Output::ok(LIST));
        let mut a = Applied::default();
        AddArabic.apply(&ctx, &Params::new(), &mut a).unwrap();
        let first = match &a.undo[0] {
            UndoRecord::Command { program, args, .. } => format!("{program} {}", args.join(" ")),
            r => panic!("{r:?}"),
        };
        assert!(first.contains("Set-WinUserLanguageList") && first.contains("'en-US'"));
        assert!(f.run.lines().iter().any(|l| l.contains("$l.Add('ar-SA')")));
    }

    #[test]
    fn arabic_adds_preload_for_other_users_without_duplicates() {
        let (ctx, f) = fake();
        f.run.on("Get-WinUserLanguageList |", Output::ok(LIST));
        let other = KeyPath::hku(format!("3zClick_{OTHER}"), PRELOAD);
        f.reg.set(&other, "1", &RegData::Sz("00000409".into())).unwrap();
        AddArabic.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        assert_eq!(f.reg.get(&other, "2").unwrap(), Some(RegData::Sz(ARABIC_KLID.into())));
        AddArabic.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        assert_eq!(f.reg.get(&other, "3").unwrap(), None);
        // current user is handled by PowerShell, not the registry
        assert!(!f.reg.key_exists(&KeyPath::hku(CUR, PRELOAD)).unwrap());
        // languages list for a profile that had none is copied from the current user + ar-SA
        let up = KeyPath::hku("3zClick_Default", UP);
        assert_eq!(
            f.reg.get(&up, "Languages").unwrap(),
            Some(RegData::MultiSz(vec!["en-US".into(), "ar-SA".into()]))
        );
        assert_eq!(
            f.reg
                .get(&KeyPath::hku("3zClick_Default", format!("{UP}\\ar-SA")), ARABIC_TIP)
                .unwrap(),
            Some(RegData::Dword(1))
        );
        assert_eq!(
            f.reg.get(&KeyPath::hku(".DEFAULT", PRELOAD), "1").unwrap(),
            Some(RegData::Sz("00000409".into()))
        );
        assert_eq!(
            f.reg.get(&KeyPath::hku(".DEFAULT", PRELOAD), "2").unwrap(),
            Some(RegData::Sz(ARABIC_KLID.into()))
        );
    }

    #[test]
    fn hotkey_ctrl_shift_writes_2() {
        let (ctx, f) = fake();
        let p: Params = [("combo".to_string(), "ctrl_shift".to_string())].into();
        SwitchHotkey.apply(&ctx, &p, &mut Applied::default()).unwrap();
        for hive in [
            CUR.to_string(),
            format!("3zClick_{OTHER}"),
            "3zClick_Default".into(),
            ".DEFAULT".into(),
        ] {
            let k = KeyPath::hku(hive, TOGGLE);
            assert_eq!(f.reg.get(&k, "Hotkey").unwrap(), Some(RegData::Sz("2".into())));
            assert_eq!(f.reg.get(&k, "Language Hotkey").unwrap(), Some(RegData::Sz("2".into())));
            assert_eq!(f.reg.get(&k, "Layout Hotkey").unwrap(), Some(RegData::Sz("3".into())));
        }
    }

    /// Read-only: runs the real script on this machine. Get-WinUserLanguageList emits the whole
    /// list as one object, which once made every LanguageTag come back null.
    #[test]
    fn read_list_returns_each_language_on_real_windows() {
        let o = std::process::Command::new("powershell.exe")
            .args(crate::runner::ps_args(READ_LIST))
            .output()
            .unwrap();
        let list = parse_lang_list(&String::from_utf8_lossy(&o.stdout)).unwrap();
        assert!(!list.is_empty());
        assert!(list.iter().all(|e| e.tag.contains('-')), "{list:?}");
    }

    #[test]
    fn scripts_parse() {
        use crate::runner::ps_parse_errors;
        assert_eq!(ps_parse_errors(READ_LIST), 0);
        assert_eq!(ps_parse_errors(ADD_ARABIC), 0);
        let one = restore_script(&[LangEntry {
            tag: "en-US".into(),
            tips: "0409:00000409".into(),
        }]);
        assert_eq!(ps_parse_errors(&one), 0);
        let two = restore_script(&[
            LangEntry {
                tag: "en-US".into(),
                tips: "".into(),
            },
            LangEntry {
                tag: "x'y".into(),
                tips: "a,b".into(),
            },
        ]);
        assert_eq!(ps_parse_errors(&two), 0);
    }

    #[test]
    fn hotkey_default_is_alt_shift() {
        let (ctx, f) = fake();
        SwitchHotkey.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        assert_eq!(
            f.reg.get(&KeyPath::hku(CUR, TOGGLE), "Hotkey").unwrap(),
            Some(RegData::Sz("1".into()))
        );
    }
}
