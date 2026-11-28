use crate::ctx::{Ctx, RegLoc, UserKind};
use crate::registry::RegData;
use crate::runner::{ps_ok, run_ok};
use crate::tweak::{param, Applied, Needs, ParamSpec, Params, Section, Tweak, TweakInfo};
use crate::undo::{set_if_diff, UndoRecord};

pub const INTL: &str = "Control Panel\\International";

/// `(id, display)` pairs from `tzutil /l`.
pub fn parse_tzutil_list(out: &str) -> Vec<(String, String)> {
    let text = out.replace("\r\n", "\n");
    text.split("\n\n")
        .filter_map(|block| {
            let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
            let display = lines.next()?;
            let id = lines.next()?;
            Some((id.to_string(), display.to_string()))
        })
        .collect()
}

/// All time zones plus the current one.
pub fn list_timezones(ctx: &Ctx) -> anyhow::Result<(Vec<(String, String)>, String)> {
    let list = run_ok(ctx, "tzutil", &["/l"])?;
    let cur = run_ok(ctx, "tzutil", &["/g"])?;
    Ok((parse_tzutil_list(&list.stdout), cur.stdout.trim().to_string()))
}

pub struct RegionFormat;

impl Tweak for RegionFormat {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "region.format",
            Section::Region,
            "صيغة المنطقة: العربية (السعودية)",
            "يغيّر صيغة التاريخ والأرقام والعملة وأول يوم في الأسبوع. لغة عرض ويندوز لا تتغير.",
            Needs::Logoff,
        )
        .param(ParamSpec::choice(
            "calendar",
            "التقويم",
            &[("hijri", "هجري أم القرى"), ("gregorian", "ميلادي")],
            "hijri",
        ))
        .param(ParamSpec::choice(
            "digits",
            "الأرقام",
            &[("latin", "123"), ("native", "١٢٣")],
            "latin",
        ))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let cal = if param(&info, p, "calendar") == "gregorian" {
            "1"
        } else {
            "23"
        };
        let digits = if param(&info, p, "digits") == "native" { "2" } else { "1" };
        let cur = ctx.current_user().ok_or_else(|| anyhow::anyhow!("الحساب الحالي غير متاح"))?;
        let loc = RegLoc::user(cur.user_ref.clone(), INTL);
        let key = ctx.key(&loc)?;

        // Snapshot the current user's raw values first: Set-Culture rewrites many of them.
        let snap = ctx.reg.values(&key)?;
        for (n, d) in &snap {
            out.undo.push(UndoRecord::RegValue {
                loc: loc.clone(),
                name: n.clone(),
                previous: Some(d.clone()),
            });
        }
        let known = |names: &[(String, RegData)], n: &str| names.iter().any(|(x, _)| x.eq_ignore_ascii_case(n));

        ps_ok(ctx, "Set-Culture ar-SA")?;
        let after = ctx.reg.values(&key)?;
        for (n, _) in &after {
            if !known(&snap, n) {
                out.undo.push(UndoRecord::RegValue {
                    loc: loc.clone(),
                    name: n.clone(),
                    previous: None,
                });
            }
        }
        for (n, v) in [("iCalendarType", cal), ("NumShape", digits)] {
            if !known(&snap, n) && !known(&after, n) {
                out.undo.push(UndoRecord::RegValue {
                    loc: loc.clone(),
                    name: n.into(),
                    previous: None,
                });
            }
            ctx.reg.set(&key, n, &RegData::Sz(v.into()))?;
        }

        let fin = ctx.reg.values(&key)?;
        for u in ctx.users_of(&[UserKind::Other, UserKind::Default, UserKind::WelcomeScreen]) {
            let l = RegLoc::user(u.user_ref.clone(), INTL);
            for (n, d) in &fin {
                set_if_diff(ctx, &l, n, d.clone(), &mut out.undo)?;
            }
        }
        Ok(())
    }
}

pub struct TimeZone;

impl Tweak for TimeZone {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "region.timezone",
            Section::Region,
            "المنطقة الزمنية",
            "يضبط المنطقة الزمنية للجهاز.",
            Needs::None,
        )
        .param(ParamSpec::choice("tz", "المنطقة الزمنية", &[], ""))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let want = param(&info, p, "tz").trim().to_string();
        let cur = run_ok(ctx, "tzutil", &["/g"])?.stdout.trim().to_string();
        if want.is_empty() || want.eq_ignore_ascii_case(&cur) {
            out.skipped = Some("مطبّق مسبقاً".into());
            return Ok(());
        }
        out.undo.push(UndoRecord::cmd("tzutil", &["/s", &cur]));
        run_ok(ctx, "tzutil", &["/s", &want])?;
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

    const TZL: &str = "(UTC-12:00) International Date Line West\r\nDateline Standard Time\r\n\r\n(UTC+03:00) Kuwait, Riyadh\r\nArab Standard Time\r\n\r\n(UTC) Coordinated Universal Time\r\nUTC\r\n";

    #[test]
    fn parse_tzutil_list_pairs() {
        let v = parse_tzutil_list(TZL);
        assert_eq!(v.len(), 3);
        assert_eq!(
            v[1],
            ("Arab Standard Time".to_string(), "(UTC+03:00) Kuwait, Riyadh".to_string())
        );
    }

    fn seed_cur(f: &crate::ctx::testutil::Fakes) {
        let k = KeyPath::hku(CUR, INTL);
        f.reg.set(&k, "LocaleName", &RegData::Sz("en-US".into())).unwrap();
        f.reg.set(&k, "iCalendarType", &RegData::Sz("1".into())).unwrap();
        f.reg.set(&k, "NumShape", &RegData::Sz("1".into())).unwrap();
    }

    /// Fake Set-Culture: rewrite LocaleName and add a new value, as Windows would.
    struct SetCultureReg(std::sync::Arc<crate::registry::FakeRegistry>);
    impl crate::runner::Runner for SetCultureReg {
        fn run(&self, _p: &str, args: &[String]) -> anyhow::Result<Output> {
            if args.last().is_some_and(|s| s.contains("Set-Culture ar-SA")) {
                let k = KeyPath::hku(CUR, INTL);
                self.0.set(&k, "LocaleName", &RegData::Sz("ar-SA".into())).unwrap();
                self.0.set(&k, "sNativeDigits", &RegData::Sz("٠١٢٣٤٥٦٧٨٩".into())).unwrap();
            }
            Ok(Output::default())
        }
    }

    #[test]
    fn region_hijri_latin_writes_23_and_1() {
        let (mut ctx, f) = fake();
        seed_cur(&f);
        ctx.run = std::sync::Arc::new(SetCultureReg(f.reg.clone()));
        RegionFormat.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        let k = KeyPath::hku(CUR, INTL);
        assert_eq!(f.reg.get(&k, "iCalendarType").unwrap(), Some(RegData::Sz("23".into())));
        assert_eq!(f.reg.get(&k, "NumShape").unwrap(), Some(RegData::Sz("1".into())));
        assert_eq!(f.reg.get(&k, "LocaleName").unwrap(), Some(RegData::Sz("ar-SA".into())));
    }

    #[test]
    fn region_native_gregorian() {
        let (mut ctx, f) = fake();
        seed_cur(&f);
        ctx.run = std::sync::Arc::new(SetCultureReg(f.reg.clone()));
        let p: Params = [
            ("calendar".to_string(), "gregorian".to_string()),
            ("digits".to_string(), "native".to_string()),
        ]
        .into();
        RegionFormat.apply(&ctx, &p, &mut Applied::default()).unwrap();
        let k = KeyPath::hku(CUR, INTL);
        assert_eq!(f.reg.get(&k, "iCalendarType").unwrap(), Some(RegData::Sz("1".into())));
        assert_eq!(f.reg.get(&k, "NumShape").unwrap(), Some(RegData::Sz("2".into())));
    }

    #[test]
    fn region_copies_to_others_and_welcome_screen() {
        let (mut ctx, f) = fake();
        seed_cur(&f);
        ctx.run = std::sync::Arc::new(SetCultureReg(f.reg.clone()));
        RegionFormat.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap();
        for hive in [format!("3zClick_{OTHER}"), "3zClick_Default".into(), ".DEFAULT".into()] {
            let k = KeyPath::hku(hive, INTL);
            assert_eq!(f.reg.get(&k, "LocaleName").unwrap(), Some(RegData::Sz("ar-SA".into())));
            assert_eq!(f.reg.get(&k, "iCalendarType").unwrap(), Some(RegData::Sz("23".into())));
        }
    }

    #[test]
    fn region_undo_restores_snapshot() {
        let (mut ctx, f) = fake();
        seed_cur(&f);
        ctx.run = std::sync::Arc::new(SetCultureReg(f.reg.clone()));
        let before = f.reg.snapshot();
        let mut a = Applied::default();
        RegionFormat.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(replay(&ctx, &a.undo).is_empty());
        assert_eq!(f.reg.snapshot(), before);
    }

    #[test]
    fn timezone_same_is_skipped() {
        let (ctx, f) = fake();
        f.run.on("tzutil /g", Output::ok("Arab Standard Time\r\n"));
        let p: Params = [("tz".to_string(), "Arab Standard Time".to_string())].into();
        let mut a = Applied::default();
        TimeZone.apply(&ctx, &p, &mut a).unwrap();
        assert_eq!(a.skipped.as_deref(), Some("مطبّق مسبقاً"));
        let mut a = Applied::default();
        TimeZone.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
    }

    #[test]
    fn timezone_change_records_previous() {
        let (ctx, f) = fake();
        f.run.on("tzutil /g", Output::ok("UTC"));
        let p: Params = [("tz".to_string(), "Arab Standard Time".to_string())].into();
        let mut a = Applied::default();
        TimeZone.apply(&ctx, &p, &mut a).unwrap();
        assert_eq!(a.undo, vec![UndoRecord::cmd("tzutil", &["/s", "UTC"])]);
        assert!(f.run.lines().contains(&"tzutil /s Arab Standard Time".to_string()));
    }
}
