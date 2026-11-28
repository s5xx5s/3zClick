//! Console harness for 3zClick: list tweaks, dry-run, and apply→check→undo round trips.
//!
//!   zclick-cli list
//!   zclick-cli search <words>...
//!   zclick-cli apply <id>... [--dry-run] [--current-user-only] [--param id.key=value]... [--base DIR]
//!   zclick-cli roundtrip <id> [--current-user-only] [--param id.key=value]... [--base DIR]
//!   zclick-cli undo <id> [--base DIR]
//!
//! `--lang ar|en` picks the message language (default: the Windows display language).
use std::collections::BTreeMap;
use std::path::PathBuf;
use zclick_core::ctx::{Ctx, RegLoc};
use zclick_core::engine::{apply_selected, undo_one, Status};
use zclick_core::registry::RegData;
use zclick_core::session::Session;
use zclick_core::tweak::{target_locs, Params, Tweak};
use zclick_core::tweaks;
use zclick_i18n::Lang;

struct Args {
    cmd: String,
    ids: Vec<String>,
    dry: bool,
    current_only: bool,
    params: BTreeMap<String, Params>,
    base: PathBuf,
    lang: Lang,
}

fn parse() -> Result<Args, String> {
    let mut it = std::env::args().skip(1);
    let cmd = it.next().ok_or("usage: zclick-cli list|search|apply|roundtrip|undo ...")?;
    let mut a = Args {
        cmd,
        ids: vec![],
        dry: false,
        current_only: false,
        params: BTreeMap::new(),
        base: std::env::current_dir().map_err(|e| e.to_string())?,
        lang: zclick_i18n::system_lang(),
    };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--dry-run" => a.dry = true,
            "--current-user-only" => a.current_only = true,
            "--lang" => {
                let code = it.next().ok_or("--lang needs ar or en")?;
                a.lang = Lang::from_code(&code).ok_or("--lang needs ar or en")?;
            }
            "--base" => a.base = PathBuf::from(it.next().ok_or("--base needs a path")?),
            "--param" => {
                let kv = it.next().ok_or("--param needs id.key=value")?;
                let (lhs, v) = kv.split_once('=').ok_or("--param needs id.key=value")?;
                let (id, k) = lhs.rsplit_once('.').ok_or("--param needs id.key=value")?;
                a.params.entry(id.into()).or_default().insert(k.into(), v.into());
            }
            _ => a.ids.push(x),
        }
    }
    Ok(a)
}

/// Every (location, value name) a tweak touches, with its current data, for before/after comparison.
fn snapshot(ctx: &Ctx, t: &dyn Tweak) -> Option<Vec<(String, Option<RegData>)>> {
    let mut out = vec![];
    if let Some(vals) = t.reg_values() {
        for v in vals {
            for loc in target_locs(ctx, v.target, v.path) {
                let k = ctx.key(&loc).ok()?;
                out.push((
                    format!("{:?}\\{} [{}]", k.hive, k.path, v.name),
                    ctx.reg.get(&k, v.name).ok()?,
                ));
            }
        }
        return Some(out);
    }
    if t.info().id == "region.format" {
        let u = ctx.current_user()?;
        let k = ctx.key(&RegLoc::user(u.user_ref.clone(), tweaks::region::INTL)).ok()?;
        let mut vals = ctx.reg.values(&k).ok()?;
        vals.sort_by_key(|a| a.0.to_lowercase());
        return Some(vals.into_iter().map(|(n, d)| (n, Some(d))).collect());
    }
    None
}

fn main() {
    let a = match parse() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let session = match Session::new(&a.base, a.dry, a.lang) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("session: {e:#}");
            std::process::exit(1);
        }
    };
    let (all, warnings) = tweaks::all(&a.base, a.lang);
    for w in warnings {
        eprintln!("warning: {w}");
    }
    let writes = !matches!(a.cmd.as_str(), "list" | "search") && !a.dry;
    let _lock = if writes {
        match zclick_core::sys::instance_lock(zclick_core::sys::STORE_LOCK) {
            Some(l) => Some(l),
            None => {
                eprintln!("3zClick is already running (app or CLI); close it first.");
                std::process::exit(4);
            }
        }
    } else {
        None
    };
    if writes {
        for w in session.sweep_stale_mounts() {
            eprintln!("warning: {}", w.render(a.lang));
        }
    }
    match a.cmd.as_str() {
        "list" => {
            for t in &all {
                let i = t.info();
                println!("{}\t{:?}\t{}", i.id, i.section, i.title.render(a.lang));
            }
        }
        "search" => {
            let (ctx, _m, _w) = session.ctx(false);
            match tweaks::apps::search(&ctx, &a.ids.join(" ")) {
                Ok(hits) => {
                    for h in hits {
                        println!("{}	{}	{}	{}", h.source, h.id, h.version, h.name);
                    }
                }
                Err(e) => {
                    eprintln!("{e:#}");
                    std::process::exit(1);
                }
            }
        }
        "apply" => {
            let (ctx, mounts, w) = session.ctx(!a.current_only);
            let (mut store, sw) = session.store();
            let mut r = apply_selected(&ctx, &all, &a.ids, &a.params, &mut store, &mut |_| {});
            r.warnings.extend(w);
            r.warnings.extend(sw.map(|w| w.render(a.lang)));
            r.warnings.extend(mounts.release());
            println!("{}", serde_json::to_string_pretty(&r).unwrap());
            if let Some(p) = &session.log.path {
                eprintln!("log: {}", p.display());
            }
        }
        "undo" => {
            let (ctx, mounts, _w) = session.ctx(!a.current_only);
            let (mut store, _) = session.store();
            for id in &a.ids {
                match undo_one(&ctx, &mut store, id) {
                    Ok(()) => println!("{id}: undone"),
                    Err(e) => println!("{id}: {e:#}"),
                }
            }
            for w in mounts.release() {
                eprintln!("warning: {w}");
            }
        }
        "roundtrip" => {
            let Some(id) = a.ids.first() else {
                eprintln!("roundtrip needs an id");
                std::process::exit(2);
            };
            let Some(t) = all.iter().find(|t| &t.info().id == id) else {
                eprintln!("unknown id {id}");
                std::process::exit(2);
            };
            // std::process::exit skips destructors, so every exit below releases the hives first.
            let (ctx, mounts, _w) = session.ctx(!a.current_only);
            let Some(before) = snapshot(&ctx, t.as_ref()) else {
                println!("roundtrip unsupported for {id}");
                drop(ctx);
                mounts.release();
                std::process::exit(3);
            };
            let (mut store, _) = session.store();
            let r = apply_selected(&ctx, &all, std::slice::from_ref(id), &a.params, &mut store, &mut |_| {});
            let status = &r.items[0].status;
            let applied = t.is_applied(&ctx).ok().flatten();
            let undo = undo_one(&ctx, &mut store, id);
            let after = snapshot(&ctx, t.as_ref()).unwrap_or_default();
            let diffs: Vec<String> = before
                .iter()
                .zip(after.iter())
                .filter(|(b, a)| b != a)
                .map(|(b, a)| format!("  {}: before {:?} after {:?}", b.0, b.1, a.1))
                .collect();
            let len_ok = before.len() == after.len();
            drop(ctx);
            let left = mounts.release();
            for w in &left {
                println!("  {w}");
            }
            let ok = matches!(status, Status::Ok)
                && applied != Some(false)
                && undo.is_ok()
                && diffs.is_empty()
                && len_ok
                && left.is_empty();
            println!(
                "{id}: apply={status:?} is_applied={applied:?} undo={:?}",
                undo.as_ref().map_err(|e| e.to_string())
            );
            for d in &diffs {
                println!("{d}");
            }
            if !len_ok {
                println!("  value count changed: {} -> {}", before.len(), after.len());
            }
            println!("{}", if ok { "PASS" } else { "FAIL" });
            std::process::exit(if ok { 0 } else { 1 });
        }
        other => {
            eprintln!("unknown command {other}");
            std::process::exit(2);
        }
    }
}
