use crate::tweak::{dw, reg_tweak, sz, Needs, Section, Target::*, Tweak, TweakInfo};

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    let s = Section::Typing;
    vec![
        reg_tweak(
            TweakInfo::new("type.clipboard", s, Needs::None),
            vec![dw(AllUsers, "Software\\Microsoft\\Clipboard", "EnableClipboardHistory", 1)],
        ),
        reg_tweak(
            TweakInfo::new("type.sticky", s, Needs::Logoff),
            vec![
                sz(AllUsers, "Control Panel\\Accessibility\\StickyKeys", "Flags", "506"),
                sz(AllUsers, "Control Panel\\Accessibility\\ToggleKeys", "Flags", "58"),
                sz(AllUsers, "Control Panel\\Accessibility\\Keyboard Response", "Flags", "122"),
            ],
        ),
        reg_tweak(
            TweakInfo::new("type.mouse_accel", s, Needs::Logoff),
            vec![
                sz(AllUsers, "Control Panel\\Mouse", "MouseSpeed", "0"),
                sz(AllUsers, "Control Panel\\Mouse", "MouseThreshold1", "0"),
                sz(AllUsers, "Control Panel\\Mouse", "MouseThreshold2", "0"),
            ],
        ),
    ]
}
