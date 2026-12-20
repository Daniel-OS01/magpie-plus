//! Synthetic, offline comparison of the application's real CPU and DirectML paths.
use anyhow::{ensure, Result};
use magpie_core::{
    accelerator::{self, Accelerator},
    embed::Embedder,
    models,
    siglip::Siglip,
};
use std::{path::PathBuf, time::Instant};

fn measure(mut run: impl FnMut() -> Result<Vec<Vec<f32>>>) -> Result<(f64, Vec<Vec<f32>>)> {
    let vectors = run()?;
    let mut times = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        let rows = run()?;
        ensure!(rows.len() == vectors.len());
        times.push(start.elapsed().as_secs_f64());
    }
    times.sort_by(f64::total_cmp);
    Ok((vectors.len() as f64 / times[4], vectors))
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x * y).sum()
}

fn main() -> Result<()> {
    let cache = PathBuf::from(std::env::var_os("MAGPIE_TEST_MODEL_CACHE").expect("model cache"));
    let ts = models::text_model("e5-base-int8").unwrap();
    let vs = models::image_model("siglip2-base-224-int8").unwrap();
    let mut text = Embedder::new_cached(&cache, ts, 4)?;
    let mut vision = Siglip::new_cached(&cache, vs, 4)?;
    let docs = [
        "הכלב משחק בגינה ליד הבית ",
        "שקיעה יפה מעל חוף הים ",
        "מסמך על לימודים בבית הספר ",
        "מחשב נייד על שולחן העבודה ",
    ]
    .map(|s| s.repeat(20));
    let queries =
        ["כלב", "שקיעה בים", "בית ספר", "מחשב נייד"].map(|s| text.embed_query(s).unwrap());
    let images: Vec<_> = (0..4)
        .map(|seed| {
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(224, 224, |x, y| {
                image::Rgb([
                    (x + seed * 35) as u8,
                    (y + seed * 51) as u8,
                    (x * y + seed * 91) as u8,
                ])
            }))
        })
        .collect();
    let mut baseline = None;
    for device in std::iter::once(String::new()).chain(accelerator::devices()?) {
        text.accelerator = Accelerator::new(
            "text",
            &device,
            &ts.snapshot(&cache).join(ts.weights.path),
            4,
        );
        let (rate, rows) = measure(|| text.embed_passages(&docs))?;
        let name = if device.is_empty() { "CPU" } else { &device };
        ensure!(text.accelerator.processor() == name, "{name} text fallback");
        let hits = queries
            .iter()
            .enumerate()
            .filter(|(i, q)| {
                rows.iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| cosine(q, a).total_cmp(&cosine(q, b)))
                    .unwrap()
                    .0
                    == *i
            })
            .count();
        println!("{name} passages/s {rate:.3} Hebrew top-1 {hits}/4");
        text.accelerator = Accelerator::default();
        vision.accelerator = Accelerator::new(
            "image",
            &device,
            &vs.snapshot(&cache).join(vs.vision.path),
            4,
        );
        let (rate, pics) = measure(|| {
            images
                .iter()
                .map(|img| vision.embed_dynamic(img.clone()))
                .collect()
        })?;
        ensure!(
            vision.accelerator.processor() == name,
            "{name} image fallback"
        );
        println!("{name} images/s {rate:.3}");
        let all: Vec<_> = rows.into_iter().chain(pics).collect();
        let cpu = baseline.get_or_insert_with(|| all.clone());
        let scores: Vec<_> = all
            .iter()
            .zip(cpu.iter())
            .map(|(x, y)| cosine(x, y))
            .collect();
        println!("cosines {scores:?}");
        ensure!(scores.iter().all(|s| *s > 0.95));
        vision.accelerator = Accelerator::default();
    }
    text.accelerator = Accelerator::new(
        "text",
        "missing-adapter",
        &ts.snapshot(&cache).join(ts.weights.path),
        4,
    );
    ensure!(text.embed_passages(&docs)?.len() == 4 && text.accelerator.processor() == "CPU");
    println!("missing adapter CPU recovery passed");
    Ok(())
}
