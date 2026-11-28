use super::ADV;
use crate::tweak::{dw, reg_tweak, sz, Needs, Section, Target::*, Tweak, TweakInfo};

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    let s = Section::Typing;
    vec![
        reg_tweak(
            TweakInfo::new(
                "type.clipboard",
                s,
                "تفعيل سجل الحافظة (Win+V)",
                "يحفظ آخر ما نسخته لتختار منه بالضغط على Win+V.",
                Needs::None,
            ),
            vec![dw(AllUsers, "Software\\Microsoft\\Clipboard", "EnableClipboardHistory", 1)],
        ),
        reg_tweak(
            TweakInfo::new(
                "type.sticky",
                s,
                "إيقاف نافذة مفاتيح التثبيت",
                "يمنع ظهور نافذة مفاتيح التثبيت عند ضغط Shift خمس مرات.",
                Needs::Logoff,
            ),
            vec![
                sz(AllUsers, "Control Panel\\Accessibility\\StickyKeys", "Flags", "506"),
                sz(AllUsers, "Control Panel\\Accessibility\\ToggleKeys", "Flags", "58"),
                sz(AllUsers, "Control Panel\\Accessibility\\Keyboard Response", "Flags", "122"),
            ],
        ),
        reg_tweak(
            TweakInfo::new(
                "type.mouse_accel",
                s,
                "إيقاف تسارع الماوس",
                "يتحرك المؤشر بنفس سرعة حركة يدك دائماً.",
                Needs::Logoff,
            ),
            vec![
                sz(AllUsers, "Control Panel\\Mouse", "MouseSpeed", "0"),
                sz(AllUsers, "Control Panel\\Mouse", "MouseThreshold1", "0"),
                sz(AllUsers, "Control Panel\\Mouse", "MouseThreshold2", "0"),
            ],
        ),
        reg_tweak(
            TweakInfo::new(
                "region.seconds",
                Section::Region,
                "إظهار الثواني في الساعة",
                "يعرض الثواني في ساعة شريط المهام.",
                Needs::None,
            )
            .min_build(22000),
            vec![dw(AllUsers, ADV, "ShowSecondsInSystemClock", 1)],
        ),
    ]
}
