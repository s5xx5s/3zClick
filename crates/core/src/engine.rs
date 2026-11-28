use crate::ctx::Ctx;
use crate::store::UndoStore;
use crate::tweak::{Applied, Needs, Params, Tweak};
use crate::undo::replay;
use serde::Serialize;
use std::collections::BTreeMap;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub enum Status {
    Ok,
    Skipped(String),
    Cancelled,
    Failed(String),
}

#[derive(Serialize, Clone, Debug)]
pub struct ItemResult {
    pub id: String,
    pub title: String,
    pub status: Status,
    pub needs: Needs,
    pub notes: Vec<String>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct RunReport {
    pub items: Vec<ItemResult>,
    pub warnings: Vec<String>,
    pub needs: Needs,
}

/// Like `apply_selected`, but checks `cancelled` before each item and skips the rest once it is true.
pub fn apply_selected_with_cancel(
    ctx: &Ctx,
    tweaks: &[Box<dyn Tweak>],
    selected: &[String],
    params: &BTreeMap<String, Params>,
    store: &mut UndoStore,
    progress: &mut dyn FnMut(&ItemResult),
    cancelled: &dyn Fn() -> bool,
) -> RunReport {
    run(ctx, tweaks, selected, params, store, progress, cancelled)
}

pub fn undo_all_with_cancel(
    ctx: &Ctx,
    store: &mut UndoStore,
    progress: &mut dyn FnMut(&ItemResult),
    cancelled: &dyn Fn() -> bool,
) -> RunReport {
    let mut report = RunReport::default();
    let order: Vec<(String, String)> = store
        .entries
        .iter()
        .rev()
        .map(|e| (e.tweak_id.clone(), e.title.render(ctx.lang)))
        .collect();
    for (id, title) in order {
        let status = if cancelled() {
            Status::Cancelled
        } else {
            match undo_one(ctx, store, &id) {
                Ok(()) => Status::Ok,
                Err(e) => Status::Failed(format!("{e:#}")),
            }
        };
        let item = ItemResult {
            id,
            title,
            status,
            needs: Needs::None,
            notes: vec![],
        };
        progress(&item);
        report.items.push(item);
    }
    report
}

/// The selected ids that are already applied with the given options, so a run would skip them.
pub fn already_applied(
    ctx: &Ctx,
    tweaks: &[Box<dyn Tweak>],
    selected: &[String],
    params: &BTreeMap<String, Params>,
) -> Vec<String> {
    let empty = Params::new();
    selected
        .iter()
        .filter(|id| {
            tweaks.iter().find(|t| &t.info().id == *id).is_some_and(|t| {
                let p = params.get(*id).unwrap_or(&empty);
                matches!(t.is_applied_with(ctx, p), Ok(Some(true)))
            })
        })
        .cloned()
        .collect()
}

pub fn apply_selected(
    ctx: &Ctx,
    tweaks: &[Box<dyn Tweak>],
    selected: &[String],
    params: &BTreeMap<String, Params>,
    store: &mut UndoStore,
    progress: &mut dyn FnMut(&ItemResult),
) -> RunReport {
    run(ctx, tweaks, selected, params, store, progress, &|| false)
}

fn run(
    ctx: &Ctx,
    tweaks: &[Box<dyn Tweak>],
    selected: &[String],
    params: &BTreeMap<String, Params>,
    store: &mut UndoStore,
    progress: &mut dyn FnMut(&ItemResult),
    cancelled: &dyn Fn() -> bool,
) -> RunReport {
    let mut report = RunReport::default();
    let empty = Params::new();
    // Without a place to keep undo data nothing may change.
    let mut halted: Option<Status> = store.is_readonly().then(|| Status::Skipped(ctx.t("skip.store_unavailable")));
    for id in selected {
        let Some(t) = tweaks.iter().find(|t| &t.info().id == id) else {
            report.warnings.push(ctx.tf("warn.unknown_tweak", &[("id", id)]));
            continue;
        };
        let info = t.info();
        let mut out = Applied::default();
        // Cancel takes effect between items: a tweak is never stopped halfway.
        if halted.is_none() && cancelled() {
            ctx.log("run cancelled by the user");
            halted = Some(Status::Cancelled);
        }
        if let Some(status) = &halted {
            let item = ItemResult {
                id: id.clone(),
                title: info.title.render(ctx.lang),
                status: status.clone(),
                needs: info.needs,
                notes: vec![],
            };
            progress(&item);
            report.items.push(item);
            continue;
        }
        let p = params.get(id).unwrap_or(&empty);
        let mut status = if info.min_build.is_some_and(|b| ctx.os_build < b) {
            Status::Skipped(ctx.t("skip.unsupported"))
        } else if matches!(t.is_applied_with(ctx, p), Ok(Some(true))) {
            Status::Skipped(ctx.t("skip.already_applied"))
        } else {
            ctx.log(&format!("== apply {id}"));
            let res = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| t.apply(ctx, p, &mut out)));
            match res {
                Ok(Ok(())) => match out.skipped.take() {
                    Some(r) => Status::Skipped(r),
                    None => Status::Ok,
                },
                Ok(Err(e)) => Status::Failed(format!("{e:#}")),
                Err(_) => Status::Failed(ctx.t("err.internal")),
            }
        };
        if !out.undo.is_empty() {
            store.merge(id, &info.title, std::mem::take(&mut out.undo));
            if let Err(e) = store.save() {
                ctx.log(&format!("saving undo data failed: {e:#}"));
                status = Status::Failed(ctx.tf("err.undo_not_saved", &[("error", &e.to_string())]));
                halted = Some(Status::Skipped(ctx.t("skip.halted_undo_save")));
            }
        }
        if status == Status::Ok {
            report.needs = report.needs.max(info.needs);
        }
        ctx.log(&format!("   {id}: {status:?} {:?}", out.notes));
        let item = ItemResult {
            id: id.clone(),
            title: info.title.render(ctx.lang),
            status,
            needs: info.needs,
            notes: out.notes,
        };
        progress(&item);
        report.items.push(item);
    }
    report
}

pub fn undo_one(ctx: &Ctx, store: &mut UndoStore, tweak_id: &str) -> anyhow::Result<()> {
    let Some(mut entry) = store.take(tweak_id) else {
        anyhow::bail!(ctx.t("err.no_undo_data"));
    };
    ctx.log(&format!("== undo {tweak_id}"));
    let failed = replay(ctx, &entry.records);
    let result = if failed.is_empty() {
        Ok(())
    } else {
        let msg = failed
            .iter()
            .map(|(_, e)| format!("{e:#}"))
            .collect::<Vec<_>>()
            .join(&ctx.t("list.sep_strong"));
        entry.records = failed.into_iter().rev().map(|(r, _)| r).collect();
        store.entries.push(entry);
        Err(anyhow::anyhow!(ctx.tf("err.undo_partial", &[("details", &msg)])))
    };
    store.save()?;
    result
}

pub fn undo_all(ctx: &Ctx, store: &mut UndoStore, progress: &mut dyn FnMut(&ItemResult)) -> RunReport {
    undo_all_with_cancel(ctx, store, progress, &|| false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ctx::testutil::fake;
    use crate::registry::{KeyPath, RegData, Registry};
    use crate::runner::Output;
    use crate::tweak::{dw, RegTweak, Section, Target, TweakInfo};
    use crate::undo::UndoRecord;
    use zclick_i18n::Lang;

    fn reg_t(id: &'static str, needs: Needs) -> Box<dyn Tweak> {
        Box::new(RegTweak {
            info: TweakInfo::new(id, Section::Appearance, needs),
            values: vec![dw(Target::Machine, "SOFTWARE\\T", id, 0)],
        })
    }

    struct Bad;
    impl Tweak for Bad {
        fn info(&self) -> TweakInfo {
            TweakInfo::new("bad", Section::Privacy, Needs::Reboot)
        }
        fn apply(&self, _ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
            out.undo.push(UndoRecord::cmd("undo-bad", &[]));
            anyhow::bail!("broke")
        }
    }

    struct Panics;
    impl Tweak for Panics {
        fn info(&self) -> TweakInfo {
            TweakInfo::new("panics", Section::Privacy, Needs::None)
        }
        fn apply(&self, _ctx: &Ctx, _p: &Params, _out: &mut Applied) -> anyhow::Result<()> {
            panic!("oops")
        }
    }

    struct Cmd;
    impl Tweak for Cmd {
        fn info(&self) -> TweakInfo {
            TweakInfo::new("cmd", Section::Privacy, Needs::None)
        }
        fn apply(&self, _ctx: &Ctx, _p: &Params, out: &mut Applied) -> anyhow::Result<()> {
            out.undo.push(UndoRecord::cmd("ok-undo", &[]));
            out.undo.push(UndoRecord::cmd("fail-undo", &[]));
            Ok(())
        }
    }

    fn store(ctx: &Ctx) -> UndoStore {
        UndoStore::empty(&ctx.data_dir.join("undo.json"), None, ctx.lang)
    }

    fn ids(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn merge_keeps_original_previous() {
        let (ctx, f) = fake();
        let k = KeyPath::hklm("SOFTWARE\\T");
        f.reg.set(&k, "a", &RegData::Dword(1)).unwrap();
        let tw = vec![reg_t("a", Needs::None)];
        let mut s = store(&ctx);
        apply_selected(&ctx, &tw, &ids(&["a"]), &BTreeMap::new(), &mut s, &mut |_| {});
        apply_selected(&ctx, &tw, &ids(&["a"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(f.reg.get(&k, "a").unwrap(), Some(RegData::Dword(0)));
        undo_one(&ctx, &mut s, "a").unwrap();
        assert_eq!(f.reg.get(&k, "a").unwrap(), Some(RegData::Dword(1)));
        assert!(s.entries.is_empty());
    }

    #[test]
    fn failure_does_not_stop_run_and_keeps_partial_undo() {
        let (ctx, f) = fake();
        let tw: Vec<Box<dyn Tweak>> = vec![Box::new(Bad), reg_t("b", Needs::None)];
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["bad", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(r.items[0].status, Status::Failed("broke".into()));
        assert_eq!(r.items[1].status, Status::Ok);
        assert_eq!(
            f.reg.get(&KeyPath::hklm("SOFTWARE\\T"), "b").unwrap(),
            Some(RegData::Dword(0))
        );
        assert_eq!(
            s.entries.iter().find(|e| e.tweak_id == "bad").unwrap().records,
            vec![UndoRecord::cmd("undo-bad", &[])]
        );
    }

    #[test]
    fn panic_in_tweak_is_reported_as_failure() {
        let (ctx, _f) = fake();
        let tw: Vec<Box<dyn Tweak>> = vec![Box::new(Panics), reg_t("b", Needs::None)];
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["panics", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert!(matches!(r.items[0].status, Status::Failed(_)));
        assert_eq!(r.items[1].status, Status::Ok);
    }

    #[test]
    fn unknown_id_is_warning() {
        let (ctx, _f) = fake();
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &[], &ids(&["nope"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert!(r.items.is_empty());
        assert_eq!(r.warnings.len(), 1);
    }

    #[test]
    fn store_saved_after_each_item() {
        let (ctx, _f) = fake();
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None)];
        let mut s = store(&ctx);
        let path = ctx.data_dir.join("undo.json");
        let mut seen_after_first = None;
        apply_selected(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new(), &mut s, &mut |item| {
            if item.id == "a" {
                seen_after_first = Some(std::fs::read_to_string(&path).unwrap_or_default());
            }
        });
        assert!(seen_after_first.unwrap().contains("\"tweak_id\": \"a\""));
    }

    #[test]
    fn undo_one_partial_failure_keeps_failed_records() {
        let (ctx, f) = fake();
        f.run.on("fail-undo", Output::fail(1, "x"));
        let tw: Vec<Box<dyn Tweak>> = vec![Box::new(Cmd)];
        let mut s = store(&ctx);
        apply_selected(&ctx, &tw, &ids(&["cmd"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert!(undo_one(&ctx, &mut s, "cmd").is_err());
        assert_eq!(s.entries[0].records, vec![UndoRecord::cmd("fail-undo", &[])]);
    }

    #[test]
    fn min_build_skips() {
        let (mut ctx, f) = fake();
        ctx.os_build = 19045;
        let tw: Vec<Box<dyn Tweak>> = vec![Box::new(RegTweak {
            info: TweakInfo::new("w11", Section::Appearance, Needs::None).min_build(22000),
            values: vec![dw(Target::Machine, "SOFTWARE\\T", "w11", 0)],
        })];
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["w11"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(r.items[0].status, Status::Skipped(ctx.t("skip.unsupported")));
        assert_eq!(f.reg.get(&KeyPath::hklm("SOFTWARE\\T"), "w11").unwrap(), None);
    }

    #[test]
    fn report_needs_is_max_of_ok_items() {
        let (ctx, _f) = fake();
        let tw: Vec<Box<dyn Tweak>> = vec![reg_t("l", Needs::Logoff), Box::new(Bad), reg_t("n", Needs::None)];
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["l", "bad", "n"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(r.needs, Needs::Logoff);
    }

    #[test]
    fn unwritable_store_applies_nothing() {
        let (ctx, f) = fake();
        let blocker = ctx.data_dir.parent().unwrap().join("blocker");
        std::fs::write(&blocker, "file").unwrap();
        let mut s = UndoStore::empty(&blocker.join("undo.json"), None, ctx.lang);
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None)];
        let r = apply_selected(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        // a's change was made but its undo could not be saved: the run stops right there
        assert_eq!(r.items.len(), 2);
        assert!(matches!(r.items[0].status, Status::Failed(_)));
        assert!(matches!(r.items[1].status, Status::Skipped(_)));
        assert_eq!(f.reg.get(&KeyPath::hklm("SOFTWARE\\T"), "b").unwrap(), None);
    }

    #[test]
    fn readonly_store_blocks_the_run() {
        use std::os::windows::fs::OpenOptionsExt;
        let (ctx, f) = fake();
        let p = ctx.data_dir.join("undo.json");
        std::fs::create_dir_all(&ctx.data_dir).unwrap();
        std::fs::write(&p, "[]").unwrap();
        let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let (mut s, _w) = UndoStore::load(&p, None, ctx.lang);
        let tw = vec![reg_t("a", Needs::None)];
        let r = apply_selected(&ctx, &tw, &ids(&["a"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert!(matches!(r.items[0].status, Status::Skipped(_)));
        assert_eq!(f.reg.get(&KeyPath::hklm("SOFTWARE\\T"), "a").unwrap(), None);
    }

    #[test]
    fn readonly_store_refuses_undo() {
        use std::os::windows::fs::OpenOptionsExt;
        let (ctx, f) = fake();
        let tw: Vec<Box<dyn Tweak>> = vec![Box::new(Cmd)];
        let p = ctx.data_dir.join("undo.json");
        let mut s = UndoStore::empty(&p, None, ctx.lang);
        apply_selected(&ctx, &tw, &ids(&["cmd"]), &BTreeMap::new(), &mut s, &mut |_| {});
        let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&p).unwrap();
        let (mut ro, _) = UndoStore::load(&p, None, ctx.lang);
        f.run.calls.lock().unwrap().clear();
        assert!(undo_one(&ctx, &mut ro, "cmd").is_err());
        assert!(f.run.lines().is_empty());
    }

    #[test]
    fn cancel_skips_the_remaining_items() {
        let (ctx, f) = fake();
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None), reg_t("c", Needs::None)];
        let mut s = store(&ctx);
        let cancel = std::cell::Cell::new(false);
        let r = apply_selected_with_cancel(
            &ctx,
            &tw,
            &ids(&["a", "b", "c"]),
            &BTreeMap::new(),
            &mut s,
            &mut |i| {
                if i.id == "a" {
                    cancel.set(true); // pressed while "a" was running
                }
            },
            &|| cancel.get(),
        );
        assert_eq!(r.items[0].status, Status::Ok);
        assert_eq!(r.items[1].status, Status::Cancelled);
        assert_eq!(r.items[2].status, Status::Cancelled);
        assert_eq!(f.reg.get(&KeyPath::hklm("SOFTWARE\\T"), "b").unwrap(), None);
        assert!(s.get("a").is_some());
    }

    #[test]
    fn cancel_stops_undo_all() {
        let (ctx, _f) = fake();
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None)];
        let mut s = store(&ctx);
        apply_selected(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        let r = undo_all_with_cancel(&ctx, &mut s, &mut |_| {}, &|| true);
        assert!(r.items.iter().all(|i| i.status == Status::Cancelled));
        assert_eq!(s.entries.len(), 2);
    }

    #[test]
    fn undo_titles_follow_current_language() {
        let (mut ctx, _f) = fake();
        let tw = vec![reg_t("look.dark", Needs::None)];
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["look.dark"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(r.items[0].title, zclick_i18n::t(Lang::Ar, "tweak.look.dark.title"));
        ctx.lang = Lang::En;
        let r = undo_all(&ctx, &mut s, &mut |_| {});
        assert_eq!(r.items[0].title, zclick_i18n::t(Lang::En, "tweak.look.dark.title"));
        assert_ne!(r.items[0].title, zclick_i18n::t(Lang::Ar, "tweak.look.dark.title"));
    }

    #[test]
    fn already_applied_items_are_skipped_without_changes() {
        let (ctx, f) = fake();
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None)];
        f.reg.set(&KeyPath::hklm("SOFTWARE\\T"), "a", &RegData::Dword(0)).unwrap();
        assert_eq!(already_applied(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new()), ids(&["a"]));
        let mut s = store(&ctx);
        let r = apply_selected(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        assert_eq!(r.items[0].status, Status::Skipped(ctx.t("skip.already_applied")));
        assert_eq!(r.items[1].status, Status::Ok);
        assert!(s.get("a").is_none(), "nothing recorded for a skipped item");
    }

    #[test]
    fn undo_all_newest_first() {
        let (ctx, f) = fake();
        let k = KeyPath::hklm("SOFTWARE\\T");
        let tw = vec![reg_t("a", Needs::None), reg_t("b", Needs::None)];
        let mut s = store(&ctx);
        apply_selected(&ctx, &tw, &ids(&["a", "b"]), &BTreeMap::new(), &mut s, &mut |_| {});
        let mut order = vec![];
        let r = undo_all(&ctx, &mut s, &mut |i| order.push(i.id.clone()));
        assert_eq!(order, vec!["b", "a"]);
        assert!(r.items.iter().all(|i| i.status == Status::Ok));
        assert!(!f.reg.key_exists(&k).unwrap());
        assert!(s.entries.is_empty());
    }
}
