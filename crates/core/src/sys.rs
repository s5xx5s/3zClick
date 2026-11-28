//! Process / OS facts and the real Win32 implementations of the seams.
use crate::ctx::Native;
use crate::registry::{KeyPath, RegData, Registry};
use crate::users::HiveLoader;
use std::path::Path;
use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, LPARAM, LUID, WPARAM};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    AdjustTokenPrivileges, GetTokenInformation, LookupPrivilegeValueW, TokenElevation, TokenUser, LUID_AND_ATTRIBUTES,
    SE_PRIVILEGE_ENABLED, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Registry::{RegLoadKeyW, RegUnLoadKeyW, HKEY_USERS};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

struct Token(HANDLE);
impl Drop for Token {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

fn token(access: windows::Win32::Security::TOKEN_ACCESS_MASK) -> anyhow::Result<Token> {
    let mut h = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), access, &mut h)? };
    Ok(Token(h))
}

pub fn is_elevated() -> bool {
    let Ok(t) = token(TOKEN_QUERY) else { return false };
    let mut e = TOKEN_ELEVATION::default();
    let mut ret = 0u32;
    unsafe {
        GetTokenInformation(
            t.0,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        )
        .is_ok()
            && e.TokenIsElevated != 0
    }
}

pub fn current_sid() -> anyhow::Result<String> {
    let t = token(TOKEN_QUERY)?;
    let mut len = 0u32;
    unsafe {
        let _ = GetTokenInformation(t.0, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        GetTokenInformation(t.0, TokenUser, Some(buf.as_mut_ptr() as *mut _), len, &mut len)?;
        let tu = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(tu.User.Sid, &mut s)?;
        let out = s.to_string()?;
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        Ok(out)
    }
}

/// True when the process runs as the user signed in to this session (not a different admin via UAC credentials).
pub fn session_user_matches_process() -> bool {
    use windows::Win32::System::RemoteDesktop::{WTSFreeMemory, WTSQuerySessionInformationW, WTSUserName, WTS_CURRENT_SESSION};
    use windows::Win32::System::WindowsProgramming::GetUserNameW;
    unsafe {
        let mut p = PWSTR::null();
        let mut bytes = 0u32;
        if WTSQuerySessionInformationW(None, WTS_CURRENT_SESSION, WTSUserName, &mut p, &mut bytes).is_err() {
            return true;
        }
        let session = p.to_string().unwrap_or_default();
        WTSFreeMemory(p.0 as *mut _);
        let mut buf = [0u16; 257];
        let mut n = buf.len() as u32;
        if GetUserNameW(Some(PWSTR(buf.as_mut_ptr())), &mut n).is_err() {
            return true;
        }
        let me = String::from_utf16_lossy(&buf[..(n as usize).saturating_sub(1)]);
        session.is_empty() || session.eq_ignore_ascii_case(&me)
    }
}

pub fn os_build(reg: &dyn Registry) -> u32 {
    match reg.get(
        &KeyPath::hklm("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
        "CurrentBuildNumber",
    ) {
        Ok(Some(RegData::Sz(s))) => s.trim().parse().unwrap_or(0),
        _ => 0,
    }
}

pub fn computer_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

fn enable_privilege(name: &str) -> anyhow::Result<()> {
    let t = token(TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY)?;
    let mut luid = LUID::default();
    let w = wide(name);
    unsafe {
        LookupPrivilegeValueW(PCWSTR::null(), PCWSTR(w.as_ptr()), &mut luid)?;
        let tp = TOKEN_PRIVILEGES {
            PrivilegeCount: 1,
            Privileges: [LUID_AND_ATTRIBUTES {
                Luid: luid,
                Attributes: SE_PRIVILEGE_ENABLED,
            }],
        };
        AdjustTokenPrivileges(t.0, false, Some(&tp), 0, None, None)?;
    }
    Ok(())
}

pub struct WinHiveLoader;

impl HiveLoader for WinHiveLoader {
    fn load(&self, name: &str, file: &Path) -> anyhow::Result<()> {
        enable_privilege("SeRestorePrivilege")?;
        enable_privilege("SeBackupPrivilege")?;
        let n = wide(name);
        let f = wide(&file.display().to_string());
        let r = unsafe { RegLoadKeyW(HKEY_USERS, PCWSTR(n.as_ptr()), PCWSTR(f.as_ptr())) };
        if r.is_err() {
            anyhow::bail!("RegLoadKey {}: {:?}", file.display(), r);
        }
        Ok(())
    }
    fn unload(&self, name: &str) -> anyhow::Result<()> {
        // Needed here too: the start-up sweep unloads before this process has loaded anything.
        enable_privilege("SeRestorePrivilege")?;
        enable_privilege("SeBackupPrivilege")?;
        let n = wide(name);
        let r = unsafe { RegUnLoadKeyW(HKEY_USERS, PCWSTR(n.as_ptr())) };
        if r.is_err() {
            anyhow::bail!("RegUnLoadKey {name}: {:?}", r);
        }
        Ok(())
    }
}

/// Held for the life of a process that may write undo data. `None` = another instance holds it.
pub struct InstanceLock(HANDLE);

impl Drop for InstanceLock {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

pub fn instance_lock(name: &str) -> Option<InstanceLock> {
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;
    let w = wide(name);
    unsafe {
        let h = CreateMutexW(None, false, PCWSTR(w.as_ptr())).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = CloseHandle(h);
            return None;
        }
        Some(InstanceLock(h))
    }
}

pub const STORE_LOCK: &str = "Global\\3zClickUndoStore";

pub struct WinNative;

impl Native for WinNative {
    fn add_font(&self, path: &Path) -> anyhow::Result<()> {
        let w = wide(&path.display().to_string());
        let n = unsafe { windows::Win32::Graphics::Gdi::AddFontResourceW(PCWSTR(w.as_ptr())) };
        if n == 0 {
            anyhow::bail!("AddFontResource failed: {}", path.display());
        }
        Ok(())
    }
    fn remove_font(&self, path: &Path) -> anyhow::Result<()> {
        let w = wide(&path.display().to_string());
        unsafe { windows::Win32::Graphics::Gdi::RemoveFontResourceW(PCWSTR(w.as_ptr())).ok()? };
        Ok(())
    }
    fn font_change_broadcast(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, HWND_BROADCAST, WM_FONTCHANGE};
        unsafe {
            let _ = PostMessageW(Some(HWND_BROADCAST), WM_FONTCHANGE, WPARAM(0), LPARAM(0));
        }
    }
    fn set_wallpaper(&self, path: &str) -> anyhow::Result<()> {
        use windows::Win32::UI::WindowsAndMessaging::{
            SystemParametersInfoW, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE, SPI_SETDESKWALLPAPER,
        };
        let mut w = wide(path);
        unsafe {
            SystemParametersInfoW(
                SPI_SETDESKWALLPAPER,
                0,
                Some(w.as_mut_ptr() as *mut _),
                SPIF_UPDATEINIFILE | SPIF_SENDCHANGE,
            )?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_lock_is_exclusive_until_dropped() {
        let name = format!("Local\\3zClickTest-{}", std::process::id());
        let a = instance_lock(&name);
        assert!(a.is_some());
        assert!(instance_lock(&name).is_none());
        drop(a);
        assert!(instance_lock(&name).is_some());
    }
}
