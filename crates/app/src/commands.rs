use serde::Serialize;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use zclick_core::engine::{self, ItemResult, RunReport};
use zclick_core::profile::{self, Profile};
use zclick_core::session::Session;
use zclick_core::store::UndoStore;
use zclick_core::tweak::{Params, Tweak, TweakInfo};
use zclick_core::tweaks::{self, fixes::FixView};

pub struct Inner {
    session: Session,
    store: Mutex<UndoStore>,
    startup_warnings: Vec<String>,
    tweaks: Vec<Box<dyn Tweak>>,
    /// True while apply/undo/fix runs: closing the window then would leave user hives mounted.
    running: AtomicBool,
    /// Set by the "cancel" button; the engine stops before the next item.
    cancel: AtomicBool,
}

struct Running<'a>(&'a AtomicBool);
impl<'a> Running<'a> {
    fn start(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::SeqCst);
        Running(flag)
    }
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

type S<'a> = State<'a, Arc<Inner>>;

#[derive(Serialize)]
pub struct TweakView {
    #[serde(flatten)]
    info: TweakInfo,
    applied: Option<bool>,
}

#[derive(Serialize)]
pub struct UndoEntryView {
    tweak_id: String,
    title: String,
    applied_at: String,
    count: usize,
}

#[derive(Serialize)]
pub struct SystemInfo {
    computer_name: String,
    os_build: u32,
    users: Vec<String>,
    dry_run: bool,
    base_dir: String,
    log_path: Option<String>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
async fn system_info(st: S<'_>) -> Result<SystemInfo, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let s = &inner.session;
        Ok(SystemInfo {
            computer_name: s.computer.clone(),
            os_build: s.os_build,
            users: s.user_labels(),
            dry_run: s.dry,
            base_dir: s.base.display().to_string(),
            log_path: s.log.path.as_ref().map(|p| p.display().to_string()),
        })
    })
    .await
}

#[tauri::command]
async fn list_tweaks(st: S<'_>) -> Result<(Vec<TweakView>, Vec<String>), String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, mut warnings) = inner.session.ctx(false);
        let views = inner
            .tweaks
            .iter()
            .map(|t| TweakView {
                info: t.info(),
                applied: t.is_applied(&ctx).ok().flatten(),
            })
            .collect();
        warnings.extend(inner.startup_warnings.iter().cloned());
        Ok((views, warnings))
    })
    .await
}

#[tauri::command]
fn list_fixes(st: S<'_>) -> Vec<FixView> {
    let lang = st.session.lang;
    tweaks::fixes::all_fixes().iter().map(|f| f.view(lang)).collect()
}

#[tauri::command]
async fn list_timezones(st: S<'_>) -> Result<(Vec<(String, String)>, String), String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, _w) = inner.session.ctx(false);
        tweaks::region::list_timezones(&ctx).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
fn load_profile(st: S<'_>) -> Result<Profile, String> {
    profile::load_profile(&st.session.base).map_err(|e| format!("تعذّر قراءة الاختيارات المحفوظة: {e}"))
}

#[tauri::command]
fn save_profile(st: S<'_>, profile: Profile) -> Result<(), String> {
    profile::save_profile(&st.session.base, &profile).map_err(|e| format!("تعذّر حفظ الاختيارات: {e}"))
}

#[tauri::command]
async fn create_restore_point(st: S<'_>) -> Result<Vec<String>, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, _w) = inner.session.ctx(false);
        let mut store = inner.store.lock().unwrap();
        zclick_core::restore::create_restore_point(&ctx, &mut store).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
async fn apply(app: AppHandle, st: S<'_>, selected: Vec<String>, params: BTreeMap<String, Params>) -> Result<RunReport, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let _running = Running::start(&inner.running);
        let (ctx, mounts, warnings) = inner.session.ctx(true);
        let mut store = inner.store.lock().unwrap();
        let mut report = engine::apply_selected_with_cancel(
            &ctx,
            &inner.tweaks,
            &selected,
            &params,
            &mut store,
            &mut |item: &ItemResult| {
                let _ = app.emit("progress", item.clone());
            },
            &|| inner.cancel.load(Ordering::SeqCst),
        );
        report.warnings.splice(0..0, warnings);
        report.warnings.extend(mounts.release());
        Ok(report)
    })
    .await
}

/// Clears the cancel flag; the UI calls this before starting a run.
#[tauri::command]
fn begin_run(st: S<'_>) {
    st.cancel.store(false, Ordering::SeqCst);
}

/// Stops the current run after the item in progress (never halfway through a setting).
#[tauri::command]
fn cancel_run(st: S<'_>) {
    st.cancel.store(true, Ordering::SeqCst);
}

#[tauri::command]
fn list_undo(st: S<'_>) -> Vec<UndoEntryView> {
    let store = st.store.lock().unwrap();
    store
        .entries
        .iter()
        .rev()
        .map(|e| UndoEntryView {
            tweak_id: e.tweak_id.clone(),
            title: e.title.render(st.session.lang),
            applied_at: e.applied_at.clone(),
            count: e.records.len(),
        })
        .collect()
}

#[tauri::command]
async fn undo(st: S<'_>, tweak_id: String) -> Result<(), String> {
    let inner = st.inner().clone();
    blocking(move || {
        let _running = Running::start(&inner.running);
        let (ctx, mounts, _w) = inner.session.ctx(true);
        let mut store = inner.store.lock().unwrap();
        let r = engine::undo_one(&ctx, &mut store, &tweak_id).map_err(|e| format!("{e:#}"));
        let left = mounts.release();
        match (r, left.is_empty()) {
            (Ok(()), true) => Ok(()),
            (Ok(()), false) => Err(left.join("\n")),
            (Err(e), _) => Err([vec![e], left].concat().join("\n")),
        }
    })
    .await
}

#[tauri::command]
async fn undo_all(app: AppHandle, st: S<'_>) -> Result<RunReport, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let _running = Running::start(&inner.running);
        let (ctx, mounts, warnings) = inner.session.ctx(true);
        let mut store = inner.store.lock().unwrap();
        let mut r = engine::undo_all_with_cancel(
            &ctx,
            &mut store,
            &mut |item: &ItemResult| {
                let _ = app.emit("progress", item.clone());
            },
            &|| inner.cancel.load(Ordering::SeqCst),
        );
        r.warnings.splice(0..0, warnings);
        r.warnings.extend(mounts.release());
        Ok(r)
    })
    .await
}

#[tauri::command]
async fn run_fix(st: S<'_>, id: String) -> Result<String, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let _running = Running::start(&inner.running);
        let (ctx, _m, _w) = inner.session.ctx(false);
        let fix = tweaks::fixes::all_fixes()
            .into_iter()
            .find(|f| f.id == id)
            .ok_or("إصلاح غير معروف")?;
        ctx.log(&format!("== إصلاح {id}"));
        (fix.run)(&ctx).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
async fn export_wifi(st: S<'_>) -> Result<usize, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, _w) = inner.session.ctx(false);
        tweaks::carry::export_wifi(&ctx).map_err(|e| format!("{e:#}"))
    })
    .await
}

pub fn run(base: PathBuf, dry: bool) -> anyhow::Result<()> {
    let lang = zclick_i18n::system_lang();
    let session = Session::new(&base, dry, lang)?;
    let mut startup_warnings = if dry { vec![] } else { session.sweep_stale_mounts() };
    let (store, store_warning) = session.store();
    let (tweaks, tweak_warnings) = tweaks::all(&base, lang);
    startup_warnings.extend(tweak_warnings);
    startup_warnings.extend(store_warning);
    let inner = Arc::new(Inner {
        session,
        store: Mutex::new(store),
        startup_warnings,
        tweaks,
        running: AtomicBool::new(false),
        cancel: AtomicBool::new(false),
    });
    tauri::Builder::default()
        .manage(inner)
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let busy = window.app_handle().state::<Arc<Inner>>().running.load(Ordering::SeqCst);
                if busy {
                    api.prevent_close();
                    let _ = window.emit("close-blocked", ());
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            system_info,
            list_tweaks,
            list_fixes,
            list_timezones,
            load_profile,
            save_profile,
            create_restore_point,
            apply,
            begin_run,
            cancel_run,
            list_undo,
            undo,
            undo_all,
            run_fix,
            export_wifi
        ])
        .run(tauri::generate_context!())?;
    Ok(())
}
