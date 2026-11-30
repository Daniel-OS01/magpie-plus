//! Check filename indexing, FFmpeg decoding and poster generation on synthetic media.

use anyhow::{Context, Result, ensure};
use magpie_core::{db, files, videos::{self, DecodeOpts}};
use std::{path::PathBuf, process::Command};

fn main() -> Result<()> {
    let root = PathBuf::from(std::env::args_os().nth(1).context("provide a validation directory")?);
    let fixtures = root.join(format!("video-fixtures-{}", std::process::id()));
    std::fs::create_dir_all(&fixtures)?;
    let (ffmpeg, source) = videos::ensure_ffmpeg_with(&root, &mut |_| {})?;
    let video = fixtures.join("test-scene.mp4");
    let status = Command::new(ffmpeg).args([
        "-v", "error", "-f", "lavfi", "-i", "color=blue:s=320x240:r=10:d=3",
        "-c:v", "mpeg4", "-pix_fmt", "yuv420p",
    ]).arg(&video).status()?;
    ensure!(status.success(), "synthetic video creation failed");
    let conn = db::open_in_memory()?;
    files::add_folder(&conn, fixtures.to_str().context("validation path must be UTF-8")?)?;
    files::index_folders(&conn, |_| {})?;
    ensure!(videos::video_name_search(&conn, "test-scene", 5)?.len() == 1);
    ensure!(videos::pending_videos(&conn)?.len() == 1);
    let path = video.to_str().context("video path must be UTF-8")?;
    let opts = DecodeOpts::default();
    let (shots, duration) = videos::detect_shots(path, opts)?;
    ensure!(!shots.is_empty() && duration >= 2000);
    ensure!(!videos::poster_b64(path, duration, opts, 320)?.is_empty());
    println!("FFmpeg ({source}): filename hit, queued video, {} detected shot(s), and poster", shots.len());
    Ok(())
}
