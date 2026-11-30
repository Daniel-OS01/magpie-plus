//! Local models and the indexers they run: semantic, OCR, image and video search.

use crate::*;

/// Switch the model download endpoint (e.g. hf-mirror.com for regions where
/// huggingface.co is unreachable). Retries any failed model init immediately.
#[tauri::command]
pub(crate) async fn set_hf_endpoint(
    app: AppHandle,
    state: State<'_, AppState>,
    endpoint: String,
) -> Result<(), String> {
    let endpoint = endpoint.trim().trim_end_matches('/').to_string();
    if !endpoint.starts_with("https://") {
        return Err("endpoint must be an https:// URL".into());
    }
    {
        let conn = state.db.lock().await;
        db::meta_set(&conn, "hf_endpoint", &endpoint).map_err(err_str)?;
    }
    std::env::set_var("HF_ENDPOINT", &endpoint);
    // retry model init unless the model is already usable. If an init is
    // still running (e.g. wedged against the old endpoint), the spawn guard
    // skips and the reinit flag queues one fresh attempt for when it ends.
    if *state.model_status.lock().unwrap() != "ready" {
        state.model_reinit.store(true, Ordering::SeqCst);
        spawn_model_init(app.clone());
    }
    // an idle image model has nothing to do yet; it loads, from the new
    // endpoint, once something needs it
    let image = state.siglip_status.lock().unwrap().clone();
    if image != "ready" && image != IMAGE_MODEL_IDLE {
        state.siglip_reinit.store(true, Ordering::SeqCst);
        spawn_siglip_init(app);
    }
    Ok(())
}

/// Set by a local user action only. Settings imports cannot select a program.
#[tauri::command(async)]
pub(crate) fn set_tesseract_path(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<(), String> {
    let conn = db::open(&state.db_path).map_err(err_str)?;
    db::meta_set(&conn, "tesseract_path", path.trim()).map_err(err_str)?;
    if db::meta_get(&conn, "ocr_model").map_err(err_str)?.as_deref() == Some("tesseract")
        && db::meta_get(&conn, "ocr_enabled").map_err(err_str)?.as_deref() == Some("1")
    {
        *state.ocr.lock().unwrap() = None;
        spawn_ocr_init(app);
    }
    Ok(())
}

/// Background pass: shot-detect + embed every new/changed video in the
/// indexed folders. Needs the image model; holds its lock per video (search
/// degrades to "busy indexing" exactly like bulk image embedding does).
pub(crate) fn spawn_video_index(app: AppHandle) {
    let state = app.state::<AppState>();
    // shots are found through the image model: without it, decoding (and
    // fetching ffmpeg, ~80 MB) buys nothing. It runs again once the model
    // is up (see spawn_siglip_init), so semantic search off or paused costs
    // nothing here (#8)
    if state.siglip.lock().unwrap().is_none() {
        return;
    }
    if state.video_indexing.swap(true, Ordering::SeqCst) {
        return;
    }
    let db_path = state.db_path.clone();
    let model_dir = state.model_dir.clone();
    let siglip = state.siglip.clone();
    let store = state.store.clone();
    let running = state.video_indexing.clone();
    let note = state.video_note.clone();
    let ffmpeg_status = state.ffmpeg_status.clone();
    std::thread::spawn(move || {
        let result = (|| -> Result<usize> {
            let conn = db::open(&db_path)?;
            let enabled = db::meta_get(&conn, "video_indexing")
                .ok()
                .flatten()
                .map(|v| v != "0")
                .unwrap_or(true);
            if !enabled {
                return Ok(0);
            }
            let pending = magpie_core::videos::pending_videos(&conn)?;
            magpie_core::videos::prune_orphan_shots(&conn)?;
            if pending.is_empty() {
                return Ok(0);
            }
            // resolve ffmpeg once per pass (may download a static build);
            // the settings row mirrors progress via ffmpeg_status
            let fs2 = ffmpeg_status.clone();
            let (_, label) = magpie_core::videos::ensure_ffmpeg_with(&model_dir, &mut move |m| {
                *fs2.lock().unwrap() = m;
            })?;
            log::info!("ffmpeg resolved: {label}");
            *ffmpeg_status.lock().unwrap() = label.to_string();
            let total = pending.len();
            let mut done = 0usize;
            for (file_id, path, mtime) in pending {
                let _ = app.emit(
                    "local-progress",
                    json!({ "stage": "videos", "done": done, "total": total }),
                );
                // hold the model only per video; skip (retry next pass) if a
                // bulk image embed owns it right now
                let opts = decode_opts_from_meta(&conn);
                let indexed = match siglip.try_lock() {
                    Ok(mut guard) => match guard.as_mut() {
                        Some(s) => {
                            magpie_core::videos::index_video(&conn, s, file_id, &path, mtime, opts)
                        }
                        None => return Ok(done), // model gone (reinit) — stop quietly
                    },
                    Err(_) => continue,
                };
                match indexed {
                    Ok(_) => done += 1,
                    Err(e) => {
                        // a broken file must not wedge the queue: record the
                        // attempt at this mtime and move on
                        log::warn!("video index {path}: {e}");
                        let _ = conn.execute(
                            "INSERT INTO video_index (file_id, mtime, duration_ms, shot_count, indexed_at)
                             VALUES (?1, ?2, 0, 0, strftime('%s','now'))
                             ON CONFLICT(file_id) DO UPDATE SET mtime = excluded.mtime",
                            magpie_core::rusqlite::params![file_id, mtime],
                        );
                    }
                }
            }
            Ok(done)
        })();
        match result {
            Ok(n) => {
                *note.lock().unwrap() = String::new();
                if n > 0 {
                    reload_store(&db_path, &store);
                    let _ = app.emit("local-done", json!({ "videos": n }));
                    // fresh shots may need frame OCR (no-op when OCR is off)
                    spawn_ocr_index(app.clone());
                }
            }
            Err(e) => {
                *note.lock().unwrap() = e.to_string();
                log::warn!("video indexing failed: {e:#}");
                let _ = app.emit("local-error", format!("video indexing: {e}"));
            }
        }
        running.store(false, Ordering::SeqCst);
    });
}

/// Decode limits from meta (threads default 2, hwaccel default off).
pub(crate) fn decode_opts_from_meta(conn: &magpie_core::rusqlite::Connection) -> magpie_core::videos::DecodeOpts {
    let threads = db::meta_get(conn, "video_decode_threads")
        .ok()
        .flatten()
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(2);
    let hwaccel = db::meta_get(conn, "video_hwaccel")
        .ok()
        .flatten()
        .map(|v| v == "1")
        .unwrap_or(false);
    magpie_core::videos::DecodeOpts { threads, hwaccel }
}

/// The thread cap the model sessions load with (see `magpie_core::threads`).
/// A database that will not open falls back to the default cap rather than
/// to every core: the polite choice is the safe one.
pub(crate) fn index_threads(db_path: &std::path::Path) -> usize {
    db::open(db_path)
        .map(|c| magpie_core::threads::from_meta(&c))
        .unwrap_or(magpie_core::threads::DEFAULT)
}

/// Text model status while semantic search is off or not chosen yet (#8).
pub(crate) const MODEL_OFF: &str = "off";
/// Text model status while semantic search is paused to free memory.
pub(crate) const MODEL_PAUSED: &str = "paused";

/// Semantic search on, off, or not chosen yet (a fresh install before the
/// welcome screen). Read each time: a switch in settings applies at once.
pub(crate) fn semantic_choice(state: &AppState) -> magpie_core::semantic::Choice {
    db::open(&state.db_path)
        .ok()
        .and_then(|c| magpie_core::semantic::choice(&c, &state.model_dir).ok())
        .unwrap_or(magpie_core::semantic::Choice::On)
}

/// May a model load now? Not while semantic search is off, undecided or
/// paused.
pub(crate) fn models_allowed(state: &AppState) -> bool {
    !state.models_paused.load(Ordering::SeqCst)
        && semantic_choice(state) == magpie_core::semantic::Choice::On
}

/// The text model's status when it may not load, for the settings row.
pub(crate) fn blocked_status(state: &AppState) -> &'static str {
    if state.models_paused.load(Ordering::SeqCst) {
        MODEL_PAUSED
    } else {
        MODEL_OFF
    }
}

/// Drop both models from memory. Passes holding one end at their next item
/// (the stop flags) so the lock comes free; after a reload their catch-up
/// carries on where they stopped.
pub(crate) fn unload_models(state: &AppState) {
    use magpie_core::threads::{self as th, Model};
    th::stop(Model::Text);
    th::stop(Model::Image);
    let text = lock_model(&state.embedder, Model::Text).take();
    let image = lock_model(&state.siglip, Model::Image).take();
    th::resume(Model::Text);
    th::resume(Model::Image);
    drop((text, image));
}

/// Pause semantic search and free the models' memory (#8), for a game or
/// another program that needs it; or resume, loading them again. Search
/// runs on keywords while paused. Not remembered: a restart resumes. Not
/// resumed by a search either: launching the game from the box would load
/// the models straight back. Blocking: a pause waits for a pass that holds
/// a model to reach its next item.
pub(crate) fn pause_models_now(app: &AppHandle, pause: bool) {
    let state = app.state::<AppState>();
    if semantic_choice(&state) != magpie_core::semantic::Choice::On {
        return; // off or undecided: nothing is loaded, nothing to resume
    }
    if pause {
        state.models_paused.store(true, Ordering::SeqCst);
        unload_models(&state);
        *state.model_status.lock().unwrap() = MODEL_PAUSED.into();
        *state.siglip_status.lock().unwrap() = IMAGE_MODEL_IDLE.into();
        let _ = app.emit("model-status", MODEL_PAUSED);
        log::info!("semantic search paused; models unloaded");
    } else if state.models_paused.swap(false, Ordering::SeqCst) {
        log::info!("semantic search resumed");
        spawn_model_init(app.clone());
        ensure_image_model(app);
    }
    refresh_tray(app);
}

#[tauri::command(async)]
pub(crate) fn pause_semantic(app: AppHandle, pause: bool) -> Result<(), String> {
    pause_models_now(&app, pause);
    Ok(())
}

/// Turn semantic search on or off (settings, the welcome screen). Off frees
/// the models and keeps them from downloading or loading; on loads the text
/// model (downloading it the first time) and the image model if anything
/// needs it.
#[tauri::command(async)]
pub(crate) fn set_semantic(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    {
        let conn = db::open(&state.db_path).map_err(err_str)?;
        magpie_core::semantic::set(&conn, enabled).map_err(err_str)?;
    }
    apply_semantic(&app, enabled);
    Ok(())
}

/// Make the stored semantic choice real: load, or unload and keep off.
/// Blocking when it unloads (a pass holding a model finishes its item).
pub(crate) fn apply_semantic(app: &AppHandle, enabled: bool) {
    let state = app.state::<AppState>();
    log::info!("semantic search {}", if enabled { "on" } else { "off" });
    state.models_paused.store(false, Ordering::SeqCst);
    if enabled {
        spawn_model_init(app.clone());
        ensure_image_model(app);
    } else {
        unload_models(&state);
        *state.model_status.lock().unwrap() = MODEL_OFF.into();
        *state.siglip_status.lock().unwrap() = IMAGE_MODEL_IDLE.into();
        let _ = app.emit("model-status", MODEL_OFF);
    }
    refresh_tray(app);
}

/// Load the embedding model in the background, then embed anything pending.
pub(crate) fn spawn_model_init(app: AppHandle) {
    if is_hebrew_local(&app)
        && std::env::var("MAGPIE_HEBREW_LOCAL_TEXT_SEMANTIC").as_deref() != Ok("1")
    {
        let state = app.state::<AppState>();
        *state.model_status.lock().unwrap() = MODEL_OFF.into();
        let _ = app.emit("model-status", MODEL_OFF);
        return;
    }
    let state = app.state::<AppState>();
    if !models_allowed(&state) {
        let s = blocked_status(&state);
        *state.model_status.lock().unwrap() = s.into();
        let _ = app.emit("model-status", s);
        return;
    }
    if state.model_initing.swap(true, Ordering::SeqCst) {
        return; // an init is already running; model_reinit may queue a rerun
    }
    let embedder = state.embedder.clone();
    let status = state.model_status.clone();
    let model_dir = state.model_dir.clone();
    let db_path = state.db_path.clone();
    let store = state.store.clone();
    let initing = state.model_initing.clone();
    let reinit = state.model_reinit.clone();
    let threads = index_threads(&db_path);
    tauri::async_runtime::spawn(async move {
        *status.lock().unwrap() = "loading".into();
        let _ = app.emit("model-status", "loading");
        let init = tokio::task::spawn_blocking({
            let model_dir = model_dir.clone();
            let status = status.clone();
            let app = app.clone();
            move || {
                let mut last = String::new();
                Embedder::new_with_fallback(&model_dir, threads, &mut |msg| {
                    // percent strings repeat per read; only surface changes
                    if msg != last {
                        last = msg.clone();
                        *status.lock().unwrap() = msg.clone();
                        let _ = app.emit("model-status", msg);
                    }
                })
            }
        })
        .await;
        // Store it under the model's lock, checking under that same lock that
        // it may still load: a pause sets its flag first and then takes this
        // lock to unload, so it either sees the model stored or this sees the
        // flag. Checked before taking the lock, a pause landing in between
        // found nothing to unload and the model stayed in memory (T34).
        let kept = match init {
            Ok(Ok(e)) => {
                let mut slot = embedder.lock().unwrap();
                if models_allowed(&app.state::<AppState>()) {
                    *slot = Some(e);
                    Ok(Ok(true))
                } else {
                    Ok(Ok(false)) // switched off or paused while it loaded
                }
            }
            Ok(Err(e)) => Ok(Err(e)),
            Err(e) => Err(e),
        };
        match kept {
            Ok(Ok(false)) => {
                let s = blocked_status(&app.state::<AppState>());
                *status.lock().unwrap() = s.into();
                let _ = app.emit("model-status", s);
                reinit.store(false, Ordering::SeqCst);
                initing.store(false, Ordering::SeqCst);
            }
            Ok(Ok(true)) => {
                *status.lock().unwrap() = "ready".into();
                log::info!("semantic model ready ({threads} threads)");
                let _ = app.emit("model-status", "ready");
                initing.store(false, Ordering::SeqCst);
                // a load-time setting (thread cap, mirror) changed while this
                // load ran: load once more before catching up, so the
                // catch-up runs on the final session. The passes stay
                // stopped until that load has swapped its session in.
                if reinit.swap(false, Ordering::SeqCst) {
                    spawn_model_init(app.clone());
                    return;
                }
                magpie_core::threads::resume(magpie_core::threads::Model::Text);
                // catch up on vectors for repos/files ingested while the model was absent
                let app2 = app.clone();
                let catchup_path = db_path.clone();
                let done = tokio::task::spawn_blocking(move || -> Result<usize> {
                    let conn = db::open(&catchup_path)?;
                    // minutes of work on a first launch (browser history):
                    // done in rounds that give the model to a waiting pass
                    run_yielding(magpie_core::threads::Model::Text, || {
                        let mut guard = embedder.lock().unwrap();
                        let Some(e) = guard.as_mut() else { return Ok(0) };
                        let repos = sync::embed_pending(&conn, e, |p| {
                            let _ = app2.emit("sync-progress", &p);
                        })?;
                        let files_n = files::embed_pending_files(&conn, e, |done, total| {
                            if total > 0 {
                                let _ = app2.emit(
                                    "local-progress",
                                    json!({ "stage": "embed", "done": done, "total": total }),
                                );
                            }
                        })?;
                        let bm = bookmarks::embed_pending_bookmarks(&conn, e, |_, _| {})?;
                        let hi = history::embed_pending_history(&conn, e, |_, _| {})?;
                        let cl = clips::embed_pending_clips(&conn, e, |_, _| {})?;
                        Ok(repos + files_n + bm + hi + cl)
                    })
                })
                .await;
                reload_store(&db_path, &store);
                // close out any progress state the catch-up opened; without
                // these the UI spinner never stops
                let _ = app.emit("sync-done", json!({ "catchup": true }));
                let _ = app.emit("local-done", json!({ "catchup": true }));
                if let Ok(Ok(n)) = done {
                    if n > 0 {
                        let _ = app.emit("embed-caught-up", n);
                    }
                }
            }
            Ok(Err(e)) => {
                log::error!("semantic model init failed: {e}");
                let msg = format!("failed: {e}");
                *status.lock().unwrap() = msg.clone();
                let _ = app.emit("model-status", msg);
                initing.store(false, Ordering::SeqCst);
                // whatever model is loaded stays in use; let its passes run
                magpie_core::threads::resume(magpie_core::threads::Model::Text);
                if reinit.swap(false, Ordering::SeqCst) {
                    // a setting changed while this attempt ran; try once more
                    spawn_model_init(app.clone());
                }
            }
            Err(e) => {
                log::error!("semantic model init task panicked: {e}");
                let msg = format!("failed: {e}");
                *status.lock().unwrap() = msg.clone();
                let _ = app.emit("model-status", msg);
                initing.store(false, Ordering::SeqCst);
                magpie_core::threads::resume(magpie_core::threads::Model::Text);
            }
        }
    });
}

/// Load the OCR models in the background (downloading on first run), then
/// sweep any images that are waiting for text extraction.
pub(crate) fn spawn_ocr_init(app: AppHandle) {
    let state = app.state::<AppState>();
    if state.ocr_initing.swap(true, Ordering::SeqCst) {
        state.ocr_reinit.store(true, Ordering::SeqCst);
        return;
    }
    let ocr = state.ocr.clone();
    let status = state.ocr_status.clone();
    let model_dir = state.model_dir.clone();
    let initing = state.ocr_initing.clone();
    let reinit = state.ocr_reinit.clone();
    let db_path = state.db_path.clone();
    let local_only = is_hebrew_local(&app);
    let threads = index_threads(&state.db_path);
    tauri::async_runtime::spawn(async move {
        *status.lock().unwrap() = "loading".into();
        let init = tokio::task::spawn_blocking({
            let model_dir = model_dir.clone();
            let status = status.clone();
            let app = app.clone();
            move || -> Result<OcrEngine> {
                use magpie_core::ocr;
                let conn = db::open(&db_path)?;
                let model_id = db::meta_get(&conn, "ocr_model")?
                    .unwrap_or_else(|| ocr::OCR_MODEL_ID.into());
                if model_id == "tesseract" {
                    let path = db::meta_get(&conn, "tesseract_path")?.unwrap_or_default();
                    return ocr::tesseract::Tesseract::new(&path).map(OcrEngine::Tesseract);
                }
                if local_only {
                    ocr::require_local_model(&model_dir, &model_id)?;
                }
                let mut last = String::new();
                let engine = ocr::Ocr::new_with_model(&model_dir, &model_id, threads, &mut |msg| {
                    if msg != last {
                        last = msg.clone();
                        *status.lock().unwrap() = msg.clone();
                        let _ = app.emit("model-status", msg);
                    }
                })?;
                let revision = if model_id == "rivok-hebrew" {
                    format!("{model_id}:1:{}", ocr::RIVOK_REVISION)
                } else {
                    format!("{model_id}:1")
                };
                Ok(OcrEngine::Onnx(Box::new(engine), revision))
            }
        })
        .await;
        match init {
            Ok(Ok(engine)) => {
                // the user may have toggled OCR off while the download ran;
                // installing the engine anyway would keep extracting forever
                let mut slot = ocr.lock().unwrap();
                let still_on = !reinit.load(Ordering::SeqCst) && {
                    let state = app.state::<AppState>();
                    db::open(&state.db_path)
                        .ok()
                        .and_then(|c| db::meta_get(&c, "ocr_enabled").ok().flatten())
                        .map(|v| v == "1")
                        .unwrap_or(false)
                };
                if still_on {
                    *slot = Some(engine);
                    *status.lock().unwrap() = "ready".into();
                    log::info!("ocr engine ready");
                } else {
                    *status.lock().unwrap() = String::new();
                }
            }
            Ok(Err(e)) => {
                log::error!("ocr init failed: {e}");
                *status.lock().unwrap() = format!("failed: {e}");
            }
            Err(e) => {
                log::error!("ocr init task panicked: {e}");
                *status.lock().unwrap() = format!("failed: {e}");
            }
        }
        initing.store(false, Ordering::SeqCst);
        // a load-time setting changed while this load ran: once more
        if reinit.swap(false, Ordering::SeqCst) {
            spawn_ocr_init(app.clone());
        } else if ocr.lock().unwrap().is_some() {
            spawn_ocr_index(app.clone());
        }
        let _ = app.emit("model-status", "ocr");
    });
}

fn ocr_result(result: Result<String>, row_id: i64) -> Option<String> {
    match result {
        Ok(text) if !text.trim().is_empty() => Some(text),
        Ok(_) => None,
        Err(error) => {
            log::warn!("OCR row {row_id}: {error}");
            None
        }
    }
}

fn extract_pdf_ocr(engine: &mut OcrEngine, path: &Path) -> Result<String> {
    let Some((pages, native)) = files::pdf_ocr_plan(path) else {
        return Ok(String::new());
    };
    if pages.is_empty() {
        return Ok(String::new());
    }
    let images = files::pdf_page_images(path, &pages, 50);
    if images.len() != pages.len().min(50) {
        anyhow::bail!("could not extract all scheduled scan images");
    }
    let mut parts = Vec::new();
    for image in images {
        let text = engine.extract_text(&image)?;
        if !text.trim().is_empty() {
            parts.push(text);
        }
    }
    if parts.is_empty() {
        return Ok(String::new());
    }
    parts.insert(0, native);
    Ok(parts.join("\n").chars().take(2_000_000).collect())
}

/// Resume extraction in bounded batches and keep successful text on failure.
pub(crate) fn spawn_ocr_index(app: AppHandle) {
    let state = app.state::<AppState>();
    if state.ocr_indexing.swap(true, Ordering::SeqCst) {
        return;
    }
    let ocr = state.ocr.clone();
    let db_path = state.db_path.clone();
    let indexing = state.ocr_indexing.clone();
    tauri::async_runtime::spawn(async move {
        let worked = tokio::task::spawn_blocking(move || -> Result<usize> {
            let conn = db::open(&db_path)?;
            use magpie_core::rusqlite::params;

            let Some(revision) = ocr.lock().unwrap().as_ref().map(|e| e.revision().to_owned()) else {
                return Ok(0);
            };
            let mut done = 0;
            let pdf_on = db::meta_get(&conn, "ocr_pdf")?.as_deref() == Some("1");
            loop {
                let pending = {
                    let mut stmt = conn.prepare(
                        "SELECT id, path, mtime, lower(ext), size FROM files
                         WHERE (lower(ext) IN ('jpg','jpeg','png','webp','bmp','gif')
                                OR (?2 AND lower(ext) = 'pdf'))
                           AND (ocr_mtime IS NOT mtime OR ocr_attempt_revision IS NOT ?1)
                         ORDER BY id LIMIT 32",
                    )?;
                    let rows = stmt.query_map(params![revision, pdf_on], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?))
                    })?;
                    rows.collect::<magpie_core::rusqlite::Result<Vec<_>>>()?
                };
                if pending.is_empty() {
                    break;
                }
                for (id, path, mtime, ext, size) in pending {
                    let mut guard = ocr.lock().unwrap();
                    let Some(engine) = guard.as_mut().filter(|e| e.revision() == revision) else {
                        return Ok(done);
                    };
                    let path = Path::new(&path);
                    let result = if ext == "pdf" {
                        extract_pdf_ocr(engine, path)
                    } else {
                        engine.extract_text_from_path(path)
                    };
                    let text = ocr_result(result, id);
                    conn.execute(
                        "UPDATE files SET content = coalesce(?4, content), ocr_mtime = ?2,
                             ocr_attempt_revision = ?3,
                             ocr_revision = CASE WHEN ?4 IS NULL THEN ocr_revision ELSE ?3 END
                         WHERE id = ?1 AND mtime = ?2 AND path = ?5 AND size = ?6",
                        params![id, mtime, revision, text, path.to_string_lossy(), size],
                    )?;
                    done += 1;
                }
            }

            let decode = decode_opts_from_meta(&conn);
            loop {
                let batch = {
                    let mut stmt = conn.prepare(
                        "SELECT s.id, f.path, f.mtime, s.ts_ms FROM video_shots s
                         JOIN files f ON f.id = s.file_id
                         WHERE s.ocr_attempt_revision IS NOT ?1
                         ORDER BY s.id LIMIT 32",
                    )?;
                    let rows = stmt.query_map([&revision], |r| {
                        Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?, r.get::<_, i64>(3)?))
                    })?;
                    rows.collect::<magpie_core::rusqlite::Result<Vec<_>>>()?
                };
                if batch.is_empty() {
                    break;
                }
                for (id, path, mtime, ts_ms) in batch {
                    let mut guard = ocr.lock().unwrap();
                    let Some(engine) = guard.as_mut().filter(|e| e.revision() == revision) else {
                        return Ok(done);
                    };
                    let result = magpie_core::videos::frame_at_sized(&path, ts_ms, decode, 960)
                        .and_then(|img| engine.extract_text(&img));
                    let text = ocr_result(result, id);
                    conn.execute(
                        "UPDATE video_shots SET ocr_text = coalesce(?3, ocr_text),
                             ocr_attempt_revision = ?2,
                             ocr_revision = CASE WHEN ?3 IS NULL THEN ocr_revision ELSE ?2 END
                         WHERE id = ?1 AND ts_ms = ?4 AND EXISTS (
                             SELECT 1 FROM files WHERE id = file_id AND path = ?5 AND mtime = ?6
                         )",
                        params![id, revision, text, ts_ms, path, mtime],
                    )?;
                    done += 1;
                }
            }
            Ok(done)
        })
        .await;
        match worked {
            Ok(Ok(n)) if n > 0 => log::info!("OCR attempted {n} rows"),
            Ok(Ok(_)) => {}
            Ok(Err(error)) => log::warn!("OCR pass failed: {error}"),
            Err(error) => log::error!("OCR worker panicked: {error}"),
        }
        indexing.store(false, Ordering::SeqCst);
    });
}

/// SigLIP status while nothing needs it: not loaded, not loading. Issue #4:
/// the model sat in memory for users who index no images at all.
pub(crate) const IMAGE_MODEL_IDLE: &str = "idle";

/// Load the image model if it is idle and something now needs it. Called
/// wherever the need can appear: after an index pass (new images or videos),
/// when an image lands on the clipboard history, and when the user searches
/// by an image. A model that is loading, ready or failed is left alone.
pub(crate) fn ensure_image_model(app: &AppHandle) -> bool {
    let state = app.state::<AppState>();
    if !models_allowed(&state) || *state.siglip_status.lock().unwrap() != IMAGE_MODEL_IDLE {
        return false;
    }
    let needed = db::open(&state.db_path)
        .ok()
        .and_then(|c| files::needs_image_model(&c).ok())
        .unwrap_or(false);
    if needed {
        log::info!("image model needed now; loading it");
        spawn_siglip_init(app.clone());
    }
    needed
}

/// Load SigLIP in the background, then embed any images that are waiting.
pub(crate) fn spawn_siglip_init(app: AppHandle) {
    if is_hebrew_local(&app) {
        let state = app.state::<AppState>();
        *state.siglip_status.lock().unwrap() = MODEL_OFF.into();
        return;
    }
    let state = app.state::<AppState>();
    if !models_allowed(&state) {
        // off, undecided or freed: idle, so ensure_image_model can bring it
        // back once semantic search is on and something needs it
        *state.siglip_status.lock().unwrap() = IMAGE_MODEL_IDLE.into();
        return;
    }
    if state.siglip_initing.swap(true, Ordering::SeqCst) {
        return; // an init is already running; siglip_reinit may queue a rerun
    }
    let siglip = state.siglip.clone();
    let status = state.siglip_status.clone();
    let model_dir = state.model_dir.clone();
    let db_path = state.db_path.clone();
    let store = state.store.clone();
    let initing = state.siglip_initing.clone();
    let reinit = state.siglip_reinit.clone();
    let threads = index_threads(&db_path);
    tauri::async_runtime::spawn(async move {
        *status.lock().unwrap() = "loading".into();
        let init = tokio::task::spawn_blocking({
            let model_dir = model_dir.clone();
            let status = status.clone();
            let app = app.clone();
            move || {
                let mut last = String::new();
                Siglip::new_with_progress(&model_dir, threads, &mut |msg| {
                    if msg != last {
                        last = msg.clone();
                        *status.lock().unwrap() = msg.clone();
                        let _ = app.emit("model-status", msg);
                    }
                })
            }
        })
        .await;
        // stored under the model's lock, checked under it (see spawn_model_init)
        let kept = match init {
            Ok(Ok(s)) => {
                let mut slot = siglip.lock().unwrap();
                if models_allowed(&app.state::<AppState>()) {
                    *slot = Some(s);
                    Ok(Ok(true))
                } else {
                    Ok(Ok(false)) // switched off or paused while it loaded
                }
            }
            Ok(Err(e)) => Ok(Err(e)),
            Err(e) => Err(e),
        };
        match kept {
            Ok(Ok(false)) => {
                *status.lock().unwrap() = IMAGE_MODEL_IDLE.into();
                reinit.store(false, Ordering::SeqCst);
                initing.store(false, Ordering::SeqCst);
            }
            Ok(Ok(true)) => {
                *status.lock().unwrap() = "ready".into();
                let _ = app.emit("model-status", "image-ready");
                initing.store(false, Ordering::SeqCst);
                // a load-time setting changed while this load ran: load once
                // more before catching up (see spawn_model_init)
                if reinit.swap(false, Ordering::SeqCst) {
                    spawn_siglip_init(app.clone());
                    return;
                }
                magpie_core::threads::resume(magpie_core::threads::Model::Image);
                let app2 = app.clone();
                let catchup_path = db_path.clone();
                let done = tokio::task::spawn_blocking(move || -> Result<usize> {
                    let conn = db::open(&catchup_path)?;
                    // rounds that give the model to a waiting index pass
                    run_yielding(magpie_core::threads::Model::Image, || {
                        match siglip.lock().unwrap().as_mut() {
                            Some(s) => files::embed_pending_images(&conn, s, |done, total| {
                                if total > 0 {
                                    let _ = app2.emit(
                                        "local-progress",
                                        json!({ "stage": "embed-images", "done": done, "total": total }),
                                    );
                                }
                            }),
                            None => Ok(0),
                        }
                    })
                })
                .await;
                reload_store(&db_path, &store);
                let _ = app.emit("local-done", json!({ "catchup": true }));
                if let Ok(Ok(n)) = done {
                    if n > 0 {
                        let _ = app.emit("embed-caught-up", n);
                    }
                }
                // image model is up → catch up image clips, then sweep videos
                {
                    let siglip2 = app.state::<AppState>().siglip.clone();
                    let path2 = db_path.clone();
                    let store2 = store.clone();
                    tokio::task::spawn_blocking(move || {
                        if let Ok(conn) = db::open(&path2) {
                            // batches of 64 until none are left, in rounds
                            // that give the model to a waiting index pass
                            let _ = run_yielding(magpie_core::threads::Model::Image, || {
                                let mut guard = siglip2.lock().unwrap();
                                let Some(s) = guard.as_mut() else { return Ok(0) };
                                let mut n = 0;
                                loop {
                                    let batch = clips::embed_pending_image_clips(&conn, s)?;
                                    if batch == 0 {
                                        return Ok(n);
                                    }
                                    n += batch;
                                }
                            });
                        }
                        reload_store(&path2, &store2);
                    });
                }
                spawn_video_index(app.clone());
            }
            Ok(Err(e)) => {
                let msg = format!("failed: {e}");
                *status.lock().unwrap() = msg;
                let _ = app.emit("model-status", "image-failed");
                initing.store(false, Ordering::SeqCst);
                // whatever model is loaded stays in use; let its passes run
                magpie_core::threads::resume(magpie_core::threads::Model::Image);
                if reinit.swap(false, Ordering::SeqCst) {
                    spawn_siglip_init(app.clone());
                }
            }
            Err(e) => {
                let msg = format!("failed: {e}");
                *status.lock().unwrap() = msg;
                let _ = app.emit("model-status", "image-failed");
                initing.store(false, Ordering::SeqCst);
                magpie_core::threads::resume(magpie_core::threads::Model::Image);
            }
        }
    });
}

// ---------- window / tray / shortcut ----------

/// Sub-switch: also OCR scanned PDFs (pages pdf-inspector routes to OCR).
/// Separate from the main toggle because large scans are slow — the user
/// decides. Off by default.
#[tauri::command]
pub(crate) fn set_ocr_pdf(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    let conn = db::open(&state.db_path).map_err(err_str)?;
    db::meta_set(&conn, "ocr_pdf", if enabled { "1" } else { "0" }).map_err(err_str)?;
    if enabled {
        spawn_ocr_index(app); // no-op until the engine is up
    }
    Ok(())
}

/// Toggle OCR text extraction for indexed images. Turning it on downloads
/// the models (first run) and sweeps pending images; turning it off drops
/// the engine — extracted text stays searchable until a folder rebuild.
#[tauri::command(async)]
pub(crate) fn set_ocr(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    model: String,
) -> Result<(), String> {
    if !magpie_core::ocr::is_known_model(&model) {
        return Err(format!("unknown OCR model {model:?}"));
    }
    let conn = db::open(&state.db_path).map_err(err_str)?;
    let tx = db::write_tx(&conn).map_err(err_str)?;
    db::meta_set(&tx, "ocr_enabled", if enabled { "1" } else { "0" }).map_err(err_str)?;
    db::meta_set(&tx, "ocr_model", &model).map_err(err_str)?;
    tx.commit().map_err(err_str)?;
    if enabled {
        // drop any loaded engine first: the model may have changed, and the
        // index worker must not keep extracting with the old one meanwhile
        *state.ocr.lock().unwrap() = None;
        spawn_ocr_init(app);
    } else {
        *state.ocr.lock().unwrap() = None; // the index worker stops on its own
        *state.ocr_status.lock().unwrap() = String::new();
    }
    Ok(())
}

