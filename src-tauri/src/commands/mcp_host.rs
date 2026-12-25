//! The app's side of the MCP server: the backend it calls and starting/stopping it.

use crate::*;

/// The MCP tools over the live app: a fresh read connection per call (WAL
/// keeps it clear of the writer, and the palette's cancellable connection
/// stays the palette's), the loaded models for query vectors, the resident
/// vector store. The ranking is the palette's own, through the shared
/// `rank_*` helpers, so an assistant sees the order the user sees.
pub(crate) struct TauriBackend {
    pub(crate) app: AppHandle,
}

/// A clip as the MCP server hands it out: passwords and keys never leave for
/// another program in the clear, whatever the palette shows (issue #6).
pub(crate) fn clip_for_mcp(mut c: clips::ClipHit) -> serde_json::Value {
    if let Some(m) = c.masked.take() {
        c.content = m;
    }
    tag_kind(serde_json::to_value(&c).unwrap_or_default(), "clip")
}

impl TauriBackend {
    /// Query vectors the way the palette gets them: `try_lock`, so a bulk
    /// embed pass owning a model degrades the call to keyword-only instead
    /// of stalling it.
    fn vectors(state: &AppState, words: &str, want_image: bool) -> (Option<Vec<f32>>, Option<Vec<f32>>) {
        if words.trim().is_empty() {
            return (None, None);
        }
        let text = state
            .embedder
            .try_lock()
            .ok()
            .and_then(|mut g| g.as_mut().and_then(|e| e.embed_query(words).ok()));
        let image = if want_image {
            state
                .siglip
                .try_lock()
                .ok()
                .and_then(|mut g| g.as_mut().and_then(|s| s.embed_query(words).ok()))
        } else {
            None
        };
        (text, image)
    }
}

impl mcp::Backend for TauriBackend {
    fn search(&self, source: mcp::Source, query: &str, limit: usize) -> Result<Vec<serde_json::Value>> {
        use mcp::Source::{Bookmarks, Clips, History, Local, Stars};
        let state = self.app.state::<AppState>();
        let conn = db::open(&state.db_path)?;
        // local queries carry filter tokens: embed the words only, as the palette does
        let words = match source {
            Local => magpie_core::filters::parse(query).1,
            _ => query.to_string(),
        };
        let (qvec, image_qvec) = Self::vectors(&state, &words, matches!(source, Local | Clips));
        let store = state.store.lock().unwrap();
        Ok(match source {
            Local => rank_local(
                &conn,
                &store,
                query,
                qvec.as_deref(),
                image_qvec.as_deref(),
                search::LocalScope::All,
                limit,
            )?,
            Stars => rank_stars(&conn, &store, query, qvec.as_deref(), search::RepoSort::Relevance, limit)?
                .into_iter()
                .map(|h| tag_kind(serde_json::to_value(&h).unwrap_or_default(), "repo"))
                .collect(),
            Bookmarks => rank_web(&conn, &store, query, qvec.as_deref(), "bookmarks", limit)?,
            History => rank_web(&conn, &store, query, qvec.as_deref(), "history", limit)?,
            Clips => {
                search::search_clips(&conn, &store, query, qvec.as_deref(), image_qvec.as_deref(), limit)?
                    .into_iter()
                    .map(clip_for_mcp)
                    .collect()
            }
        })
    }

    fn read_file(&self, path: &str, max_chars: usize) -> Result<mcp::ReadOutcome> {
        let state = self.app.state::<AppState>();
        let conn = db::open(&state.db_path)?;
        // the same fence open_file uses: only what the user chose to index
        if !files::path_is_allowed(&conn, path)? {
            return Ok(mcp::ReadOutcome::Outside);
        }
        let Some(hit) = files::file_by_path(&conn, path)? else {
            return Ok(mcp::ReadOutcome::NotIndexed);
        };
        // the indexed text, not the bytes on disk: PDF, Office and OCR text
        // come out as text, and the size cap the user set already applied
        let content: Option<String> =
            conn.query_row("SELECT content FROM files WHERE id = ?1", [hit.id], |r| r.get(0))?;
        let full = content.unwrap_or_default();
        let total = full.chars().count();
        let text: String = full.chars().take(max_chars).collect();
        Ok(mcp::ReadOutcome::Text(json!({
            "path": hit.path,
            "name": hit.name,
            "ext": hit.ext,
            "size": hit.size,
            "mtime": hit.mtime,
            "chars": total,
            "clipped": total > max_chars,
            "note": if total == 0 { "no indexed text: an image without OCR, a video, or a binary" } else { "" },
            "text": text,
        })))
    }

    fn recent(&self, source: mcp::Source, limit: usize) -> Result<Vec<serde_json::Value>> {
        use mcp::Source::{Bookmarks, Clips, History, Local, Stars};
        let kinds: &[&str] = match source {
            Local => &["file", "video"],
            Stars => &["repo"],
            Bookmarks => &["bookmark"],
            History => &["history"],
            Clips => return Ok(Vec::new()),
        };
        let state = self.app.state::<AppState>();
        let conn = db::open(&state.db_path)?;
        recent_rows(&conn, &[], kinds, limit)
    }
}

/// Start the MCP server from the stored settings: the remembered port (or
/// any free one, then remembered so client configs stay valid) and the
/// stored token (minted on first use). Reports through `mcp_status`.
pub(crate) fn start_mcp(app: AppHandle) {
    let state = app.state::<AppState>();
    if is_hebrew_local(&app) {
        *state.mcp_status.lock().unwrap() = "disabled for Hebrew Local".into();
        return;
    }
    let db_path = state.db_path.clone();
    let slot = state.mcp.clone();
    let status = state.mcp_status.clone();
    let generation = state.mcp_generation.clone();
    let mine = begin_start(&slot, &generation);
    tauri::async_runtime::spawn(async move {
        let outcome = async {
            let (port, token) = {
                let conn = db::open(&db_path)?;
                let port = db::meta_get(&conn, "mcp_port")?
                    .and_then(|p| p.parse::<u16>().ok())
                    .unwrap_or(0);
                let token = match db::meta_get(&conn, "mcp_token")? {
                    Some(t) if t.len() >= 32 => t,
                    _ => {
                        let t = mcp::new_token()?;
                        db::meta_set(&conn, "mcp_token", &t)?;
                        t
                    }
                };
                (port, token)
            };
            let backend: Arc<dyn mcp::Backend> = Arc::new(TauriBackend { app: app.clone() });
            mcp::serve(backend, token, port).await
        }
        .await;
        finish_start(&slot, &generation, &status, mine, outcome, |server| {
            log::info!("mcp server listening on 127.0.0.1:{}", server.port);
            let conn = db::open(&db_path)?;
            let port = server.port.to_string();
            if db::meta_get(&conn, "mcp_port")?.as_deref() != Some(&port) {
                db::meta_set(&conn, "mcp_port", &port)?;
            }
            Ok(())
        });
    });
}

/// Number a start; it replaces any start still binding.
fn begin_start<S>(slot: &StdMutex<Option<S>>, generation: &AtomicU64) -> u64 {
    let _slot = slot.lock().unwrap();
    generation.fetch_add(1, Ordering::SeqCst) + 1
}

/// Install the server start number `mine` bound, or report why it failed.
/// After a later stop or start the result is dropped, which closes the
/// server; `remember` (the port) then does not run either.
fn finish_start<S>(
    slot: &StdMutex<Option<S>>,
    generation: &AtomicU64,
    status: &StdMutex<String>,
    mine: u64,
    outcome: Result<S>,
    remember: impl FnOnce(&S) -> Result<()>,
) {
    let mut slot = slot.lock().unwrap();
    if generation.load(Ordering::SeqCst) != mine {
        log::info!("mcp server start overtaken by a later switch");
        return;
    }
    match outcome.and_then(|server| remember(&server).map(|()| server)) {
        Ok(server) => {
            *slot = Some(server);
            *status.lock().unwrap() = "listening".into();
        }
        Err(e) => {
            log::warn!("mcp server failed to start: {e:#}");
            *status.lock().unwrap() = format!("failed: {e}");
        }
    }
}

/// Take the server out and overtake any start still binding.
fn take_server<S>(slot: &StdMutex<Option<S>>, generation: &AtomicU64, status: &StdMutex<String>) -> Option<S> {
    let mut slot = slot.lock().unwrap();
    generation.fetch_add(1, Ordering::SeqCst);
    *status.lock().unwrap() = String::new();
    slot.take()
}

pub(crate) fn stop_mcp(state: &AppState) {
    if let Some(server) = take_server(&state.mcp, &state.mcp_generation, &state.mcp_status) {
        server.stop();
        log::info!("mcp server stopped");
    }
}

/// Switch the MCP server on or off. Persisted, applied now.
#[tauri::command]
pub(crate) async fn set_mcp(app: AppHandle, state: State<'_, AppState>, enabled: bool) -> Result<(), String> {
    {
        let conn = state.db.lock().await;
        db::meta_set(&conn, "mcp_enabled", if enabled { "1" } else { "0" }).map_err(err_str)?;
    }
    if enabled {
        // one start at a time: a second one while the first still binds
        // would lose the race for the remembered port and move it for nothing
        let running = state.mcp.lock().unwrap().is_some();
        let starting = *state.mcp_status.lock().unwrap() == "starting";
        if !running && !starting {
            *state.mcp_status.lock().unwrap() = "starting".into();
            start_mcp(app);
        }
    } else {
        stop_mcp(&state);
    }
    Ok(())
}

/// Mint a new bearer token. A running server restarts with it on the same
/// port, so every client has to be re-added with the new command.
#[tauri::command]
pub(crate) async fn rotate_mcp_token(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    // a start in flight has already read the token it will serve with; a
    // new one written now would not match it
    if *state.mcp_status.lock().unwrap() == "starting" {
        return Err("the server is still starting; try again in a moment".into());
    }
    let token = mcp::new_token().map_err(err_str)?;
    {
        let conn = state.db.lock().await;
        db::meta_set(&conn, "mcp_token", &token).map_err(err_str)?;
    }
    if state.mcp.lock().unwrap().is_some() {
        stop_mcp(&state);
        *state.mcp_status.lock().unwrap() = "starting".into();
        start_mcp(app);
    }
    Ok(())
}

// ---------- file watcher ----------

#[cfg(test)]
mod clip_mcp_tests {
    use super::clip_for_mcp;
    use magpie_core::{clips, db};

    /// issue #6: a copied key reaches MCP clients starred, plain text as is
    #[test]
    fn mcp_gets_keys_masked_and_plain_clips_whole() {
        let conn = db::open_in_memory().unwrap();
        let key = format!("ghp_{}", "a1B2".repeat(9));
        clips::record_clip(&conn, &format!("GITHUB_TOKEN={key}"), 1000, 0).unwrap();
        clips::record_clip(&conn, "cargo build --release", 1001, 0).unwrap();
        let out: Vec<serde_json::Value> =
            clips::recent_clips(&conn, 10).unwrap().into_iter().map(clip_for_mcp).collect();
        let text: Vec<&str> = out.iter().map(|v| v["content"].as_str().unwrap()).collect();
        assert_eq!(text, ["cargo build --release", "GITHUB_TOKEN=ghp_a1****B2a1B2"]);
        let wire = serde_json::to_string(&out).unwrap();
        assert!(!wire.contains(&key), "the key is nowhere in what is sent");
        assert!(out.iter().all(|v| v["kind"] == "clip" && v["masked"].is_null()));
    }
}

#[cfg(test)]
mod mcp_switch_tests {
    use super::*;

    /// Stands in for a server: open until dropped.
    struct Fake(&'static str, Arc<AtomicBool>);

    impl Drop for Fake {
        fn drop(&mut self) {
            self.1.store(false, Ordering::SeqCst);
        }
    }

    #[derive(Default)]
    struct Host {
        slot: StdMutex<Option<Fake>>,
        generation: AtomicU64,
        status: StdMutex<String>,
        remembered: StdMutex<Vec<&'static str>>,
    }

    impl Host {
        fn start(&self) -> u64 {
            *self.status.lock().unwrap() = "starting".into();
            begin_start(&self.slot, &self.generation)
        }

        fn bound(&self, mine: u64, name: &'static str) -> Arc<AtomicBool> {
            let open = Arc::new(AtomicBool::new(true));
            self.finish(mine, Ok(Fake(name, open.clone())));
            open
        }

        fn finish(&self, mine: u64, outcome: Result<Fake>) {
            finish_start(&self.slot, &self.generation, &self.status, mine, outcome, |s| {
                self.remembered.lock().unwrap().push(s.0);
                Ok(())
            });
        }

        fn stop(&self) {
            drop(take_server(&self.slot, &self.generation, &self.status));
        }

        fn running(&self) -> Option<&'static str> {
            self.slot.lock().unwrap().as_ref().map(|s| s.0)
        }

        fn status(&self) -> String {
            self.status.lock().unwrap().clone()
        }
    }

    #[test]
    fn off_while_binding_stays_off() {
        let host = Host::default();
        let first = host.start();
        host.stop();
        let open = host.bound(first, "first");
        assert_eq!(host.running(), None);
        assert!(!open.load(Ordering::SeqCst), "the late server is closed");
        assert_eq!(host.status(), "");
        assert!(host.remembered.lock().unwrap().is_empty());
    }

    #[test]
    fn off_and_on_again_leaves_the_latest_server_whichever_binds_first() {
        for latest_first in [false, true] {
            let host = Host::default();
            let first = host.start();
            host.stop();
            let second = host.start();
            let (old, new) = if latest_first {
                let new = host.bound(second, "second");
                (host.bound(first, "first"), new)
            } else {
                let old = host.bound(first, "first");
                assert_eq!(host.status(), "starting", "the second start is still binding");
                (old, host.bound(second, "second"))
            };
            assert_eq!(host.running(), Some("second"));
            assert!(!old.load(Ordering::SeqCst) && new.load(Ordering::SeqCst));
            assert_eq!(host.status(), "listening");
            assert_eq!(*host.remembered.lock().unwrap(), ["second"]);
        }
    }

    #[test]
    fn only_the_current_start_reports_a_failure() {
        let host = Host::default();
        let first = host.start();
        host.stop();
        host.finish(first, Err(anyhow::anyhow!("no port")));
        assert_eq!(host.status(), "");
        let second = host.start();
        host.finish(second, Err(anyhow::anyhow!("no port")));
        assert_eq!(host.status(), "failed: no port");
    }
}
