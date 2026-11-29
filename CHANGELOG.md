# Changelog

## 1.0.3 — 2026-11-29

- Removing preinstalled apps skips apps Windows marks as part of the system.
- Tips (Microsoft.Getstarted) is no longer in the default removal list: current Windows 11 restores it.
- When no app could be removed, the run shows one clear message, and Windows' reason goes to the log.

## 1.0.2 — 2026-11-29

- Registry writes ask only for read and write access, so settings such as *Hide Widgets* work on PCs
  where those keys allow changing values but not permissions.
- A refused registry write now names the key and the likely cause, in Arabic or English.
- App-removal notes are grouped into one line per kind, and long notes stay inside the results window.

## 1.0.1 — 2026-11-28

- Warnings found at start (user hives left open, undo data problems) now switch language with the app.
- Removing an app from the list names the app itself, such as "VLC", instead of its install title.
- CI and release workflows use actions that run on Node 24.

## 1.0.0 — 2026-11-28

First public release.

- Arabic and English interface that follows the Windows language, with a switch in the sidebar.
- 40+ settings in nine sections, applied to every account, each with its own undo.
- Search winget and the Microsoft Store from the Apps section and add apps with one click.
- Regional format chosen from a list; Hijri calendar and Arabic digits for Arabic formats.
- KeyFlip: fix text typed in the wrong keyboard layout with a shortcut (default Ctrl+Shift+Space),
  with its own Arabic and English tray menu.
- Right Alt+Shift fix for Windows update KB5070311.
