//! Works around the Windows 11 bug (since KB5070311) where Right Alt acts as AltGr with the Arabic
//! layout, so Right Alt+Shift only switches one way. Remaps Right Alt to Left Alt with a Scancode Map.
use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::tweak::{Applied, Needs, Params, Section, Tweak, TweakInfo};
use crate::undo::set_value;

pub const KEY: &str = "SYSTEM\\CurrentControlSet\\Control\\Keyboard Layout";
pub const VALUE: &str = "Scancode Map";
/// Right Alt (E0 38) becomes Left Alt (00 38). Each entry is a u32: low word = new key, high word = original key.
pub const RALT_TO_LALT: u32 = 0xE038_0038;
const RALT: u16 = 0xE038;

/// Adds the Right Alt → Left Alt entry to an existing Scancode Map, keeping every other remap.
/// `Ok(None)` = already present. A different remap of Right Alt is replaced.
pub fn merge_scancode_map(existing: Option<&[u8]>) -> Result<Option<Vec<u8>>, String> {
    let (header, mut entries) = match existing.filter(|b| !b.is_empty()) {
        None => (vec![0u8; 8], vec![]),
        Some(b) => {
            let (header, entries) = parse(b)?;
            if entries.contains(&RALT_TO_LALT) {
                return Ok(None);
            }
            (header, entries)
        }
    };
    entries.retain(|e| (e >> 16) as u16 != RALT);
    entries.push(RALT_TO_LALT);
    let mut out = header;
    out.extend_from_slice(&((entries.len() + 1) as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.to_le_bytes());
    }
    out.extend_from_slice(&[0, 0, 0, 0]);
    Ok(Some(out))
}

/// Header (version + flags) and the mapping entries, without the null terminator.
fn parse(b: &[u8]) -> Result<(Vec<u8>, Vec<u32>), String> {
    let word = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    if b.len() < 16 {
        return Err("قصيرة جداً".into());
    }
    let count = word(8) as usize;
    if count == 0 || b.len() != 12 + 4 * count || word(b.len() - 4) != 0 {
        return Err("عدد المدخلات لا يطابق حجمها".into());
    }
    Ok((b[..8].to_vec(), (0..count - 1).map(|i| word(12 + 4 * i)).collect()))
}

fn current(ctx: &Ctx) -> anyhow::Result<Option<Vec<u8>>> {
    match ctx.reg.get(&ctx.key(&RegLoc::machine(KEY))?, VALUE)? {
        None => Ok(None),
        Some(RegData::Binary(b)) => Ok(Some(b)),
        Some(_) => anyhow::bail!("قيمة Scancode Map الحالية من نوع غير متوقع، لم يُغيَّر شيء"),
    }
}

pub struct RightAltFix;

impl Tweak for RightAltFix {
    fn info(&self) -> TweakInfo {
        TweakInfo::new(
            "lang.right_alt_fix",
            Section::Language,
            "إصلاح Alt+Shift من الجهة اليمنى",
            "منذ تحديث ويندوز KB5070311 صار Alt+Shift من الجهة اليمنى يحوّل للعربية فقط. هذا الإصلاح يجعل Alt الأيمن يعمل مثل الأيسر فيبدّل بين اللغتين. يحتاج إعادة تشغيل.",
            Needs::Reboot,
        )
    }
    fn apply(&self, ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
        let existing = current(ctx)?;
        match merge_scancode_map(existing.as_deref()) {
            Ok(None) => out.skipped = Some("مطبّق مسبقاً".into()),
            Ok(Some(map)) => set_value(ctx, &RegLoc::machine(KEY), VALUE, RegData::Binary(map), &mut out.undo)?,
            Err(e) => anyhow::bail!("قيمة Scancode Map الحالية غير صالحة ({e})، لم يُغيَّر شيء"),
        }
        Ok(())
    }
    fn is_applied(&self, ctx: &Ctx) -> anyhow::Result<Option<bool>> {
        Ok(Some(match current(ctx)? {
            Some(b) => matches!(merge_scancode_map(Some(&b)), Ok(None)),
            None => false,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::undo::replay;

    /// The exact value from the Microsoft Q&A answers.
    const ARTICLE: [u8; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0x38, 0, 0x38, 0xE0, 0, 0, 0, 0];
    const CAPS_TO_CTRL: [u8; 20] = [0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0x1D, 0, 0x3A, 0, 0, 0, 0, 0];

    #[test]
    fn fresh_map_matches_the_published_fix() {
        assert_eq!(merge_scancode_map(None).unwrap().unwrap(), ARTICLE.to_vec());
    }

    #[test]
    fn already_present_is_left_alone() {
        assert_eq!(merge_scancode_map(Some(&ARTICLE)).unwrap(), None);
    }

    #[test]
    fn keeps_other_remaps() {
        let m = merge_scancode_map(Some(&CAPS_TO_CTRL)).unwrap().unwrap();
        assert_eq!(
            m,
            vec![0, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0x1D, 0, 0x3A, 0, 0x38, 0, 0x38, 0xE0, 0, 0, 0, 0]
        );
    }

    #[test]
    fn replaces_a_different_right_alt_remap() {
        // Right Alt -> Right Ctrl (E0 1D)
        let other = [0, 0, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0x1D, 0xE0, 0x38, 0xE0, 0, 0, 0, 0];
        assert_eq!(merge_scancode_map(Some(&other)).unwrap().unwrap(), ARTICLE.to_vec());
    }

    #[test]
    fn malformed_map_is_an_error() {
        assert!(merge_scancode_map(Some(&[1, 2, 3])).is_err());
        assert!(merge_scancode_map(Some(&[0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 0, 0, 0])).is_err());
    }

    #[test]
    fn apply_and_undo_restore_the_exact_previous_map() {
        let (ctx, f) = fake();
        let k = KeyPath::hklm(KEY);
        f.reg.set(&k, VALUE, &RegData::Binary(CAPS_TO_CTRL.to_vec())).unwrap();
        assert_eq!(RightAltFix.is_applied(&ctx).unwrap(), Some(false));
        let mut a = Applied::default();
        RightAltFix.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert_eq!(RightAltFix.is_applied(&ctx).unwrap(), Some(true));
        assert!(replay(&ctx, &a.undo).is_empty());
        assert_eq!(f.reg.get(&k, VALUE).unwrap(), Some(RegData::Binary(CAPS_TO_CTRL.to_vec())));
    }

    #[test]
    fn already_applied_is_skipped() {
        let (ctx, f) = fake();
        f.reg
            .set(&KeyPath::hklm(KEY), VALUE, &RegData::Binary(ARTICLE.to_vec()))
            .unwrap();
        let mut a = Applied::default();
        RightAltFix.apply(&ctx, &Params::new(), &mut a).unwrap();
        assert!(a.skipped.is_some());
        assert!(a.undo.is_empty());
    }
}
