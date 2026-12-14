//! Person detection with YOLOX-Nano (Apache-2.0, by Megvii), run by tract,
//! a pure-Rust model runner. One picture takes well under a second on a
//! Raspberry Pi 4, so it only runs when motion starts, never on every frame.

use image::{DynamicImage, GenericImageView, Rgb, RgbImage};
use std::path::Path;
use tract_onnx::prelude::*;

/// The model's input is a square this many pixels wide.
const SIZE: usize = 416;
/// COCO class 0 is "person".
const PERSON: usize = 0;

type Model = Arc<TypedRunnableModel>;

pub struct Detector {
    model: Model,
}

/// A person found in a picture, in the picture's own pixels.
#[derive(Debug, Clone, Copy)]
pub struct Person {
    pub score: f32,
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
}

impl Detector {
    pub fn load(path: &Path) -> Result<Detector, String> {
        let model = tract_onnx::onnx()
            .model_for_path(path)
            .and_then(|m| {
                m.with_input_fact(0, f32::fact([1, 3, SIZE, SIZE]).into())?
                    .into_optimized()?
                    .into_runnable()
            })
            .map_err(|e| format!("can't load the person model {}: {e}", path.display()))?;
        Ok(Detector { model })
    }

    /// People in a JPEG picture with at least `min_score` (0 to 1).
    pub fn people(&self, jpeg: &[u8], min_score: f32) -> Result<Vec<Person>, String> {
        let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
            .map_err(|e| format!("bad picture: {e}"))?;
        self.people_in(&img, min_score)
    }

    pub fn people_in(&self, img: &DynamicImage, min_score: f32) -> Result<Vec<Person>, String> {
        let (w, h) = img.dimensions();
        if w == 0 || h == 0 {
            return Ok(Vec::new());
        }
        // Scale to fit, pinned to the top left, padded with grey (as YOLOX trained).
        let r = (SIZE as f32 / w as f32).min(SIZE as f32 / h as f32);
        let (nw, nh) = (
            ((w as f32 * r) as u32).clamp(1, SIZE as u32),
            ((h as f32 * r) as u32).clamp(1, SIZE as u32),
        );
        let small = img
            .resize_exact(nw, nh, image::imageops::FilterType::Triangle)
            .to_rgb8();
        let mut input = tract_ndarray::Array4::<f32>::from_elem((1, 3, SIZE, SIZE), 114.0);
        for (x, y, p) in small.enumerate_pixels() {
            // The model expects blue, green, red order, values 0 to 255.
            for (c, v) in [p[2], p[1], p[0]].into_iter().enumerate() {
                input[[0, c, y as usize, x as usize]] = v as f32;
            }
        }
        let out = self
            .model
            .run(tvec!(Tensor::from(input).into()))
            .map_err(|e| format!("person check failed: {e}"))?;
        let out = out[0]
            .to_plain_array_view::<f32>()
            .map_err(|e| e.to_string())?;
        let rows = out.shape().get(1).copied().unwrap_or(0);

        let mut found = Vec::new();
        let mut i = 0;
        for stride in [8usize, 16, 32] {
            let n = SIZE / stride;
            for gy in 0..n {
                for gx in 0..n {
                    if i >= rows {
                        break;
                    }
                    let row = |k: usize| out[[0, i, k]];
                    let score = row(4) * row(5 + PERSON);
                    if score >= min_score {
                        let cx = (row(0) + gx as f32) * stride as f32;
                        let cy = (row(1) + gy as f32) * stride as f32;
                        let bw = row(2).exp() * stride as f32;
                        let bh = row(3).exp() * stride as f32;
                        found.push(Person {
                            score,
                            x0: ((cx - bw / 2.0) / r).max(0.0),
                            y0: ((cy - bh / 2.0) / r).max(0.0),
                            x1: ((cx + bw / 2.0) / r).min(w as f32),
                            y1: ((cy + bh / 2.0) / r).min(h as f32),
                        });
                    }
                    i += 1;
                }
            }
        }
        Ok(keep_best(found))
    }
}

/// Drops boxes that mostly cover a better one (non-maximum suppression).
fn keep_best(mut boxes: Vec<Person>) -> Vec<Person> {
    boxes.sort_by(|a, b| b.score.total_cmp(&a.score));
    let mut kept: Vec<Person> = Vec::new();
    for b in boxes {
        if kept.iter().all(|k| overlap(k, &b) < 0.45) {
            kept.push(b);
        }
    }
    kept
}

fn overlap(a: &Person, b: &Person) -> f32 {
    let iw = (a.x1.min(b.x1) - a.x0.max(b.x0)).max(0.0);
    let ih = (a.y1.min(b.y1) - a.y0.max(b.y0)).max(0.0);
    let inter = iw * ih;
    let area = |p: &Person| (p.x1 - p.x0).max(0.0) * (p.y1 - p.y0).max(0.0);
    let union = area(a) + area(b) - inter;
    if union <= 0.0 { 0.0 } else { inter / union }
}

/// The picture turned `degrees` clockwise (0, 90, 180 or 270), as a JPEG.
/// People standing sideways in a picture are hard for the model to see, so a
/// camera mounted on its side gets its picture turned upright first.
pub fn rotate(jpeg: Vec<u8>, degrees: u16) -> Result<Vec<u8>, String> {
    let turn = degrees % 360;
    if turn == 0 {
        return Ok(jpeg);
    }
    let img = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg)
        .map_err(|e| format!("bad picture: {e}"))?;
    let img = match turn {
        90 => img.rotate90(),
        180 => img.rotate180(),
        270 => img.rotate270(),
        d => return Err(format!("can't turn a picture {d} degrees")),
    };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85)
        .encode_image(&img.to_rgb8())
        .map_err(|e| e.to_string())?;
    Ok(out)
}

/// The picture with a box around each person, as a JPEG.
pub fn mark_people(jpeg: &[u8], people: &[Person]) -> Option<Vec<u8>> {
    let mut img: RgbImage = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg)
        .ok()?
        .to_rgb8();
    let (w, h) = img.dimensions();
    let t = ((w.max(h) / 300).max(2)) as i64;
    let red = Rgb([255, 40, 40]);
    for p in people {
        let (x0, y0, x1, y1) = (p.x0 as i64, p.y0 as i64, p.x1 as i64, p.y1 as i64);
        let mut put = |x: i64, y: i64| {
            if x >= 0 && y >= 0 && (x as u32) < w && (y as u32) < h {
                img.put_pixel(x as u32, y as u32, red);
            }
        };
        for d in 0..t {
            for x in x0..=x1 {
                put(x, y0 + d);
                put(x, y1 - d);
            }
            for y in y0..=y1 {
                put(x0 + d, y);
                put(x1 - d, y);
            }
        }
    }
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 80)
        .encode_image(&img)
        .ok()?;
    Some(out)
}

/// A small copy of a picture, base64 JPEG, that fits inside a push message
/// (Firebase allows 4 KB in all). The phone shows it when it can't reach the
/// Pi for the full picture, e.g. away from home.
pub fn tiny_preview(jpeg: &[u8], max_chars: usize) -> Option<String> {
    use base64::Engine;
    let img = image::load_from_memory_with_format(jpeg, image::ImageFormat::Jpeg).ok()?;
    for (width, quality) in [(240, 55), (200, 50), (160, 45), (128, 40), (96, 35)] {
        let small = img
            .resize(width, width, image::imageops::FilterType::Triangle)
            .to_rgb8();
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality)
            .encode_image(&small)
            .ok()?;
        let b64 = base64::engine::general_purpose::STANDARD.encode(&out);
        if b64.len() <= max_chars {
            return Some(b64);
        }
    }
    None
}
