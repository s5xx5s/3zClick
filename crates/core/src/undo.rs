use crate::ctx::{Ctx, RegLoc};
use crate::registry::RegData;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind")]
pub enum UndoRecord {
    RegValue {
        loc: RegLoc,
        name: String,
        previous: Option<RegData>,
    },
    RegKeyCreated {
        loc: RegLoc,
    },
    Command {
        program: String,
        args: Vec<String>,
        ignore_failure: bool,
    },
    FileCreated {
        path: PathBuf,
    },
    FileWritten {
        path: PathBuf,
        previous: Option<String>,
    },
    FontAdded {
        path: PathBuf,
    },
    WallpaperSet {
        previous: String,
    },
}

impl UndoRecord {
    pub fn cmd(program: &str, args: &[&str]) -> Self {
        UndoRecord::Command {
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            ignore_failure: false,
        }
    }
    pub fn cmd_lenient(program: &str, args: &[&str]) -> Self {
        UndoRecord::Command {
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            ignore_failure: true,
        }
    }
}

/// Writes a registry value, first recording how to undo it.
pub fn set_value(ctx: &Ctx, loc: &RegLoc, name: &str, d: RegData, undo: &mut Vec<UndoRecord>) -> anyhow::Result<()> {
    let key = ctx.key(loc)?;
    let comps: Vec<&str> = loc.path.trim_matches('\\').split('\\').filter(|c| !c.is_empty()).collect();
    // One record per key level we create, shallowest first, so undo removes them deepest first
    // and only while they are empty: values that others add later survive.
    let mut created_any = false;
    for i in 1..=comps.len() {
        let prefix = comps[..i].join("\\");
        if created_any || !ctx.reg.key_exists(&ctx.key(&loc.with_path(prefix.clone()))?)? {
            created_any = true;
            undo.push(UndoRecord::RegKeyCreated {
                loc: loc.with_path(prefix),
            });
        }
    }
    let previous = if created_any { None } else { ctx.reg.get(&key, name)? };
    undo.push(UndoRecord::RegValue {
        loc: loc.clone(),
        name: name.into(),
        previous,
    });
    ctx.reg.set(&key, name, &d).map_err(|e| access_error(ctx, &key, e))?;
    if !ctx.dry_run {
        ctx.log(&format!("REG {:?}\\{} [{}] = {:?}", key.hive, key.path, name, d));
    }
    Ok(())
}

/// Explains a refused registry write in the user's language; other errors pass through.
fn access_error(ctx: &Ctx, key: &crate::registry::KeyPath, e: anyhow::Error) -> anyhow::Error {
    let denied = e
        .downcast_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::PermissionDenied);
    if denied {
        anyhow::anyhow!(ctx.tf("err.registry_denied", &[("key", &key.to_string())]))
    } else {
        e
    }
}

/// `set_value`, skipped when the value already equals `d`.
pub fn set_if_diff(ctx: &Ctx, loc: &RegLoc, name: &str, d: RegData, undo: &mut Vec<UndoRecord>) -> anyhow::Result<()> {
    if ctx.reg.get(&ctx.key(loc)?, name)? == Some(d.clone()) {
        return Ok(());
    }
    set_value(ctx, loc, name, d, undo)
}

/// Undoes records in reverse order. Returns the records that failed.
pub fn replay(ctx: &Ctx, records: &[UndoRecord]) -> Vec<(UndoRecord, anyhow::Error)> {
    let mut failed = Vec::new();
    for r in records.iter().rev() {
        if let Err(e) = undo_one(ctx, r) {
            ctx.log(&format!("UNDO FAILED {r:?}: {e}"));
            failed.push((r.clone(), e));
        }
    }
    failed
}

fn remove_if_exists(p: &std::path::Path) -> anyhow::Result<()> {
    match std::fs::remove_file(p) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

fn undo_one(ctx: &Ctx, r: &UndoRecord) -> anyhow::Result<()> {
    match r {
        UndoRecord::RegValue { loc, name, previous } => {
            let k = ctx.key(loc)?;
            match previous {
                Some(d) => ctx.reg.set(&k, name, d),
                None => ctx.reg.delete_value(&k, name),
            }
        }
        UndoRecord::RegKeyCreated { loc } => ctx.reg.delete_key_if_empty(&ctx.key(loc)?),
        UndoRecord::Command {
            program,
            args,
            ignore_failure,
        } => {
            let out = ctx.run.run(program, args)?;
            if out.code != 0 && !ignore_failure {
                anyhow::bail!(ctx.tf(
                    "err.command_failed",
                    &[
                        ("command", &crate::runner::joined(program, args)),
                        ("code", &out.code.to_string()),
                        ("message", out.stderr.trim()),
                    ],
                ));
            }
            Ok(())
        }
        UndoRecord::FileCreated { path } => remove_if_exists(path),
        UndoRecord::FileWritten { path, previous } => match previous {
            Some(s) => Ok(std::fs::write(path, s)?),
            None => remove_if_exists(path),
        },
        UndoRecord::FontAdded { path } => {
            let _ = ctx.native.remove_font(path);
            remove_if_exists(path)
        }
        UndoRecord::WallpaperSet { previous } => ctx.native.set_wallpaper(previous),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, Registry};

    #[test]
    fn refused_write_names_the_key_in_the_users_language() {
        let (ctx, f) = fake();
        let path = r"SOFTWARE\Policies\Microsoft\Dsh";
        f.reg.lock_key(&KeyPath::hklm(path));
        let mut undo = vec![];
        let e = set_value(&ctx, &RegLoc::machine(path), "x", RegData::Dword(0), &mut undo).unwrap_err();
        let key = format!(r"HKLM\{path}");
        assert_eq!(e.to_string(), ctx.tf("err.registry_denied", &[("key", &key)]));
    }

    #[test]
    fn set_value_records_previous_value() {
        let (ctx, f) = fake();
        f.reg.set(&KeyPath::hklm("A\\B"), "x", &RegData::Dword(1)).unwrap();
        let mut undo = vec![];
        set_value(&ctx, &RegLoc::machine("A\\B"), "x", RegData::Dword(0), &mut undo).unwrap();
        assert_eq!(f.reg.get(&KeyPath::hklm("A\\B"), "x").unwrap(), Some(RegData::Dword(0)));
        assert_eq!(
            undo,
            vec![UndoRecord::RegValue {
                loc: RegLoc::machine("A\\B"),
                name: "x".into(),
                previous: Some(RegData::Dword(1))
            }]
        );
        assert!(replay(&ctx, &undo).is_empty());
        assert_eq!(f.reg.get(&KeyPath::hklm("A\\B"), "x").unwrap(), Some(RegData::Dword(1)));
    }

    #[test]
    fn set_value_records_each_created_key_and_replay_removes_them() {
        let (ctx, f) = fake();
        f.reg.create_key(&KeyPath::hklm("A"));
        let mut undo = vec![];
        set_value(&ctx, &RegLoc::machine("A\\B\\C"), "v", RegData::Sz("1".into()), &mut undo).unwrap();
        assert_eq!(
            undo,
            vec![
                UndoRecord::RegKeyCreated {
                    loc: RegLoc::machine("A\\B")
                },
                UndoRecord::RegKeyCreated {
                    loc: RegLoc::machine("A\\B\\C")
                },
                UndoRecord::RegValue {
                    loc: RegLoc::machine("A\\B\\C"),
                    name: "v".into(),
                    previous: None
                },
            ]
        );
        assert!(replay(&ctx, &undo).is_empty());
        assert!(!f.reg.key_exists(&KeyPath::hklm("A\\B")).unwrap());
        assert!(f.reg.key_exists(&KeyPath::hklm("A")).unwrap());
    }

    #[test]
    fn undo_keeps_values_others_put_in_a_created_key() {
        let (ctx, f) = fake();
        f.reg.create_key(&KeyPath::hklm("SOFTWARE\\Policies"));
        let (mut a, mut b) = (vec![], vec![]);
        set_value(
            &ctx,
            &RegLoc::machine("SOFTWARE\\Policies\\WU\\AU"),
            "NoAutoReboot",
            RegData::Dword(1),
            &mut a,
        )
        .unwrap();
        set_value(
            &ctx,
            &RegLoc::machine("SOFTWARE\\Policies\\WU"),
            "Defer",
            RegData::Dword(1),
            &mut b,
        )
        .unwrap();
        // Windows later writes its own value into the key we created
        f.reg
            .set(&KeyPath::hklm("SOFTWARE\\Policies\\WU\\AU"), "WindowsOwn", &RegData::Dword(7))
            .unwrap();
        assert!(replay(&ctx, &a).is_empty());
        assert_eq!(
            f.reg.get(&KeyPath::hklm("SOFTWARE\\Policies\\WU"), "Defer").unwrap(),
            Some(RegData::Dword(1))
        );
        assert_eq!(
            f.reg.get(&KeyPath::hklm("SOFTWARE\\Policies\\WU\\AU"), "WindowsOwn").unwrap(),
            Some(RegData::Dword(7))
        );
        assert_eq!(
            f.reg
                .get(&KeyPath::hklm("SOFTWARE\\Policies\\WU\\AU"), "NoAutoReboot")
                .unwrap(),
            None
        );
        f.reg
            .delete_value(&KeyPath::hklm("SOFTWARE\\Policies\\WU\\AU"), "WindowsOwn")
            .unwrap();
        assert!(replay(&ctx, &b).is_empty());
        assert_eq!(f.reg.get(&KeyPath::hklm("SOFTWARE\\Policies\\WU"), "Defer").unwrap(), None);
    }

    #[test]
    fn delete_key_if_empty_only_removes_empty_keys() {
        let (_ctx, f) = fake();
        f.reg.set(&KeyPath::hklm("X\\Y"), "v", &RegData::Dword(1)).unwrap();
        f.reg.delete_key_if_empty(&KeyPath::hklm("X")).unwrap();
        f.reg.delete_key_if_empty(&KeyPath::hklm("X\\Y")).unwrap();
        assert!(f.reg.key_exists(&KeyPath::hklm("X\\Y")).unwrap());
        f.reg.delete_value(&KeyPath::hklm("X\\Y"), "v").unwrap();
        f.reg.delete_key_if_empty(&KeyPath::hklm("X\\Y")).unwrap();
        assert!(!f.reg.key_exists(&KeyPath::hklm("X\\Y")).unwrap());
        assert!(f.reg.key_exists(&KeyPath::hklm("X")).unwrap());
    }

    #[test]
    fn replay_absent_previous_deletes_value() {
        let (ctx, f) = fake();
        f.reg.create_key(&KeyPath::hklm("A"));
        let mut undo = vec![];
        set_value(&ctx, &RegLoc::machine("A"), "v", RegData::Dword(3), &mut undo).unwrap();
        assert!(replay(&ctx, &undo).is_empty());
        assert_eq!(f.reg.get(&KeyPath::hklm("A"), "v").unwrap(), None);
        assert!(f.reg.key_exists(&KeyPath::hklm("A")).unwrap());
    }

    #[test]
    fn replay_runs_in_reverse_order_and_reports_failed_commands() {
        let (ctx, f) = fake();
        f.run.on("bad", crate::runner::Output::fail(1, "nope"));
        let recs = vec![
            UndoRecord::cmd("first", &[]),
            UndoRecord::cmd("bad", &[]),
            UndoRecord::cmd_lenient("bad", &["x"]),
        ];
        let failed = replay(&ctx, &recs);
        assert_eq!(f.run.lines(), vec!["bad x", "bad", "first"]);
        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].0, UndoRecord::cmd("bad", &[]));
    }

    #[test]
    fn replay_file_records() {
        let (ctx, f) = fake();
        let created = f.dir.path().join("new.txt");
        std::fs::write(&created, "x").unwrap();
        let written = f.dir.path().join("cfg.json");
        std::fs::write(&written, "new").unwrap();
        let font = f.dir.path().join("a.ttf");
        std::fs::write(&font, "f").unwrap();
        let recs = vec![
            UndoRecord::FileCreated { path: created.clone() },
            UndoRecord::FileWritten {
                path: written.clone(),
                previous: Some("old".into()),
            },
            UndoRecord::FontAdded { path: font.clone() },
            UndoRecord::WallpaperSet {
                previous: "C:\\old.jpg".into(),
            },
        ];
        assert!(replay(&ctx, &recs).is_empty());
        assert!(!created.exists());
        assert_eq!(std::fs::read_to_string(&written).unwrap(), "old");
        assert!(!font.exists());
        let calls = f.native.calls.lock().unwrap().clone();
        assert_eq!(
            calls,
            vec![
                "set_wallpaper C:\\old.jpg".to_string(),
                format!("remove_font {}", font.display())
            ]
        );
    }
}
