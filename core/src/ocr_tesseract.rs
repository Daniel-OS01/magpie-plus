//! System Tesseract subprocess integration.

use anyhow::{bail, Context, Result};
use image::{DynamicImage, ImageFormat};
use sha2::{Digest, Sha256};
use std::{
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

pub struct Tesseract {
    exe: PathBuf,
    revision: String,
}

impl Tesseract {
    pub fn new(configured: &str) -> Result<Self> {
        let exe = executable(configured.trim())?;
        let timeout = Duration::from_secs(10);
        let languages = run(&exe, &["--list-langs"], None, Instant::now() + timeout)?;
        for required in ["heb", "eng"] {
            if !languages.lines().any(|line| line.trim() == required) {
                bail!("Tesseract language {required} missing");
            }
        }
        let version = run(&exe, &["--version"], None, Instant::now() + timeout)?;
        let mut identity = Sha256::new();
        identity.update(exe.to_string_lossy().as_bytes());
        identity.update(version.as_bytes());
        identity.update(languages.as_bytes());
        let fingerprint: String = identity.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        Ok(Self {
            exe,
            revision: format!("tesseract:2:{fingerprint}"),
        })
    }

    pub fn revision(&self) -> &str {
        &self.revision
    }

    pub fn extract_text(&self, image: &DynamicImage) -> Result<String> {
        let deadline = Instant::now() + Duration::from_secs(30);
        // PSM 3 can join two distinct columns into one line. Only override
        // the page boundaries when a clean central gutter separates several
        // paired text rows. Tesseract still determines each region's text.
        if let Some(cut) = paired_column_cut(image) {
            let left = self.extract_region(&image.crop_imm(0, 0, cut, image.height()), deadline)?;
            let right = self.extract_region(
                &image.crop_imm(cut, 0, image.width() - cut, image.height()),
                deadline,
            )?;
            if !left.trim().is_empty() && !right.trim().is_empty() {
                let (first, second) = if super::rivok_order::is_rtl([left.as_str(), right.as_str()].into_iter()) {
                    (right, left)
                } else {
                    (left, right)
                };
                return Ok(format!("{}\n\n{}", first.trim_end(), second.trim_start()));
            }
        }
        self.extract_region(image, deadline)
    }

    fn extract_region(&self, image: &DynamicImage, deadline: Instant) -> Result<String> {
        let mut png = Cursor::new(Vec::new());
        image.write_to(&mut png, ImageFormat::Png)?;
        let text = run(
            &self.exe,
            &["stdin", "stdout", "--psm", "3", "-l", "heb+eng"],
            Some(png.into_inner()),
            deadline,
        )?;
        Ok(strip_bidi_markers(&text))
    }
}

fn paired_column_cut(image: &DynamicImage) -> Option<u32> {
    if image.width() < 240 || image.height() < 80 {
        return None;
    }
    let gray = image.thumbnail(image.width().min(1024), image.height().min(1024)).into_luma8();
    let width = gray.width() as usize;
    let height = gray.height() as usize;
    if width < 240 || height < 80 {
        return None;
    }
    // Limit the heuristic to dark writing on a light background with a
    // continuous gutter. Graphics, headings that cross it, and narrow gaps
    // defer to ordinary Tesseract page segmentation.
    const INK: u8 = 150;
    let mut columns = vec![false; width];
    for row in gray.as_raw().chunks_exact(width) {
        for (filled, &pixel) in columns.iter_mut().zip(row) {
            *filled |= pixel < INK;
        }
    }
    let runs = columns.chunk_by(|a, b| a == b);
    let mut offset = 0;
    let mut gutter = None;
    for band in runs {
        let start = offset;
        let stop = start + band.len();
        offset = stop;
        let center = start + band.len() / 2;
        if !band[0]
            && band.len() >= width / 8
            && (width / 4..=width * 3 / 4).contains(&center)
            && columns[..start].iter().filter(|&&ink| ink).count() >= width / 14
            && columns[stop..].iter().filter(|&&ink| ink).count() >= width / 14
            && gutter.is_none_or(|(_, len)| band.len() > len)
        {
            gutter = Some((center, band.len()));
        }
    }
    let (cut, _) = gutter?;
    let mut paired_lines = 0;
    let mut band_height = 0;
    for row in gray.as_raw().chunks_exact(width) {
        let (left, right) = row.split_at(cut);
        let ink = |side: &[u8]| side.iter().filter(|&&pixel| pixel < INK).take(4).count() >= 4;
        if ink(left) && ink(right) {
            band_height += 1;
        } else {
            // Exclude isolated specks and the descenders of a single row.
            paired_lines += usize::from(band_height >= 4);
            band_height = 0;
        }
    }
    paired_lines += usize::from(band_height >= 4);
    (paired_lines >= 3).then_some((cut as u64 * u64::from(image.width()) / width as u64) as u32)
}

fn strip_bidi_markers(text: &str) -> String {
    text.chars()
        .filter(|c| !matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'))
        .collect()
}

fn executable(configured: &str) -> Result<PathBuf> {
    if !configured.is_empty() {
        let path = Path::new(configured);
        if !path.is_absolute() || !path.is_file() {
            bail!("Tesseract executable not found at {configured} (use an absolute path)");
        }
        #[cfg(windows)]
        if !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("exe")) {
            bail!("Tesseract executable must be an .exe file");
        }
        return Ok(path.to_owned());
    }
    let name = if cfg!(windows) { "tesseract.exe" } else { "tesseract" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(exe) = std::env::split_paths(&path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|exe| exe.is_file())
    {
        return Ok(exe);
    }
    if cfg!(windows) {
        let exe = PathBuf::from(
            std::env::var_os("ProgramFiles").unwrap_or_else(|| r"C:\Program Files".into()),
        )
        .join("Tesseract-OCR")
        .join(name);
        if exe.is_absolute() && exe.is_file() {
            return Ok(exe);
        }
        bail!("Tesseract not found in PATH or at {}", exe.display());
    }
    bail!("Tesseract not found in PATH");
}

fn run(exe: &Path, args: &[&str], input: Option<Vec<u8>>, deadline: Instant) -> Result<String> {
    if Instant::now() >= deadline {
        bail!("Tesseract timed out before starting");
    }
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().with_context(|| format!("start Tesseract at {}", exe.display()))?;
    if let Some(input) = input {
        let mut stdin = child.stdin.take().expect("piped stdin");
        thread::spawn(move || stdin.write_all(&input));
    }
    let stdout = child.stdout.take().expect("piped stdout");
    let (sender, receiver) = mpsc::sync_channel(1);
    thread::spawn(move || {
        let mut output = Vec::new();
        let result = stdout.take(16 * 1024 * 1024).read_to_end(&mut output);
        let _ = sender.send(result.map(|_| output));
    });

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(15)),
            other => {
                let _ = child.kill();
                let _ = child.wait();
                other.context("wait for Tesseract")?;
                bail!("Tesseract timed out");
            }
        }
    };
    if !status.success() {
        bail!("Tesseract failed ({status})");
    }
    let output = receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .context("Tesseract output did not close before timeout")??;
    String::from_utf8(output).context("invalid UTF-8 from Tesseract")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_logical_text_and_isolates() {
        assert_eq!(strip_bidi_markers("שלום\u{200f} \u{2066}IP 10.0.0.1\u{2069}\u{202c}\n"), "שלום \u{2066}IP 10.0.0.1\u{2069}\n");
    }

    #[test]
    fn configured_path_does_not_fall_back() {
        assert!(Tesseract::new("missing-tesseract").err().unwrap().to_string().contains("not found"));
    }

    #[test]
    fn only_a_persistent_gutter_with_paired_rows_splits_the_page() {
        let mut pixels = image::GrayImage::from_pixel(500, 120, image::Luma([255]));
        for y in [16, 45, 74] {
            for py in y..y + 8 {
                for px in (42..148).chain(320..423) {
                    pixels.put_pixel(px, py, image::Luma([0]));
                }
            }
        }
        let mut page = DynamicImage::ImageLuma8(pixels);
        assert!(paired_column_cut(&page).is_some_and(|cut| (148..320).contains(&cut)));
        // A spanning heading interrupts the gutter.
        let pixels = page.as_mut_luma8().unwrap();
        for py in 3..11 {
            for px in 100..380 {
                pixels.put_pixel(px, py, image::Luma([0]));
            }
        }
        assert_eq!(paired_column_cut(&page), None);
    }

    #[test]
    fn a_single_aligned_row_does_not_split_the_page() {
        let mut pixels = image::GrayImage::from_pixel(500, 120, image::Luma([255]));
        for py in 10..25 {
            for px in (42..148).chain(320..423) {
                pixels.put_pixel(px, py, image::Luma([0]));
            }
        }
        assert_eq!(paired_column_cut(&DynamicImage::ImageLuma8(pixels)), None);
    }
}
