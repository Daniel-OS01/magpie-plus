//! Settings export/import, the status the settings page reads, and app-level switches.

use crate::*;

/// Backend halves of a settings snapshot: exportable meta keys. The GitHub
/// token is deliberately NEVER exported.
pub(crate) const EXPORTABLE_META: &[&str] = &[
    "app_aliases",
    "video_indexing",
    "video_decode_threads",
    "video_hwaccel",
    "ui_lang",
    "clipboard_enabled",
    "clip_retention_days",
    "clip_max_entries",
    "max_file_mb",
    "hf_endpoint",
    "ocr_enabled",
    "ocr_model",
    "ocr_pdf",
    "skip_worktrees",
    "index_threads",
    "watch_enabled",
    "rescan_minutes",
    "term_notify",
    magpie_core::semantic::META_KEY,
    magpie_core::semantic::IMAGE_META_KEY,
    magpie_core::models::TEXT_MODEL_META,
    magpie_core::models::IMAGE_MODEL_META,
    magpie_core::edit::META_KEY,
    magpie_core::workspace::META_KEY,
    magpie_core::scripts::META_KEY,
    magpie_core::pins::META_KEY,
];

/// Write to `dest` via a unique sibling temporary file and replace `dest` only
/// after the write and sync succeed, so a failed or partial write leaves any
/// existing file at `dest` intact.
fn write_atomic_with<F>(dest: &Path, write_fn: F) -> std::io::Result<()>
where
    F: FnOnce(&mut std::fs::File) -> std::io::Result<()>,
{
    use std::io::ErrorKind;

    static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = dest.file_name().ok_or_else(|| {
        std::io::Error::new(ErrorKind::InvalidInput, "destination has no file name")
    })?;
    let pid = std::process::id();

    let mut opened = None;
    for _ in 0..64 {
        let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let mut name = std::ffi::OsString::from(".");
        name.push(file_name);
        name.push(format!(".{pid}.{seq}.tmp"));
        let candidate = parent.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(file) => {
                opened = Some((candidate, file));
                break;
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp_path, mut file)) = opened else {
        return Err(std::io::Error::new(
            ErrorKind::AlreadyExists,
            "could not create a unique temporary export file",
        ));
    };

    let write_res = write_fn(&mut file).and_then(|()| file.sync_all());
    // Drop the handle before renaming or removing: Windows refuses to
    // delete or replace a file while an open handle remains.
    drop(file);

    if let Err(err) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, dest) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub(crate) fn write_file_atomically(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    write_atomic_with(dest, |file| file.write_all(bytes))
}

/// Write a settings snapshot (backend meta + the frontend's localStorage
/// half, passed in) to a JSON file the user picked.
#[tauri::command]
pub(crate) async fn export_settings(
    state: State<'_, AppState>,
    path: String,
    frontend: serde_json::Value,
) -> Result<(), String> {
    let doc = {
        let conn = state.db.lock().await;
        let mut meta = serde_json::Map::new();
        for key in EXPORTABLE_META {
            if let Some(v) = db::meta_get(&conn, key).map_err(err_str)? {
                meta.insert((*key).into(), serde_json::Value::String(v));
            }
        }
        let text = magpie_core::semantic::choice(&conn, &state.model_dir).map_err(err_str)?;
        let image = magpie_core::semantic::image_enabled(&conn, text).map_err(err_str)?;
        meta.insert(magpie_core::semantic::IMAGE_META_KEY.into(), json!(if image { "1" } else { "0" }));
        for (key, model) in magpie_core::models::resolved_selection(&conn).map_err(err_str)? {
            meta.insert(key.into(), json!(model));
        }
        json!({ "magpie_settings": 1, "meta": meta, "frontend": frontend })
    };
    let bytes = serde_json::to_string_pretty(&doc).map_err(err_str)?;
    write_file_atomically(Path::new(&path), bytes.as_bytes()).map_err(err_str)?;
    Ok(())
}

/// What an imported setting needs beyond being stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    /// Read where it is used, so the next use has it.
    Live,
    /// The app scan and tray refresh, which every import runs.
    AppScan,
    Clipboard,
    /// Done with the write itself (see `store_imported`).
    ClipPrune,
    HfEndpoint,
    Ocr,
    OcrPdf,
    Rescan,
    Semantic,
    TextModel,
    ImageModel,
    Threads,
    Video,
    Watch,
}

/// Every exportable key and its effect; None for a key nobody decided on.
fn import_effect(key: &str) -> Option<Effect> {
    use magpie_core::{edit, models, pins, scripts, semantic, workspace};
    Some(match key {
        "app_aliases" | "ui_lang" => Effect::AppScan,
        "clipboard_enabled" => Effect::Clipboard,
        "clip_retention_days" | "clip_max_entries" => Effect::ClipPrune,
        "hf_endpoint" => Effect::HfEndpoint,
        "ocr_enabled" | "ocr_model" => Effect::Ocr,
        "ocr_pdf" => Effect::OcrPdf,
        "max_file_mb" | "skip_worktrees" => Effect::Rescan,
        "index_threads" => Effect::Threads,
        "video_indexing" => Effect::Video,
        "watch_enabled" => Effect::Watch,
        semantic::META_KEY | semantic::IMAGE_META_KEY => Effect::Semantic,
        models::TEXT_MODEL_META => Effect::TextModel,
        models::IMAGE_MODEL_META => Effect::ImageModel,
        "video_decode_threads" | "video_hwaccel" | "rescan_minutes" | "term_notify" => Effect::Live,
        edit::META_KEY | workspace::META_KEY | scripts::META_KEY | pins::META_KEY => Effect::Live,
        _ => return None,
    })
}

/// The exportable settings in a snapshot, each checked as its setter would
/// and in the form it is stored. One bad value refuses them all.
fn checked_meta(meta: &serde_json::Map<String, serde_json::Value>) -> Result<Vec<(&'static str, String)>, String> {
    use magpie_core::{edit, models, ocr, pins, semantic, workspace};
    fn reads_as<T: serde::de::DeserializeOwned>(text: Option<&str>) -> bool {
        text.is_some_and(|v| serde_json::from_str::<T>(v).is_ok())
    }
    let mut values = Vec::new();
    for &key in EXPORTABLE_META {
        let Some(value) = meta.get(key) else { continue };
        let text = value.as_str();
        let valid = match key {
            semantic::META_KEY | semantic::IMAGE_META_KEY | "ocr_enabled" | "ocr_pdf" | "clipboard_enabled"
            | "skip_worktrees" | "term_notify" | "video_hwaccel" | "video_indexing" | "watch_enabled" => {
                matches!(text, Some("0" | "1"))
            }
            "clip_max_entries" | "clip_retention_days" | "video_decode_threads" => {
                text.is_some_and(|v| v.parse::<u32>().is_ok())
            }
            "max_file_mb" | "rescan_minutes" => text.is_some_and(|v| v.parse::<u64>().is_ok()),
            "index_threads" => text.is_some_and(|v| v.parse::<usize>().is_ok()),
            "ocr_model" if !text.is_some_and(ocr::is_known_model) => {
                return Err("unknown OCR model in settings".into());
            }
            models::TEXT_MODEL_META if text.and_then(models::text_model).is_none() => {
                return Err("unknown text model in settings".into());
            }
            models::IMAGE_MODEL_META if text.and_then(models::image_model).is_none() => {
                return Err("unknown image model in settings".into());
            }
            "ui_lang" => matches!(text, Some("en" | "zh")),
            // a damaged one reads as none: it would wipe the user's own
            workspace::META_KEY => reads_as::<Vec<workspace::Workspace>>(text),
            pins::META_KEY => reads_as::<Vec<String>>(text),
            edit::META_KEY => reads_as::<Vec<edit::EditRule>>(text),
            _ => text.is_some(),
        };
        if !valid {
            return Err(format!("invalid setting {key}"));
        }
        let Some(text) = text else { continue };
        // empty is the default endpoint, as it is at startup
        let text = if key == "hf_endpoint" && !text.is_empty() {
            checked_hf_endpoint(text).map_err(|e| format!("invalid setting {key}: {e}"))?
        } else {
            text.to_string()
        };
        values.push((key, text));
    }
    Ok(values)
}

/// The two halves of a settings file, meta and frontend. A missing one is
/// empty; one of another shape refuses the file before anything is written.
fn snapshot_halves(
    doc: &serde_json::Value,
) -> Result<(serde_json::Map<String, serde_json::Value>, serde_json::Value), String> {
    if doc.get("magpie_settings").and_then(|v| v.as_i64()) != Some(1) {
        return Err("not a magpie settings file".into());
    }
    let half = |key: &str| match doc.get(key) {
        None | Some(serde_json::Value::Null) => Ok(serde_json::Map::new()),
        Some(serde_json::Value::Object(m)) => Ok(m.clone()),
        Some(_) => Err(format!("damaged settings file: {key}")),
    };
    Ok((half("meta")?, half("frontend")?.into()))
}

/// Write what differs from the stored settings, all of it or nothing, and
/// return the keys that changed. A new size cap is refused while a scan runs,
/// as its setter refuses it: that scan would index files under the old cap
/// and mark them as read.
fn store_imported(
    conn: &magpie_core::rusqlite::Connection,
    values: &[(&'static str, String)],
    indexing: bool,
) -> Result<Vec<&'static str>, String> {
    use magpie_core::semantic::{IMAGE_META_KEY, META_KEY};
    let mut imported = Vec::new();
    let tx = db::write_tx(conn).map_err(err_str)?;
    for (key, v) in values {
        if db::meta_get(&tx, key).map_err(err_str)?.as_deref() == Some(v) {
            continue;
        }
        db::meta_set(&tx, key, v).map_err(err_str)?;
        imported.push(*key);
        match *key {
            "max_file_mb" if indexing => {
                return Err("indexing is running; try again when it finishes".into());
            }
            "max_file_mb" => files::reread_all(&tx).map_err(err_str)?,
            "clip_retention_days" => {
                clips::prune_clips(&tx, v.parse().map_err(err_str)?, unix_now()).map_err(err_str)?;
            }
            "clip_max_entries" => {
                clips::prune_clips_to_count(&tx, v.parse().map_err(err_str)?).map_err(err_str)?;
            }
            _ => {}
        }
    }
    // Version 1 snapshots from before separate switches applied
    // the shared preference to both models.
    if let Some((_, v)) = values.iter().find(|(key, _)| *key == META_KEY) {
        if !values.iter().any(|(key, _)| *key == IMAGE_META_KEY) {
            db::meta_set(&tx, IMAGE_META_KEY, v).map_err(err_str)?;
            imported.push(IMAGE_META_KEY);
        }
    }
    tx.commit().map_err(err_str)?;
    Ok(imported)
}

/// Parse a settings snapshot string, tolerating a leading UTF-8 BOM that
/// Windows editors and PowerShell often prepend.
fn parse_snapshot_json(raw: &str) -> Result<serde_json::Value, String> {
    let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    serde_json::from_str(text).map_err(err_str)
}

/// Read a snapshot back: apply the meta half here, hand the frontend half
/// back for localStorage. Unknown keys are ignored; the token can't sneak in.
#[tauri::command]
pub(crate) async fn import_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<serde_json::Value, String> {
    let raw = std::fs::read_to_string(&path).map_err(err_str)?;
    let doc = parse_snapshot_json(&raw)?;
    let (meta, frontend) = snapshot_halves(&doc)?;
    let values = checked_meta(&meta)?;
    let imported = {
        let conn = state.db.lock().await;
        let mut ocr = state.ocr.lock().unwrap();
        let imported = store_imported(&conn, &values, state.local_indexing.load(Ordering::SeqCst))?;
        if imported.iter().any(|key| import_effect(key) == Some(Effect::Ocr)) {
            state.ocr_generation.fetch_add(1, Ordering::SeqCst);
            *ocr = None;
            *state.ocr_status.lock().unwrap() = String::new();
        }
        imported
    };
    let wants = |effect: Effect| imported.iter().any(|key| import_effect(key) == Some(effect));
    let value = |key: &str| values.iter().find(|(k, _)| *k == key).map_or("", |(_, v)| v.as_str());
    // before anything below can start a model download
    if wants(Effect::HfEndpoint) {
        apply_hf_endpoint(&app, value("hf_endpoint"));
    }
    // side effects that read meta live: aliases re-attach, tray language,
    // OCR spin-up if the imported settings enable it
    spawn_app_scan(app.clone());
    if let Ok(conn) = db::open(&state.db_path) {
        if let Ok(Some(lang)) = db::meta_get(&conn, "ui_lang") {
            let _ = refresh_tray_menu(&app, &lang);
        }
        if wants(Effect::Ocr)
            && db::meta_get(&conn, "ocr_enabled").ok().flatten().as_deref() == Some("1")
        {
            spawn_ocr_init(app.clone());
        } else if wants(Effect::OcrPdf) {
            spawn_ocr_index(app.clone());
        }
    }
    // an imported thread cap applies to the loaded models now, as the
    // settings row does; an imported worktree rule or size cap needs a rescan
    if wants(Effect::Threads) {
        apply_index_threads(&app, state.inner());
    }
    if wants(Effect::Rescan) {
        spawn_local_index(app.clone());
    }
    if wants(Effect::Clipboard) {
        apply_clipboard_enabled(&app, value("clipboard_enabled") == "1");
    }
    if wants(Effect::Video) {
        apply_video_indexing(&app, value("video_indexing") == "1");
    }
    // not waited for: a folder on a share that does not answer takes a while
    if wants(Effect::Watch) {
        tauri::async_runtime::spawn(apply_watch(app.clone(), value("watch_enabled") == "1"));
    }
    if wants(Effect::TextModel) {
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || switch_text_model(&app2));
    }
    if wants(Effect::ImageModel) {
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || switch_image_model(&app2));
    }
    // semantic search on or off takes effect as the settings switch does
    if wants(Effect::Semantic) {
        let app2 = app.clone();
        tauri::async_runtime::spawn_blocking(move || apply_semantic(&app2));
    }
    Ok(frontend)
}

/// The user opened a hit — feed the frecency stats (stable identity per
/// kind: path / url / target / repo id).
// async: opens the database; nothing of that belongs on the main thread
#[tauri::command(async)]
pub(crate) fn record_hit_use(state: State<'_, AppState>, kind: String, key: String) -> Result<(), String> {
    let conn = db::open(&state.db_path).map_err(err_str)?;
    magpie_core::frecency::record_use(&conn, &kind, &key, unix_now()).map_err(err_str)
}

#[tauri::command]
pub(crate) async fn get_status(state: State<'_, AppState>) -> Result<serde_json::Value, String> {
    let conn = state.db.lock().await;
    let count = db::repo_count(&conn).map_err(err_str)?;
    let file_count = files::file_count(&conn).map_err(err_str)?;
    let folder_count = files::folder_count(&conn).map_err(err_str)?;
    let bookmark_count = bookmarks::bookmark_count(&conn).map_err(err_str)?;
    let history_count = history::history_count(&conn).map_err(err_str)?;
    let clip_count = clips::clip_count(&conn).map_err(err_str)?;
    let clip_retention_days = db::meta_get(&conn, "clip_retention_days")
        .map_err(err_str)?
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(30);
    let clip_max_entries = db::meta_get(&conn, "clip_max_entries")
        .map_err(err_str)?
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    let last_sync = db::meta_get(&conn, "last_sync").map_err(err_str)?;
    let username = db::meta_get(&conn, "username").map_err(err_str)?;
    let has_token = db::meta_get(&conn, "token").map_err(err_str)?.is_some();
    let token_rejected = has_token && db::token_rejected(&conn).map_err(err_str)?;
    let embedded = db::repo_chunk_hashes(&conn).map_err(err_str)?.len();
    let max_file_mb = db::meta_get(&conn, "max_file_mb")
        .map_err(err_str)?
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(files::DEFAULT_MAX_FILE_MB);
    let hotkey = db::meta_get(&conn, "hotkey")
        .map_err(err_str)?
        .unwrap_or_else(|| DEFAULT_HOTKEY.to_string());
    let hf_endpoint = db::meta_get(&conn, "hf_endpoint")
        .map_err(err_str)?
        .unwrap_or_else(|| "https://huggingface.co".to_string());
    // MCP server: the switch, the live state, and the command to paste
    let mcp_enabled = db::meta_get(&conn, "mcp_enabled")
        .ok()
        .flatten()
        .map(|v| v == "1")
        .unwrap_or(false);
    let mcp_status = state.mcp_status.lock().unwrap().clone();
    // file watcher and the reconciliation walk behind it
    let watch_enabled = db::meta_get(&conn, "watch_enabled")
        .ok()
        .flatten()
        .map(|v| v != "0")
        .unwrap_or(true);
    let watch_status = state.watch_status.lock().unwrap().clone();
    let watched_folders = state.watched_folders.lock().unwrap().len();
    let rescan_every = db::meta_get(&conn, "rescan_minutes")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_RESCAN_MINUTES);
    let mcp_port = state.mcp.lock().unwrap().as_ref().map(|s| s.port);
    let mcp_url = mcp_port.map(mcp::url).unwrap_or_default();
    let mcp_command = match (mcp_port, db::meta_get(&conn, "mcp_token").ok().flatten()) {
        (Some(p), Some(t)) => mcp::client_command(p, &t),
        _ => String::new(),
    };
    let semantic = magpie_core::semantic::choice(&conn, &state.model_dir).map_err(err_str)?;
    Ok(json!({
        "version": env!("CARGO_PKG_VERSION"),
        "repo_count": count,
        "file_count": file_count,
        "folder_count": folder_count,
        "bookmark_count": bookmark_count,
        "history_count": history_count,
        "clip_count": clip_count,
        "clipboard_enabled": state.clip_watch.load(Ordering::SeqCst),
        "clip_retention_days": clip_retention_days,
        "clip_max_entries": clip_max_entries,
        "app_aliases": db::meta_get(&conn, "app_aliases").map_err(err_str)?.unwrap_or_default(),
        "app_folders": db::meta_get(&conn, "app_folders")
            .map_err(err_str)?
            .map(|t| magpie_core::apps::parse_app_folders(&t))
            .unwrap_or_default(),
        "video_count": magpie_core::videos::video_count(&conn).map_err(err_str)?,
        "video_shot_count": magpie_core::videos::shot_count(&conn).map_err(err_str)?,
        "video_indexing_enabled": db::meta_get(&conn, "video_indexing")
            .map_err(err_str)?
            .map(|v| v != "0")
            .unwrap_or(true),
        "video_indexing": state.video_indexing.load(Ordering::SeqCst),
        "video_note": state.video_note.lock().unwrap().clone(),
        "ffmpeg_status": state.ffmpeg_status.lock().unwrap().clone(),
        "video_decode_threads": db::meta_get(&conn, "video_decode_threads")
            .map_err(err_str)?
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(2),
        "video_hwaccel": db::meta_get(&conn, "video_hwaccel")
            .map_err(err_str)?
            .map(|v| v == "1")
            .unwrap_or(false),
        "max_file_mb": max_file_mb,
        "hotkey": hotkey,
        "hotkey_selection": resolve_selection_hotkey(db::meta_get(&conn, "hotkey_selection").ok().flatten().as_deref()).unwrap_or_default(),
        "hotkey_selection_default": DEFAULT_SELECTION_HOTKEY,
        "skip_worktrees": db::meta_get(&conn, "skip_worktrees").ok().flatten().map(|v| v != "0").unwrap_or(true),
        "index_threads": magpie_core::threads::displayed(magpie_core::threads::setting(&conn), magpie_core::threads::cores()),
        "cpu_cores": magpie_core::threads::cores(),
        "text_device": db::meta_get(&conn, "text_device").map_err(err_str)?.unwrap_or_default(),
        "image_device": db::meta_get(&conn, "image_device").map_err(err_str)?.unwrap_or_default(),
        "mcp_enabled": mcp_enabled,
        "mcp_status": mcp_status,
        "mcp_url": mcp_url,
        "mcp_command": mcp_command,
        "watch_enabled": watch_enabled,
        "watch_status": watch_status,
        "watched_folders": watched_folders,
        "rescan_minutes": rescan_every,
        "note_path": note_path_from(&conn, &state.db_path).to_string_lossy().into_owned(),
        "hf_endpoint": hf_endpoint,
        "embedded_count": embedded,
        "last_sync": last_sync,
        "username": username,
        "has_token": has_token,
        "token_rejected": token_rejected,
        "model": state.model_status.lock().unwrap().clone(),
        "semantic": semantic.as_str(),
        "image_semantic": magpie_core::semantic::image_enabled(&conn, semantic).map_err(err_str)?,
        "semantic_paused": state.models_paused.load(Ordering::SeqCst),
        // which models sit in memory right now (a busy lock counts as yes)
        "text_model_loaded": state.embedder.try_lock().map(|g| g.is_some()).unwrap_or(true),
        "image_model_loaded": state.siglip.try_lock().map(|g| g.is_some()).unwrap_or(true),
        // a load in flight: it cannot be cut short, it finishes and is dropped
        "text_model_loading": state.model_initing.load(Ordering::SeqCst),
        "image_model_loading": state.siglip_initing.load(Ordering::SeqCst),
        "image_model": state.siglip_status.lock().unwrap().clone(),
        "models": model_catalog(&state),
        "ocr_enabled": db::meta_get(&conn, "ocr_enabled")
            .map_err(err_str)?
            .map(|v| v == "1")
            .unwrap_or(false),
        "ocr_model": db::meta_get(&conn, "ocr_model")
            .map_err(err_str)?
            .unwrap_or_else(|| magpie_core::ocr::OCR_MODEL_ID.into()),
        "ocr_status": state.ocr_status.lock().unwrap().clone(),
        "tesseract_path": db::meta_get(&conn, "tesseract_path").map_err(err_str)?.unwrap_or_default(),
        "ocr_pdf": db::meta_get(&conn, "ocr_pdf")
            .map_err(err_str)?
            .map(|v| v == "1")
            .unwrap_or(false),
        "term_notify": term_notify_on(&conn),
        "window_corners": WINDOW_CORNERS.get().copied(),
        // the preview pane in a window of its own beside the palette (#27);
        // false where windows cannot be placed (GTK on Wayland)
        "preview_window": crate::preview_window::preview_has_window(),
        // Wayland: how the summon key is bound (None elsewhere)
        "wayland_hotkey": wayland_hotkey::status(),
        // the tips on the empty box join in on the first day of a term
        "term_today": term_notify_on(&conn)
            .then(|| magpie_core::chinese_calendar::term_of_day(magpie_core::chinese_calendar::local_now().date()))
            .flatten()
            .map(|t| json!({ "term": t.term, "line": t.line, "source": t.source })),
        "term_notified": db::meta_get(&conn, "term_notified").map_err(err_str)?.unwrap_or_default(),
        "syncing": state.sync_running.load(Ordering::SeqCst),
        "local_indexing": state.local_indexing.load(Ordering::SeqCst),
    }))
}

/// Change the file-size cap (MB, 0 = unlimited) and read every file again:
/// mtime-based increments would miss files the old cap truncated or skipped.
/// The rows stay (files::reread_all), so an offline folder loses nothing.
#[tauri::command]
pub(crate) async fn set_max_file_mb(
    app: AppHandle,
    state: State<'_, AppState>,
    mb: u64,
) -> Result<(), String> {
    if state.local_indexing.load(Ordering::SeqCst) {
        return Err("indexing is running; try again when it finishes".into());
    }
    {
        let conn = state.db.lock().await;
        db::meta_set(&conn, "max_file_mb", &mb.to_string()).map_err(err_str)?;
        files::reread_all(&conn).map_err(err_str)?;
    }
    spawn_local_index(app);
    Ok(())
}

/// Whether magpie starts at login. Read from the OS registration itself (a
/// LaunchAgent, the Run key, an XDG autostart file), never from a stored
/// flag, so removing it in the OS's own settings shows up here too.
#[tauri::command]
pub(crate) fn get_autostart(app: AppHandle) -> Result<bool, String> {
    if is_hebrew_local(&app) {
        return Err("autostart is disabled for Hebrew Local".into());
    }
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().map_err(err_str)
}

#[tauri::command]
pub(crate) fn set_autostart(app: AppHandle, on: bool) -> Result<(), String> {
    if is_hebrew_local(&app) {
        return Err("autostart is disabled for Hebrew Local".into());
    }
    use tauri_plugin_autostart::ManagerExt;
    let al = app.autolaunch();
    if on {
        al.enable().map_err(err_str)
    } else {
        al.disable().map_err(err_str)
    }
}

// ---------- app icons ----------

/// The Accessibility page of System Settings, where the selection search's
/// copy chord gets its permission (#17).
pub(crate) const ACCESSIBILITY_SETTINGS: &str = "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility";

/// Open that page, from the hint the palette shows when the permission is
/// missing. The hint replaces macOS's own prompt, which opened underneath
/// the palette: the palette floats above every other window.
#[tauri::command]
pub(crate) fn open_accessibility_settings(app: AppHandle) -> Result<(), String> {
    if open_dry_run() {
        log::info!("dry run: open {ACCESSIBILITY_SETTINGS}");
        return Ok(());
    }
    open_web(&app, ACCESSIBILITY_SETTINGS, "the Accessibility settings")
}

/// Open the OS log directory in the file manager — one click to grab the
/// log file for a bug report.
#[tauri::command]
pub(crate) fn open_log_dir(app: AppHandle) -> Result<(), String> {
    let dir = app.path().app_log_dir().map_err(err_str)?;
    std::fs::create_dir_all(&dir).map_err(err_str)?;
    open_default(&dir, "the log folder")
}

/// Frontend found a pending update (or cleared it): remember the version,
/// re-badge the tray icon, and add/remove the update menu item.
#[tauri::command]
pub(crate) fn set_update_badge(
    app: AppHandle,
    state: State<'_, AppState>,
    version: Option<String>,
) -> Result<(), String> {
    let version = version.unwrap_or_default();
    if let Ok(mut v) = state.update_badge.lock() {
        if *v == version {
            return Ok(()); // periodic re-checks re-report the same version
        }
        *v = version.clone();
    }
    if !version.is_empty() {
        log::info!("update available: v{version}");
    }
    let lang = db::open(&state.db_path)
        .ok()
        .and_then(|c| db::meta_get(&c, "ui_lang").ok().flatten())
        .unwrap_or_else(|| "en".into());
    refresh_tray_menu(&app, &lang).map_err(err_str)?;
    if let (Some(tray), Some(base)) = (app.tray_by_id("main"), app.default_window_icon()) {
        let icon = if version.is_empty() {
            base.clone()
        } else {
            let (w, h) = (base.width(), base.height());
            let mut rgba = base.rgba().to_vec();
            magpie_core::badge::overlay_badge(&mut rgba, w, h);
            tauri::image::Image::new_owned(rgba, w, h)
        };
        tray.set_icon(Some(icon)).map_err(err_str)?;
    }
    Ok(())
}

/// Persist the resolved UI language ("en"/"zh") and retitle the tray menu.
/// The frontend resolves "auto" against the OS locale before calling this.
#[tauri::command]
pub(crate) fn set_ui_lang(app: AppHandle, state: State<'_, AppState>, lang: String) -> Result<(), String> {
    let lang = if lang == "zh" { "zh" } else { "en" };
    let conn = db::open(&state.db_path).map_err(err_str)?;
    let before = db::meta_get(&conn, "ui_lang").map_err(err_str)?;
    db::meta_set(&conn, "ui_lang", lang).map_err(err_str)?;
    refresh_tray_menu(&app, lang).map_err(err_str)?;
    // apps show their name in the interface language (活动监视器 in
    // Chinese); the frontend reports the language on every launch, so only
    // an actual change rescans
    if before.as_deref() != Some(lang) {
        spawn_app_scan(app);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Write};

    struct ExportTempDir(PathBuf);

    impl ExportTempDir {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let dir = std::env::temp_dir().join(format!(
                "magpie-settings-export-{tag}-{}-{}",
                std::process::id(),
                SEQ.fetch_add(1, Ordering::Relaxed),
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for ExportTempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The same list decides what an export writes and what an import accepts.
    #[test]
    fn a_settings_snapshot_never_carries_credentials() {
        for key in super::EXPORTABLE_META {
            assert!(!key.contains("token"), "{key} must stay on this machine");
        }
    }

    #[test]
    fn a_failed_export_write_preserves_the_prior_file_and_cleans_up_temp() {
        let dir = ExportTempDir::new("partial-fail");
        let dest = dir.path().join("magpie-settings.json");
        let prior = r#"{"magpie_settings":1,"meta":{"ui_lang":"en"},"frontend":{}}"#;
        std::fs::write(&dest, prior).unwrap();

        let err = write_atomic_with(&dest, |file| {
            file.write_all(br#"{"magpie_settings":1,"partial"#)?;
            Err(std::io::Error::new(ErrorKind::WriteZero, "simulated disk full"))
        })
        .unwrap_err();
        assert_eq!(err.kind(), ErrorKind::WriteZero);
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), prior);

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("magpie-settings.json")]);
    }

    #[test]
    fn exporting_settings_creates_and_replaces_existing_file_cleanly() {
        let dir = ExportTempDir::new("replace");
        let dest = dir.path().join("magpie-settings.json");
        let first = r#"{"magpie_settings":1,"meta":{"ui_lang":"en"},"frontend":{}}"#;
        let second = r#"{"magpie_settings":1,"meta":{"ui_lang":"zh"},"frontend":{"theme":"dark"}}"#;

        write_file_atomically(&dest, first.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), first);

        write_file_atomically(&dest, second.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), second);

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("magpie-settings.json")]);
    }

    #[test]
    fn a_failed_replace_cleans_up_the_temp_file() {
        let dir = ExportTempDir::new("dir-dest");
        let dest = dir.path().join("existing-dir");
        std::fs::create_dir(&dest).unwrap();

        assert!(write_file_atomically(&dest, b"{}").is_err());
        assert!(dest.is_dir());

        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("existing-dir")]);
    }

    #[cfg(windows)]
    #[test]
    fn a_readonly_destination_is_preserved_on_windows() {
        let dir = ExportTempDir::new("readonly");
        let dest = dir.path().join("magpie-settings.json");
        let prior = r#"{"magpie_settings":1,"meta":{"ui_lang":"en"},"frontend":{}}"#;
        std::fs::write(&dest, prior).unwrap();
        let orig_perms = std::fs::metadata(&dest).unwrap().permissions();
        let mut readonly_perms = orig_perms.clone();
        readonly_perms.set_readonly(true);
        std::fs::set_permissions(&dest, readonly_perms).unwrap();

        let res = write_file_atomically(&dest, br#"{"magpie_settings":1,"meta":{},"frontend":{}}"#);

        std::fs::set_permissions(&dest, orig_perms).unwrap();

        assert!(res.is_err());
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), prior);
        let entries: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("magpie-settings.json")]);
    }
}

#[cfg(test)]
mod import_tests {
    use super::*;

    fn checked(meta: serde_json::Value) -> Result<Vec<(&'static str, String)>, String> {
        checked_meta(meta.as_object().unwrap())
    }

    #[test]
    fn every_exportable_setting_has_a_decided_effect() {
        for key in EXPORTABLE_META {
            assert!(import_effect(key).is_some(), "{key}: what does importing it need?");
        }
        for (key, effect) in [
            ("clipboard_enabled", Effect::Clipboard),
            ("watch_enabled", Effect::Watch),
            ("max_file_mb", Effect::Rescan),
            ("video_indexing", Effect::Video),
            ("hf_endpoint", Effect::HfEndpoint),
            ("clip_retention_days", Effect::ClipPrune),
            ("clip_max_entries", Effect::ClipPrune),
        ] {
            assert_eq!(import_effect(key), Some(effect), "{key}");
        }
    }

    #[test]
    fn a_value_its_setter_would_refuse_refuses_the_import() {
        for (key, bad) in [
            ("hf_endpoint", json!("http://mirror.example")),
            ("hf_endpoint", json!("https://")),
            ("hf_endpoint", json!(1)),
            ("max_file_mb", json!("lots")),
            ("max_file_mb", json!("")),
            ("max_file_mb", json!(5)),
            ("clip_retention_days", json!("-1")),
            ("clip_max_entries", json!("4294967296")),
            ("video_decode_threads", json!("1.5")),
            ("rescan_minutes", json!("soon")),
            ("index_threads", json!("all")),
            ("clipboard_enabled", json!("true")),
            ("watch_enabled", json!("")),
            ("video_indexing", json!(true)),
            ("video_hwaccel", json!("2")),
            ("skip_worktrees", json!("yes")),
            ("term_notify", json!("on")),
            ("ui_lang", json!("fr")),
            ("workspaces", json!("not json")),
            ("workspaces", json!([])),
            ("pinned_folders", json!("{}")),
            ("edit_with", json!("[1]")),
            ("scripts_dir", json!(5)),
            ("app_aliases", json!(5)),
        ] {
            let err = checked(json!({ "clip_max_entries": "1", key: bad })).unwrap_err();
            assert!(err.contains(key), "{key}: {err}");
        }
    }

    #[test]
    fn what_the_app_exports_still_imports() {
        let values = checked(json!({
            "app_aliases": "", "hf_endpoint": "", "ui_lang": "en", "clipboard_enabled": "1",
            "clip_retention_days": "0", "clip_max_entries": "500", "max_file_mb": "0",
            "index_threads": "0", "rescan_minutes": "0", "watch_enabled": "0", "unknown": "x",
        }))
        .unwrap();
        assert_eq!(values.len(), 10);
        assert!(values.contains(&("app_aliases", String::new())));
        assert!(values.contains(&("hf_endpoint", String::new())));
        let mirror = checked(json!({ "hf_endpoint": " https://hf-mirror.com/ " })).unwrap();
        assert_eq!(mirror, [("hf_endpoint", "https://hf-mirror.com".to_string())]);
    }

    #[test]
    fn stored_lists_import_as_their_setters_wrote_them() {
        use magpie_core::{edit, pins, workspace};
        let conn = db::open_in_memory().unwrap();
        let item = workspace::Item { kind: "url".into(), target: "https://a.example".into(), title: "A".into() };
        workspace::add(&conn, "work", item, 1).unwrap();
        pins::set(&conn, &[std::env::temp_dir().to_string_lossy().into_owned()]).unwrap();
        let read = |key: &str| db::meta_get(&conn, key).unwrap().unwrap();
        let rules = serde_json::to_string(&edit::default_rules()).unwrap();
        let values = checked(json!({
            "workspaces": read(workspace::META_KEY), "pinned_folders": read(pins::META_KEY),
            "edit_with": rules, "scripts_dir": "/not/on/this/computer",
        }));
        assert_eq!(values.unwrap().len(), 4);
    }

    #[test]
    fn a_bom_prefixed_snapshot_parses_cleanly() {
        let raw = "\u{feff}{\"magpie_settings\":1,\"meta\":{\"ui_lang\":\"en\"},\"frontend\":{\"magpie.theme\":\"dark\"}}";
        let doc = parse_snapshot_json(raw).unwrap();
        let (meta, frontend) = snapshot_halves(&doc).unwrap();
        assert_eq!(checked_meta(&meta).unwrap(), [("ui_lang", "en".to_string())]);
        assert_eq!(frontend, json!({ "magpie.theme": "dark" }));
    }

    #[test]
    fn a_damaged_file_is_refused_whole() {
        let halves = |doc: serde_json::Value| snapshot_halves(&doc);
        assert!(halves(json!({ "meta": {} })).is_err(), "not ours");
        assert!(halves(json!({ "magpie_settings": 1, "meta": [] })).is_err());
        assert!(halves(json!({ "magpie_settings": 1, "meta": {}, "frontend": "x" })).is_err());
        let (meta, frontend) = halves(json!({ "magpie_settings": 1, "frontend": null })).unwrap();
        assert!(meta.is_empty());
        assert_eq!(frontend, json!({}), "the page reads keys from it");
    }

    #[test]
    fn a_new_size_cap_rereads_files_and_waits_for_a_running_scan() {
        let conn = db::open_in_memory().unwrap();
        conn.execute_batch(
            "INSERT INTO folders(id, path) VALUES (1, '/f');
             INSERT INTO files(folder_id, path, name, ext, size, mtime) VALUES (1, '/f/a', 'a', 'txt', 1, 7);",
        )
        .unwrap();
        let mtime = || conn.query_row("SELECT mtime FROM files", [], |r| r.get::<_, i64>(0)).unwrap();
        let values = checked(json!({ "app_aliases": "x", "max_file_mb": "9" })).unwrap();
        assert!(store_imported(&conn, &values, true).unwrap_err().contains("indexing is running"));
        assert_eq!(db::meta_get(&conn, "app_aliases").unwrap(), None, "nothing written");
        assert_eq!(mtime(), 7);
        assert_eq!(store_imported(&conn, &values, false).unwrap(), ["app_aliases", "max_file_mb"]);
        assert_eq!(mtime(), -1);
        // the cap is the same now, so a running scan is no obstacle
        assert!(store_imported(&conn, &values, true).unwrap().is_empty());
    }

    #[test]
    fn imported_clip_limits_prune_now() {
        let conn = db::open_in_memory().unwrap();
        let now = unix_now();
        for (text, age) in [("one", 0), ("two", 10), ("old", 9 * 86_400)] {
            clips::record_clip(&conn, text, now - age, 0).unwrap();
        }
        store_imported(&conn, &checked(json!({ "clip_retention_days": "7" })).unwrap(), false).unwrap();
        assert_eq!(clips::clip_count(&conn).unwrap(), 2);
        store_imported(&conn, &checked(json!({ "clip_max_entries": "1" })).unwrap(), false).unwrap();
        assert_eq!(clips::clip_count(&conn).unwrap(), 1);
    }
}
