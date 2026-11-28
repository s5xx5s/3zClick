use crate::tweak::{dw, reg_tweak, Needs, Section, Target::*, Tweak, TweakInfo};

pub fn tweaks() -> Vec<Box<dyn Tweak>> {
    let s = Section::Updates;
    vec![
        reg_tweak(
            TweakInfo::new(
                "upd.no_auto_reboot",
                s,
                "منع إعادة التشغيل التلقائية بعد التحديث",
                "لا يعيد ويندوز تشغيل الجهاز وحده ما دمت مسجّل الدخول.",
                Needs::None,
            ),
            vec![dw(
                Machine,
                "SOFTWARE\\Policies\\Microsoft\\Windows\\WindowsUpdate\\AU",
                "NoAutoRebootWithLoggedOnUsers",
                1,
            )],
        ),
        reg_tweak(
            TweakInfo::new(
                "upd.defer_feature",
                s,
                "تأجيل التحديثات الكبيرة سنة",
                "يؤجل ترقيات ويندوز الكبيرة 365 يوماً. يعمل على نسخة Pro فقط.",
                Needs::None,
            ),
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
            TweakInfo::new(
                "upd.fast_startup_off",
                s,
                "إيقاف التشغيل السريع",
                "يجعل إيقاف التشغيل كاملاً، وهذا قد يحلّ مشاكل التعريفات والتحديثات العالقة.",
                Needs::Reboot,
            ),
            vec![dw(
                Machine,
                "SYSTEM\\CurrentControlSet\\Control\\Session Manager\\Power",
                "HiberbootEnabled",
                0,
            )],
        ),
    ]
}
