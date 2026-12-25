//! Image files the `image` crate will not decode whole.
//!
//! Its decoders fill one buffer with every pixel and refuse a file whose
//! buffer would pass a memory limit: a 139 megapixel PNG with 16 bits a
//! channel needs 1,061 MiB. No caller here needs that many pixels, so such a
//! PNG is read row by row and averaged down on the way. Only a few source
//! rows and the small result are ever in memory.

use image::error::{DecodingError, ImageFormatHint};
use image::{DynamicImage, ImageBuffer, ImageError, ImageFormat, ImageReader, ImageResult};
use std::io::BufReader;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

pub(crate) struct Limits {
    /// Bytes an image may take decoded whole. A PNG above it is scaled down
    /// while it is read; another format is refused.
    whole: u64,
    /// Bytes a PNG may hold decoded before it is refused outright. Memory is
    /// bounded without it; this bounds the time a crafted header can ask for.
    ceiling: u64,
    /// Pixels a scaled down PNG keeps at most.
    scaled_pixels: u64,
}

pub(crate) const LIMITS: Limits = Limits {
    // the `image` crate's own default
    whole: 512 << 20,
    ceiling: 2 << 30,
    // an A4 page scanned at 400 dpi is 15.5 megapixels, so text stays
    // readable for OCR; at four bytes a pixel this is at most 92 MiB
    scaled_pixels: 24_000_000,
};

/// Bytes the `png` crate may allocate for one row and for metadata.
const PNG_BUFFERS: usize = 16 << 20;

/// Bytes one decoded row may take. The `png` crate keeps a few rows in a buffer
/// that [`PNG_BUFFERS`] does not limit. This still allows 524,288 pixels a row
/// at the largest pixel size.
const ROW_BYTES: u64 = 4 << 20;

/// Held while a large image is decoded, so that indexing, OCR and a preview
/// never pay for two at once.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Decode an image file. Its signature decides the format, and its extension
/// only when the signature is unknown.
pub(crate) fn open(path: &Path, limits: &Limits) -> ImageResult<DynamicImage> {
    let mut reader = ImageReader::open(path)?.with_guessed_format()?;
    let format = reader.format();
    let mut whole = image::Limits::default();
    whole.max_alloc = Some(limits.whole);
    reader.limits(whole);
    match reader.decode() {
        Err(ImageError::Limits(_)) if format == Some(ImageFormat::Png) => scaled_png(path, limits),
        result => result,
    }
}

/// Read a PNG row by row into an image at most `scaled_pixels` large: each
/// pixel is the average of a square of source pixels, 8 bits a channel.
fn scaled_png(path: &Path, limits: &Limits) -> ImageResult<DynamicImage> {
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let file = BufReader::new(std::fs::File::open(path)?);
    let mut decoder = png::Decoder::new_with_limits(file, png::Limits { bytes: PNG_BUFFERS });
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    decoder.set_transformations(png::Transformations::normalize_to_color8());

    let mut reader = decoder.read_info().map_err(png_error)?;
    let (width, height) = reader.info().size();
    let channels = reader.output_color_type().0.samples();
    // what the `image` crate would allocate: a palette becomes RGB or RGBA
    let depth = if reader.info().bit_depth == png::BitDepth::Sixteen { 2 } else { 1 };
    let bytes = u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(channels as u64 * depth);
    if bytes > limits.ceiling {
        return Err(refused(format!(
            "needs {} MiB decoded, over the {} MiB ceiling",
            bytes >> 20,
            limits.ceiling >> 20
        )));
    }
    let row_bytes = u64::from(width) * channels as u64 * depth;
    if row_bytes > ROW_BYTES {
        return Err(refused(format!("has rows of {} KiB, over the {} KiB limit", row_bytes >> 10, ROW_BYTES >> 10)));
    }
    // an interlaced file spreads each part of the picture over seven passes,
    // so averaging it would need the whole picture in memory
    if reader.info().interlaced {
        return Err(refused(format!("needs {} MiB decoded and is interlaced", bytes >> 20)));
    }

    let mut factor = 1u32;
    while u64::from(width.div_ceil(factor)) * u64::from(height.div_ceil(factor)) > limits.scaled_pixels {
        factor += 1;
    }
    let (out_width, out_height) = (width.div_ceil(factor), height.div_ceil(factor));
    // Colors are not weighted by alpha, as in `DynamicImage::thumbnail`: callers
    // drop the alpha, and weighting would turn a transparent white page black.
    let mut sums = vec![0u32; out_width as usize * channels];
    let mut out = Vec::with_capacity(sums.len() * out_height as usize);
    let mut rows = 0u32;
    while let Some(row) = reader.next_row().map_err(png_error)? {
        let squares = row.data().chunks(factor as usize * channels);
        for (sum, square) in sums.chunks_exact_mut(channels).zip(squares) {
            for pixel in square.chunks_exact(channels) {
                for (total, value) in sum.iter_mut().zip(pixel) {
                    *total += u32::from(*value);
                }
            }
        }
        rows += 1;
        if rows.is_multiple_of(factor) || rows == height {
            let square_rows = (rows - 1) % factor + 1;
            for (x, sum) in (0u32..).zip(sums.chunks_exact(channels)) {
                let count = factor.min(width - x * factor) * square_rows;
                out.extend(sum.iter().map(|total| ((total + count / 2) / count) as u8));
            }
            sums.fill(0);
        }
    }
    match channels {
        1 => ImageBuffer::from_raw(out_width, out_height, out).map(DynamicImage::ImageLuma8),
        2 => ImageBuffer::from_raw(out_width, out_height, out).map(DynamicImage::ImageLumaA8),
        3 => ImageBuffer::from_raw(out_width, out_height, out).map(DynamicImage::ImageRgb8),
        _ => ImageBuffer::from_raw(out_width, out_height, out).map(DynamicImage::ImageRgba8),
    }
    .ok_or_else(|| refused("has fewer rows than its header says".into()))
}

fn refused(reason: String) -> ImageError {
    ImageError::Decoding(DecodingError::new(ImageFormatHint::Exact(ImageFormat::Png), reason))
}

/// An I/O error keeps its type: OCR retries a file another program has locked.
fn png_error(error: png::DecodingError) -> ImageError {
    match error {
        png::DecodingError::IoError(error) => ImageError::IoError(error),
        error => ImageError::Decoding(DecodingError::new(ImageFormatHint::Exact(ImageFormat::Png), error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ColorType, GenericImageView, Rgba};
    use std::path::PathBuf;
    use std::time::Duration;

    /// Small enough that [`large_png`] stands for a file of a gigabyte.
    const SMALL: Limits = Limits { whole: 8 << 10, ceiling: 1 << 20, scaled_pixels: 1000 };

    /// 65x49 with 16 bits a channel, 25 KB decoded. Red and black rows by
    /// turns on the left, blue from x = 32 on.
    fn large_png(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("magpie-large-{name}-{}.png", std::process::id()));
        ImageBuffer::<Rgba<u16>, Vec<u16>>::from_fn(65, 49, |x, y| match (x < 32, y % 2) {
            (true, 0) => Rgba([u16::MAX, 0, 0, u16::MAX]),
            (true, _) => Rgba([0, 0, 0, u16::MAX]),
            _ => Rgba([0, 0, u16::MAX, u16::MAX]),
        })
        .save(&path)
        .unwrap();
        path
    }

    #[test]
    fn a_png_over_the_limit_is_scaled_down_while_it_is_read() {
        let path = large_png("scaled");
        let img = open(&path, &SMALL).unwrap();
        assert_eq!((img.width(), img.height(), img.color()), (33, 25, ColorType::Rgba8));
        assert_eq!(img.get_pixel(0, 0), Rgba([128, 0, 0, 255]), "the average of red and black");
        assert_eq!(img.get_pixel(16, 0), Rgba([0, 0, 255, 255]));
        assert_eq!(img.get_pixel(0, 24), Rgba([255, 0, 0, 255]), "the last row has one source row");
        assert_eq!(img.get_pixel(32, 24), Rgba([0, 0, 255, 255]), "the corner has one source pixel");
        // under the limit nothing is scaled
        let whole = open(&path, &LIMITS).unwrap();
        assert_eq!((whole.width(), whole.height(), whole.color()), (65, 49, ColorType::Rgba16));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_png_over_the_ceiling_is_refused_with_the_reason() {
        let path = large_png("ceiling");
        let error = open(&path, &Limits { ceiling: 16 << 10, ..SMALL }).unwrap_err().to_string();
        assert!(error.contains("over the 0 MiB ceiling"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    /// Two bits a pixel in the file, four bytes once decoded.
    #[test]
    fn a_large_palette_png_keeps_its_colors_and_transparency() {
        let path = std::env::temp_dir().join(format!("magpie-large-palette-{}.png", std::process::id()));
        let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), 64, 64);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Two);
        encoder.set_palette(vec![255, 0, 0, 0, 0, 255]);
        encoder.set_trns(vec![255, 0]);
        // by turns two red pixels and two transparent blue ones
        encoder.write_header().unwrap().write_image_data(&[0b0000_0101; 64 * 16]).unwrap();
        let limits = Limits { scaled_pixels: 32 * 32, ..SMALL };
        let img = open(&path, &limits).unwrap();
        assert_eq!((img.width(), img.height(), img.color()), (32, 32, ColorType::Rgba8));
        assert_eq!(img.get_pixel(0, 0), Rgba([255, 0, 0, 255]));
        assert_eq!(img.get_pixel(1, 0), Rgba([0, 0, 255, 0]));
        // the ceiling counts the 16 KiB it decodes to
        let error = open(&path, &Limits { ceiling: 12 << 10, ..limits }).unwrap_err().to_string();
        assert!(error.contains("ceiling"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_png_with_very_long_rows_is_refused_with_the_reason() {
        let path = std::env::temp_dir().join(format!("magpie-large-wide-{}.png", std::process::id()));
        let width = ROW_BYTES as u32 + 1;
        let mut encoder = png::Encoder::new(std::fs::File::create(&path).unwrap(), width, 1);
        encoder.set_color(png::ColorType::Grayscale);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&vec![0; width as usize]).unwrap();
        let error = open(&path, &Limits { ceiling: 1 << 30, ..SMALL }).unwrap_err().to_string();
        assert!(error.contains("over the 4096 KiB limit"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_large_interlaced_png_is_refused_with_the_reason() {
        let path = large_png("interlaced");
        let mut bytes = std::fs::read(&path).unwrap();
        // the last byte of the IHDR chunk, then the chunk's checksum
        bytes[28] = 1;
        let mut crc = !0u32;
        for byte in &bytes[12..29] {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
            }
        }
        bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
        std::fs::write(&path, bytes).unwrap();
        let error = open(&path, &SMALL).unwrap_err().to_string();
        assert!(error.contains("is interlaced"), "{error}");
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn two_large_images_are_never_decoded_together() {
        let path = large_png("turns");
        let turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
        let (done, finished) = std::sync::mpsc::channel();
        let worker = std::thread::spawn({
            let path = path.clone();
            move || done.send(open(&path, &SMALL).is_ok()).unwrap()
        });
        // an image under the limit does not wait for the turn
        assert!(open(&path, &LIMITS).is_ok());
        assert!(
            finished.recv_timeout(Duration::from_millis(500)).is_err(),
            "decoded while another large decode had the turn"
        );
        drop(turn);
        assert!(finished.recv().unwrap(), "decodes once it has the turn");
        worker.join().unwrap();
        std::fs::remove_file(path).unwrap();
    }
}
