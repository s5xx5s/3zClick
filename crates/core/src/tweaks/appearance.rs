//! Look and feel: theme, File Explorer and taskbar.

use super::ADV;
use crate::tweak::{dw, reg_tweak, sz, Needs, Section, Target::*, Tweak, TweakInfo};

const S: Section = Section::Appearance;

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
    vec![
        reg_tweak(
            TweakInfo::new("look.dark", S, Needs::None),
            vec![
                dw(AllUsers, PERSONALIZE, "AppsUseLightTheme", 0),
                dw(AllUsers, PERSONALIZE, "SystemUsesLightTheme", 0),
            ],
        ),
        reg_tweak(
            TweakInfo::new("look.extensions", S, Needs::None),
            vec![dw(AllUsers, ADV, "HideFileExt", 0)],
        ),
        reg_tweak(
            TweakInfo::new("look.hidden", S, Needs::None),
            vec![dw(AllUsers, ADV, "Hidden", 1)],
        ),
        // An empty InprocServer32 for this CLSID makes Explorer fall back to the classic context menu.
        reg_tweak(
            TweakInfo::new("look.classic_menu", S, Needs::Logoff).min_build(22000),
            vec![sz(
                AllUsers,
                "Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\\InprocServer32",
                "",
                "",
            )],
        ),
        reg_tweak(
            TweakInfo::new("look.taskbar_left", S, Needs::None).min_build(22000),
            vec![dw(AllUsers, ADV, "TaskbarAl", 0)],
        ),
        // Policy keys: the per-user TaskbarDa value is write-protected on current Windows 11 builds.
        reg_tweak(
            TweakInfo::new("look.hide_widgets", S, Needs::Logoff),
            vec![
                dw(Machine, "SOFTWARE\\Policies\\Microsoft\\Dsh", "AllowNewsAndInterests", 0),
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\Windows Feeds",
                    "EnableFeeds",
                    0,
                ),
            ],
        ),
        reg_tweak(
            TweakInfo::new("look.hide_taskview", S, Needs::None),
            vec![dw(AllUsers, ADV, "ShowTaskViewButton", 0)],
        ),
        reg_tweak(
            TweakInfo::new("look.hide_search", S, Needs::None),
            vec![dw(
                AllUsers,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Search",
                "SearchboxTaskbarMode",
                0,
            )],
        ),
        reg_tweak(
            TweakInfo::new("look.explorer_thispc", S, Needs::None),
            vec![dw(AllUsers, ADV, "LaunchTo", 1)],
        ),
        reg_tweak(
            TweakInfo::new("look.desktop_thispc", S, Needs::Logoff),
            vec![dw(
                AllUsers,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel",
                "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                0,
            )],
        ),
    ]
}
