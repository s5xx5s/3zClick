use crate::ctx::Ctx;
use crate::tweak::Needs;
use serde::Serialize;

/// One-shot repairs. They are not tweaks: nothing is recorded and they cannot be undone.
pub struct Fix {
    pub id: &'static str,
    pub title_ar: &'static str,
    pub desc_ar: &'static str,
    pub needs: Needs,
    pub run: fn(&Ctx) -> anyhow::Result<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct FixView {
    pub id: String,
    pub title_ar: String,
    pub desc_ar: String,
    pub needs: Needs,
}

impl Fix {
    pub fn view(&self) -> FixView {
        FixView {
            id: self.id.into(),
            title_ar: self.title_ar.into(),
            desc_ar: self.desc_ar.into(),
            needs: self.needs,
        }
    }
}

pub fn all_fixes() -> Vec<Fix> {
    vec![
        Fix {
            id: "fix.sfc_dism",
            title_ar: "فحص ملفات النظام وإصلاحها",
            desc_ar: "يشغّل DISM ثم SFC لإصلاح ملفات ويندوز التالفة. قد يستغرق ربع ساعة أو أكثر.",
            needs: Needs::Reboot,
            run: sfc_dism,
        },
        Fix {
            id: "fix.network",
            title_ar: "إعادة ضبط الشبكة",
            desc_ar: "يعيد ضبط إعدادات الشبكة (winsock وIP) ويمسح ذاكرة DNS. يحتاج إعادة تشغيل.",
            needs: Needs::Reboot,
            run: network,
        },
        Fix {
            id: "fix.windows_update",
            title_ar: "إصلاح Windows Update",
            desc_ar: "يوقف خدمات التحديث، ويعيد تسمية مجلدات التحديث العالقة، ثم يشغّل الخدمات من جديد.",
            needs: Needs::None,
            run: windows_update,
        },
    ]
}

fn tail(s: &str, n: usize) -> String {
    let lines: Vec<&str> = s.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].join("\n")
}

fn run_report(ctx: &Ctx, program: &str, args: &[&str], keep: usize) -> anyhow::Result<String> {
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let o = ctx.run.run(program, &a)?;
    Ok(format!(
        "{} ({})\n{}",
        crate::runner::joined(program, &a),
        o.code,
        tail(&format!("{}\n{}", o.stdout, o.stderr), keep)
    ))
}

/// DISM first: SFC repairs from the component store that DISM fixes.
fn sfc_dism(ctx: &Ctx) -> anyhow::Result<String> {
    let a = run_report(ctx, "DISM", &["/Online", "/Cleanup-Image", "/RestoreHealth"], 5)?;
    let b = run_report(ctx, "sfc", &["/scannow"], 5)?;
    Ok(format!("{a}\n\n{b}"))
}

fn network(ctx: &Ctx) -> anyhow::Result<String> {
    let mut out = vec![];
    for (p, args) in [
        ("netsh", &["winsock", "reset"][..]),
        ("netsh", &["int", "ip", "reset"]),
        ("ipconfig", &["/flushdns"]),
    ] {
        out.push(run_report(ctx, p, args, 2)?);
    }
    out.push("أعد تشغيل الجهاز لإكمال الإصلاح.".into());
    Ok(out.join("\n\n"))
}

fn windows_update(ctx: &Ctx) -> anyhow::Result<String> {
    const SERVICES: [&str; 3] = ["wuauserv", "bits", "cryptsvc"];
    let mut out = vec![];
    for s in SERVICES {
        let _ = ctx.run.run("net", &["stop".into(), s.into()]);
    }
    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S");
    for dir in [
        ctx.paths.windows.join("SoftwareDistribution"),
        ctx.paths.windows.join("System32").join("catroot2"),
    ] {
        if !dir.exists() {
            continue;
        }
        let name = dir.file_name().unwrap().to_string_lossy().to_string();
        let to = dir.with_file_name(format!("{name}.old-{stamp}"));
        if ctx.dry_run {
            ctx.log(&format!("DRY: rename {} -> {}", dir.display(), to.display()));
            continue;
        }
        match std::fs::rename(&dir, &to) {
            Ok(()) => out.push(format!("تمت إعادة تسمية {name}")),
            Err(e) => out.push(format!("تعذّرت إعادة تسمية {name}: {e}")),
        }
    }
    for s in SERVICES {
        let o = ctx.run.run("net", &["start".into(), s.into()])?;
        if o.code != 0 {
            out.push(format!("تعذّر تشغيل خدمة {s}"));
        }
    }
    out.push("انتهى. جرّب البحث عن التحديثات من جديد.".into());
    Ok(out.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::runner::Output;

    fn fix(id: &str) -> Fix {
        all_fixes().into_iter().find(|f| f.id == id).unwrap()
    }

    #[test]
    fn sfc_dism_runs_dism_first_and_reports_codes() {
        let (ctx, f) = fake();
        f.run.on(
            "sfc",
            Output {
                code: 1,
                stdout: "a\nb\nWindows Resource Protection found corrupt files".into(),
                stderr: String::new(),
            },
        );
        let out = (fix("fix.sfc_dism").run)(&ctx).unwrap();
        let lines = f.run.lines();
        assert!(lines[0].starts_with("DISM /Online /Cleanup-Image /RestoreHealth"));
        assert_eq!(lines[1], "sfc /scannow");
        assert!(out.contains("found corrupt files"));
        assert!(out.contains("(1)"));
    }

    #[test]
    fn network_fix_runs_three_commands() {
        let (ctx, f) = fake();
        (fix("fix.network").run)(&ctx).unwrap();
        assert_eq!(
            f.run.lines(),
            vec!["netsh winsock reset", "netsh int ip reset", "ipconfig /flushdns"]
        );
    }

    #[test]
    fn wu_fix_renames_folders() {
        let (ctx, f) = fake();
        let sd = ctx.paths.windows.join("SoftwareDistribution");
        let cr = ctx.paths.windows.join("System32").join("catroot2");
        std::fs::create_dir_all(&sd).unwrap();
        std::fs::create_dir_all(&cr).unwrap();
        (fix("fix.windows_update").run)(&ctx).unwrap();
        assert!(!sd.exists() && !cr.exists());
        let renamed: Vec<String> = std::fs::read_dir(&ctx.paths.windows)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.file_name().to_string_lossy().to_string())
            .filter(|n| n.starts_with("SoftwareDistribution.old-"))
            .collect();
        assert_eq!(renamed.len(), 1);
        let lines = f.run.lines();
        assert_eq!(lines[..3], ["net stop wuauserv", "net stop bits", "net stop cryptsvc"]);
        assert_eq!(lines[3..], ["net start wuauserv", "net start bits", "net start cryptsvc"]);
    }
}
