#![windows_subsystem = "windows"]
//! KeyFlip: tray app that fixes text typed in the wrong keyboard layout.
//! Reads the selection with UI Automation (clipboard only as a fallback), or uses the last word
//! typed when nothing is selected, and writes the fix by typing it (never by pasting).

use std::cell::Cell;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize, Ordering};
use std::time::{Duration, Instant};
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use zclick_i18n::Lang;
use zclick_keyflip::{convert, detect, typing_units, Config, Dir, Hotkey, TypeUnit, WordBuffer};

const CF_UNICODETEXT: u32 = 13;
const WM_TRAY: u32 = WM_APP + 1;
const HOTKEY_ID: i32 = 1;
const ID_PAUSE: usize = 100;
const ID_EXIT: usize = 101;
const ID_CHANGE_HK: usize = 110;
/// One menu item per entry of `Lang::ALL`, starting here.
const ID_LANG_BASE: usize = 120;
const ID_SAVE: usize = 1;
const ID_CANCEL: usize = 2;
const ID_HKCTRL: usize = 100;
const HKM_SETHOTKEY: u32 = 0x0401;
const HKM_GETHOTKEY: u32 = 0x0402;
const HOTKEYF_SHIFT: u32 = 0x01;
const HOTKEYF_CONTROL: u32 = 0x02;
const HOTKEYF_ALT: u32 = 0x04;
const WM_INPUTLANGCHANGEREQUEST: u32 = 0x0050;

static BUSY: AtomicBool = AtomicBool::new(false);
/// Index into `Lang::ALL`; shared with the worker thread, which also shows messages.
static LANG: AtomicUsize = AtomicUsize::new(0);

fn lang() -> Lang {
    Lang::ALL[LANG.load(Ordering::Relaxed) % Lang::ALL.len()]
}

fn set_lang(l: Lang) {
    LANG.store(Lang::ALL.iter().position(|&x| x == l).unwrap_or(0), Ordering::Relaxed);
}

fn tr(key: &str) -> String {
    zclick_i18n::t(lang(), key)
}

fn tip_text(paused: bool) -> String {
    tr(if paused { "keyflip.tip.paused" } else { "keyflip.name" })
}

const WM_CLEAR_WORD: u32 = WM_APP + 2;

struct State {
    cfg: Config,
    user_cfg: PathBuf,
    taskbar_created: u32,
    /// Keys of the word being typed (memory only, never saved).
    word: WordBuffer,
    last_fg: isize,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// `None` if the state isn't set up or is already borrowed (hooks can re-enter during modal loops).
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow_mut().ok().and_then(|mut b| b.as_mut().map(f)))
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn copy_into(dst: &mut [u16], s: &str) {
    let w: Vec<u16> = s.encode_utf16().take(dst.len() - 1).collect();
    dst[..w.len()].copy_from_slice(&w);
    dst[w.len()] = 0;
}

// ---------- diagnostics ----------

/// Problems only, never the user's text: %LOCALAPPDATA%\3zClick\keyflip.log (recreated at start).
fn dlog(msg: &str) {
    use std::io::Write;
    let Ok(dir) = std::env::var("LOCALAPPDATA") else { return };
    let path = PathBuf::from(dir).join("3zClick").join("keyflip.log");
    let _ = std::fs::create_dir_all(path.parent().unwrap());
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() % 100_000)
            .unwrap_or(0);
        let _ = writeln!(f, "{t:>6} {msg}");
    }
}

// ---------- layouts ----------

fn layouts() -> Vec<HKL> {
    unsafe {
        let n = GetKeyboardLayoutList(None);
        let mut v = vec![HKL::default(); n.max(0) as usize];
        GetKeyboardLayoutList(Some(&mut v));
        v
    }
}

fn post_layout(hkl: HKL) {
    unsafe {
        let fg = GetForegroundWindow();
        if !fg.is_invalid() {
            let _ = PostMessageW(Some(fg), WM_INPUTLANGCHANGEREQUEST, WPARAM(0), LPARAM(hkl.0 as isize));
        }
    }
}

/// Switches the foreground window to the layout whose language id is `lang` (0x0409 / 0x0401).
fn switch_to_lang(lang: u16) {
    let all = layouts();
    if let Some(h) = all.into_iter().find(|h| (h.0 as usize & 0xFFFF) as u16 == lang) {
        post_layout(h);
    } else {
        dlog(&format!("keyboard layout {lang:04X} is not installed"));
    }
}

// ---------- input ----------

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn send(inputs: &[INPUT]) {
    unsafe {
        SendInput(inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

fn ctrl_plus(vk: VIRTUAL_KEY) {
    send(&[key(VK_CONTROL, false), key(vk, false), key(vk, true), key(VK_CONTROL, true)]);
}

fn held(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

/// Waits for the user to let go of the hotkey's modifiers, so Ctrl+C isn't seen as Ctrl+Alt+C.
/// Waits until the user has really let go of Ctrl/Alt/Shift/Win. Anything typed while one is still
/// down arrives as a shortcut (Backspace -> Ctrl+Backspace deletes words, Space -> Ctrl+Space is dropped),
/// and a synthetic key-up can't help: the held key keeps auto-repeating. Returns false after 10 s.
fn wait_modifiers_released() -> bool {
    let mods = [VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN];
    let start = Instant::now();
    while mods.iter().any(|&m| held(m)) {
        if start.elapsed() > Duration::from_secs(10) {
            dlog("shortcut keys held for more than 10 s: cancelled");
            return false;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    // let the release reach the target app before we type
    std::thread::sleep(Duration::from_millis(30));
    true
}

// ---------- clipboard ----------

/// Our hidden window: the clipboard owner (a NULL owner makes SetClipboardData fail after EmptyClipboard).
static OWNER: AtomicIsize = AtomicIsize::new(0);

fn owner() -> Option<HWND> {
    let h = OWNER.load(Ordering::SeqCst);
    (h != 0).then_some(HWND(h as *mut _))
}

/// Tries for up to `ms` milliseconds; other apps (clipboard history, RDP) hold it briefly.
fn open_clipboard_for(ms: u64) -> bool {
    let start = Instant::now();
    loop {
        if unsafe { OpenClipboard(owner()) }.is_ok() {
            return true;
        }
        if start.elapsed() > Duration::from_millis(ms) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open_clipboard() -> bool {
    open_clipboard_for(300)
}

const CF_ENHMETAFILE: u32 = 14;

/// GDI-handle formats can't be copied as bytes. Bitmaps/palettes/old metafiles are re-created by
/// Windows from DIB/EMF; EMF itself is copied with CopyEnhMetaFile.
fn skip_format(f: u32) -> bool {
    matches!(f, 2 | 3 | 9 | 0x80 | 0x82 | 0x83 | 0x8E) || (0x300..=0x3FF).contains(&f)
}

enum Clip {
    Bytes(u32, Vec<u8>),
    Emf(windows::Win32::Graphics::Gdi::HENHMETAFILE),
}

fn save_clipboard() -> Option<Vec<Clip>> {
    use windows::Win32::Graphics::Gdi::{CopyEnhMetaFileW, HENHMETAFILE};
    if !open_clipboard() {
        return None;
    }
    let mut saved = Vec::new();
    unsafe {
        let mut f = EnumClipboardFormats(0);
        while f != 0 {
            if f == CF_ENHMETAFILE {
                if let Ok(h) = GetClipboardData(f) {
                    let copy = CopyEnhMetaFileW(HENHMETAFILE(h.0), PCWSTR::null());
                    if !copy.is_invalid() {
                        saved.push(Clip::Emf(copy));
                    }
                }
            } else if !skip_format(f) {
                if let Ok(h) = GetClipboardData(f) {
                    let g = HGLOBAL(h.0);
                    let size = GlobalSize(g);
                    let p = GlobalLock(g) as *const u8;
                    if !p.is_null() {
                        saved.push(Clip::Bytes(f, std::slice::from_raw_parts(p, size).to_vec()));
                        let _ = GlobalUnlock(g);
                    }
                }
            }
            f = EnumClipboardFormats(f);
        }
        let _ = CloseClipboard();
    }
    Some(saved)
}

/// Replaces the clipboard with `items`. Returns false if the clipboard could not be opened.
fn put_clips(items: &[Clip], wait_ms: u64) -> bool {
    use windows::Win32::Graphics::Gdi::CopyEnhMetaFileW;
    if !open_clipboard_for(wait_ms) {
        return false;
    }
    unsafe {
        let _ = EmptyClipboard();
        for item in items {
            match item {
                Clip::Bytes(f, bytes) => {
                    if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1)) {
                        let p = GlobalLock(g) as *mut u8;
                        if !p.is_null() {
                            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
                            let _ = GlobalUnlock(g);
                            let _ = SetClipboardData(*f, Some(HANDLE(g.0)));
                        }
                    }
                }
                // The clipboard takes ownership of what it is given, so hand it a fresh copy.
                Clip::Emf(h) => {
                    let copy = CopyEnhMetaFileW(*h, PCWSTR::null());
                    if !copy.is_invalid() {
                        let _ = SetClipboardData(CF_ENHMETAFILE, Some(HANDLE(copy.0)));
                    }
                }
            }
        }
        let _ = CloseClipboard();
    }
    true
}

fn free_clips(items: Vec<Clip>) {
    for c in items {
        if let Clip::Emf(h) = c {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::DeleteEnhMetaFile(Some(h));
            }
        }
    }
}

fn read_text() -> Option<String> {
    if !open_clipboard() {
        return None;
    }
    let out = unsafe {
        GetClipboardData(CF_UNICODETEXT).ok().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let n = GlobalSize(g) / 2;
            let s = std::slice::from_raw_parts(p, n);
            let end = s.iter().position(|&c| c == 0).unwrap_or(n);
            let t = String::from_utf16_lossy(&s[..end]);
            let _ = GlobalUnlock(g);
            Some(t)
        })
    };
    unsafe {
        let _ = CloseClipboard();
    }
    out
}

fn wait_seq_change(before: u32, ms: u64) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        if unsafe { GetClipboardSequenceNumber() } != before {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

// ---------- reading the selection ----------

enum Selection {
    Text(String),
    Empty,
    /// The focused control doesn't expose its text to UI Automation.
    Unsupported,
}

/// Reads the selected text straight from the focused control (UI Automation), no clipboard.
fn uia_selection() -> Selection {
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, IUIAutomationTextPattern, UIA_TextPatternId};
    unsafe {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let result = (|| -> windows::core::Result<Selection> {
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?;
            let el = uia.GetFocusedElement()?;
            let Ok(pattern) = el.GetCurrentPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId) else {
                return Ok(Selection::Unsupported);
            };
            let ranges = pattern.GetSelection()?;
            if ranges.Length()? == 0 {
                return Ok(Selection::Empty);
            }
            let text = ranges.GetElement(0)?.GetText(-1)?.to_string();
            Ok(if text.is_empty() {
                Selection::Empty
            } else {
                Selection::Text(text)
            })
        })();
        if init.is_ok() {
            CoUninitialize();
        }
        result.unwrap_or(Selection::Unsupported)
    }
}

/// Fallback for controls without UI Automation text: copy, read, and put the clipboard back at once.
fn copy_selection() -> Option<String> {
    let saved = save_clipboard()?;
    let seq = unsafe { GetClipboardSequenceNumber() };
    ctrl_plus(VK_C);
    let text = if wait_seq_change(seq, 400) { read_text() } else { None };
    if !put_clips(&saved, 2000) {
        if let Some(h) = owner() {
            balloon(h, &tr("keyflip.clipboard_not_restored"));
        }
    }
    free_clips(saved);
    text.filter(|t| !t.is_empty())
}

// ---------- writing ----------

fn unicode_key(unit: u16, up: bool) -> INPUT {
    let flags = if up {
        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
    } else {
        KEYEVENTF_UNICODE
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Types `text` as if from the keyboard (replacing any selection). Never touches the clipboard.
fn type_text(text: &str) {
    let mut inputs = Vec::new();
    for u in typing_units(text) {
        match u {
            TypeUnit::Unicode(c) => inputs.extend([unicode_key(c, false), unicode_key(c, true)]),
            TypeUnit::Enter => inputs.extend([key(VK_RETURN, false), key(VK_RETURN, true)]),
        }
    }
    for chunk in inputs.chunks(64) {
        send(chunk);
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn backspaces(n: usize) {
    let inputs: Vec<INPUT> = (0..n).flat_map(|_| [key(VK_BACK, false), key(VK_BACK, true)]).collect();
    for chunk in inputs.chunks(64) {
        send(chunk);
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Converts selected text in place by typing over it.
fn replace_selection(text: &str) {
    let Some(dir) = detect(text) else {
        return;
    };
    let fixed = convert(text, dir);
    type_text(&fixed);
    switch_to_lang(if dir == Dir::ToArabic { 0x0401 } else { 0x0409 });
    if let Some(h) = owner() {
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLEAR_WORD, WPARAM(0), LPARAM(0));
        }
    }
}

/// Runs on a worker thread. `word` = the last word typed (snapshot), `typed_in_arabic` = layout at hotkey time.
fn fix(word: Option<WordBuffer>, typed_in_arabic: bool) {
    if !wait_modifiers_released() {
        return;
    }
    match uia_selection() {
        Selection::Text(t) => {
            replace_selection(&t);
        }
        sel => {
            if let Some(w) = word {
                let (shown, fixed) = w.texts(typed_in_arabic);
                backspaces(shown.chars().count());
                type_text(&fixed);
                switch_to_lang(if typed_in_arabic { 0x0409 } else { 0x0401 });
            } else if matches!(sel, Selection::Unsupported) {
                if let Some(t) = copy_selection() {
                    replace_selection(&t)
                }
            }
        }
    }
}

// ---------- tray / hotkey ----------

fn hotkey_spec(h: Hotkey) -> (HOT_KEY_MODIFIERS, u32) {
    let mut m = MOD_NOREPEAT;
    for (on, f) in [
        (h.ctrl, MOD_CONTROL),
        (h.alt, MOD_ALT),
        (h.shift, MOD_SHIFT),
        (h.win, MOD_WIN),
    ] {
        if on {
            m |= f;
        }
    }
    (m, h.vk)
}

fn tray_data(hwnd: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        ..Default::default()
    };
    nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = unsafe { LoadIconW(None, IDI_APPLICATION).unwrap_or_default() };
    nid
}

fn add_tray(hwnd: HWND, paused: bool) {
    let mut nid = tray_data(hwnd);
    copy_into(&mut nid.szTip, &tip_text(paused));
    unsafe {
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
    }
}

fn update_tip(hwnd: HWND, paused: bool) {
    let mut nid = tray_data(hwnd);
    copy_into(&mut nid.szTip, &tip_text(paused));
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn balloon(hwnd: HWND, text: &str) {
    let mut nid = tray_data(hwnd);
    nid.uFlags = NIF_INFO;
    nid.dwInfoFlags = NIIF_WARNING;
    copy_into(&mut nid.szInfoTitle, &tr("keyflip.name"));
    copy_into(&mut nid.szInfo, text);
    unsafe {
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

/// Registers `h` as the text-flip shortcut. Returns false (and leaves none registered) if Windows refuses.
fn register_hotkey(hwnd: HWND, h: Hotkey) -> bool {
    unsafe {
        let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
        let (m, vk) = hotkey_spec(h);
        RegisterHotKey(Some(hwnd), HOTKEY_ID, m, vk).is_ok()
    }
}

fn show_menu(hwnd: HWND) {
    let Some(cfg) = with_state(|s| s.cfg.clone()) else { return };
    unsafe {
        let Ok(menu) = CreatePopupMenu() else { return };
        let pause = wide(&tr(if cfg.paused {
            "keyflip.menu.resume"
        } else {
            "keyflip.menu.pause"
        }));
        let _ = AppendMenuW(menu, MF_STRING, ID_PAUSE, PCWSTR(pause.as_ptr()));
        let hk = wide(&zclick_i18n::tf(
            lang(),
            "keyflip.menu.change_hotkey",
            &[("hotkey", &cfg.hotkey().to_string())],
        ));
        let _ = AppendMenuW(menu, MF_STRING, ID_CHANGE_HK, PCWSTR(hk.as_ptr()));
        let names: Vec<Vec<u16>> = Lang::ALL
            .iter()
            .map(|l| wide(&tr(&format!("lang.name.{}", l.code()))))
            .collect();
        if let Ok(langs) = CreatePopupMenu() {
            for (i, (l, name)) in Lang::ALL.iter().zip(&names).enumerate() {
                let check = if *l == lang() { MF_CHECKED } else { MF_UNCHECKED };
                let _ = AppendMenuW(langs, MF_STRING | check, ID_LANG_BASE + i, PCWSTR(name.as_ptr()));
            }
            let label = wide(&tr("keyflip.menu.language"));
            let _ = AppendMenuW(menu, MF_POPUP, langs.0 as usize, PCWSTR(label.as_ptr()));
        }
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let exit = wide(&tr("keyflip.menu.exit"));
        let _ = AppendMenuW(menu, MF_STRING, ID_EXIT, PCWSTR(exit.as_ptr()));
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let layout = if lang().is_rtl() {
            TPM_LAYOUTRTL
        } else {
            TRACK_POPUP_MENU_FLAGS(0)
        };
        let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON | layout, pt.x, pt.y, None, hwnd, None);
        let _ = PostMessageW(Some(hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(menu);
        on_command(hwnd, cmd.0 as usize);
    }
}

fn on_command(hwnd: HWND, cmd: usize) {
    match cmd {
        ID_EXIT => unsafe {
            let _ = DestroyWindow(hwnd);
        },
        ID_PAUSE => {
            if let Some(paused) = with_state(|s| {
                s.cfg.paused = !s.cfg.paused;
                let _ = Config::save_user_field(&s.user_cfg, "paused", s.cfg.paused.into());
                s.cfg.paused
            }) {
                update_tip(hwnd, paused);
            }
        }
        ID_CHANGE_HK => open_hotkey_window(),
        id if (ID_LANG_BASE..ID_LANG_BASE + Lang::ALL.len()).contains(&id) => {
            let chosen = Lang::ALL[id - ID_LANG_BASE];
            set_lang(chosen);
            if let Some(paused) = with_state(|s| {
                s.cfg.language = Some(chosen);
                let _ = Config::save_user_field(&s.user_cfg, "language", chosen.code().into());
                s.cfg.paused
            }) {
                update_tip(hwnd, paused);
            }
        }
        _ => {}
    }
}

// ---------- "change shortcut" window ----------

thread_local! {
    static HK_WIN: Cell<isize> = const { Cell::new(0) };
}

fn msg_box(owner: HWND, text: &str) {
    let t = wide(text);
    let c = wide(&tr("keyflip.name"));
    let layout = if lang().is_rtl() {
        MB_RTLREADING | MB_RIGHT
    } else {
        MESSAGEBOX_STYLE(0)
    };
    unsafe {
        MessageBoxW(
            Some(owner),
            PCWSTR(t.as_ptr()),
            PCWSTR(c.as_ptr()),
            MB_OK | MB_ICONWARNING | layout,
        );
    }
}

fn child(parent: HWND, class: PCWSTR, text: &str, style: u32, id: usize, (x, y, w, h): (i32, i32, i32, i32)) -> HWND {
    use windows::Win32::Graphics::Gdi::{GetStockObject, DEFAULT_GUI_FONT};
    let t = wide(text);
    unsafe {
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(t.as_ptr()),
            WINDOW_STYLE(style) | WS_CHILD | WS_VISIBLE,
            x,
            y,
            w,
            h,
            Some(parent),
            Some(HMENU(id as *mut _)),
            None,
            None,
        )
        .unwrap_or_default();
        let font = GetStockObject(DEFAULT_GUI_FONT);
        SendMessageW(hwnd, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        hwnd
    }
}

fn open_hotkey_window() {
    use windows::Win32::UI::Controls::{InitCommonControlsEx, ICC_HOTKEY_CLASS, INITCOMMONCONTROLSEX};
    let existing = HK_WIN.with(|c| c.get());
    unsafe {
        if existing != 0 {
            let _ = SetForegroundWindow(HWND(existing as *mut _));
            return;
        }
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_HOTKEY_CLASS,
        };
        let _ = InitCommonControlsEx(&icc);
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("3zClickKeyFlipHotkey");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(hotkey_wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH((15 + 1) as usize as *mut _), // COLOR_BTNFACE + 1
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            ..Default::default()
        };
        RegisterClassW(&wc); // fails harmlessly if already registered
        let (w, h) = (400, 190);
        let x = (GetSystemMetrics(SM_CXSCREEN) - w) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - h) / 2;
        let title = wide(&tr("keyflip.dialog.title"));
        let Ok(win) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_DLGMODALFRAME,
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        HK_WIN.with(|c| c.set(win.0 as isize));
        const SS_RIGHT: u32 = 0x2;
        const BS_DEFPUSHBUTTON: u32 = 0x1;
        let align = if lang().is_rtl() { SS_RIGHT } else { 0 };
        child(win, w!("STATIC"), &tr("keyflip.dialog.prompt"), align, 0, (16, 14, 352, 20));
        child(win, w!("STATIC"), &tr("keyflip.dialog.win_note"), align, 0, (16, 34, 352, 20));
        let hk = child(
            win,
            w!("msctls_hotkey32"),
            "",
            WS_BORDER.0 | WS_TABSTOP.0,
            ID_HKCTRL,
            (16, 62, 352, 26),
        );
        child(
            win,
            w!("BUTTON"),
            &tr("keyflip.dialog.save"),
            BS_DEFPUSHBUTTON | WS_TABSTOP.0,
            ID_SAVE,
            (16, 104, 90, 30),
        );
        child(
            win,
            w!("BUTTON"),
            &tr("keyflip.dialog.cancel"),
            WS_TABSTOP.0,
            ID_CANCEL,
            (114, 104, 90, 30),
        );
        if let Some(cur) = with_state(|s| s.cfg.hotkey()) {
            let mut f = 0;
            for (on, bit) in [
                (cur.shift, HOTKEYF_SHIFT),
                (cur.ctrl, HOTKEYF_CONTROL),
                (cur.alt, HOTKEYF_ALT),
            ] {
                if on {
                    f |= bit;
                }
            }
            SendMessageW(hk, HKM_SETHOTKEY, Some(WPARAM(((f << 8) | (cur.vk & 0xFF)) as usize)), None);
        }
        let _ = SetForegroundWindow(win);
        let _ = SetFocus(Some(hk));
    }
}

fn save_hotkey_from(win: HWND) {
    let main = owner().unwrap_or(win);
    unsafe {
        let Ok(ctrl) = GetDlgItem(Some(win), ID_HKCTRL as i32) else {
            return;
        };
        let r = SendMessageW(ctrl, HKM_GETHOTKEY, None, None).0 as u32;
        let (vk, f) = (r & 0xFF, (r >> 8) & 0xFF);
        let picked = Hotkey {
            ctrl: f & HOTKEYF_CONTROL != 0,
            alt: f & HOTKEYF_ALT != 0,
            shift: f & HOTKEYF_SHIFT != 0,
            win: false,
            vk,
        };
        if vk == 0 {
            return msg_box(win, &tr("keyflip.dialog.press_first"));
        }
        // Same rules as 3zClick: nothing that would fire during normal typing.
        let h = match Hotkey::parse(&picked.to_string()) {
            Ok(h) => h,
            Err(e) => return msg_box(win, &e.message(lang())),
        };
        let Some(old) = with_state(|s| s.cfg.hotkey()) else { return };
        if !register_hotkey(main, h) {
            register_hotkey(main, old);
            return msg_box(win, &tr("keyflip.dialog.in_use"));
        }
        with_state(|s| {
            s.cfg.hotkey = h.to_string();
            let _ = Config::save_user_field(&s.user_cfg, "hotkey", s.cfg.hotkey.clone().into());
        });
        if let Some(w) = h.warning() {
            msg_box(
                win,
                &zclick_i18n::tf(lang(), "keyflip.dialog.saved_with_warning", &[("warning", &tr(w))]),
            );
        }
        let _ = DestroyWindow(win);
    }
}

unsafe extern "system" fn hotkey_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            match wp.0 & 0xFFFF {
                ID_SAVE => save_hotkey_from(hwnd),
                ID_CANCEL => {
                    let _ = DestroyWindow(hwnd);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            HK_WIN.with(|c| c.set(0));
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => {
            let paused = with_state(|s| s.cfg.paused).unwrap_or(true);
            if !paused && !BUSY.swap(true, Ordering::SeqCst) {
                // Snapshot on this thread (the hook's), then work on another so the hook never stalls.
                let word = with_state(|s| (!s.word.is_empty()).then(|| s.word.clone())).flatten();
                let arabic = unsafe {
                    let fg = GetForegroundWindow();
                    (GetKeyboardLayout(GetWindowThreadProcessId(fg, None)).0 as usize & 0xFFFF) == 0x0401
                };
                std::thread::spawn(move || {
                    fix(word, arabic);
                    BUSY.store(false, Ordering::SeqCst);
                });
            }
            LRESULT(0)
        }
        WM_CLEAR_WORD => {
            with_state(|s| s.word.clear());
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lp.0 as u32) & 0xFFFF;
            if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU || ev == WM_LBUTTONUP {
                show_menu(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            let nid = tray_data(hwnd);
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => {
            if with_state(|s| s.taskbar_created == msg && msg != 0).unwrap_or(false) {
                let paused = with_state(|s| s.cfg.paused).unwrap_or(false);
                add_tray(hwnd, paused);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
    }
}

/// Remembers the keys of the word being typed (memory only). Injected keys (ours) are ignored.
unsafe extern "system" fn keyboard_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    const LLKHF_INJECTED: u32 = 0x10;
    if code >= 0 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        let m = wp.0 as u32;
        if (m == WM_KEYDOWN || m == WM_SYSKEYDOWN) && k.flags.0 & LLKHF_INJECTED == 0 {
            let ctrl = held(VK_CONTROL);
            let alt = held(VK_MENU);
            let shift = held(VK_SHIFT);
            let win = held(VK_LWIN) || held(VK_RWIN);
            let fg = GetForegroundWindow().0 as isize;
            with_state(|s| {
                let hk = s.cfg.hotkey();
                if k.vkCode == hk.vk && ctrl == hk.ctrl && alt == hk.alt && shift == hk.shift && win == hk.win {
                    return; // our own shortcut must not end the word
                }
                if s.last_fg != fg {
                    s.word.clear();
                    s.last_fg = fg;
                }
                // Only real Shift counts: Caps Lock doesn't change Arabic letters.
                s.word.on_key(k.vkCode, shift, ctrl || alt || win);
            });
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

/// A click can move the caret, so the remembered word no longer sits before it.
unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code >= 0 && matches!(wp.0 as u32, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN) {
        with_state(|s| s.word.clear());
    }
    CallNextHookEx(None, code, wp, lp)
}

fn main() {
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\3zClickKeyFlip"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return;
        }
        let program_data = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
        let appdata = std::env::var("APPDATA").unwrap_or_default();
        let machine_cfg = PathBuf::from(program_data).join("3zClick").join("keyflip.json");
        let user_cfg = PathBuf::from(appdata).join("3zClick").join("keyflip.json");
        let cfg = Config::load(&machine_cfg, &user_cfg);
        set_lang(cfg.lang());
        if let Ok(dir) = std::env::var("LOCALAPPDATA") {
            let _ = std::fs::remove_file(PathBuf::from(dir).join("3zClick").join("keyflip.log"));
        }
        dlog(&format!(
            "start: hotkey={} paused={} lang={}",
            cfg.hotkey(),
            cfg.paused,
            lang().code()
        ));

        let hinst = GetModuleHandleW(None).unwrap_or_default();
        let class = w!("3zClickKeyFlip");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let Ok(hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("KeyFlip"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            return;
        };
        OWNER.store(hwnd.0 as isize, Ordering::SeqCst);
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        let (paused, hotkey) = (cfg.paused, cfg.hotkey());
        STATE.with(|s| {
            *s.borrow_mut() = Some(State {
                cfg,
                user_cfg,
                taskbar_created,
                word: WordBuffer::default(),
                last_fg: 0,
            })
        });
        add_tray(hwnd, paused);
        if !register_hotkey(hwnd, hotkey) {
            balloon(hwnd, &tr("keyflip.hotkey_in_use"));
        }
        let _kb = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), Some(hinst.into()), 0);
        let _mouse = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook), Some(hinst.into()), 0);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
