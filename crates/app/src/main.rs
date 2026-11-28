#![windows_subsystem = "windows"]

mod commands;

use windows::core::PCWSTR;
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONWARNING, MB_OK, MB_RTLREADING, MESSAGEBOX_STYLE,
};
use zclick_core::registry::{KeyPath, RegData, Registry};
use zclick_core::winreg_impl::WinRegistry;

const WEBVIEW2_CLIENT: &str = "Microsoft\\EdgeUpdate\\Clients\\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}";
const WEBVIEW2_URL: &str = "https://go.microsoft.com/fwlink/p/?LinkId=2124703";

fn message(text: &str, style: MESSAGEBOX_STYLE) {
    let t: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
    let c: Vec<u16> = "تجهيز ويندوز".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(None, PCWSTR(t.as_ptr()), PCWSTR(c.as_ptr()), style | MB_OK | MB_RTLREADING);
    }
}

fn webview2_installed() -> bool {
    let r = WinRegistry;
    let mut keys = vec![
        KeyPath::hklm(format!("SOFTWARE\\WOW6432Node\\{WEBVIEW2_CLIENT}")),
        KeyPath::hklm(format!("SOFTWARE\\{WEBVIEW2_CLIENT}")),
    ];
    if let Ok(sid) = zclick_core::sys::current_sid() {
        keys.push(KeyPath::hku(sid, format!("Software\\{WEBVIEW2_CLIENT}")));
    }
    keys.iter()
        .any(|k| matches!(r.get(k, "pv"), Ok(Some(RegData::Sz(v))) if !v.is_empty() && v != "0.0.0.0"))
}

/// Installs WebView2 from the tool folder if it is missing. Returns false when the app cannot start.
fn ensure_webview2(base: &std::path::Path) -> bool {
    if webview2_installed() {
        return true;
    }
    let setup = base.join("assets").join("webview2").join("MicrosoftEdgeWebview2Setup.exe");
    if setup.is_file() {
        let _ = std::process::Command::new(&setup).args(["/silent", "/install"]).status();
        if webview2_installed() {
            return true;
        }
    }
    message(
        "هذا البرنامج يحتاج مكوّن Microsoft WebView2 وهو غير مثبت على هذا الجهاز.\n\nسيُفتح الآن رابط تنزيله. ثبّته ثم شغّل البرنامج من جديد.\n\nأو ضع ملف MicrosoftEdgeWebview2Setup.exe في مجلد assets\\webview2 بجانب البرنامج.",
        MB_ICONWARNING,
    );
    let _ = std::process::Command::new("explorer.exe").arg(WEBVIEW2_URL).spawn();
    false
}

fn main() {
    let dry = std::env::args().any(|a| a == "--dry-run");
    let base = zclick_core::session::base_dir();
    if !zclick_core::sys::is_elevated() || !zclick_core::sys::session_user_matches_process() {
        message(
            "شغّل البرنامج من حساب مدير مسجّل الدخول على هذا الجهاز.\n\nإذا طلب ويندوز كلمة مرور حساب مدير آخر، فالإعدادات ستُطبَّق على ذلك الحساب وليس عليك، لذلك توقف البرنامج.",
            MB_ICONERROR,
        );
        return;
    }
    // One writer of the undo data at a time (two windows, or the CLI, would overwrite each other).
    let _lock = if dry {
        None
    } else {
        match zclick_core::sys::instance_lock(zclick_core::sys::STORE_LOCK) {
            Some(l) => Some(l),
            None => {
                message("البرنامج يعمل بالفعل في نافذة أخرى.", MB_ICONWARNING);
                return;
            }
        }
    };
    if !ensure_webview2(&base) {
        return;
    }
    if let Err(e) = commands::run(base, dry) {
        message(&format!("تعذّر تشغيل البرنامج:\n{e:#}"), MB_ICONERROR);
    }
}
