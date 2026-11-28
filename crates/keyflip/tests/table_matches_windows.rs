//! Checks `PAIRS` against what Windows' own Arabic (101) layout produces for each key.
//! Ignored by default because it loads keyboard layouts into the session.
use windows::core::PCWSTR;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyboardLayoutList, LoadKeyboardLayoutW, MapVirtualKeyExW, ToUnicodeEx, UnloadKeyboardLayout, VkKeyScanExW, HKL,
    KLF_NOTELLSHELL, MAPVK_VK_TO_VSC,
};
use zclick_keyflip::PAIRS;

fn layouts() -> Vec<isize> {
    unsafe {
        let n = GetKeyboardLayoutList(None);
        let mut v = vec![HKL::default(); n as usize];
        GetKeyboardLayoutList(Some(&mut v));
        v.into_iter().map(|h| h.0 as isize).collect()
    }
}

fn load(klid: &str) -> HKL {
    let w: Vec<u16> = klid.encode_utf16().chain(Some(0)).collect();
    unsafe { LoadKeyboardLayoutW(PCWSTR(w.as_ptr()), KLF_NOTELLSHELL).expect("load layout") }
}

#[test]
#[ignore]
fn table_matches_windows() {
    let before = layouts();
    let us = load("00000409");
    let ar = load("00000401");
    let mut mismatches = vec![];
    for (ch, want) in PAIRS {
        let scan = unsafe { VkKeyScanExW(*ch as u16, us) };
        assert!(scan != -1, "US layout cannot type {ch}");
        let vk = (scan & 0xFF) as u32;
        let shift = (scan >> 8) & 1 == 1;
        let mut state = [0u8; 256];
        if shift {
            state[0x10] = 0x80;
        }
        let sc = unsafe { MapVirtualKeyExW(vk, MAPVK_VK_TO_VSC, Some(ar)) };
        let mut buf = [0u16; 8];
        // flag 0x4: do not change kernel keyboard state
        let n = unsafe { ToUnicodeEx(vk, sc, &state, &mut buf, 0x4, Some(ar)) };
        let got = if n > 0 {
            String::from_utf16_lossy(&buf[..n as usize])
        } else {
            format!("<{n}>")
        };
        if got != *want {
            mismatches.push(format!(
                "{ch:?}: table {want:?} ({:04X?}) windows {got:?} ({:04X?})",
                want.encode_utf16().collect::<Vec<_>>(),
                got.encode_utf16().collect::<Vec<_>>()
            ));
        }
    }
    for h in [us, ar] {
        if !before.contains(&(h.0 as isize)) {
            unsafe {
                let _ = UnloadKeyboardLayout(h);
            }
        }
    }
    assert!(mismatches.is_empty(), "\n{}", mismatches.join("\n"));
}
