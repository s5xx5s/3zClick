use super::ADV;
use crate::tweak::{dw, reg_tweak, sz, Needs, Section, Target::*, Tweak, TweakInfo};

const S: Section = Section::Appearance;

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    vec![
        reg_tweak(
            TweakInfo::new(
                "look.dark",
                S,
                "الوضع الداكن",
                "يجعل ويندوز والتطبيقات باللون الداكن.",
                Needs::None,
            ),
            vec![
                dw(
                    AllUsers,
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                    "AppsUseLightTheme",
                    0,
                ),
                dw(
                    AllUsers,
                    "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize",
                    "SystemUsesLightTheme",
                    0,
                ),
            ],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.extensions",
                S,
                "إظهار امتدادات الملفات",
                "يظهر نوع الملف في اسمه، مثل .exe و.pdf.",
                Needs::None,
            ),
            vec![dw(AllUsers, ADV, "HideFileExt", 0)],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.hidden",
                S,
                "إظهار الملفات المخفية",
                "يظهر الملفات والمجلدات المخفية في المستكشف.",
                Needs::None,
            ),
            vec![dw(AllUsers, ADV, "Hidden", 1)],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.classic_menu",
                S,
                "قائمة النقر اليمين القديمة",
                "يرجع قائمة النقر اليمين الكاملة بدل قائمة ويندوز 11 المختصرة.",
                Needs::Logoff,
            )
            .min_build(22000),
            vec![sz(
                AllUsers,
                "Software\\Classes\\CLSID\\{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}\\InprocServer32",
                "",
                "",
            )],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.taskbar_left",
                S,
                "محاذاة شريط المهام لليسار",
                "ينقل زر ابدأ والأيقونات إلى طرف الشاشة.",
                Needs::None,
            )
            .min_build(22000),
            vec![dw(AllUsers, ADV, "TaskbarAl", 0)],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.hide_widgets",
                S,
                "إخفاء الأدوات (Widgets)",
                "يزيل زر الأخبار والطقس من شريط المهام.",
                Needs::Logoff,
            ),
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
            TweakInfo::new(
                "look.hide_taskview",
                S,
                "إخفاء زر عرض المهام",
                "يزيل زر عرض المهام من شريط المهام.",
                Needs::None,
            ),
            vec![dw(AllUsers, ADV, "ShowTaskViewButton", 0)],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.hide_search",
                S,
                "إخفاء مربع البحث",
                "يزيل مربع البحث من شريط المهام، ويبقى البحث من زر ابدأ.",
                Needs::None,
            ),
            vec![dw(
                AllUsers,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Search",
                "SearchboxTaskbarMode",
                0,
            )],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.explorer_thispc",
                S,
                "فتح المستكشف على \"هذا الكمبيوتر\"",
                "يفتح مستكشف الملفات على الأقراص مباشرة.",
                Needs::None,
            ),
            vec![dw(AllUsers, ADV, "LaunchTo", 1)],
        ),
        reg_tweak(
            TweakInfo::new(
                "look.desktop_thispc",
                S,
                "أيقونة \"هذا الكمبيوتر\" على سطح المكتب",
                "يضع أيقونة هذا الكمبيوتر على سطح المكتب.",
                Needs::Logoff,
            ),
            vec![dw(
                AllUsers,
                "Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\HideDesktopIcons\\NewStartPanel",
                "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
                0,
            )],
        ),
    ]
}
