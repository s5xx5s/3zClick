use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use crate::store::UndoStore;
use crate::tweak::Text;

pub const SR_KEY: &str = "SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\SystemRestore";

/// Creates a restore point, turning System Protection on for the system drive if needed.
/// Returns Arabic notes for the report.
pub fn create_restore_point(ctx: &Ctx, store: &mut UndoStore) -> anyhow::Result<Vec<String>> {
    let mut notes = Vec::new();
    let mut undo = Vec::new();
    // Windows allows one restore point per 24h by default; 0 lifts that limit.
    crate::undo::set_value(
        ctx,
        &RegLoc::machine(SR_KEY),
        "SystemRestorePointCreationFrequency",
        RegData::Dword(0),
        &mut undo,
    )?;
    store.merge("_restore", &Text::new("undo.restore_frequency"), undo);
    store.save()?;
    let enabled = matches!(
        ctx.reg.get(&ctx.key(&RegLoc::machine(SR_KEY))?, "RPSessionInterval")?,
        Some(RegData::Dword(1))
    );
    if !enabled {
        crate::runner::ps_ok(ctx, "Enable-ComputerRestore -Drive \"$env:SystemDrive\\\"")?;
        notes.push(ctx.t("note.protection_enabled"));
    }
    crate::runner::ps_ok(
        ctx,
        "Checkpoint-Computer -Description '3zClick' -RestorePointType MODIFY_SETTINGS",
    )?;
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};
    use crate::runner::Output;

    #[test]
    fn sets_frequency_and_records_undo() {
        let (ctx, f) = fake();
        f.reg
            .set(&KeyPath::hklm(SR_KEY), "RPSessionInterval", &RegData::Dword(1))
            .unwrap();
        let mut s = UndoStore::empty(&ctx.data_dir.join("undo.json"), None, ctx.lang);
        let notes = create_restore_point(&ctx, &mut s).unwrap();
        assert!(notes.is_empty());
        assert_eq!(
            f.reg
                .get(&KeyPath::hklm(SR_KEY), "SystemRestorePointCreationFrequency")
                .unwrap(),
            Some(RegData::Dword(0))
        );
        assert!(s.get("_restore").is_some());
        let lines = f.run.lines();
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("Checkpoint-Computer"));
    }

    #[test]
    fn enables_protection_when_off() {
        let (ctx, f) = fake();
        f.reg
            .set(&KeyPath::hklm(SR_KEY), "RPSessionInterval", &RegData::Dword(0))
            .unwrap();
        let mut s = UndoStore::empty(&ctx.data_dir.join("undo.json"), None, ctx.lang);
        let notes = create_restore_point(&ctx, &mut s).unwrap();
        assert_eq!(notes, vec![zclick_i18n::t(zclick_i18n::Lang::Ar, "note.protection_enabled")]);
        let lines = f.run.lines();
        assert!(lines[0].contains("Enable-ComputerRestore"));
        assert!(lines[1].contains("Checkpoint-Computer"));
    }

    #[test]
    fn checkpoint_failure_is_error() {
        let (ctx, f) = fake();
        f.reg
            .set(&KeyPath::hklm(SR_KEY), "RPSessionInterval", &RegData::Dword(1))
            .unwrap();
        f.run
            .on("Checkpoint-Computer", Output::fail(1, "The service cannot be started"));
        let mut s = UndoStore::empty(&ctx.data_dir.join("undo.json"), None, ctx.lang);
        let e = create_restore_point(&ctx, &mut s).unwrap_err();
        assert!(e.to_string().contains("service cannot be started"));
    }
}
