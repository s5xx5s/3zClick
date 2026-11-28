use crate::tweak::{dw, reg_tweak, Needs, Section, Target::*, Tweak, TweakInfo};

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    let s = Section::Updates;
    vec![
        reg_tweak(
            TweakInfo::new("upd.no_auto_reboot", s, Needs::None),
            vec![dw(
                Machine,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU",
                "NoAutoRebootWithLoggedOnUsers",
                1,
            )],
        ),
        reg_tweak(
            TweakInfo::new("upd.defer_feature", s, Needs::None),
            vec![
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                    "DeferFeatureUpdates",
                    1,
                ),
                dw(
                    Machine,
                    "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate",
                    "DeferFeatureUpdatesPeriodInDays",
                    365,
                ),
            ],
        ),
        reg_tweak(
            TweakInfo::new("upd.fast_startup_off", s, Needs::Reboot),
            vec![dw(
                Machine,
                "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power",
                "HiberbootEnabled",
                0,
            )],
        ),
    ]
}
