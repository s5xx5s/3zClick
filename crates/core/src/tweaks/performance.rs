use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::runner::{ps_args, ps_ok, run_ok};
use crate::tweak::{param, Applied, Needs, ParamSpec, Params, Section, Tweak, TweakInfo};
use crate::undo::UndoRecord;
use serde::Deserialize;

pub const HIGH_PERF: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";

/// First GUID (8-4-4-4-12 hex) in `s`, lowercase.
pub fn find_guid(s: &str) -> Option<String> {
    let b = s.as_bytes();
    (0..b.len().saturating_sub(35)).find_map(|i| {
        let w = &b[i..i + 36];
        let ok = w.iter().enumerate().all(|(j, c)| {
            if [8, 13, 18, 23].contains(&j) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        });
        ok.then(|| String::from_utf8_lossy(w).to_lowercase())
    })
}

pub struct PowerPlan;

impl Tweak for PowerPlan {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "perf.power",
            Section::Performance,
            "خطة طاقة أداء عالٍ",
            "يشغّل الجهاز بأعلى أداء بدل التوفير في الطاقة.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let cur = find_guid(&run_ok(ctx, "powercfg", &["/getactivescheme"])?.stdout)
            .ok_or_else(|| anyhow::anyhow!("تعذّر قراءة خطة الطاقة الحالية"))?;
        if cur == HIGH_PERF {
            out.skipped = Some("مطبّق مسبقاً".into());
            return Ok(());
        }
        let slot = out.undo.len();
        out.undo.push(UndoRecord::cmd("powercfg", &["/setactive", &cur]));
        let o = ctx.run.run("powercfg", &["/setactive".into(), HIGH_PERF.into()])?;
        if o.code != 0 {
            // Modern Standby laptops hide the plan; a copy of it can still be activated.
            let dup = run_ok(ctx, "powercfg", &["-duplicatescheme", HIGH_PERF])?;
            let new = find_guid(&dup.stdout).ok_or_else(|| anyhow::anyhow!("تعذّر إنشاء خطة الأداء العالي"))?;
            out.undo.insert(slot, UndoRecord::cmd_lenient("powercfg", &["/delete", &new]));
            run_ok(ctx, "powercfg", &["/setactive", &new])?;
        }
        Ok(())
    }
}

pub struct HibernateOff;

impl Tweak for HibernateOff {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "perf.hibernate_off",
            Section::Performance,
            "إيقاف وضع السبات",
            "يوقف السبات ويحذف ملفه الكبير من القرص C.",
            Needs::None,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let k = ctx.key(&RegLoc::machine("SYSTEM\\CurrentControlSet\\Control\\Power"))?;
        if ctx.reg.get(&k, "HibernateEnabled")? == Some(RegData::Dword(0)) {
            out.skipped = Some("السبات متوقف مسبقاً".into());
            return Ok(());
        }
        out.undo.push(UndoRecord::cmd("powercfg", &["/h", "on"]));
        run_ok(ctx, "powercfg", &["/h", "off"])?;
        Ok(())
    }
}

#[derive(Deserialize, Debug, Clone)]
struct Adapter {
    #[serde(rename = "ifIndex")]
    index: u32,
    #[serde(rename = "InterfaceGuid")]
    guid: String,
}

pub const ADAPTERS: &str =
    "Get-NetAdapter -Physical | Where-Object Status -eq 'Up' | Select-Object ifIndex, InterfaceGuid | ConvertTo-Json -Compress";
const TCPIP: &str = "SYSTEM\\CurrentControlSet\\Services\\Tcpip\\Parameters\\Interfaces";
const TCPIP6: &str = "SYSTEM\\CurrentControlSet\\Services\\Tcpip6\\Parameters\\Interfaces";

/// PowerShell that puts an adapter's DNS back to `servers` (empty = automatic/DHCP).
pub fn dns_script(index: u32, servers: &[String]) -> String {
    let reset = format!("Set-DnsClientServerAddress -InterfaceIndex {index} -ResetServerAddresses");
    if servers.is_empty() {
        return reset;
    }
    let list = servers
        .iter()
        .map(|s| format!("'{}'", s.replace('\'', "")))
        .collect::<Vec<_>>()
        .join(",");
    format!("{reset}; Set-DnsClientServerAddress -InterfaceIndex {index} -ServerAddresses ({list})")
}

fn split_servers(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .map(str::trim)
        .filter(|x| !x.is_empty())
        .map(String::from)
        .collect()
}

fn parse_adapters(json: &str) -> anyhow::Result<Vec<Adapter>> {
    let t = json.trim();
    if t.is_empty() {
        return Ok(vec![]);
    }
    let v: serde_json::Value = serde_json::from_str(t)?;
    Ok(match v {
        serde_json::Value::Array(_) => serde_json::from_value(v)?,
        _ => vec![serde_json::from_value(v)?],
    })
}

pub struct Dns;

impl Tweak for Dns {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "perf.dns",
            Section::Performance,
            "تغيير DNS",
            "يغيّر خادم DNS لكل اتصالات الشبكة النشطة.",
            Needs::None,
        )
        .param(ParamSpec::choice(
            "provider",
            "الخادم",
            &[
                ("cloudflare", "Cloudflare (1.1.1.1)"),
                ("google", "Google (8.8.8.8)"),
                ("auto", "تلقائي من الراوتر"),
            ],
            "cloudflare",
        ))
    }
    fn apply(&self, ctx: &Ctx, p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let info = self.info();
        let servers: Vec<String> = match param(&info, p, "provider") {
            "google" => vec!["8.8.8.8", "8.8.4.4", "2001:4860:4860::8888", "2001:4860:4860::8844"],
            "auto" => vec![],
            _ => vec!["1.1.1.1", "1.0.0.1", "2606:4700:4700::1111", "2606:4700:4700::1001"],
        }
        .into_iter()
        .map(String::from)
        .collect();
        let adapters = parse_adapters(&ps_ok(ctx, ADAPTERS)?)?;
        if adapters.is_empty() {
            anyhow::bail!("لا يوجد اتصال شبكة نشط");
        }
        for a in adapters {
            let guid = a.guid.to_lowercase();
            let mut prev = vec![];
            for base in [TCPIP, TCPIP6] {
                if let Some(RegData::Sz(s)) = ctx
                    .reg
                    .get(&ctx.key(&RegLoc::machine(format!("{base}\\{guid}")))?, "NameServer")?
                {
                    prev.extend(split_servers(&s));
                }
            }
            out.undo.push(UndoRecord::Command {
                program: "powershell.exe".into(),
                args: ps_args(&dns_script(a.index, &prev)),
                ignore_failure: false,
            });
            ps_ok(ctx, &dns_script(a.index, &servers))?;
        }
        let _ = ctx.run.run("ipconfig", &["/flushdns".into()]);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::runner::{ps_parse_errors, Output};

    #[test]
    fn finds_guid() {
        assert_eq!(
            find_guid("Power Scheme GUID: 381B4222-F694-41F0-9685-FF5BB260DF2E  (Balanced)").as_deref(),
            Some("381b4222-f694-41f0-9685-ff5bb260df2e")
        );
        assert_eq!(find_guid("nothing here"), None);
    }

    #[test]
    fn power_records_previous_scheme() {
        let (ctx, f) = fake();
        f.run.on(
            "powercfg /getactivescheme",
            Output::ok("GUID: 381b4222-f694-41f0-9685-ff5bb260df2e  (Balanced)"),
        );
        let mut a = Applied::default();
        PowerPlan.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(
            a.undo,
            vec![UndoRecord::cmd(
                "powercfg",
                &["/setactive", "381b4222-f694-41f0-9685-ff5bb260df2e"]
            )]
        );
        assert!(f.run.lines().contains(&format!("powercfg /setactive {HIGH_PERF}")));
    }

    #[test]
    fn power_already_high_is_skipped() {
        let (ctx, f) = fake();
        f.run.on(
            "powercfg /getactivescheme",
            Output::ok(format!("GUID: {HIGH_PERF}  (High performance)")),
        );
        let mut a = Applied::default();
        PowerPlan.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
    }

    #[test]
    fn power_duplicates_when_missing() {
        let (ctx, f) = fake();
        f.run.on(
            "powercfg /getactivescheme",
            Output::ok("GUID: 381b4222-f694-41f0-9685-ff5bb260df2e"),
        );
        f.run
            .on(&format!("powercfg /setactive {HIGH_PERF}"), Output::fail(1, "does not exist"));
        f.run.on(
            "powercfg -duplicatescheme",
            Output::ok("Power Scheme GUID: aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee  (High performance)"),
        );
        let mut a = Applied::default();
        PowerPlan.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(f
            .run
            .lines()
            .contains(&"powercfg /setactive aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee".to_string()));
        // undo runs in reverse: restore previous scheme first, then delete the copy
        assert_eq!(
            a.undo,
            vec![
                UndoRecord::cmd_lenient("powercfg", &["/delete", "aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"]),
                UndoRecord::cmd("powercfg", &["/setactive", "381b4222-f694-41f0-9685-ff5bb260df2e"]),
            ]
        );
    }

    #[test]
    fn hibernate_skipped_when_off() {
        let (ctx, f) = fake();
        f.reg
            .set(
                &KeyPath::hklm("SYSTEM\\CurrentControlSet\\Control\\Power"),
                "HibernateEnabled",
                &RegData::Dword(0),
            )
            .unwrap();
        let mut a = Applied::default();
        HibernateOff.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
        assert!(f.run.lines().is_empty());
    }

    #[test]
    fn hibernate_off_records_on() {
        let (ctx, f) = fake();
        f.reg
            .set(
                &KeyPath::hklm("SYSTEM\\CurrentControlSet\\Control\\Power"),
                "HibernateEnabled",
                &RegData::Dword(1),
            )
            .unwrap();
        let mut a = Applied::default();
        HibernateOff.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(a.undo, vec![UndoRecord::cmd("powercfg", &["/h", "on"])]);
        assert_eq!(f.run.lines(), vec!["powercfg /h off"]);
    }

    #[test]
    fn dns_records_dhcp_as_reset_and_static_as_list() {
        let (ctx, f) = fake();
        f.run.on(
            "Get-NetAdapter",
            Output::ok(r#"[{"ifIndex":7,"InterfaceGuid":"{AAA}"},{"ifIndex":9,"InterfaceGuid":"{BBB}"}]"#),
        );
        f.reg
            .set(
                &KeyPath::hklm(format!("{TCPIP}\\{{aaa}}")),
                "NameServer",
                &RegData::Sz("".into()),
            )
            .unwrap();
        f.reg
            .set(
                &KeyPath::hklm(format!("{TCPIP}\\{{bbb}}")),
                "NameServer",
                &RegData::Sz("9.9.9.9,149.112.112.112".into()),
            )
            .unwrap();
        let mut a = Applied::default();
        Dns.apply(&ctx, &Params::new(), &mut a).unwrap();
        let scripts: Vec<String> = a
            .undo
            .iter()
            .map(|r| match r {
                UndoRecord::Command { args, .. } => args.last().unwrap().clone(),
                r => panic!("{r:?}"),
            })
            .collect();
        assert!(scripts[0].contains("-InterfaceIndex 7 -ResetServerAddresses"));
        assert!(!scripts[0].contains("-ServerAddresses"));
        assert!(scripts[1].contains("-InterfaceIndex 9 -ServerAddresses ('9.9.9.9','149.112.112.112')"));
        let lines = f.run.lines();
        assert!(lines.iter().any(|l| l
            .contains("-InterfaceIndex 7 -ServerAddresses ('1.1.1.1','1.0.0.1','2606:4700:4700::1111','2606:4700:4700::1001')")));
        assert!(lines.contains(&"ipconfig /flushdns".to_string()));
    }

    #[test]
    fn dns_auto_resets() {
        let (ctx, f) = fake();
        f.run
            .on("Get-NetAdapter", Output::ok(r#"{"ifIndex":7,"InterfaceGuid":"{AAA}"}"#));
        let p: Params = [("provider".to_string(), "auto".to_string())].into();
        Dns.apply(&ctx, &p, &mut Applied::default()).unwrap();
        assert!(f
            .run
            .lines()
            .iter()
            .any(|l| l.contains("Set-DnsClientServerAddress -InterfaceIndex 7 -ResetServerAddresses")));
    }

    #[test]
    fn dns_no_adapters_fails() {
        let (ctx, _f) = fake();
        let e = Dns.apply(&ctx, &Params::new(), &mut Applied::default()).unwrap_err();
        assert!(e.to_string().contains("لا يوجد اتصال شبكة نشط"));
    }

    #[test]
    fn scripts_parse() {
        assert_eq!(ps_parse_errors(ADAPTERS), 0);
        assert_eq!(ps_parse_errors(&dns_script(3, &[])), 0);
        assert_eq!(ps_parse_errors(&dns_script(3, &["1.1.1.1".into(), "::1".into()])), 0);
    }
}
