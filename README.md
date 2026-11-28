# 3zClick

[![CI](https://github.com/s5xx5s/3zClick/actions/workflows/ci.yml/badge.svg)](https://github.com/s5xx5s/3zClick/actions/workflows/ci.yml)

**[العربية](README.ar.md)** · English

Set up a fresh Windows 10 or 11 PC from one window: keyboard and language, appearance, apps,
privacy, performance, region and updates. Every change can be undone, and a restore point is
created before each run. The interface is in Arabic and English.

![3zClick](docs/screenshot.jpg)

## Download

1. Download `3zClick-vX.Y.Z-x64.zip` from [Releases](https://github.com/s5xx5s/3zClick/releases/latest).
2. Unzip it anywhere, for example on a USB stick, and run `3zClick.exe`. Windows asks for administrator approval.
3. The program is not signed, so the first run on each PC may show *Windows protected your PC*.
   Click **More info**, then **Run anyway**.

WebView2 is needed and is already part of Windows 11 and most Windows 10 PCs. If it is missing,
3zClick opens its download page, or you can put `MicrosoftEdgeWebview2Setup.exe` in `assets\webview2`.

## What it does

| Section | Examples |
| --- | --- |
| Language & keyboard | Add the Arabic keyboard, the language switch shortcut, the right Alt+Shift fix, KeyFlip |
| Appearance | Dark mode, file extensions, the classic context menu, taskbar alignment |
| Apps | Install apps with winget or the Microsoft Store, and search for more inside the program |
| Cleanup & privacy | Remove preinstalled apps, reduce telemetry, turn off ads, Bing results and Copilot |
| Performance & network | High performance power plan, hibernation, DNS |
| Region & time | Regional format, Hijri calendar and Arabic digits for Arabic formats, time zone |
| From the tool folder | Wi-Fi networks, fonts and a wallpaper kept next to the program |
| Updates | No automatic restart, delay feature updates, turn off Fast Startup |

Settings apply to every account on the PC and to accounts created later. Some need a sign-out or a
restart, and the report says which.

- **Save choices** keeps your selection in `config\profile.json`; **Run my saved settings** applies it on the next PC.
- To try without changing the PC, run `3zClick.exe --dry-run`: what would happen is written to `logs` instead.

## Adding apps

Open **Apps**, type a name in the search box and click **Add**. The app joins the list in
`config\apps.json` and can be ticked like any other setting. The **×** on an app removes it from the
list without uninstalling it.

You can also edit `config\apps.json` by hand. An installer kept in the tool folder works too:

```json
{ "id": "Example", "name": "Example", "source": "local", "file": "assets\\installers\\example.msi" }
```

`.msi` files install silently; for an `.exe`, add `"args"` with its silent-install switches.

## KeyFlip

Text typed in the wrong keyboard layout, such as `high` instead of `اهلا`, is fixed with a shortcut.
Turn on **Fix wrong-layout text with a shortcut** in *Language & keyboard*, then:

- select the text and press the shortcut (default **Ctrl+Shift+Space**), or press it right after typing a word;
- the text is retyped in the other layout and the keyboard switches with it;
- the tray icon lets you pause it, change the shortcut and pick its language.

The letter `لا` becomes `b` when converting to English.

## Right Alt+Shift

Since Windows update KB5070311, right Alt with Arabic acts as AltGr, so right Alt+Shift only switches
to Arabic. **Fix right Alt+Shift** maps right Alt to left Alt (the `Scancode Map` registry value), so
both sides switch both ways. It needs a restart and can be undone.

## Undo

Undo data is kept on the PC in `C:\ProgramData\3zClick\undo.json`, with a copy next to the program in
`backups\<PC name>\undo.json`. The **Undo** page reverts one setting or all of them. Repairs and
temporary-file cleanup cannot be undone.

## Files next to the program

| Folder | Contents |
| --- | --- |
| `config\` | `apps.json` (app list), `bloat.json` (apps removed by *Cleanup*), `settings.json` (language), `profile.json` (saved choices) |
| `assets\fonts\` | Fonts to install (`.ttf`, `.otf`, `.ttc`) |
| `assets\wallpaper\` | The wallpaper; the first image in alphabetical order is used |
| `assets\wifi\` | Exported Wi-Fi networks. Passwords are stored as plain text, so keep the folder safe |
| `assets\installers\` | Installers for apps that are not in winget |
| `assets\webview2\` | Optional WebView2 installer for PCs without it |
| `logs\` | A log of every run |

## Languages

The interface follows the Windows display language, and the button at the bottom of the sidebar
switches it. All text lives in [`locales/ar.json`](locales/ar.json) and [`locales/en.json`](locales/en.json).

## Building from source

Requires Windows and the stable Rust toolchain.

```powershell
cargo test --workspace
.\packaging\package.ps1 -Version v1.0.0   # builds dist\3zClick-v1.0.0-x64.zip
```

| Crate | Purpose |
| --- | --- |
| `crates/core` | Tweaks, undo, user hives, app search |
| `crates/app` | The Tauri window (`3zClick.exe`) |
| `crates/keyflip` | The KeyFlip tray program and layout conversion |
| `crates/i18n` | Arabic and English text |
| `crates/cli` | A console harness for development |

See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
