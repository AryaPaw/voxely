use crate::app::lifecycle::configure_tray;
use crate::app::machine::SessionState;
use crate::app::overlay::OverlayTimingReport;
use crate::app::overlay_controller::OverlaySnapshot;
use crate::app::session::{
    current_meter, devices, reserve_meter_monitor, start_meter_monitor, stop_meter_capture,
    take_meter_monitor_for_release, take_owned_meter_monitor, AppContext,
};
use crate::audio::capture::{read_pcm16_wav, write_pcm16_wav, CaptureSession, CaptureStopOutcome};
use crate::audio::devices::InputDeviceInfo;
use crate::dsp::metrics::SAMPLE_RATE;
use crate::dsp::pipeline::prepare_listen_preview;
use crate::error::AppError;
use crate::history::repository::Recording;
use crate::settings::{validate_settings_graph, AppSettings};
use crate::transcription::openrouter::{list_transcription_models, SttModel};
use crate::transcription::TranscriptionProvider;
use crate::windows_int::credentials::{delete_api_key, has_api_key, set_api_key};
use crate::windows_int::text_injector::native;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager, State};

#[tauri::command]
pub fn get_session_state(ctx: State<'_, Arc<AppContext>>) -> SessionState {
    ctx.state.lock().clone()
}

#[tauri::command]
pub fn get_overlay_snapshot(ctx: State<'_, Arc<AppContext>>) -> OverlaySnapshot {
    ctx.overlay_snapshot()
}

#[tauri::command]
pub fn overlay_pointer_matches(window: tauri::WebviewWindow, client_x: f64, client_y: f64) -> bool {
    let (Ok(hwnd), Ok(scale_factor)) = (window.hwnd(), window.scale_factor()) else {
        return false;
    };
    crate::windows_int::overlay::pointer_event_matches_overlay(
        hwnd.0 as isize,
        client_x,
        client_y,
        scale_factor,
    )
}

#[tauri::command]
pub fn get_settings(ctx: State<'_, Arc<AppContext>>) -> AppSettings {
    ctx.settings.lock().clone()
}

#[tauri::command]
pub fn save_settings(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    settings: AppSettings,
) -> Result<AppSettings, AppError> {
    persist_settings(&app, ctx.inner().as_ref(), settings)
}

#[tauri::command]
pub fn inspect_text_replacement_regex(
    pattern: String,
    case_sensitive: bool,
    samples: Vec<String>,
) -> crate::text_replacements::RegexInspection {
    crate::text_replacements::inspect_regex(&pattern, case_sensitive, &samples)
}

#[tauri::command]
pub async fn export_settings_file(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
) -> Result<bool, AppError> {
    use tauri_plugin_dialog::DialogExt;
    let text = crate::settings_transfer::export(&ctx.settings.lock())?;
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("JSON", &["json"])
            .set_file_name("voxely-settings.json")
            .blocking_save_file()
        else {
            return Ok(false);
        };
        let path = file
            .into_path()
            .map_err(|err| AppError::StorageFailed(err.to_string()))?;
        let temporary = path.with_file_name(format!(".voxely-export-{}.tmp", uuid::Uuid::new_v4()));
        let result =
            std::fs::write(&temporary, text).and_then(|()| std::fs::rename(&temporary, &path));
        if let Err(err) = result {
            let _ = std::fs::remove_file(&temporary);
            return Err(AppError::StorageFailed(err.to_string()));
        }
        Ok(true)
    })
    .await
    .map_err(|err| AppError::StorageFailed(err.to_string()))?
}

#[tauri::command]
pub async fn read_settings_file(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
) -> Result<Option<String>, AppError> {
    use tauri_plugin_dialog::DialogExt;
    let current = ctx.settings.lock().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let Some(file) = app
            .dialog()
            .file()
            .add_filter("JSON", &["json"])
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = file
            .into_path()
            .map_err(|err| AppError::StorageFailed(err.to_string()))?;
        let file =
            std::fs::File::open(path).map_err(|err| AppError::StorageFailed(err.to_string()))?;
        let text = crate::settings_transfer::read(file)?;
        crate::settings_transfer::import(&text, &current)?;
        Ok(Some(text))
    })
    .await
    .map_err(|err| AppError::StorageFailed(err.to_string()))?
}

#[tauri::command]
pub fn import_settings(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    data: String,
) -> Result<AppSettings, AppError> {
    persist_settings_with(
        &app,
        ctx.inner().as_ref(),
        |current| crate::settings_transfer::import(&data, current),
        false,
        false,
        false,
    )
}

fn persist_settings(
    app: &AppHandle,
    ctx: &AppContext,
    settings: AppSettings,
) -> Result<AppSettings, AppError> {
    persist_settings_inner(app, ctx, settings, true, false)
}

fn persist_settings_inner(
    app: &AppHandle,
    ctx: &AppContext,
    settings: AppSettings,
    run_retention: bool,
    allow_retention_change: bool,
) -> Result<AppSettings, AppError> {
    persist_settings_with(
        app,
        ctx,
        |_| Ok(settings),
        run_retention,
        allow_retention_change,
        false,
    )
}

fn persist_settings_with(
    app: &AppHandle,
    ctx: &AppContext,
    prepare: impl FnOnce(&AppSettings) -> Result<AppSettings, AppError>,
    run_retention: bool,
    allow_retention_change: bool,
    reset_disclosure: bool,
) -> Result<AppSettings, AppError> {
    let _writer = ctx.settings_write_gate.lock();
    let previous = ctx.settings.lock().clone();
    let mut settings = prepare(&previous)?;
    settings.retry.validate()?;
    settings.mic_tune.validate()?;
    validate_settings_graph(&settings)?;
    settings.retention_policy_confirmed = previous.retention_policy_confirmed;
    if !allow_retention_change
        && (settings.retention != previous.retention
            || settings.storage_limit != previous.storage_limit)
    {
        return Err(AppError::RequestValidationFailed(
            "retention changes require preview and confirmation".into(),
        ));
    }
    settings.first_run_complete = !reset_disclosure && previous.first_run_complete;
    if settings.write_seq != 0 && settings.write_seq <= previous.write_seq {
        return Ok(previous);
    }
    if settings.hotkey != previous.hotkey {
        crate::app::shortcuts::parse_hotkey(&settings.hotkey)?;
    }
    let hotkey_changed = settings.hotkey != previous.hotkey;
    let autostart_changed = settings.start_with_windows != previous.start_with_windows;
    if let Err(error) = commit_settings_snapshot(ctx, &mut settings, &previous, |snapshot| {
        ctx.transport
            .lock()
            .sync(snapshot.retry.to_policy().connect_timeout)?;
        if hotkey_changed {
            crate::app::shortcuts::sync_shortcuts(app)?;
        }
        if autostart_changed {
            crate::app::lifecycle::sync_autostart(app, snapshot.start_with_windows)?;
        }
        Ok(())
    }) {
        let restored = ctx.settings.lock().clone();
        let _ = app.emit_to("main", "settings://changed", restored.clone());
        let _ = app.emit_to("overlay", "settings://changed", restored);
        return Err(error);
    }
    let _ = app.emit_to("main", "settings://changed", settings.clone());
    let _ = app.emit_to("overlay", "settings://changed", settings.clone());
    if run_retention
        && (settings.retention != previous.retention
            || settings.storage_limit != previous.storage_limit)
    {
        let _ = crate::app::session::apply_configured_retention(ctx);
    }
    if previous.ui_language != settings.ui_language {
        let _ = configure_tray(app);
    }
    if settings.debug_logging != previous.debug_logging {
        crate::logging::apply_debug_logging(settings.debug_logging);
    }
    Ok(settings)
}

// The writer gate is held by the caller. A failed multi-field import restores the
// entire snapshot; a fresh sequence lets subscribers accept the rollback.
fn commit_settings_snapshot(
    ctx: &AppContext,
    settings: &mut AppSettings,
    previous: &AppSettings,
    mut synchronize: impl FnMut(&AppSettings) -> Result<(), AppError>,
) -> Result<(), AppError> {
    if !write_ordered_settings_snapshot(ctx, settings, previous)? {
        return Ok(());
    }
    if let Err(error) = synchronize(settings) {
        let mut restored = previous.clone();
        restored.write_seq = settings.write_seq.saturating_add(1);
        write_settings_snapshot(ctx, &restored)?;
        if let Err(rollback_error) = synchronize(&restored) {
            return Err(AppError::StorageFailed(format!("Settings were restored, but runtime rollback failed: {rollback_error}; original error: {error}")));
        }
        return Err(error);
    }
    Ok(())
}

fn write_settings_snapshot(ctx: &AppContext, settings: &AppSettings) -> Result<(), AppError> {
    settings.save(&ctx.settings_path)?;
    let policy_changed = {
        let mut current = ctx.settings.lock();
        let changed = current.close_to_tray != settings.close_to_tray;
        *current = settings.clone();
        changed
    };
    if policy_changed {
        crate::runtime_diagnostics::record(crate::runtime_diagnostics::Event::ClosePolicyChanged {
            close_to_tray: settings.close_to_tray,
            write_seq: settings.write_seq,
        });
    }
    Ok(())
}

fn write_ordered_settings_snapshot(
    ctx: &AppContext,
    settings: &mut AppSettings,
    previous: &AppSettings,
) -> Result<bool, AppError> {
    if settings.write_seq != 0 && settings.write_seq <= previous.write_seq {
        return Ok(false);
    }
    settings.write_seq = settings.write_seq.max(previous.write_seq.saturating_add(1));
    write_settings_snapshot(ctx, settings)?;
    Ok(true)
}

#[tauri::command]
pub fn acknowledge_first_run_disclosure(
    ctx: State<'_, Arc<AppContext>>,
) -> Result<AppSettings, AppError> {
    let _writer = ctx.settings_write_gate.lock();
    let mut settings = ctx.settings.lock().clone();
    settings.first_run_complete = true;
    settings.write_seq = settings.write_seq.saturating_add(1);
    settings.save(&ctx.settings_path)?;
    *ctx.settings.lock() = settings.clone();
    Ok(settings)
}

#[tauri::command]
pub fn list_history(ctx: State<'_, Arc<AppContext>>) -> Result<Vec<Recording>, AppError> {
    ctx.history.lock().list(500)
}

#[tauri::command]
pub fn preview_retention_settings(
    ctx: State<'_, Arc<AppContext>>,
    settings: AppSettings,
) -> Result<crate::history::retention::RetentionPreview, AppError> {
    validate_settings_graph(&settings)?;
    let protected = crate::app::operations::protected_recording_ids(ctx.inner());
    let protected_names = crate::app::operations::protected_audio_names(ctx.inner());
    crate::history::retention::preview_retention(
        &ctx.history.lock(),
        &crate::history::repository::audio_dir(&ctx.data_dir),
        crate::history::retention::Retention::from_setting(&settings.retention),
        settings.storage_limit_bytes(),
        &protected,
        &protected_names,
    )
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetentionApplyResult {
    pub settings: AppSettings,
    pub deleted: Vec<String>,
    pub failed: Vec<String>,
}

#[tauri::command]
pub fn apply_retention_settings(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    settings: AppSettings,
    expected_preview: crate::history::retention::RetentionPreview,
    confirmed: bool,
) -> Result<RetentionApplyResult, AppError> {
    if !confirmed {
        return Err(AppError::RequestValidationFailed(
            "retention confirmation required".into(),
        ));
    }
    let requested_retention = settings.retention.clone();
    let requested_storage_limit = settings.storage_limit.clone();
    settings.retry.validate()?;
    settings.mic_tune.validate()?;
    validate_settings_graph(&settings)?;
    let _admission = crate::app::operations::lock_admission(ctx.inner());
    let protected = crate::app::operations::protected_recording_ids(ctx.inner());
    let names = crate::app::operations::protected_audio_names(ctx.inner());
    let audio_root = crate::history::repository::audio_dir(&ctx.data_dir);
    let current_preview = crate::history::retention::preview_retention(
        &ctx.history.lock(),
        &audio_root,
        crate::history::retention::Retention::from_setting(&requested_retention),
        settings.storage_limit_bytes(),
        &protected,
        &names,
    )?;
    if current_preview != expected_preview {
        return Err(AppError::RequestValidationFailed(
            "retention preview changed; review the updated preview before applying".into(),
        ));
    }
    let persisted = persist_settings_inner(&app, ctx.inner().as_ref(), settings, false, true)?;
    if persisted.retention != requested_retention
        || persisted.storage_limit != requested_storage_limit
    {
        return Err(AppError::RequestValidationFailed(
            "retention settings changed before they could be applied".into(),
        ));
    }
    let settings = {
        let _writer = ctx.settings_write_gate.lock();
        let mut settings = ctx.settings.lock().clone();
        settings.retention_policy_confirmed = true;
        write_settings_snapshot(ctx.inner(), &settings)?;
        *ctx.settings_recovery.lock() = false;
        settings
    };
    let result = crate::history::retention::apply_retention_recording_ids(
        &ctx.history.lock(),
        &audio_root,
        &expected_preview.recording_ids_to_delete,
        &protected,
        &names,
    )?;
    ctx.emit_history(&app);
    Ok(RetentionApplyResult {
        settings,
        deleted: result.deleted,
        failed: result.failed,
    })
}

#[tauri::command]
pub fn list_history_summaries(
    ctx: State<'_, Arc<AppContext>>,
    cursor: Option<String>,
    limit: Option<i64>,
    query: Option<String>,
) -> Result<crate::history::repository::HistorySummaryPage, AppError> {
    ctx.history
        .lock()
        .list_summaries_page(cursor.as_deref(), limit.unwrap_or(50), query.as_deref())
}

#[tauri::command]
pub fn search_history(
    ctx: State<'_, Arc<AppContext>>,
    query: String,
    cursor: Option<String>,
    limit: Option<i64>,
) -> Result<crate::history::repository::HistorySummaryPage, AppError> {
    ctx.history.lock().list_summaries_page(
        cursor.as_deref(),
        limit.unwrap_or(50),
        Some(query.as_str()),
    )
}

#[tauri::command]
pub fn get_usage_statistics(
    ctx: State<'_, Arc<AppContext>>,
    start: String,
    end: String,
) -> Result<crate::history::repository::UsageStatistics, AppError> {
    let start = chrono::DateTime::parse_from_rfc3339(&start)
        .map_err(|e| AppError::StorageFailed(e.to_string()))?
        .with_timezone(&chrono::Utc);
    let end = chrono::DateTime::parse_from_rfc3339(&end)
        .map_err(|e| AppError::StorageFailed(e.to_string()))?
        .with_timezone(&chrono::Utc);
    let first_day = start.with_timezone(&chrono::Local).date_naive();
    let last_day = (end - chrono::Duration::nanoseconds(1))
        .with_timezone(&chrono::Local)
        .date_naive();
    if end <= start || last_day < first_day || (last_day - first_day).num_days() >= 90 {
        return Err(AppError::StorageFailed(
            "statistics range must be 1-90 days".into(),
        ));
    }
    ctx.history.lock().get_usage_statistics(start, end)
}

#[tauri::command]
pub fn get_recording(
    ctx: State<'_, Arc<AppContext>>,
    id: String,
) -> Result<Option<Recording>, AppError> {
    ctx.history.lock().get(&id)
}

#[tauri::command]
pub fn delete_history_item(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    id: String,
) -> Result<(), AppError> {
    let _admission = crate::app::operations::lock_admission(ctx.inner());
    if crate::app::operations::history_recording_is_protected(ctx.inner(), &id) {
        return Err(AppError::TranscriptionInProgress);
    }
    let rec = ctx
        .history
        .lock()
        .get(&id)?
        .ok_or_else(|| AppError::StorageFailed("not found".into()))?;
    let root = crate::history::repository::audio_dir(&ctx.data_dir);
    let history = ctx.history.lock();
    let deletion = crate::history::retention::delete_recording_and_usage(&history, &root, &rec);
    drop(history);
    ctx.emit_history(&app);
    if !deletion? {
        return Err(AppError::StorageFailed("recording missing".into()));
    }
    Ok(())
}

#[tauri::command]
pub fn delete_all_history(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
) -> Result<crate::history::retention::DeleteAllResult, AppError> {
    let _admission = crate::app::operations::lock_admission(ctx.inner());
    let root = crate::history::repository::audio_dir(&ctx.data_dir);
    let protected = crate::app::operations::protected_recording_ids(ctx.inner());
    let mut result =
        crate::history::retention::delete_all_recordings(&ctx.history.lock(), &root, &protected)?;
    if !crate::app::operations::system_busy(ctx.inner()) {
        result.failed.extend(clear_idle_audio_after_history_delete(
            ctx.inner(),
            &root,
            &_admission,
        ));
        crate::app::compare::emit_compare(&app);
    } else {
        result.failed.push("active audio samples".into());
    }
    clear_usage_after_delete_all(&ctx.history.lock(), &result, &protected)?;
    ctx.emit_history(&app);
    Ok(result)
}

fn clear_idle_audio_after_history_delete(
    ctx: &AppContext,
    root: &Path,
    _admission: &parking_lot::MutexGuard<'_, ()>,
) -> Vec<String> {
    let mut previews = ctx.filter_previews.lock();
    previews.invalidate();
    let mut failed = crate::history::retention::remove_filter_artifacts(root);
    drop(previews);
    failed.extend(crate::app::compare::remove_compare_artifacts(root));
    // Failed deletion can leave an older take on disk. Keep the monotonic
    // nonce and publication revision so future takes never reuse its paths.
    ctx.compare_state.lock().reset();
    failed
}

fn clear_usage_after_delete_all(
    history: &crate::history::repository::HistoryRepo,
    result: &crate::history::retention::DeleteAllResult,
    protected_ids: &std::collections::HashSet<String>,
) -> Result<(), AppError> {
    if protected_ids.is_empty() && history.count(None)? == 0 {
        history.clear_usage_statistics()?;
    } else {
        for id in &result.deleted {
            history.delete_usage_for_recording(id)?;
        }
    }
    Ok(())
}

#[tauri::command]
pub fn list_microphones(ctx: State<'_, Arc<AppContext>>) -> Result<Vec<InputDeviceInfo>, AppError> {
    let mut list = devices()?;
    let selected = ctx.settings.lock().input_device.clone();
    crate::audio::devices::annotate_missing_selection(&mut list, &selected);
    Ok(list)
}

#[tauri::command]
pub fn get_meter(app: AppHandle) -> crate::audio::capture::MeterSample {
    current_meter(&app)
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DspPreview {
    pub original_path: String,
    pub processed_path: String,
    pub peak: f32,
    pub rms: f32,
    pub clip_count: u32,
    pub nonce: u64,
    #[serde(skip)]
    _lease: Arc<crate::history::retention::FilterPreviewLease>,
}

fn preview_from_original(ctx: &AppContext, original: &Path) -> Result<DspPreview, AppError> {
    preview_from_original_interested(ctx, original, None)
}

fn preview_from_original_interested(
    ctx: &AppContext,
    original: &Path,
    interest: Option<std::sync::Weak<()>>,
) -> Result<DspPreview, AppError> {
    let generation = {
        let _admission = crate::app::operations::lock_admission(ctx);
        ctx.filter_previews.lock().reserve()
    };
    let abandoned = || {
        interest
            .as_ref()
            .is_some_and(|interest| interest.strong_count() == 0)
    };
    if abandoned() {
        return Err(AppError::Cancelled);
    }
    let samples = read_pcm16_wav(original)?;
    let preset = ctx.settings.lock().active_preset();
    let (original_listen, processed, metrics, _) = prepare_listen_preview(preset, samples)?;
    publish_prepared_preview(
        ctx,
        generation,
        original_listen,
        processed,
        metrics,
        interest,
    )
}

fn publish_prepared_preview(
    ctx: &AppContext,
    generation: u64,
    original_listen: Vec<f32>,
    processed: Vec<f32>,
    metrics: crate::dsp::metrics::AudioMetrics,
    interest: Option<std::sync::Weak<()>>,
) -> Result<DspPreview, AppError> {
    publish_prepared_preview_with(ctx, generation, metrics, interest, |original, output| {
        write_pcm16_wav(original, SAMPLE_RATE, &original_listen)?;
        write_pcm16_wav(output, SAMPLE_RATE, &processed)
    })
}

fn publish_prepared_preview_with(
    ctx: &AppContext,
    generation: u64,
    metrics: crate::dsp::metrics::AudioMetrics,
    interest: Option<std::sync::Weak<()>>,
    write: impl FnOnce(&Path, &Path) -> Result<(), AppError>,
) -> Result<DspPreview, AppError> {
    let audio_root = crate::history::repository::audio_dir(&ctx.data_dir);
    // No file exists yet, so reserving collision-free names needs no UI gate.
    let lease = crate::history::retention::FilterPreviewLease::new(&audio_root)?;
    let abandoned = || {
        interest
            .as_ref()
            .is_some_and(|interest| interest.strong_count() == 0)
    };
    let reservation = {
        let _admission = crate::app::operations::lock_admission(ctx);
        if abandoned()
            || !ctx.filter_previews.lock().is_current(generation)
            || ctx
                .shutdown_requested
                .load(std::sync::atomic::Ordering::SeqCst)
        {
            return Err(AppError::Cancelled);
        }
        crate::app::operations::AudioWriteReservation::reserve(ctx, lease.names())?
    };
    let (original_preview, processed_path) = lease.paths();
    let written = write(&original_preview, &processed_path);
    let published = match written {
        Ok(()) => {
            let _admission = crate::app::operations::lock_admission(ctx);
            let mut owner = ctx.filter_previews.lock();
            if abandoned()
                || !owner.is_current(generation)
                || ctx
                    .shutdown_requested
                    .load(std::sync::atomic::Ordering::SeqCst)
            {
                Err(AppError::Cancelled)
            } else {
                // Return the retired lease: its destructor removes files and
                // must run after releasing both owner and admission.
                Ok(owner.publish(&lease, interest.is_none()))
            }
        }
        Err(error) => Err(error),
    };
    let retired = match published {
        Ok(retired) => retired,
        Err(error) => {
            drop(lease);
            drop(reservation);
            return Err(error);
        }
    };
    drop(retired);
    drop(reservation);
    Ok(DspPreview {
        original_path: original_preview.to_string_lossy().into_owned(),
        processed_path: processed_path.to_string_lossy().into_owned(),
        peak: metrics.peak,
        rms: metrics.rms,
        clip_count: metrics.clip_count,
        nonce: generation,
        _lease: lease,
    })
}

fn finish_filter_start<T>(
    ctx: &AppContext,
    generation: u64,
    started: Result<T, AppError>,
    publish: impl FnOnce(T),
    discard: impl FnOnce(T),
) -> Result<(), AppError> {
    let _admission = crate::app::operations::lock_admission(ctx);
    if ctx
        .filter_generation
        .load(std::sync::atomic::Ordering::SeqCst)
        != generation
    {
        match started {
            Ok(session) => {
                drop(_admission);
                discard(session);
            }
            Err(_) => {
                ctx.filter_recording
                    .store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
        return Err(AppError::Cancelled);
    }
    match started {
        Ok(session) => {
            publish(session);
            Ok(())
        }
        Err(err) => {
            ctx.filter_recording
                .store(false, std::sync::atomic::Ordering::SeqCst);
            Err(err)
        }
    }
}

#[tauri::command]
pub async fn preview_dsp(ctx: State<'_, Arc<AppContext>>) -> Result<Option<DspPreview>, AppError> {
    let ctx = ctx.inner().clone();
    tokio::task::spawn_blocking(move || {
        ctx.settings.lock().mic_tune.validate()?;
        let audio_root = crate::history::repository::audio_dir(&ctx.data_dir);
        let original = audio_root.join("filter-sample.wav");
        match std::fs::metadata(&original) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(AppError::StorageFailed(error.to_string())),
            Ok(_) => {}
        }
        preview_from_original(&ctx, &original).map(Some)
    })
    .await
    .map_err(|e| AppError::AudioProcessingFailed(e.to_string()))?
}

#[tauri::command]
pub async fn start_filter_sample(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
) -> Result<(), AppError> {
    ctx.settings.lock().mic_tune.validate()?;
    let (generation, previous_meter) = {
        let _admission = crate::app::operations::lock_admission(ctx.inner());
        if crate::app::operations::system_busy(ctx.inner()) {
            return Err(AppError::TranscriptionInProgress);
        }
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        ctx.pending_native_capture_starts
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let generation = ctx
            .filter_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        (generation, take_meter_monitor_for_release(ctx.inner()))
    };
    let dest = crate::history::repository::audio_dir(&ctx.data_dir).join("filter-sample.wav");
    let settings = ctx.settings.lock().clone();
    let device = if settings.input_device == "default" {
        None
    } else {
        Some(settings.input_device.clone())
    };
    let ctx = ctx.inner().clone();
    let worker_ctx = ctx.clone();
    let worker_app = app.clone();
    let started = tokio::task::spawn_blocking(move || {
        let late_ctx = worker_ctx.clone();
        let late_app = worker_app.clone();
        let ready = previous_meter
            .map(|session| stop_meter_capture(&worker_ctx, session))
            .unwrap_or(Ok(()))
            .and_then(|()| {
                if worker_ctx
                    .filter_generation
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == generation
                    && !worker_ctx
                        .shutdown_requested
                        .load(std::sync::atomic::Ordering::SeqCst)
                {
                    Ok(())
                } else {
                    Err(AppError::Cancelled)
                }
            })
            .map_err(|error| crate::audio::capture::CaptureStartFailure {
                error,
                native_worker_pending: false,
            });
        let started = ready.and_then(|()| {
            CaptureSession::start_with_late_completion(device.as_deref(), dest, move || {
                let _admission = crate::app::operations::lock_admission(&late_ctx);
                if late_ctx
                    .shutdown_requested
                    .load(std::sync::atomic::Ordering::SeqCst)
                {
                    late_ctx
                        .filter_recording
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                } else {
                    release_filter_capture_reservation(&late_ctx, generation);
                }
                crate::app::session::release_pending_native_capture_start(&late_ctx);
                if late_ctx
                    .filter_generation
                    .load(std::sync::atomic::Ordering::SeqCst)
                    == generation
                    && !late_ctx
                        .filter_recording
                        .load(std::sync::atomic::Ordering::SeqCst)
                {
                    let _ = late_app.emit_to("main", "filter://sample", false);
                }
                drop(_admission);
                crate::app::session::schedule_deferred_shutdown_exit(&late_app, &late_ctx);
            })
        });
        let native_worker_pending = started
            .as_ref()
            .err()
            .is_some_and(|failure| failure.native_worker_pending);
        let started = if native_worker_pending {
            match started {
                Err(failure) => Err(failure.error),
                Ok(_) => unreachable!("native worker pending requires a timed-out start"),
            }
        } else {
            finish_filter_start(
                &worker_ctx,
                generation,
                started.map_err(|failure| failure.error),
                |session| {
                    *worker_ctx.preview_capture.lock() = Some(session);
                },
                |session| {
                    let done_ctx = worker_ctx.clone();
                    let done_app = worker_app.clone();
                    crate::app::session::stop_capture_discard_during_shutdown(
                        Arc::clone(&worker_ctx),
                        worker_app.clone(),
                        session,
                        move || {
                            done_ctx
                                .filter_recording
                                .store(false, std::sync::atomic::Ordering::SeqCst);
                            let _ = done_app.emit_to("main", "filter://sample", false);
                        },
                    );
                },
            )
        };
        if !native_worker_pending {
            crate::app::session::release_pending_native_capture_start(&worker_ctx);
            crate::app::session::schedule_deferred_shutdown_exit(&worker_app, &worker_ctx);
        }
        (started, native_worker_pending)
    })
    .await
    .unwrap_or_else(|e| (Err(AppError::AudioCaptureFailed(e.to_string())), false));
    let (started, native_worker_pending) = started;
    if let Err(err) = started {
        if !native_worker_pending
            && ctx
                .filter_generation
                .load(std::sync::atomic::Ordering::SeqCst)
                == generation
        {
            ctx.filter_recording
                .store(false, std::sync::atomic::Ordering::SeqCst);
            let _ = app.emit_to("main", "filter://sample", false);
        }
        return Err(err);
    }
    let _ = app.emit_to("main", "filter://sample", true);
    let watcher_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            if ctx
                .filter_generation
                .load(std::sync::atomic::Ordering::SeqCst)
                != generation
            {
                break;
            }
            let finished = ctx
                .preview_capture
                .lock()
                .as_ref()
                .is_some_and(CaptureSession::is_finished);
            if finished {
                if let Err(err) =
                    stop_filter_sample(watcher_app.clone(), watcher_app.state::<Arc<AppContext>>())
                        .await
                {
                    let _ = watcher_app.emit_to("main", "filter://error", err.code());
                }
                break;
            }
        }
    });
    Ok(())
}

#[tauri::command]
pub async fn stop_filter_sample(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
) -> Result<DspPreview, AppError> {
    let (session, stop_generation) = {
        let _admission = crate::app::operations::lock_admission(ctx.inner());
        let session = ctx.preview_capture.lock().take();
        let generation = if session.is_some() {
            ctx.filter_generation
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                + 1
        } else {
            ctx.filter_generation
                .load(std::sync::atomic::Ordering::SeqCst)
        };
        (session, generation)
    };
    let had_session = session.is_some();
    let ctx = ctx.inner().clone();
    let result_ctx = ctx.clone();
    let app_for_late_result = app.clone();
    let timed_out = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let timed_out_worker = Arc::clone(&timed_out);
    let preview = tokio::task::spawn_blocking(move || {
        let session =
            session.ok_or_else(|| AppError::AudioCaptureFailed("sample not started".into()))?;
        let cleanup = session.cleanup_handle();
        let late_cleanup = cleanup.clone();
        let late_handler = filter_late_result_handler(
            ctx.clone(),
            stop_generation,
            Some(app_for_late_result.clone()),
        );
        let late_app = app_for_late_result;
        let outcome = session.stop_with_late_result(move |_| {
            late_cleanup.discard_late_result();
            late_handler();
            let _ = late_app.emit_to("main", "filter://sample", false);
        });
        let result = match outcome {
            CaptureStopOutcome::Completed(Ok(result)) => result,
            CaptureStopOutcome::Completed(Err(err)) => {
                cleanup.discard_late_result();
                return Err(err);
            }
            CaptureStopOutcome::TimedOut(err) => {
                timed_out_worker.store(true, std::sync::atomic::Ordering::SeqCst);
                cleanup.discard_late_result();
                return Err(err);
            }
        };
        if let Err(err) = crate::audio::capture::validate_capture_result(&result) {
            cleanup.discard_late_result();
            return Err(err);
        }
        preview_from_original(&ctx, &result.path)
    })
    .await;
    if had_session && !timed_out.load(std::sync::atomic::Ordering::SeqCst) {
        result_ctx
            .filter_recording
            .store(false, std::sync::atomic::Ordering::SeqCst);
        crate::app::session::schedule_deferred_shutdown_exit(&app, &result_ctx);
    }
    let _ = app.emit_to("main", "filter://sample", false);
    preview.map_err(|e| AppError::AudioProcessingFailed(e.to_string()))?
}

fn release_filter_capture_reservation(ctx: &AppContext, generation: u64) {
    if ctx
        .shutdown_requested
        .load(std::sync::atomic::Ordering::SeqCst)
        || ctx
            .filter_generation
            .load(std::sync::atomic::Ordering::SeqCst)
            == generation
    {
        ctx.filter_recording
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

fn filter_late_result_handler(
    ctx: Arc<AppContext>,
    generation: u64,
    app: Option<AppHandle>,
) -> impl FnOnce() + Send + 'static {
    move || {
        release_filter_capture_reservation(&ctx, generation);
        if let Some(app) = app.as_ref() {
            crate::app::session::schedule_deferred_shutdown_exit(app, &ctx);
        }
    }
}

#[tauri::command]
pub async fn start_input_meter(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    owner: String,
) -> Result<bool, AppError> {
    let ctx = ctx.inner().clone();
    let meter_app = app.clone();
    let Some(generation) = reserve_meter_monitor(&ctx, &owner) else {
        return Ok(false);
    };
    tokio::task::spawn_blocking(move || start_meter_monitor(&ctx, generation, &meter_app))
        .await
        .map_err(|e| AppError::AudioCaptureFailed(e.to_string()))?
}

#[tauri::command]
pub async fn stop_input_meter(
    ctx: State<'_, Arc<AppContext>>,
    owner: String,
) -> Result<(), AppError> {
    let ctx = ctx.inner().clone();
    tokio::task::spawn_blocking(move || {
        let session = take_owned_meter_monitor(&ctx, &owner);
        if let Some(session) = session {
            stop_meter_capture(&ctx, session)?;
        }
        Ok::<(), AppError>(())
    })
    .await
    .map_err(|e| AppError::AudioCaptureFailed(e.to_string()))??;
    Ok(())
}

#[tauri::command]
pub async fn check_for_updates(app: AppHandle) -> Result<String, AppError> {
    let outcome = crate::updates::check_updates(&app, true).await;
    Ok(outcome.as_str().into())
}

#[tauri::command]
pub async fn install_update(app: AppHandle) -> Result<String, AppError> {
    let outcome = crate::updates::install_available_update(&app).await;
    Ok(outcome.as_str().into())
}

#[tauri::command]
pub fn show_system_notification(
    app: AppHandle,
    title: String,
    body: String,
) -> Result<(), AppError> {
    crate::notify::show_if_enabled(&app, &title, &body)
}

#[tauri::command]
pub fn api_key_configured(provider: Option<TranscriptionProvider>) -> bool {
    has_api_key(provider.unwrap_or_default())
}

#[tauri::command]
pub fn store_api_key(
    app: AppHandle,
    key: String,
    provider: Option<TranscriptionProvider>,
) -> Result<bool, AppError> {
    let provider = provider.unwrap_or_default();
    let key_value = key.trim();
    let wrong_provider = match provider {
        TranscriptionProvider::OpenAi => key_value.starts_with("sk-or-"),
        TranscriptionProvider::OpenRouter => {
            key_value.starts_with("sk-proj-") || key_value.starts_with("sk-svcacct-")
        }
    };
    if key_value.len() < 8 || wrong_provider {
        return Err(AppError::InvalidApiKey);
    }
    set_api_key(provider, &key)?;
    let _ = app.emit("credentials://changed", ());
    Ok(true)
}

#[tauri::command]
pub async fn test_openrouter(ctx: State<'_, Arc<AppContext>>) -> Result<String, AppError> {
    let key = crate::windows_int::credentials::get_api_key()?.ok_or(AppError::InvalidApiKey)?;
    let models = list_transcription_models(&ctx.clone_transport_client()?, &key).await?;
    let selected_model = ctx.settings.lock().model.clone();
    crate::transcription::openrouter::ensure_transcription_model_available(
        &selected_model,
        &models,
    )?;
    Ok(selected_model)
}

#[tauri::command]
pub async fn test_openai(ctx: State<'_, Arc<AppContext>>) -> Result<String, AppError> {
    let key = crate::windows_int::credentials::get_provider_key(TranscriptionProvider::OpenAi)?
        .ok_or(AppError::InvalidApiKey)?;
    crate::transcription::openrouter::check_openai_model(&ctx.clone_transport_client()?, &key).await
}

#[tauri::command]
pub async fn discover_models(ctx: State<'_, Arc<AppContext>>) -> Result<Vec<SttModel>, AppError> {
    let key = crate::windows_int::credentials::get_api_key()?.ok_or(AppError::InvalidApiKey)?;
    list_transcription_models(&ctx.clone_transport_client()?, &key).await
}

#[tauri::command]
pub fn toggle_dictation(app: AppHandle) -> Result<(), AppError> {
    crate::app::shortcuts::toggle_dictation(&app)
}

#[tauri::command]
pub fn cancel_dictation(app: AppHandle) -> Result<(), AppError> {
    crate::app::shortcuts::cancel_dictation(&app)
}

#[tauri::command]
pub async fn cancel_overlay_dictation(
    app: AppHandle,
    generation: u64,
    epoch: u64,
) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::app::session::cancel_recording_from_hud(&app, generation, epoch)
    })
    .await
    .map_err(|error| AppError::AudioCaptureFailed(error.to_string()))?
}

#[tauri::command]
pub fn set_hotkey_capture(app: AppHandle, capturing: bool) -> Result<(), AppError> {
    crate::app::shortcuts::set_hotkeys_suspended(&app, capturing)
}

#[tauri::command]
pub async fn retry_recording(
    app: AppHandle,
    id: String,
    provider: TranscriptionProvider,
) -> Result<Recording, AppError> {
    crate::app::session::manual_history_transcription(app, id, false, provider).await
}

#[tauri::command]
pub async fn manual_reprocess(
    app: AppHandle,
    recording_id: String,
    provider: TranscriptionProvider,
) -> Result<Recording, AppError> {
    crate::app::session::manual_history_transcription(app, recording_id, true, provider).await
}

#[tauri::command]
pub fn cancel_history_retry(app: AppHandle, id: String) -> Result<(), AppError> {
    crate::app::session::cancel_history_retry(&app, &id)
}

#[tauri::command]
pub fn open_logs(ctx: State<'_, Arc<AppContext>>) -> Result<(), AppError> {
    let dir = ctx.data_dir.join("logs");
    std::fs::create_dir_all(&dir).map_err(|e| AppError::StorageFailed(e.to_string()))?;
    tauri_plugin_opener::open_path(dir, None::<&str>)
        .map_err(|e| AppError::StorageFailed(e.to_string()))
}

#[tauri::command]
pub fn open_settings_dir(ctx: State<'_, Arc<AppContext>>) -> Result<(), AppError> {
    let dir = ctx
        .settings_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| ctx.data_dir.clone());
    std::fs::create_dir_all(&dir).map_err(|e| AppError::StorageFailed(e.to_string()))?;
    tauri_plugin_opener::open_path(dir, None::<&str>)
        .map_err(|e| AppError::StorageFailed(e.to_string()))
}

#[tauri::command]
pub fn reset_settings(
    app: AppHandle,
    ctx: State<'_, Arc<AppContext>>,
    wipe_api_key: bool,
) -> Result<AppSettings, AppError> {
    if wipe_api_key {
        let openrouter = delete_api_key(TranscriptionProvider::OpenRouter);
        let openai = delete_api_key(TranscriptionProvider::OpenAi);
        let _ = app.emit("credentials://changed", ());
        openrouter?;
        openai?;
    }
    persist_settings_with(
        &app,
        ctx.inner().as_ref(),
        |current| {
            let mut reset = AppSettings::reset_user_settings(false);
            reset.retention = current.retention.clone();
            reset.storage_limit = current.storage_limit.clone();
            Ok(reset)
        },
        false,
        false,
        wipe_api_key,
    )
}

#[tauri::command]
pub fn open_audio_dir(ctx: State<'_, Arc<AppContext>>) -> Result<(), AppError> {
    let dir = crate::history::repository::audio_dir(&ctx.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| AppError::StorageFailed(e.to_string()))?;
    tauri_plugin_opener::open_path(dir, None::<&str>)
        .map_err(|e| AppError::StorageFailed(e.to_string()))
}

#[tauri::command]
pub fn copy_transcript(text: String) -> Result<(), AppError> {
    native::clipboard_copy(&text)
}

#[tauri::command]
pub fn open_github(page: Option<String>) -> Result<(), AppError> {
    tauri_plugin_opener::open_url(
        crate::app::lifecycle::github_page_url(page.as_deref()),
        None::<&str>,
    )
    .map_err(|e| AppError::StorageFailed(e.to_string()))
}

#[tauri::command]
pub fn reset_main_window(app: AppHandle) -> Result<(), AppError> {
    crate::app::lifecycle::reset_main_window(&app)
}

#[tauri::command]
pub fn open_openrouter_models() -> Result<(), AppError> {
    tauri_plugin_opener::open_url(
        crate::app::lifecycle::OPENROUTER_TRANSCRIPTION_MODELS_URL,
        None::<&str>,
    )
    .map_err(|e| AppError::StorageFailed(e.to_string()))
}

#[tauri::command]
pub fn run_retention(ctx: State<'_, Arc<AppContext>>) -> Result<Vec<String>, AppError> {
    crate::app::session::apply_configured_retention(ctx.as_ref())
}

#[tauri::command]
pub fn overlay_timing(ctx: State<'_, Arc<AppContext>>) -> Option<u128> {
    ctx.overlay_timeline.lock().elapsed_ms()
}

#[tauri::command]
pub fn overlay_timeline(ctx: State<'_, Arc<AppContext>>) -> OverlayTimingReport {
    ctx.overlay_timeline.lock().report()
}

#[tauri::command]
pub fn overlay_mark_frame(ctx: State<'_, Arc<AppContext>>, phase: String) {
    ctx.overlay_timeline.lock().mark_phase(&phase);
}

#[tauri::command]
pub fn recording_audio_url(
    ctx: State<'_, Arc<AppContext>>,
    id: String,
) -> Result<Option<String>, AppError> {
    let rec = ctx
        .history
        .lock()
        .get(&id)?
        .ok_or_else(|| AppError::StorageFailed("not found".into()))?;
    let root = crate::history::repository::audio_dir(&ctx.data_dir);
    existing_recording_audio(&rec, &root)
        .map(|path| path.map(|path| path.to_string_lossy().into_owned()))
}

fn existing_recording_audio(rec: &Recording, root: &Path) -> Result<Option<PathBuf>, AppError> {
    crate::history::retention::resolve_recording_audio(
        root,
        [
            rec.processed_audio_path.as_deref(),
            rec.raw_audio_path.as_deref(),
        ]
        .into_iter()
        .flatten(),
    )
}

#[tauri::command]
pub async fn recording_api_audio(
    ctx: State<'_, Arc<AppContext>>,
    id: String,
) -> Result<tauri::ipc::Response, AppError> {
    recording_api_audio_bytes(ctx, id)
        .await
        .map(tauri::ipc::Response::new)
}

async fn recording_api_audio_bytes(
    ctx: State<'_, Arc<AppContext>>,
    id: String,
) -> Result<Vec<u8>, AppError> {
    // Bound memory and CPU even if several history cards request previews together.
    static PREVIEW_PERMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let permit = PREVIEW_PERMIT.try_acquire().map_err(|_| {
        AppError::AudioProcessingFailed("another audio preview is being prepared".into())
    })?;
    let path = recording_audio_url(ctx.clone(), id)?
        .ok_or_else(|| AppError::StorageFailed("audio missing".into()))?;
    let silence = ctx.settings.lock().silence_compression.clone();
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        history_api_audio(Path::new(&path), &silence)
    })
    .await
    .map_err(|error| AppError::AudioProcessingFailed(error.to_string()))?
}

// A disposable in-memory preview of the retry upload. Never rewrite retained audio.
fn history_api_audio(
    path: &Path,
    silence: &crate::dsp::silence::SilenceCompressionSettings,
) -> Result<Vec<u8>, AppError> {
    let storage_error = |error: hound::Error| AppError::StorageFailed(error.to_string());
    let file = std::fs::File::open(path).map_err(|e| AppError::StorageFailed(e.to_string()))?;
    let file_bytes = file
        .metadata()
        .map_err(|e| AppError::StorageFailed(e.to_string()))?
        .len();
    if file_bytes > crate::audio::capture::MAX_WAV_BYTES {
        return Err(AppError::RecordingTooLarge);
    }
    let mut reader = hound::WavReader::new(std::io::BufReader::new(file)).map_err(storage_error)?;
    let spec = reader.spec();
    if spec.channels != 1
        || spec.bits_per_sample != 16
        || spec.sample_format != hound::SampleFormat::Int
        || ![
            crate::dsp::metrics::SAMPLE_RATE,
            crate::dsp::metrics::STT_SAMPLE_RATE,
        ]
        .contains(&spec.sample_rate)
    {
        return Err(AppError::AudioProcessingFailed(
            "expected mono PCM16 audio at 48kHz or 16kHz".into(),
        ));
    }
    // Validate header claims before allocating or resampling damaged recordings.
    let frames = u64::from(reader.duration());
    if frames == 0 || frames * 2 > file_bytes {
        return Err(AppError::AudioProcessingFailed(
            "invalid WAV duration".into(),
        ));
    }
    if frames * u64::from(crate::dsp::metrics::SAMPLE_RATE)
        > crate::audio::capture::MAX_PCM16_FRAMES * u64::from(spec.sample_rate)
    {
        return Err(AppError::RecordingTooLarge);
    }
    let samples = reader
        .samples::<i16>()
        .map(|sample| sample.map(|value| value as f32 / 32768.0))
        .collect::<Result<Vec<_>, _>>()
        .map_err(storage_error)?;
    let samples = crate::dsp::pipeline::prepare_stt_audio(&samples, spec.sample_rate, silence)?;
    let mut bytes = std::io::Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(
            &mut bytes,
            hound::WavSpec {
                channels: 1,
                sample_rate: crate::dsp::metrics::STT_SAMPLE_RATE,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .map_err(storage_error)?;
        for sample in crate::audio::resample::f32_to_i16(&samples) {
            writer.write_sample(sample).map_err(storage_error)?;
        }
        writer.finalize().map_err(storage_error)?;
    }
    Ok(bytes.into_inner())
}

#[tauri::command]
pub async fn start_model_compare(app: AppHandle) -> Result<u64, AppError> {
    tauri::async_runtime::spawn_blocking(move || crate::app::compare::start_model_compare(&app))
        .await
        .map_err(|error| AppError::AudioCaptureFailed(error.to_string()))?
}

#[tauri::command]
pub async fn stop_model_compare(
    app: AppHandle,
    nonce: Option<u64>,
) -> Result<crate::app::compare::CompareState, AppError> {
    tauri::async_runtime::spawn_blocking(move || {
        crate::app::compare::stop_model_compare(&app, nonce)
    })
    .await
    .map_err(|error| AppError::AudioCaptureFailed(error.to_string()))?
}

#[tauri::command]
pub async fn run_model_compare(
    app: AppHandle,
) -> Result<crate::app::compare::CompareState, AppError> {
    crate::app::compare::run_model_compare(app).await
}

#[tauri::command]
pub fn get_model_compare(app: AppHandle) -> crate::app::compare::CompareState {
    crate::app::compare::get_model_compare(&app)
}

#[tauri::command]
pub async fn clear_model_compare(app: AppHandle) -> Result<(), AppError> {
    tauri::async_runtime::spawn_blocking(move || crate::app::compare::clear_model_compare(&app))
        .await
        .map_err(|error| AppError::StorageFailed(error.to_string()))?
}

#[tauri::command]
pub fn cancel_model_compare(app: AppHandle) -> Result<crate::app::compare::CompareState, AppError> {
    crate::app::compare::cancel_model_compare(&app)
}

#[tauri::command]
pub fn get_runtime_info(ctx: State<'_, Arc<AppContext>>) -> crate::app::lifecycle::RuntimeInfo {
    crate::app::lifecycle::runtime_info_with_recovery(*ctx.settings_recovery.lock())
}

#[tauri::command]
pub fn get_cue_previews() -> tauri::ipc::Response {
    tauri::ipc::Response::new(crate::audio::cue::cue_preview_bank())
}

#[tauri::command]
pub fn play_cue(ctx: State<'_, Arc<AppContext>>, kind: String) -> Result<(), AppError> {
    if !crate::app::lifecycle::is_local_build() {
        return Err(AppError::RequestValidationFailed("debug only".into()));
    }
    let preset = ctx.settings.lock().cue_preset;
    crate::audio::cue::play_dictation_cue(preset, crate::audio::cue::parse_cue_kind(&kind)?);
    Ok(())
}

#[tauri::command]
pub fn preview_error_notification(app: AppHandle) -> Result<(), AppError> {
    if !crate::app::lifecycle::is_local_build() {
        return Err(AppError::RequestValidationFailed("debug only".into()));
    }
    crate::notify::show_preview(&app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_filter_start_discards_outside_admission_and_retains_native_reservation() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(directory.path().to_path_buf()).unwrap());
        ctx.filter_generation
            .store(2, std::sync::atomic::Ordering::SeqCst);
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        ctx.pending_native_capture_starts
            .store(1, std::sync::atomic::Ordering::SeqCst);
        let (entered, received) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let worker_ctx = ctx.clone();
        let worker = std::thread::spawn(move || {
            finish_filter_start(
                &worker_ctx,
                1,
                Ok(()),
                |_| panic!("stale capture published"),
                |_| {
                    entered.send(()).unwrap();
                    waiting.recv().unwrap();
                    worker_ctx
                        .filter_recording
                        .store(false, std::sync::atomic::Ordering::SeqCst);
                    crate::app::session::release_pending_native_capture_start(&worker_ctx);
                },
            )
        });
        received
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        {
            let _admission = ctx
                .admission
                .try_lock()
                .expect("driver discard blocked UI admission");
            assert!(crate::app::operations::system_busy(&ctx));
            assert!(ctx
                .filter_recording
                .load(std::sync::atomic::Ordering::SeqCst));
            assert_eq!(
                ctx.pending_native_capture_starts
                    .load(std::sync::atomic::Ordering::SeqCst),
                1
            );
        }
        release.send(()).unwrap();
        assert_eq!(worker.join().unwrap().unwrap_err(), AppError::Cancelled);
        assert!(!ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst));
        assert_eq!(
            ctx.pending_native_capture_starts
                .load(std::sync::atomic::Ordering::SeqCst),
            0
        );
    }

    struct CommandFixture {
        app: tauri::App<tauri::test::MockRuntime>,
        _directory: tempfile::TempDir,
    }

    impl CommandFixture {
        fn new() -> Self {
            let directory = tempfile::tempdir().unwrap();
            let ctx = Arc::new(AppContext::initialize(directory.path().to_path_buf()).unwrap());
            let app = tauri::test::mock_builder()
                .invoke_handler(tauri::generate_handler![
                    get_session_state,
                    get_overlay_snapshot,
                    get_settings,
                    acknowledge_first_run_disclosure,
                    list_history,
                    list_history_summaries,
                    search_history,
                    get_usage_statistics,
                    get_recording,
                    recording_audio_url,
                    get_runtime_info,
                    preview_retention_settings,
                    run_retention,
                    preview_dsp,
                    stop_input_meter,
                    overlay_timing,
                    overlay_timeline,
                    overlay_mark_frame,
                ])
                .build(tauri::test::mock_context(tauri::test::noop_assets()))
                .unwrap();
            assert!(app.manage(ctx));
            Self {
                app,
                _directory: directory,
            }
        }

        fn state(&self) -> State<'_, Arc<AppContext>> {
            self.app.state()
        }
    }

    fn invoke_command(
        webview: &tauri::WebviewWindow<tauri::test::MockRuntime>,
        command: &str,
        body: serde_json::Value,
    ) -> Result<tauri::ipc::InvokeResponseBody, serde_json::Value> {
        tauri::test::get_ipc_response(
            webview,
            tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: "http://tauri.localhost".parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
    }

    #[test]
    fn regex_inspection_ipc_uses_production_permissions_and_rust_matches() {
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![inspect_text_replacement_regex])
            .build(tauri::generate_context!())
            .unwrap();
        let main = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let overlay = tauri::WebviewWindowBuilder::new(&app, "overlay", Default::default())
            .build()
            .unwrap();
        let inspect = |pattern: &str, case_sensitive, samples: &[&str]| {
            invoke_command(
                &main,
                "inspect_text_replacement_regex",
                serde_json::json!({ "pattern": pattern, "caseSensitive": case_sensitive, "samples": samples }),
            )
            .unwrap()
            .deserialize::<serde_json::Value>()
            .unwrap()
        };
        assert_eq!(
            inspect(r"\bvers[ea]l\b", false, &["Versel, VERSAL, Versell"]),
            serde_json::json!({"status":"valid", "matches":["Versel", "VERSAL"], "variants":["versel", "versal"]}),
        );
        assert_eq!(
            inspect(r"\benfi?eld\b", true, &["enfeld enfield Enfield"]),
            serde_json::json!({"status":"valid", "matches":["enfeld", "enfield"], "variants":["enfield", "enfeld"]}),
        );
        assert_eq!(
            inspect("a?", false, &["a"]),
            serde_json::json!({"status":"invalid", "reason":"emptyMatch"}),
        );
        assert!(invoke_command(
            &overlay,
            "inspect_text_replacement_regex",
            serde_json::json!({"pattern":r"\bvers[ea]l\b","caseSensitive":false,"samples":[]}),
        )
        .is_err());
    }

    #[test]
    fn retention_and_preview_ipc_preserve_error_codes_and_camel_case_contracts() {
        let fixture = CommandFixture::new();
        let webview = tauri::WebviewWindowBuilder::new(&fixture.app, "main", Default::default())
            .build()
            .unwrap();
        let preview = invoke_command(
            &webview,
            "preview_retention_settings",
            serde_json::json!({ "settings": get_settings(fixture.state()) }),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(
            preview,
            serde_json::json!({
                "entriesToDelete": 0,
                "recordingIdsToDelete": [],
                "filesToDelete": 0,
                "bytesToFree": 0,
                "protectedEntries": 0,
                "protectedBytes": 0,
                "totalAudioBytes": 0,
            })
        );
        let invalid = invoke_command(
            &webview,
            "preview_retention_settings",
            serde_json::json!({ "settings": { "retention": "1d" } }),
        )
        .unwrap_err();
        assert!(invalid.to_string().contains("settings"));
        let missing_sample = invoke_command(&webview, "preview_dsp", serde_json::json!({}))
            .unwrap()
            .deserialize::<serde_json::Value>()
            .unwrap();
        assert!(missing_sample.is_null());
        let stopped = invoke_command(
            &webview,
            "stop_input_meter",
            serde_json::json!({ "owner": "no-capture" }),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert!(stopped.is_null());
        assert!(invoke_command(&webview, "stop_input_meter", serde_json::json!({})).is_err());
        let deleted = invoke_command(&webview, "run_retention", serde_json::json!({}))
            .unwrap()
            .deserialize::<Vec<String>>()
            .unwrap();
        assert!(deleted.is_empty());
        assert!(list_history(fixture.state()).unwrap().is_empty());
    }

    #[test]
    fn retention_preview_is_read_only_and_excludes_live_and_retry_owned_audio() {
        let fixture = CommandFixture::new();
        let root = crate::history::repository::audio_dir(&fixture.state().data_dir);
        let mut records = Vec::new();
        for (index, size) in [10usize, 20, 30].into_iter().enumerate() {
            let mut rec = crate::history::repository::new_recording("fixture/model".into());
            rec.created_at -= chrono::Duration::days(5);
            let name = format!("{}.raw.wav", rec.id);
            rec.raw_audio_path = Some(name.clone());
            std::fs::write(root.join(name), vec![0u8; size]).unwrap();
            fixture.state().history.lock().insert(&rec).unwrap();
            if index == 1 {
                *fixture.state().session_recording_id.lock() = Some(rec.id.clone());
            } else if index == 2 {
                fixture.state().in_flight.lock().insert(rec.id.clone());
            }
            records.push(rec);
        }
        let previous = get_settings(fixture.state());
        let mut proposed = previous.clone();
        proposed.retention = "1d".into();
        proposed.storage_limit = "unlimited".into();
        let preview = preview_retention_settings(fixture.state(), proposed).unwrap();
        assert_eq!(preview.recording_ids_to_delete, [records[0].id.clone()]);
        assert_eq!((preview.entries_to_delete, preview.files_to_delete), (1, 1));
        assert_eq!((preview.bytes_to_free, preview.protected_bytes), (10, 50));
        assert_eq!(
            (preview.protected_entries, preview.total_audio_bytes),
            (2, 60)
        );
        assert_eq!(get_settings(fixture.state()), previous);
        assert_eq!(list_history(fixture.state()).unwrap().len(), 3);
        for rec in records {
            assert!(root.join(rec.raw_audio_path.unwrap()).is_file());
        }
        let mut invalid = previous;
        invalid.retention = "invalid".into();
        assert!(matches!(
            preview_retention_settings(fixture.state(), invalid),
            Err(AppError::RequestValidationFailed(_))
        ));
    }

    #[test]
    fn retention_command_waits_for_recovery_and_live_ownership_then_keeps_usage() {
        let fixture = CommandFixture::new();
        let root = crate::history::repository::audio_dir(&fixture.state().data_dir);
        let mut rec = crate::history::repository::new_recording("fixture/model".into());
        rec.created_at -= chrono::Duration::days(5);
        rec.raw_audio_path = Some(format!("{}.raw.wav", rec.id));
        let raw = root.join(rec.raw_audio_path.as_ref().unwrap());
        std::fs::write(&raw, b"retained until owner releases").unwrap();
        std::fs::write(root.join("filter-sample.wav"), b"filter fixture").unwrap();
        fixture.state().history.lock().insert(&rec).unwrap();
        {
            let state = fixture.state();
            let mut settings = state.settings.lock();
            settings.retention = "1d".into();
            settings.storage_limit = "unlimited".into();
        }
        *fixture.state().settings_recovery.lock() = true;
        assert!(run_retention(fixture.state()).unwrap().is_empty());
        assert!(raw.is_file());
        *fixture.state().settings_recovery.lock() = false;
        *fixture.state().session_recording_id.lock() = Some(rec.id.clone());
        assert!(run_retention(fixture.state()).unwrap().is_empty());
        assert!(raw.is_file());
        *fixture.state().session_recording_id.lock() = None;
        assert_eq!(run_retention(fixture.state()).unwrap(), [rec.id.clone()]);
        assert!(!raw.exists());
        assert!(get_recording(fixture.state(), rec.id).unwrap().is_none());
        assert!(root.join("filter-sample.wav").is_file());
        let stats = get_usage_statistics(
            fixture.state(),
            (rec.created_at - chrono::Duration::seconds(1)).to_rfc3339(),
            (rec.created_at + chrono::Duration::seconds(1)).to_rfc3339(),
        )
        .unwrap();
        assert_eq!(stats.dictations, 1);
        assert_eq!(stats.models[0].model, "fixture/model");
        assert!(run_retention(fixture.state()).unwrap().is_empty());
    }

    #[test]
    fn history_commands_propagate_database_failure_and_recover_without_deleting_audio() {
        let fixture = CommandFixture::new();
        let mut rec = crate::history::repository::new_recording("fixture/model".into());
        rec.raw_audio_path = Some(format!("{}.raw.wav", rec.id));
        fixture.state().history.lock().insert(&rec).unwrap();
        let raw = crate::history::repository::audio_dir(&fixture.state().data_dir)
            .join(rec.raw_audio_path.as_ref().unwrap());
        std::fs::write(&raw, b"preserve on lookup failure").unwrap();
        let fault =
            rusqlite::Connection::open(fixture.state().data_dir.join("history.sqlite")).unwrap();
        fault
            .execute_batch("ALTER TABLE recordings RENAME TO unavailable_recordings")
            .unwrap();
        assert!(matches!(
            list_history(fixture.state()),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            list_history_summaries(fixture.state(), None, None, None),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            search_history(fixture.state(), "fixture".into(), None, None),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            get_recording(fixture.state(), rec.id.clone()),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            recording_audio_url(fixture.state(), rec.id.clone()),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            preview_retention_settings(fixture.state(), get_settings(fixture.state())),
            Err(AppError::StorageFailed(_))
        ));
        assert!(matches!(
            run_retention(fixture.state()),
            Err(AppError::StorageFailed(_))
        ));
        assert!(raw.is_file());
        fault
            .execute_batch("ALTER TABLE unavailable_recordings RENAME TO recordings")
            .unwrap();
        assert_eq!(
            get_recording(fixture.state(), rec.id)
                .unwrap()
                .unwrap()
                .raw_audio_path,
            rec.raw_audio_path
        );
        assert_eq!(list_history(fixture.state()).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn dsp_preview_command_validates_sample_and_settings_before_processing() {
        let fixture = CommandFixture::new();
        assert!(preview_dsp(fixture.state()).await.unwrap().is_none());
        let source = crate::history::repository::audio_dir(&fixture.state().data_dir)
            .join("filter-sample.wav");
        std::fs::write(&source, b"invalid wave").unwrap();
        assert!(preview_dsp(fixture.state()).await.is_err());
        write_pcm16_wav(&source, SAMPLE_RATE, &[0.1; 4800]).unwrap();
        fixture.state().settings.lock().mic_tune.gain_db = f32::NAN;
        assert!(preview_dsp(fixture.state()).await.is_err());
        fixture.state().settings.lock().mic_tune = Default::default();
        let source_bytes = std::fs::read(&source).unwrap();
        let preview = preview_dsp(fixture.state()).await.unwrap().unwrap();
        assert!(Path::new(&preview.original_path).is_file());
        assert!(Path::new(&preview.processed_path).is_file());
        assert_ne!(preview.original_path, preview.processed_path);
        let processed = read_pcm16_wav(Path::new(&preview.processed_path)).unwrap();
        assert!(!processed.is_empty());
        assert!(processed
            .iter()
            .all(|sample| sample.is_finite() && sample.abs() <= 1.0));
        assert!(preview.peak.is_finite() && preview.rms.is_finite());
        assert_eq!(std::fs::read(source).unwrap(), source_bytes);
    }

    #[tokio::test]
    async fn meter_stop_command_checks_owner_and_cleans_real_worker_result_on_success_or_error() {
        for fail in [false, true] {
            let fixture = CommandFixture::new();
            let path = fixture.state().data_dir.join("meter-fixture.wav");
            let worker_path = path.clone();
            let (release, wait) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                wait.recv().unwrap();
                std::fs::write(&worker_path, b"meter fixture").unwrap();
                if fail {
                    Err(AppError::AudioCaptureFailed(
                        "fixture capture failure".into(),
                    ))
                } else {
                    Ok(crate::audio::capture::CaptureResult {
                        path: worker_path,
                        duration_ms: 100,
                        sample_rate: SAMPLE_RATE,
                        samples: vec![0.1; 8],
                        truncated: false,
                        limit_reached: false,
                        capture_error: None,
                    })
                }
            });
            *fixture.state().meter_owner.lock() = Some("owner".into());
            *fixture.state().meter_monitor.lock() =
                Some(CaptureSession::from_test_worker(worker, path.clone()));
            stop_input_meter(fixture.state(), "stale-owner".into())
                .await
                .unwrap();
            assert_eq!(fixture.state().meter_owner.lock().as_deref(), Some("owner"));
            assert!(fixture.state().meter_monitor.lock().is_some());
            release.send(()).unwrap();
            let result = stop_input_meter(fixture.state(), "owner".into()).await;
            if fail {
                assert!(
                    matches!(result, Err(AppError::AudioCaptureFailed(message)) if message == "fixture capture failure")
                );
            } else {
                result.unwrap();
            }
            assert!(fixture.state().meter_owner.lock().is_none());
            assert!(fixture.state().meter_monitor.lock().is_none());
            assert!(!fixture
                .state()
                .meter_starting
                .load(std::sync::atomic::Ordering::SeqCst));
            assert!(!path.exists());
            stop_input_meter(fixture.state(), "owner".into())
                .await
                .unwrap();
        }
    }

    #[test]
    fn overlay_timing_commands_track_first_marks_and_clear_after_hide() {
        let fixture = CommandFixture::new();
        assert!(overlay_timing(fixture.state()).is_none());
        fixture.state().overlay_timeline.lock().begin_show();
        overlay_mark_frame(fixture.state(), "unknown".into());
        assert!(overlay_timeline(fixture.state()).react_mounted_ms.is_none());
        overlay_mark_frame(fixture.state(), "react".into());
        overlay_mark_frame(fixture.state(), "frame".into());
        let first = overlay_timeline(fixture.state());
        assert_eq!(first.hotkey_ms, Some(0));
        assert!(first.react_mounted_ms.is_some());
        assert!(first.first_frame_ms.is_some());
        assert!(overlay_timing(fixture.state()).is_some());
        overlay_mark_frame(fixture.state(), "react".into());
        overlay_mark_frame(fixture.state(), "frame".into());
        assert_eq!(overlay_timeline(fixture.state()), first);
        fixture.state().overlay_timeline.lock().hide();
        assert!(overlay_timing(fixture.state()).is_none());
        let hidden = overlay_timeline(fixture.state());
        assert!(hidden.hotkey_ms.is_none());
        assert!(hidden.first_frame_ms.is_none());
    }

    #[test]
    fn history_and_statistics_ipc_commands_serialize_aggregates_and_validate_arguments() {
        let fixture = CommandFixture::new();
        let webview = tauri::WebviewWindowBuilder::new(&fixture.app, "main", Default::default())
            .build()
            .unwrap();
        let invoke =
            |command: &str, body: serde_json::Value| invoke_command(&webview, command, body);
        let idle = invoke("get_session_state", serde_json::json!({}))
            .unwrap()
            .deserialize::<serde_json::Value>()
            .unwrap();
        assert_eq!(idle, serde_json::json!({"kind": "idle"}));
        let history = invoke("list_history", serde_json::json!({}))
            .unwrap()
            .deserialize::<Vec<Recording>>()
            .unwrap();
        assert!(history.is_empty());
        let now = chrono::Utc::now();
        let stats = invoke(
            "get_usage_statistics",
            serde_json::json!({
                "start": now.to_rfc3339(),
                "end": (now + chrono::Duration::seconds(1)).to_rfc3339(),
            }),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(stats["dictations"], 0);
        assert_eq!(stats["apiRequests"], 0);
        assert!(stats["daily"].is_array());
        assert!(stats["models"].is_array());
        assert!(stats.get("transcript").is_none());
        let missing_argument = invoke("get_usage_statistics", serde_json::json!({})).unwrap_err();
        assert!(missing_argument.to_string().contains("start"));
        assert!(invoke("get_recording", serde_json::json!({"id": 42})).is_err());
    }

    #[test]
    fn state_commands_read_the_managed_context_without_exposing_transcripts() {
        let fixture = CommandFixture::new();
        assert_eq!(
            get_settings(fixture.state()),
            *fixture.state().settings.lock()
        );
        assert_eq!(get_session_state(fixture.state()), SessionState::Idle);
        let snapshot = get_overlay_snapshot(fixture.state());
        let json = serde_json::to_value(snapshot).unwrap();
        assert!(json.get("transcript").is_none());
        *fixture.state().settings_recovery.lock() = true;
        assert!(get_runtime_info(fixture.state()).settings_recovered);
    }

    #[test]
    fn disclosure_command_persists_completion_and_preserves_other_settings() {
        let fixture = CommandFixture::new();
        let before = fixture.state().settings.lock().clone();
        let saved = acknowledge_first_run_disclosure(fixture.state()).unwrap();
        assert!(saved.first_run_complete);
        assert_eq!(saved.write_seq, before.write_seq + 1);
        let mut expected = before;
        expected.first_run_complete = true;
        expected.write_seq = saved.write_seq;
        assert_eq!(saved, expected);
        assert_eq!(
            AppSettings::load(&fixture.state().settings_path).unwrap(),
            saved
        );
        assert_eq!(get_settings(fixture.state()), saved);
    }

    #[test]
    fn disclosure_command_does_not_publish_completion_when_disk_write_fails() {
        let fixture = CommandFixture::new();
        let before = get_settings(fixture.state());
        before.save(&fixture.state().settings_path).unwrap();
        std::fs::create_dir(fixture.state().settings_path.with_extension("json.tmp")).unwrap();
        assert!(acknowledge_first_run_disclosure(fixture.state()).is_err());
        assert_eq!(get_settings(fixture.state()), before);
        assert_eq!(
            AppSettings::load(&fixture.state().settings_path).unwrap(),
            before
        );
    }

    #[test]
    fn history_commands_page_and_search_real_sqlite_records() {
        let fixture = CommandFixture::new();
        let mut older = crate::history::repository::new_recording("provider/old".into());
        older.created_at -= chrono::Duration::minutes(1);
        older.transcript = Some("Older fixture transcript".into());
        let mut newer = crate::history::repository::new_recording("provider/new".into());
        newer.transcript = Some("Newer fixture transcript".into());
        for rec in [&older, &newer] {
            fixture.state().history.lock().insert(rec).unwrap();
        }
        let all = list_history(fixture.state()).unwrap();
        assert_eq!(
            all.iter().map(|rec| &rec.id).collect::<Vec<_>>(),
            [&newer.id, &older.id]
        );
        assert_eq!(
            get_recording(fixture.state(), older.id.clone()).unwrap(),
            Some(older.clone())
        );
        assert!(get_recording(fixture.state(), "missing".into())
            .unwrap()
            .is_none());
        let first = list_history_summaries(fixture.state(), None, Some(1), None).unwrap();
        assert_eq!(first.total, 2);
        assert!(first.has_more);
        assert_eq!(first.items[0].id, newer.id);
        let second =
            list_history_summaries(fixture.state(), first.next_cursor, Some(1), None).unwrap();
        assert!(!second.has_more);
        assert_eq!(second.items[0].id, older.id);
        let found = search_history(fixture.state(), "Older fixture".into(), None, None).unwrap();
        assert_eq!(found.total, 1);
        assert_eq!(found.items[0].id, older.id);
        assert_eq!(
            list_history_summaries(fixture.state(), None, None, Some("missing".into()))
                .unwrap()
                .total,
            0
        );
    }

    #[test]
    fn statistics_command_counts_attempts_and_costs_without_history_payloads() {
        let fixture = CommandFixture::new();
        let mut rec = crate::history::repository::new_recording("provider/model".into());
        rec.status = crate::history::repository::RecordingStatus::Completed;
        rec.duration_ms = 25_000;
        rec.transcript = Some("Private fixture transcript".into());
        fixture.state().history.lock().insert(&rec).unwrap();
        for (number, cost) in [(1, None), (2, Some(0.12))] {
            fixture
                .state()
                .history
                .lock()
                .record_attempt(
                    &crate::history::repository::TranscriptionAttempt {
                        id: format!("attempt-{number}"),
                        recording_id: rec.id.clone(),
                        attempt_number: number,
                        started_at: rec.created_at,
                        ended_at: Some(rec.created_at),
                        outcome: if cost.is_some() { "success" } else { "failed" }.into(),
                        error_category: None,
                        http_status: Some(if cost.is_some() { 200 } else { 500 }),
                        latency_ms: Some(20),
                    },
                    cost,
                )
                .unwrap();
        }
        let stats = get_usage_statistics(
            fixture.state(),
            (rec.created_at - chrono::Duration::seconds(1)).to_rfc3339(),
            (rec.created_at + chrono::Duration::seconds(1)).to_rfc3339(),
        )
        .unwrap();
        assert_eq!(
            (stats.dictations, stats.completed, stats.api_requests),
            (1, 1, 2)
        );
        assert_eq!(stats.audio_duration_ms, 25_000);
        assert_eq!(stats.unpriced_attempts, 1);
        assert!((stats.reported_cost_usd - 0.12).abs() < f64::EPSILON);
        assert_eq!(stats.models[0].api_requests, 2);
        assert_eq!(
            stats.daily.iter().map(|day| day.api_requests).sum::<i64>(),
            2
        );
        let serialized = serde_json::to_string(&stats).unwrap();
        assert!(!serialized.contains("Private fixture transcript"));
        assert!(!serialized.contains("rawAudioPath"));
        assert!(!serialized.contains("processedAudioPath"));
    }

    #[test]
    fn statistics_command_validates_local_calendar_range_and_exclusive_end() {
        use chrono::TimeZone;
        let fixture = CommandFixture::new();
        let start = chrono::Local
            .with_ymd_and_hms(2026, 1, 1, 0, 0, 0)
            .earliest()
            .unwrap();
        let end = start.checked_add_days(chrono::Days::new(90)).unwrap();
        assert!(
            get_usage_statistics(fixture.state(), start.to_rfc3339(), end.to_rfc3339()).is_ok()
        );
        let too_long = end + chrono::Duration::nanoseconds(1);
        assert!(
            get_usage_statistics(fixture.state(), start.to_rfc3339(), too_long.to_rfc3339())
                .is_err()
        );
        assert!(
            get_usage_statistics(fixture.state(), end.to_rfc3339(), start.to_rfc3339()).is_err()
        );
        assert!(
            get_usage_statistics(fixture.state(), start.to_rfc3339(), start.to_rfc3339()).is_err()
        );
        assert!(get_usage_statistics(fixture.state(), "invalid".into(), end.to_rfc3339()).is_err());
        assert!(
            get_usage_statistics(fixture.state(), start.to_rfc3339(), "invalid".into()).is_err()
        );
    }

    #[test]
    fn audio_url_command_uses_existing_processed_then_raw_and_rejects_unsafe_names() {
        let fixture = CommandFixture::new();
        let root = crate::history::repository::audio_dir(&fixture.state().data_dir);
        let mut rec = crate::history::repository::new_recording("provider/model".into());
        rec.processed_audio_path = Some("processed.wav".into());
        rec.raw_audio_path = Some("raw.wav".into());
        fixture.state().history.lock().insert(&rec).unwrap();
        assert!(recording_audio_url(fixture.state(), rec.id.clone())
            .unwrap()
            .is_none());
        std::fs::write(root.join("raw.wav"), b"raw fixture").unwrap();
        assert_eq!(
            recording_audio_url(fixture.state(), rec.id.clone()).unwrap(),
            Some(
                root.join("raw.wav")
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        std::fs::write(root.join("processed.wav"), b"processed fixture").unwrap();
        assert_eq!(
            recording_audio_url(fixture.state(), rec.id.clone()).unwrap(),
            Some(
                root.join("processed.wav")
                    .canonicalize()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            )
        );
        let outside = fixture.state().data_dir.join("outside.wav");
        std::fs::write(&outside, b"private fixture").unwrap();
        for unsafe_name in [
            "../outside.wav".to_string(),
            outside.to_string_lossy().into_owned(),
        ] {
            rec.processed_audio_path = Some(unsafe_name);
            rec.raw_audio_path = None;
            fixture.state().history.lock().update(&rec).unwrap();
            assert!(recording_audio_url(fixture.state(), rec.id.clone())
                .unwrap()
                .is_none());
        }
        assert!(recording_audio_url(fixture.state(), "missing".into()).is_err());
    }

    #[tokio::test]
    async fn history_api_preview_shortens_only_copy_and_preserves_recording() {
        let fixture = CommandFixture::new();
        let root = crate::history::repository::audio_dir(&fixture.state().data_dir);
        let mut rec = crate::history::repository::new_recording("fixture".into());
        rec.processed_audio_path = Some("preview.wav".into());
        rec.duration_ms = 12000;
        rec.transcript = Some("Retained transcript".into());
        fixture.state().history.lock().insert(&rec).unwrap();
        let path = root.join("preview.wav");
        let mut samples = vec![0.1; 48000];
        samples.extend(vec![0.0; 480000]);
        samples.extend(vec![-0.1; 48000]);
        write_pcm16_wav(&path, 48000, &samples).unwrap();
        let original = std::fs::read(&path).unwrap();
        let silence = crate::dsp::silence::SilenceCompressionSettings {
            enabled: true,
            max_pause_ms: 500,
        };
        let compact = history_api_audio(&path, &silence).unwrap();
        let mut wav = hound::WavReader::new(std::io::Cursor::new(compact)).unwrap();
        assert_eq!(wav.spec().sample_rate, 16000);
        // Resampling retains a 10ms transition frame at each speech boundary.
        assert_eq!(wav.duration(), 40320);
        let actual = wav.samples::<i16>().collect::<Result<Vec<_>, _>>().unwrap();
        assert!(actual.iter().filter(|&&sample| sample > 3100).count() >= 15900);
        assert!(actual.iter().filter(|&&sample| sample < -3100).count() >= 15900);
        let (saved, rate) = crate::audio::capture::read_pcm16_wav_with_rate(&path).unwrap();
        let expected = crate::dsp::pipeline::prepare_stt_audio(&saved, rate, &silence).unwrap();
        assert_eq!(actual, crate::audio::resample::f32_to_i16(&expected));
        let off = crate::dsp::silence::SilenceCompressionSettings {
            enabled: false,
            ..silence.clone()
        };
        let full = history_api_audio(&path, &off).unwrap();
        assert_eq!(
            hound::WavReader::new(std::io::Cursor::new(full))
                .unwrap()
                .duration(),
            192000
        );
        assert!(recording_api_audio(fixture.state(), rec.id.clone())
            .await
            .is_ok());
        assert!(recording_api_audio(fixture.state(), "missing".into())
            .await
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let retained = fixture
            .state()
            .history
            .lock()
            .get(&rec.id)
            .unwrap()
            .unwrap();
        assert_eq!(retained.duration_ms, 12000);
        assert_eq!(retained.transcript, rec.transcript);
        assert_eq!(std::fs::read_dir(root).unwrap().count(), 1);
    }

    #[test]
    fn history_api_preview_rejects_missing_corrupt_and_oversized_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bad.wav");
        let silence = crate::dsp::silence::SilenceCompressionSettings::default();
        assert!(history_api_audio(&path, &silence).is_err());
        std::fs::write(&path, b"not wav").unwrap();
        assert!(history_api_audio(&path, &silence).is_err());
        for rate in [0, 1, 8000, u32::MAX] {
            write_pcm16_wav(&path, 48000, &[0.1; 480]).unwrap();
            let mut bytes = std::fs::read(&path).unwrap();
            bytes[24..28].copy_from_slice(&rate.to_le_bytes());
            bytes[28..32].copy_from_slice(&rate.saturating_mul(2).to_le_bytes());
            std::fs::write(&path, bytes).unwrap();
            assert!(
                history_api_audio(&path, &silence).is_err(),
                "unsupported rate {rate}"
            );
        }
        write_pcm16_wav(&path, 48000, &[0.0; 480]).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[40..44].copy_from_slice(&1_000_000u32.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        assert!(history_api_audio(&path, &silence).is_err());
        std::fs::File::create(&path)
            .unwrap()
            .set_len(crate::audio::capture::MAX_WAV_BYTES + 1)
            .unwrap();
        assert!(matches!(
            history_api_audio(&path, &silence),
            Err(AppError::RecordingTooLarge)
        ));
    }

    #[test]
    fn filter_start_publishes_only_current_success_and_keeps_capture_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        ctx.filter_generation
            .store(7, std::sync::atomic::Ordering::SeqCst);
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let published = std::cell::Cell::new(None);
        finish_filter_start(
            &ctx,
            7,
            Ok(42),
            |result| published.set(Some(result)),
            |_| panic!("a current capture must not be discarded"),
        )
        .unwrap();
        assert_eq!(published.get(), Some(42));
        assert!(crate::app::operations::system_busy(&ctx));
    }

    #[test]
    fn failed_filter_start_releases_reservation_and_preserves_current_error() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        ctx.filter_generation
            .store(7, std::sync::atomic::Ordering::SeqCst);
        for generation in [7, 6] {
            ctx.filter_recording
                .store(true, std::sync::atomic::Ordering::SeqCst);
            let result = finish_filter_start::<()>(
                &ctx,
                generation,
                Err(AppError::AudioCaptureFailed("device unavailable".into())),
                |_| panic!("a failed capture must not be published"),
                |_| panic!("a failed capture has no result to discard"),
            );
            if generation == 7 {
                assert!(
                    matches!(result, Err(AppError::AudioCaptureFailed(message)) if message == "device unavailable")
                );
            } else {
                assert!(matches!(result, Err(AppError::Cancelled)));
            }
            assert!(!crate::app::operations::system_busy(&ctx));
        }
    }

    #[test]
    fn full_history_clear_preserves_compare_identity_after_partial_audio_cleanup() {
        let directory = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(directory.path().to_path_buf()).unwrap();
        let root = crate::history::repository::audio_dir(&ctx.data_dir);
        let old_nonce = 1;
        let blocked = root.join(crate::app::compare::compare_listen_name(old_nonce));
        // A failed file removal is deterministic on both Windows and Unix.
        // The production path must keep its generation even in this branch.
        std::fs::create_dir(&blocked).unwrap();
        *ctx.compare_state.lock() = crate::app::compare::CompareState {
            nonce: old_nonce,
            revision: 41,
            listen_path: Some(blocked.to_string_lossy().into_owned()),
            run_id: Some("retired-run".into()),
            ..Default::default()
        };

        let admission = crate::app::operations::lock_admission(&ctx);
        let failed = clear_idle_audio_after_history_delete(&ctx, &root, &admission);
        assert_eq!(failed, vec![blocked.to_string_lossy().into_owned()]);
        assert!(blocked.is_dir(), "failed deletion must remain explicit");
        let state = ctx.compare_state.lock().clone();
        assert_eq!(
            state.nonce, old_nonce,
            "history clear mustn't recycle take IDs"
        );
        assert_eq!(state.revision, 41, "history clear mustn't rewind snapshots");
        assert!(state.listen_path.is_none());
        assert!(state.run_id.is_none());
        assert!(!state.running && !state.recording);
        let next_take = state.nonce + 1;
        for name in [
            crate::app::compare::compare_raw_name(next_take),
            crate::app::compare::compare_listen_name(next_take),
            crate::app::compare::compare_stt_name(next_take),
        ] {
            assert!(
                !root.join(name).exists(),
                "future take reused a retired path"
            );
        }
    }

    #[test]
    fn partial_delete_all_preserves_protected_and_retained_unrelated_usage() {
        let dir = tempfile::tempdir().unwrap();
        let history =
            crate::history::repository::HistoryRepo::open(&dir.path().join("history.sqlite"))
                .unwrap();
        let deleted = crate::history::repository::new_recording("deleted/model".into());
        let protected = crate::history::repository::new_recording("protected/model".into());
        let retained = crate::history::repository::new_recording("retained/model".into());
        for rec in [&deleted, &protected, &retained] {
            history.insert(rec).unwrap();
        }
        assert!(history.delete(&deleted.id).unwrap());
        assert!(history.delete(&retained.id).unwrap());
        let result = crate::history::retention::DeleteAllResult {
            deleted: vec![deleted.id.clone()],
            failed: vec![protected.id.clone()],
        };
        let protected_ids = std::collections::HashSet::from([protected.id.clone()]);
        clear_usage_after_delete_all(&history, &result, &protected_ids).unwrap();

        let start = deleted.created_at - chrono::Duration::seconds(1);
        let end = retained.created_at + chrono::Duration::seconds(1);
        let stats = history.get_usage_statistics(start, end).unwrap();
        assert_eq!(stats.dictations, 2);
        let models: std::collections::HashSet<_> =
            stats.models.iter().map(|row| row.model.as_str()).collect();
        assert_eq!(
            models,
            std::collections::HashSet::from(["protected/model", "retained/model"])
        );
        assert!(history.get(&protected.id).unwrap().is_some());
    }

    #[test]
    fn filter_capture_reservation_is_only_released_by_its_own_stop_generation() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let generation = ctx
            .filter_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;

        release_filter_capture_reservation(&ctx, generation.saturating_sub(1));
        assert!(ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(crate::app::operations::system_busy(&ctx));

        release_filter_capture_reservation(&ctx, generation);
        assert!(!ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(!crate::app::operations::system_busy(&ctx));
    }

    #[test]
    fn filter_timeout_keeps_busy_until_the_late_native_capture_result() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(dir.path().to_path_buf()).unwrap());
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let generation = ctx
            .filter_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let path = dir.path().join("late-filter.wav");
        let (release, wait) = std::sync::mpsc::channel();
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            wait.recv().unwrap();
            std::fs::write(&worker_path, b"late filter sample").unwrap();
            Ok(crate::audio::capture::CaptureResult {
                path: worker_path,
                duration_ms: 100,
                sample_rate: SAMPLE_RATE,
                samples: vec![0.1; 8],
                truncated: false,
                limit_reached: false,
                capture_error: None,
            })
        });
        let session = CaptureSession::from_test_worker(worker, path);
        let late_handler = filter_late_result_handler(ctx.clone(), generation, None);

        let outcome = session
            .stop_with_late_result_timeout(std::time::Duration::from_millis(20), move |_| {
                late_handler()
            });
        assert!(matches!(outcome, CaptureStopOutcome::TimedOut(_)));
        assert!(crate::app::operations::system_busy(&ctx));

        release.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst)
            && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst));
        assert!(!crate::app::operations::system_busy(&ctx));
    }

    #[test]
    fn late_filter_stop_releases_reservation_after_shutdown_invalidates_generation() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(dir.path().to_path_buf()).unwrap());
        ctx.filter_recording
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let stop_generation = ctx
            .filter_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let handler = filter_late_result_handler(ctx.clone(), stop_generation, None);

        ctx.shutdown_requested
            .store(true, std::sync::atomic::Ordering::SeqCst);
        ctx.filter_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        handler();

        assert!(!ctx
            .filter_recording
            .load(std::sync::atomic::Ordering::SeqCst));
    }

    #[test]
    fn later_preview_preserves_the_audio_of_an_earlier_result() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let source = crate::history::repository::audio_dir(dir.path()).join("filter-sample.wav");
        write_pcm16_wav(&source, SAMPLE_RATE, &[0.1; 4800]).unwrap();
        ctx.settings.lock().active_preset_id = "stt-fast".into();
        let first = preview_from_original(&ctx, &source).unwrap();
        let first_bytes = std::fs::read(&first.processed_path).unwrap();
        {
            let mut settings = ctx.settings.lock();
            settings
                .presets
                .iter_mut()
                .find(|preset| preset.id == "stt-fast")
                .unwrap()
                .gain
                .db = -12.0;
        }
        let second = preview_from_original(&ctx, &source).unwrap();
        assert_ne!(first.original_path, second.original_path);
        assert_ne!(first.processed_path, second.processed_path);
        assert_eq!(std::fs::read(&first.processed_path).unwrap(), first_bytes);
        assert_ne!(std::fs::read(&second.processed_path).unwrap(), first_bytes);
    }

    #[test]
    fn superseded_and_abandoned_filter_previews_have_bounded_file_ownership() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let root = crate::history::repository::audio_dir(dir.path());
        let source = root.join("filter-sample.wav");
        write_pcm16_wav(&source, SAMPLE_RATE, &[0.1; 4800]).unwrap();
        ctx.settings.lock().active_preset_id = "stt-fast".into();
        let generated = || {
            std::fs::read_dir(&root)
                .unwrap()
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_string_lossy()
                        .starts_with("filter-preview-")
                })
                .count()
        };
        for _ in 0..8 {
            drop(preview_from_original(&ctx, &source).unwrap());
            assert_eq!(
                generated(),
                2,
                "Only the latest serialized legacy pair is retained"
            );
        }
        for _ in 0..8 {
            let interest = Arc::new(());
            let preview =
                preview_from_original_interested(&ctx, &source, Some(Arc::downgrade(&interest)))
                    .unwrap();
            let protected = crate::app::operations::protected_audio_names(&ctx);
            crate::history::retention::cleanup_orphans_except(
                &root,
                &ctx.history.lock(),
                &protected,
            )
            .unwrap();
            assert!(
                Path::new(&preview.original_path).is_file()
                    && Path::new(&preview.processed_path).is_file()
            );
            assert_eq!(generated(), 2);
            drop(preview);
            assert_eq!(
                generated(),
                0,
                "Dropping the native result releases its pair"
            );
        }
        let interest = Arc::new(());
        let abandoned = Arc::downgrade(&interest);
        drop(interest);
        assert!(matches!(
            preview_from_original_interested(&ctx, &source, Some(abandoned)),
            Err(AppError::Cancelled)
        ));
        assert_eq!(generated(), 0);
        assert!(source.is_file());
    }

    #[test]
    fn preview_publication_waits_for_retention_snapshot_and_cleanup_transaction() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(dir.path().to_path_buf()).unwrap());
        let root = crate::history::repository::audio_dir(dir.path());
        let generation = ctx.filter_previews.lock().reserve();
        let (original, processed, metrics, _) =
            prepare_listen_preview(crate::dsp::pipeline::DspPreset::stt_fast(), vec![0.1; 4800])
                .unwrap();
        // Match the maintenance transaction: admission stays held from the
        // protected-name snapshot until orphan cleanup has completed.
        let admission = crate::app::operations::lock_admission(&ctx);
        let protected = crate::app::operations::protected_audio_names(&ctx);
        let (started_tx, started_rx) = std::sync::mpsc::sync_channel(1);
        let (done_tx, done_rx) = std::sync::mpsc::sync_channel(1);
        let worker_ctx = ctx.clone();
        let worker = std::thread::spawn(move || {
            started_tx.send(()).unwrap();
            let result = publish_prepared_preview(
                &worker_ctx,
                generation,
                original,
                processed,
                metrics,
                None,
            );
            done_tx.send(result).unwrap();
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let early = done_rx.recv_timeout(std::time::Duration::from_millis(100));
        let blocked = matches!(&early, Err(std::sync::mpsc::RecvTimeoutError::Timeout));
        let cleanup = crate::history::retention::cleanup_orphans_except(
            &root,
            &ctx.history.lock(),
            &protected,
        );
        drop(admission);
        let result = match early {
            Ok(result) => result,
            Err(_) => done_rx
                .recv_timeout(std::time::Duration::from_secs(2))
                .unwrap(),
        };
        worker.join().unwrap();
        cleanup.unwrap();
        assert!(
            blocked,
            "Preview files must not publish after maintenance has taken its protected snapshot"
        );
        let preview = result.unwrap();
        assert!(
            Path::new(&preview.original_path).is_file()
                && Path::new(&preview.processed_path).is_file()
        );
        let admission = crate::app::operations::lock_admission(&ctx);
        let protected = crate::app::operations::protected_audio_names(&ctx);
        crate::history::retention::cleanup_orphans_except(&root, &ctx.history.lock(), &protected)
            .unwrap();
        drop(admission);
        assert!(
            Path::new(&preview.original_path).is_file()
                && Path::new(&preview.processed_path).is_file()
        );
    }

    #[test]
    fn preview_partial_write_failure_rolls_back_candidates_and_preserves_previous_lease() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let metrics = crate::dsp::metrics::metrics(&[0.1; 64]);
        let previous_generation = ctx.filter_previews.lock().reserve();
        let previous = publish_prepared_preview(
            &ctx,
            previous_generation,
            vec![0.1; 64],
            vec![0.2; 64],
            metrics,
            None,
        )
        .unwrap();
        let previous_bytes = [
            std::fs::read(&previous.original_path).unwrap(),
            std::fs::read(&previous.processed_path).unwrap(),
        ];
        let generation = ctx.filter_previews.lock().reserve();
        let failure = AppError::StorageFailed("injected second preview output failure".into());
        let mut candidates = None;
        let result =
            publish_prepared_preview_with(&ctx, generation, metrics, None, |original, output| {
                write_pcm16_wav(original, SAMPLE_RATE, &[0.3; 64])?;
                std::fs::write(
                    output.with_extension("wav.tmp"),
                    b"unfinished processed preview",
                )
                .map_err(|error| AppError::StorageFailed(error.to_string()))?;
                candidates = Some((original.to_path_buf(), output.to_path_buf()));
                Err(failure.clone())
            });
        assert!(matches!(result, Err(error) if error == failure));
        let (original, output) = candidates.expect("injected failure must follow the first write");
        for candidate in [
            &original,
            &output,
            &original.with_extension("wav.tmp"),
            &output.with_extension("wav.tmp"),
        ] {
            assert!(!candidate.exists());
        }
        assert_eq!(
            std::fs::read(&previous.original_path).unwrap(),
            previous_bytes[0]
        );
        assert_eq!(
            std::fs::read(&previous.processed_path).unwrap(),
            previous_bytes[1]
        );
        let protected = ctx.filter_previews.lock().protected_names();
        assert!(protected.contains(
            &Path::new(&previous.original_path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ));
        assert!(protected.contains(
            &Path::new(&previous.processed_path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        ));
        assert!(ctx.pending_audio_writes.lock().is_empty());
    }

    #[test]
    fn preview_disk_write_releases_admission_and_keeps_retention_safe_until_stale_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(dir.path().to_path_buf()).unwrap());
        let root = crate::history::repository::audio_dir(dir.path());
        let generation = ctx.filter_previews.lock().reserve();
        let metrics = crate::dsp::metrics::metrics(&[0.1; 64]);
        let (writing, waiting) = std::sync::mpsc::channel();
        let (release, resume) = std::sync::mpsc::channel();
        let worker_ctx = Arc::clone(&ctx);
        let worker = std::thread::spawn(move || {
            publish_prepared_preview_with(
                &worker_ctx,
                generation,
                metrics,
                None,
                |original, output| {
                    write_pcm16_wav(original, SAMPLE_RATE, &[0.1; 64])?;
                    writing
                        .send((original.to_path_buf(), output.to_path_buf()))
                        .unwrap();
                    resume
                        .recv_timeout(std::time::Duration::from_secs(3))
                        .unwrap();
                    write_pcm16_wav(output, SAMPLE_RATE, &[0.2; 64])
                },
            )
        });
        let (stale_original, stale_output) = waiting
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let admission = ctx
            .admission
            .try_lock()
            .expect("preview IO retained UI admission");
        assert!(ctx.filter_previews.try_lock().is_some());
        let protected = crate::app::operations::protected_audio_names(&ctx);
        assert!(protected.contains(stale_output.file_name().unwrap().to_str().unwrap()));
        assert!(protected.contains(
            stale_output
                .with_extension("wav.tmp")
                .file_name()
                .unwrap()
                .to_str()
                .unwrap()
        ));
        crate::history::retention::cleanup_orphans_except(&root, &ctx.history.lock(), &protected)
            .unwrap();
        assert!(stale_original.is_file());
        let newer_generation = ctx.filter_previews.lock().reserve();
        drop(admission);
        let newer = publish_prepared_preview(
            &ctx,
            newer_generation,
            vec![0.3; 64],
            vec![0.4; 64],
            metrics,
            None,
        )
        .unwrap();
        let newer_bytes = std::fs::read(&newer.processed_path).unwrap();
        release.send(()).unwrap();
        assert!(matches!(worker.join().unwrap(), Err(AppError::Cancelled)));
        assert!(!stale_original.exists());
        assert!(!stale_output.exists());
        assert_eq!(std::fs::read(&newer.processed_path).unwrap(), newer_bytes);
        assert!(Path::new(&newer.original_path).is_file());
        assert!(ctx.pending_audio_writes.lock().is_empty());
    }

    #[test]
    fn failed_settings_write_preserves_published_memory_and_saved_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let previous = ctx.settings.lock().clone();
        previous.save(&ctx.settings_path).unwrap();
        let mut next = previous.clone();
        next.model = "new/model".into();
        let lockfile = ctx.settings_path.with_extension("json.tmp");
        // Block the actual Settings::save temporary file path.
        std::fs::create_dir(&lockfile).unwrap();
        assert!(write_settings_snapshot(&ctx, &next).is_err());
        assert_eq!(*ctx.settings.lock(), previous);
        assert_eq!(AppSettings::load(&ctx.settings_path).unwrap(), previous);
    }

    #[test]
    fn failed_import_side_effect_restores_all_fields_with_a_new_sequence() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let previous = ctx.settings.lock().clone();
        previous.save(&ctx.settings_path).unwrap();
        let mut source = previous.clone();
        source.theme = "light".into();
        source.debug_logging = true;
        source.hotkey = "Ctrl+Alt+Space".into();
        source.start_with_windows = true;
        source.retry.connect_timeout_ms = 9000;
        let mut next = crate::settings_transfer::import(
            &crate::settings_transfer::export(&source).unwrap(),
            &previous,
        )
        .unwrap();
        let _writer = ctx.settings_write_gate.lock();
        let mut snapshots = Vec::new();
        let result = commit_settings_snapshot(&ctx, &mut next, &previous, |snapshot| {
            snapshots.push(snapshot.clone());
            ctx.transport
                .lock()
                .sync(snapshot.retry.to_policy().connect_timeout)?;
            if snapshots.len() == 1 {
                Err(AppError::StorageFailed("autostart denied".into()))
            } else {
                Ok(())
            }
        });
        assert!(result.is_err());
        assert_eq!(snapshots.len(), 2);
        let saved = AppSettings::load(&ctx.settings_path).unwrap();
        assert_eq!(*ctx.settings.lock(), saved);
        assert_eq!(snapshots[1], saved);
        assert!(saved.write_seq > next.write_seq);
        assert_eq!(
            ctx.transport.lock().connect_timeout(),
            previous.retry.to_policy().connect_timeout
        );
        let mut restored = saved;
        restored.write_seq = previous.write_seq;
        assert_eq!(restored, previous);
    }

    #[test]
    fn reordered_settings_requests_do_not_overwrite_the_newer_persisted_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = AppContext::initialize(dir.path().to_path_buf()).unwrap();
        let mut older = ctx.settings.lock().clone();
        older.write_seq = 1;
        older.model = "older/model".into();
        let mut newer = older.clone();
        newer.write_seq = 2;
        newer.model = "newer/model".into();
        {
            let _writer = ctx.settings_write_gate.lock();
            let previous = ctx.settings.lock().clone();
            assert!(write_ordered_settings_snapshot(&ctx, &mut newer, &previous).unwrap());
        }
        {
            let _writer = ctx.settings_write_gate.lock();
            let previous = ctx.settings.lock().clone();
            assert!(!write_ordered_settings_snapshot(&ctx, &mut older, &previous).unwrap());
        }
        let saved = AppSettings::load(&ctx.settings_path).unwrap();
        assert_eq!(saved.write_seq, 2);
        assert_eq!(saved.model, "newer/model");
        assert_eq!(*ctx.settings.lock(), saved);
    }

    #[test]
    fn delete_all_clears_retained_usage_even_when_audio_cleanup_failed_after_commit() {
        let dir = tempfile::tempdir().unwrap();
        let history =
            crate::history::repository::HistoryRepo::open(&dir.path().join("history.sqlite"))
                .unwrap();
        let rec = crate::history::repository::new_recording("provider/model".into());
        history.insert(&rec).unwrap();
        history
            .record_attempt(
                &crate::history::repository::TranscriptionAttempt {
                    id: format!("attempt-{}", rec.id),
                    recording_id: rec.id.clone(),
                    attempt_number: 1,
                    started_at: rec.created_at,
                    ended_at: Some(rec.created_at),
                    outcome: "success".into(),
                    error_category: None,
                    http_status: Some(200),
                    latency_ms: Some(20),
                },
                Some(0.01),
            )
            .unwrap();
        assert!(history.delete(&rec.id).unwrap());
        let range_end = rec.created_at + chrono::Duration::seconds(1);
        assert_eq!(
            history
                .get_usage_statistics(rec.created_at, range_end)
                .unwrap()
                .dictations,
            1
        );
        let result = crate::history::retention::DeleteAllResult {
            deleted: vec![rec.id],
            failed: vec!["post-commit audio cleanup".into()],
        };

        clear_usage_after_delete_all(&history, &result, &std::collections::HashSet::new()).unwrap();

        let stats = history
            .get_usage_statistics(rec.created_at, range_end)
            .unwrap();
        assert_eq!((stats.dictations, stats.api_requests), (0, 0));
    }

    #[test]
    fn command_validation_rejects_invalid_retention_and_duplicate_presets() {
        let mut settings = AppSettings::default();
        assert!(validate_settings_graph(&settings).is_ok());
        settings.retention = "typo".into();
        assert!(validate_settings_graph(&settings).is_err());
        settings.retention = "forever".into();
        settings.presets.push(settings.presets[0].clone());
        assert!(validate_settings_graph(&settings).is_err());
    }

    #[test]
    fn command_validation_rejects_nonfinite_and_invalid_dsp() {
        let mut settings = AppSettings::default();
        settings.presets[0].gain.db = f32::NAN;
        assert!(validate_settings_graph(&settings).is_err());
        settings.presets[0].gain.db = 0.0;
        settings.presets[0].compressor.ratio = 0.5;
        assert!(validate_settings_graph(&settings).is_err());
        settings.presets[0].compressor.ratio = 2.0;
        settings.presets[0].rnnoise_mix = 1.1;
        assert!(validate_settings_graph(&settings).is_err());
    }

    #[test]
    fn playback_uses_existing_processed_then_raw_even_with_missing_processed() {
        let dir = tempfile::tempdir().unwrap();
        let mut rec = crate::history::repository::new_recording("model".into());
        rec.raw_audio_path = Some("raw.wav".into());
        rec.processed_audio_path = Some("processed.wav".into());
        assert_eq!(existing_recording_audio(&rec, dir.path()).unwrap(), None);
        std::fs::write(dir.path().join("raw.wav"), b"raw").unwrap();
        assert_eq!(
            existing_recording_audio(&rec, dir.path()).unwrap(),
            Some(dir.path().join("raw.wav").canonicalize().unwrap())
        );
        std::fs::write(dir.path().join("processed.wav"), b"processed").unwrap();
        assert_eq!(
            existing_recording_audio(&rec, dir.path()).unwrap(),
            Some(dir.path().join("processed.wav").canonicalize().unwrap())
        );
    }

    #[test]
    fn stopped_pending_filter_worker_discards_late_result_without_publishing() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Barrier,
        };
        let dir = tempfile::tempdir().unwrap();
        let ctx = Arc::new(AppContext::initialize(dir.path().to_path_buf()).unwrap());
        ctx.filter_recording.store(true, Ordering::SeqCst);
        ctx.filter_generation.store(1, Ordering::SeqCst);
        let barrier = Arc::new(Barrier::new(2));
        let published = Arc::new(AtomicBool::new(false));
        let path = dir.path().join("late-filter.wav");
        let worker_ctx = ctx.clone();
        let worker_barrier = barrier.clone();
        let worker_published = published.clone();
        let worker_path = path.clone();
        let worker = std::thread::spawn(move || {
            worker_barrier.wait();
            std::fs::write(&worker_path, b"late audio").unwrap();
            finish_filter_start(
                &worker_ctx,
                1,
                Ok(worker_path),
                |_| worker_published.store(true, Ordering::SeqCst),
                |path| {
                    std::fs::remove_file(path).unwrap();
                    worker_ctx.filter_recording.store(false, Ordering::SeqCst);
                },
            )
        });
        {
            let _admission = crate::app::operations::lock_admission(&ctx);
            ctx.filter_generation.fetch_add(1, Ordering::SeqCst);
            assert!(crate::app::operations::system_busy(&ctx));
        }
        barrier.wait();
        assert!(matches!(worker.join().unwrap(), Err(AppError::Cancelled)));
        assert!(!published.load(Ordering::SeqCst));
        assert!(!path.exists());
        assert!(!crate::app::operations::system_busy(&ctx));
    }
}
