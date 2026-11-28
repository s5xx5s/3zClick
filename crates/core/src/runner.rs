use std::sync::Mutex;
use zclick_i18n::Lang;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(stdout: impl Into<String>) -> Self {
        Output {
            code: 0,
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }
    pub fn fail(code: i32, stderr: impl Into<String>) -> Self {
        Output {
            code,
            stdout: String::new(),
            stderr: stderr.into(),
        }
    }
}

pub trait Runner: Send + Sync {
    fn run(&self, program: &str, args: &[String]) -> anyhow::Result<Output>;
}

pub fn joined(program: &str, args: &[String]) -> String {
    let mut s = program.to_string();
    for a in args {
        s.push(' ');
        s.push_str(a);
    }
    s
}

/// Records every call; answers with the first rule whose prefix matches the
/// joined command line (case-insensitive). Unmatched calls succeed with empty output.
#[derive(Default)]
pub struct FakeRunner {
    pub calls: Mutex<Vec<(String, Vec<String>)>>,
    rules: Mutex<Vec<(String, Output)>>,
}

impl FakeRunner {
    pub fn new() -> Self {
        Self::default()
    }
    /// Later rules take priority over earlier ones.
    pub fn on(&self, prefix: &str, out: Output) {
        self.rules.lock().unwrap().insert(0, (prefix.to_lowercase(), out));
    }
    pub fn lines(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(|(p, a)| joined(p, a)).collect()
    }
}

/// Wraps `script` for Windows PowerShell 5.1 with UTF-8 output.
pub fn ps_args(script: &str) -> Vec<String> {
    vec![
        "-NoProfile".into(),
        "-NonInteractive".into(),
        "-ExecutionPolicy".into(),
        "Bypass".into(),
        "-Command".into(),
        format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $ErrorActionPreference='Stop'; {script}"),
    ]
}

pub fn ps(ctx: &crate::ctx::Ctx, script: &str) -> anyhow::Result<Output> {
    ctx.run.run("powershell.exe", &ps_args(script))
}

/// Like `ps` but turns a non-zero exit into an error carrying stderr.
pub fn ps_ok(ctx: &crate::ctx::Ctx, script: &str) -> anyhow::Result<String> {
    let o = ps(ctx, script)?;
    if o.code != 0 {
        match first_line(&o.stderr) {
            Some(line) => anyhow::bail!("{line}"),
            None => anyhow::bail!(ctx.t("err.powershell_failed")),
        }
    }
    Ok(o.stdout)
}

pub fn first_line(s: &str) -> Option<&str> {
    s.lines().map(str::trim).find(|l| !l.is_empty())
}

/// Runs a command and fails on non-zero exit.
pub fn run_ok(ctx: &crate::ctx::Ctx, program: &str, args: &[&str]) -> anyhow::Result<Output> {
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let o = ctx.run.run(program, &a)?;
    if o.code != 0 {
        let msg = first_line(&o.stderr).or(first_line(&o.stdout)).unwrap_or("").to_string();
        anyhow::bail!(ctx.tf(
            "err.command_failed",
            &[
                ("command", &joined(program, &a)),
                ("code", &o.code.to_string()),
                ("message", &msg)
            ]
        ));
    }
    Ok(o)
}

const READ_ONLY_PREFIXES: &[&str] = &[
    "powercfg /getactivescheme",
    "powercfg /list",
    "tzutil /g",
    "tzutil /l",
    "winget --version",
    "winget list",
    "winget search",
    "winget show",
    "netsh wlan show",
];
const PS_WRITE_VERBS: &[&str] = &[
    "set-",
    "remove-",
    "add-",
    "enable-",
    "disable-",
    "checkpoint-",
    "rename-",
    "new-",
    "stop-",
    "start-",
    "restart-",
    "copy-",
    "move-",
    "clear-",
    "install-",
    "uninstall-",
    "register-",
    "unregister-",
];

pub fn is_read_only(program: &str, args: &[String]) -> bool {
    let line = joined(program, args).to_lowercase();
    if READ_ONLY_PREFIXES.iter().any(|p| line.starts_with(p)) {
        return true;
    }
    if program.eq_ignore_ascii_case("powershell.exe") {
        let script = args.last().map(|s| s.to_lowercase()).unwrap_or_default();
        let script = script.replace("$erroractionpreference='stop'", "");
        return !PS_WRITE_VERBS.iter().any(|v| script.contains(v));
    }
    false
}

/// Dry-run: read-only commands go through to `inner`, everything else is only logged.
pub struct DryRunner {
    pub inner: std::sync::Arc<dyn Runner>,
    pub log: std::sync::Arc<crate::log::Logger>,
}

impl Runner for DryRunner {
    fn run(&self, program: &str, args: &[String]) -> anyhow::Result<Output> {
        if is_read_only(program, args) {
            return self.inner.run(program, args);
        }
        self.log.line(&format!("DRY: {}", joined(program, args)));
        Ok(Output::default())
    }
}

/// Real process runner (no console window). The language is used for its own errors.
pub struct RealRunner(pub Lang);

fn looks_utf16le(bytes: &[u8]) -> bool {
    let b = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
    b.len() >= 4 && b.len().is_multiple_of(2) && {
        let odd_zeros = b.iter().skip(1).step_by(2).filter(|&&c| c == 0).count();
        odd_zeros * 10 >= (b.len() / 2) * 6
    }
}

fn decode(bytes: &[u8]) -> String {
    if looks_utf16le(bytes) {
        let b = bytes.strip_prefix(&[0xFF, 0xFE]).unwrap_or(bytes);
        let u: Vec<u16> = b
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&u);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => oem_decode(bytes),
    }
}

fn oem_decode(bytes: &[u8]) -> String {
    use windows::Win32::Globalization::{MultiByteToWideChar, CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS};
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, None);
        if n <= 0 {
            return String::from_utf8_lossy(bytes).into_owned();
        }
        let mut buf = vec![0u16; n as usize];
        MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut buf));
        String::from_utf16_lossy(&buf)
    }
}

impl Runner for RealRunner {
    fn run(&self, program: &str, args: &[String]) -> anyhow::Result<Output> {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let o = std::process::Command::new(program)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| {
                anyhow::anyhow!(zclick_i18n::tf(
                    self.0,
                    "err.cannot_start",
                    &[("program", program), ("error", &e.to_string())]
                ))
            })?;
        Ok(Output {
            code: o.status.code().unwrap_or(-1),
            stdout: decode(&o.stdout),
            stderr: decode(&o.stderr),
        })
    }
}

impl Runner for FakeRunner {
    fn run(&self, program: &str, args: &[String]) -> anyhow::Result<Output> {
        self.calls.lock().unwrap().push((program.to_string(), args.to_vec()));
        let line = joined(program, args).to_lowercase();
        let rules = self.rules.lock().unwrap();
        Ok(rules
            .iter()
            .find(|(p, _)| line.starts_with(p.as_str()) || line.contains(p.as_str()))
            .map(|(_, o)| o.clone())
            .unwrap_or_default())
    }
}

/// Test helper: number of syntax errors PowerShell's parser finds in `script` (parse only, nothing runs).
#[cfg(test)]
pub fn ps_parse_errors(script: &str) -> usize {
    let o = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-Command",
            "$e=$null; [void][Management.Automation.Language.Parser]::ParseInput($env:WS_SCRIPT,[ref]$null,[ref]$e); $e.Count",
        ])
        .env("WS_SCRIPT", script)
        .output()
        .expect("powershell");
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(999)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn decode_handles_utf16le_and_utf8() {
        let w: Vec<u8> = "Verification 100% complete.\r\n"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(decode(&w), "Verification 100% complete.\r\n");
        assert_eq!(decode("مرحبا".as_bytes()), "مرحبا");
    }

    #[test]
    fn parse_helper_detects_errors() {
        assert_eq!(ps_parse_errors("Get-Date"), 0);
        assert!(ps_parse_errors("if ( {") > 0);
    }

    #[test]
    fn dry_runner_passes_reads_and_logs_writes() {
        let inner = Arc::new(FakeRunner::new());
        inner.on("tzutil /g", Output::ok("Arab Standard Time"));
        let log = Arc::new(crate::log::Logger::memory());
        let d = DryRunner {
            inner: inner.clone(),
            log: log.clone(),
        };
        assert_eq!(d.run("tzutil", &["/g".into()]).unwrap().stdout, "Arab Standard Time");
        d.run("tzutil", &["/s".into(), "X".into()]).unwrap();
        d.run("powershell.exe", &ps_args("Get-NetAdapter | ConvertTo-Json")).unwrap();
        d.run("powershell.exe", &ps_args("Set-Culture ar-SA")).unwrap();
        assert_eq!(inner.lines().len(), 2);
        assert_eq!(log.lines().iter().filter(|l| l.starts_with("DRY: ")).count(), 2);
    }

    #[test]
    fn fake_runner_latest_rule_wins() {
        let r = FakeRunner::new();
        r.on("winget", Output::fail(1, ""));
        r.on("winget list", Output::ok("x"));
        assert_eq!(r.run("winget", &["list".into()]).unwrap().code, 0);
        assert_eq!(r.run("winget", &["install".into()]).unwrap().code, 1);
    }
}
