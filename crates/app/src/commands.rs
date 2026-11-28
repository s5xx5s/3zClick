use serde::Serialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager, State};
use zclick_core::engine::{self, ItemResult, RunReport};
use zclick_core::profile::{self, Profile};
use zclick_core::session::Session;
use zclick_core::settings::{load_settings, save_settings, Settings};
use zclick_core::store::UndoStore;
use zclick_core::tweak::{Params, Text, Tweak, TweakView};
use zclick_core::tweaks::apps::{AppEntry, AppHit};
use zclick_core::tweaks::{self, fixes::FixView};
use zclick_i18n::Lang;

pub struct Inner {
    session: Session,
    store: Mutex<UndoStore>,
    /// Found once at start (hives left mounted, undo data problems), shown in the current language.
    startup_warnings: Vec<Text>,
    tweaks: Mutex<Vec<Box<dyn Tweak>>>,
    /// Problems with the app list, in the current language.
    tweak_warnings: Mutex<Vec<String>>,
    /// True while apply/undo/fix runs: closing the window then would leave user hives mounted.
    running: AtomicBool,
    /// Set by the "cancel" button; the engine stops before the next item.
    cancel: AtomicBool,
}

impl Inner {
    fn lang(&self) -> Lang {
        self.session.lang()
    }

    fn t(&self, key: &str) -> String {
        zclick_i18n::t(self.lang(), key)
    }

    fn tf(&self, key: &str, args: &[(&str, &str)]) -> String {
        zclick_i18n::tf(self.lang(), key, args)
    }

    /// Rebuilds the tweak list, e.g. after the language or the app list changed.
    fn reload_tweaks(&self) {
        let (list, warnings) = tweaks::all(&self.session.base, self.lang());
        *self.tweaks.lock().unwrap() = list;
        *self.tweak_warnings.lock().unwrap() = warnings;
    }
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
pub struct UiInfo {
    lang: Lang,
    rtl: bool,
    catalog: &'static Map<String, Value>,
}

impl UiInfo {
    fn of(lang: Lang) -> Self {
        UiInfo {
            lang,
            rtl: lang.is_rtl(),
            catalog: zclick_i18n::catalog(lang),
        }
    }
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
    /// The current user's culture name, such as "ar-SA".
    culture: Option<String>,
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_ui(st: S<'_>) -> UiInfo {
    UiInfo::of(st.lang())
}

/// Switches the language now and remembers it in `config/settings.json`.
#[tauri::command]
async fn set_language(st: S<'_>, lang: Lang) -> Result<UiInfo, String> {
    let inner = st.inner().clone();
    blocking(move || {
        inner.session.set_lang(lang);
        inner.store.lock().unwrap().set_lang(lang);
        inner.reload_tweaks();
        save_settings(&inner.session.base, &Settings { language: Some(lang) })
            .map_err(|e| inner.tf("err.settings_save", &[("error", &e.to_string())]))?;
        Ok(UiInfo::of(lang))
    })
    .await
}

#[tauri::command]
async fn system_info(st: S<'_>) -> Result<SystemInfo, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let s = &inner.session;
        let (ctx, _m, _w) = s.ctx(false);
        Ok(SystemInfo {
            computer_name: s.computer.clone(),
            os_build: s.os_build,
            users: s.user_labels(),
            dry_run: s.dry,
            base_dir: s.base.display().to_string(),
            log_path: s.log.path.as_ref().map(|p| p.display().to_string()),
            culture: tweaks::region::current_culture(&ctx),
        })
    })
    .await
}

#[tauri::command]
async fn list_tweaks(st: S<'_>) -> Result<(Vec<TweakView>, Vec<String>), String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, mut warnings) = inner.session.ctx(false);
        let lang = inner.lang();
        let views = inner
            .tweaks
            .lock()
            .unwrap()
            .iter()
            .map(|t| t.info().view(lang, t.is_applied(&ctx).ok().flatten()))
            .collect();
        warnings.extend(inner.startup_warnings.iter().map(|w| w.render(lang)));
        warnings.extend(inner.tweak_warnings.lock().unwrap().iter().cloned());
        Ok((views, warnings))
    })
    .await
}

#[tauri::command]
fn list_fixes(st: S<'_>) -> Vec<FixView> {
    let lang = st.lang();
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
    profile::load_profile(&st.session.base).map_err(|e| st.tf("err.profile_read", &[("error", &e.to_string())]))
}

#[tauri::command]
fn save_profile(st: S<'_>, profile: Profile) -> Result<(), String> {
    profile::save_profile(&st.session.base, &profile).map_err(|e| st.tf("err.profile_save", &[("error", &e.to_string())]))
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
        let tweaks = inner.tweaks.lock().unwrap();
        let mut store = inner.store.lock().unwrap();
        let mut report = engine::apply_selected_with_cancel(
            &ctx,
            &tweaks,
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

/// The selected ids that are already applied with these options; a run skips them.
#[tauri::command]
async fn check_selection(st: S<'_>, selected: Vec<String>, params: BTreeMap<String, Params>) -> Result<Vec<String>, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, _w) = inner.session.ctx(false);
        let tweaks = inner.tweaks.lock().unwrap();
        Ok(engine::already_applied(&ctx, &tweaks, &selected, &params))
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
async fn list_undo(st: S<'_>) -> Result<Vec<UndoEntryView>, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let lang = inner.lang();
        let store = inner.store.lock().unwrap();
        Ok(store
            .entries
            .iter()
            .rev()
            .map(|e| UndoEntryView {
                tweak_id: e.tweak_id.clone(),
                title: e.title.render(lang),
                applied_at: e.applied_at.clone(),
                count: e.records.len(),
            })
            .collect())
    })
    .await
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
            .ok_or_else(|| inner.t("err.unknown_fix"))?;
        ctx.log(&format!("== fix {id}"));
        (fix.run)(&ctx).map_err(|e| format!("{e:#}"))
    })
    .await
}

#[tauri::command]
async fn search_apps(st: S<'_>, query: String) -> Result<Vec<AppHit>, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let (ctx, _m, _w) = inner.session.ctx(false);
        tweaks::apps::search(&ctx, &query).map_err(|e| format!("{e:#}"))
    })
    .await
}

/// Adds a search result to `config/apps.json`; false when it was already listed.
#[tauri::command]
async fn add_app(st: S<'_>, hit: AppHit) -> Result<bool, String> {
    let inner = st.inner().clone();
    blocking(move || {
        if !matches!(hit.source.as_str(), "winget" | "msstore") {
            return Err(inner.t("err.unsupported_source"));
        }
        let entry = AppEntry {
            id: hit.id,
            name: hit.name,
            source: hit.source,
            file: None,
            args: None,
        };
        let added = tweaks::apps::add_app(&inner.session.base, entry)
            .map_err(|e| inner.tf("err.apps_json_write", &[("error", &e.to_string())]))?;
        inner.reload_tweaks();
        Ok(added)
    })
    .await
}

/// Removes an app from the list; the app itself stays installed.
#[tauri::command]
async fn remove_app(st: S<'_>, id: String) -> Result<bool, String> {
    let inner = st.inner().clone();
    blocking(move || {
        let removed = tweaks::apps::remove_app(&inner.session.base, &id)
            .map_err(|e| inner.tf("err.apps_json_write", &[("error", &e.to_string())]))?;
        inner.reload_tweaks();
        Ok(removed)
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

/// The language saved next to the tool, or the Windows display language.
pub fn startup_lang(base: &Path) -> Lang {
    load_settings(base).lang()
}

pub fn run(base: PathBuf, dry: bool) -> anyhow::Result<()> {
    let lang = startup_lang(&base);
    let session = Session::new(&base, dry, lang)?;
    let mut startup_warnings = if dry { vec![] } else { session.sweep_stale_mounts() };
    let (store, store_warning) = session.store();
    startup_warnings.extend(store_warning);
    let (tweaks, tweak_warnings) = tweaks::all(&base, lang);
    let inner = Arc::new(Inner {
        session,
        store: Mutex::new(store),
        startup_warnings,
        tweaks: Mutex::new(tweaks),
        tweak_warnings: Mutex::new(tweak_warnings),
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
            get_ui,
            set_language,
            system_info,
            list_tweaks,
            list_fixes,
            list_timezones,
            load_profile,
            save_profile,
            create_restore_point,
            check_selection,
            apply,
            begin_run,
            cancel_run,
            list_undo,
            undo,
            undo_all,
            run_fix,
            search_apps,
            add_app,
            remove_app,
            export_wifi
        ])
        .run(tauri::generate_context!())?;
    Ok(())
}
