//! Detect the two tested home-screen UI scales without storing any screenshot.
use anyhow::{Result, bail, ensure};
use image::{DynamicImage, GrayImage, ImageReader, Luma, RgbaImage, imageops};
use std::path::Path;

pub(super) fn template(path: &Path, expected: (u32, u32)) -> Result<Option<DynamicImage>> {
    if !path.is_file() || ImageReader::open(path)?.into_dimensions()? != expected {
        return Ok(None);
    }
    Ok(Some(image::open(path)?))
}

fn reduced(frame: &RgbaImage, area: [u32; 4], scale: f64) -> GrayImage {
    let [x, y, w, h] = area;
    // Match the original 8-bit BT.601 luminance, ignoring the alpha channel.
    let gray = GrayImage::from_fn(w, h, |i, j| {
        let [r, g, b, _] = frame.get_pixel(x + i, y + j).0.map(u32::from);
        Luma([((19595 * r + 38470 * g + 7471 * b + 32768) >> 16) as u8])
    });
    let size = |n: u32| (f64::from(n) * scale / 3.0).round_ties_even() as u32;
    imageops::resize(&gray, size(w), size(h), imageops::FilterType::Triangle)
}

// Best mean absolute error over all possible positions in this search box.
fn distance(area: &GrayImage, label: &GrayImage) -> f64 {
    let stride = area.width() as usize;
    let width = label.width() as usize;
    let mut best = u32::MAX;
    for y in 0..=area.height() - label.height() {
        for x in 0..=stride - width {
            let mut pos = y as usize * stride + x;
            let mut score = 0;
            for row in label.as_raw().chunks_exact(width) {
                score += row
                    .iter()
                    .zip(&area.as_raw()[pos..pos + width])
                    .map(|(a, b)| u32::from(a.abs_diff(*b)))
                    .sum::<u32>();
                if score >= best {
                    break;
                }
                pos += stride;
            }
            best = best.min(score);
        }
    }
    f64::from(best) / f64::from(label.width() * label.height())
}

struct Probe {
    area: [u32; 4],
    small: GrayImage,
    normal: GrayImage,
}

#[derive(Default)]
pub(super) struct HomeScale(Vec<Probe>);

impl HomeScale {
    pub fn load(root: &Path) -> Result<Self> {
        let dir = root.join("resource/template/UiTheme/Default");
        let mut probes = Vec::new();
        for (file, (w, h), area) in [
            ("Terminal.png", (138, 80), [836, 78, 294, 198]),
            ("Task.png", (90, 85), [646, 458, 332, 224]),
            ("EnterInfrast.png", (85, 75), [851, 476, 318, 225]),
        ] {
            if let Some(label) = template(&dir.join(file), (w, h))? {
                let label = label.to_rgba8();
                probes.push(Probe {
                    area,
                    small: reduced(&label, [0, 0, w, h], 0.91),
                    normal: reduced(&label, [0, 0, w, h], 1.0),
                });
            }
        }
        Ok(Self(probes))
    }

    fn detect(&self, frame: &RgbaImage) -> Option<u8> {
        let mut vote = None;
        let mut count = 0;
        for probe in &self.0 {
            let region = reduced(frame, probe.area, 1.0);
            let small = distance(&region, &probe.small);
            let normal = distance(&region, &probe.normal);
            let (best, other) = (small.min(normal), small.max(normal));
            if best < 35.0 && other - best > 6.0_f64.max(other * 0.2) {
                let scale = if small < normal { 90 } else { 100 };
                if vote.is_some_and(|prev| prev != scale) {
                    return None;
                }
                vote = Some(scale);
                count += 1;
            }
        }
        vote.filter(|_| count >= 2)
    }

    pub fn check(&self, frame: &RgbaImage, inspect: bool) -> Result<bool> {
        ensure!(
            frame.dimensions() == (1280, 720),
            "MaaCore window size changed"
        );
        match self.detect(frame) {
            Some(90) => {
                let tip = "Home screen UI scale appears to be 90%. Set UI scale to 100% in Settings > Game";
                println!("MaaCore {tip}");
                if !inspect {
                    super::progress::phase("scale_mismatch");
                    bail!("{tip}");
                }
            }
            Some(100) => println!("MaaCore detected 100% UI scale on the home screen"),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;
    use std::fs;

    #[test]
    fn require_multiple_consistent_labels_and_stop_only_real_tasks() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let dir = tmp.path().join("resource/template/UiTheme/Default");
        fs::create_dir_all(&dir)?;
        let labels = [
            ("Terminal", 138, 80, 914, 124),
            ("Task", 90, 85, 736, 554),
            ("EnterInfrast", 85, 75, 943, 570),
        ];
        let mut seed = 37u32;
        let mut images = Vec::new();
        for (name, w, h, x, y) in labels {
            let cells = RgbaImage::from_fn(18, 14, |_, _| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let l = if seed >> 31 == 0 { 0 } else { 255 };
                Rgba([l, l, l, 255])
            });
            let label = imageops::resize(&cells, w, h, imageops::FilterType::Nearest);
            label.save(dir.join(format!("{name}.png")))?;
            images.push((label, x, y));
        }
        let detector = HomeScale::load(tmp.path())?;
        let make = |scales: &[f64]| {
            let mut home = RgbaImage::from_pixel(1280, 720, Rgba([128, 128, 128, 255]));
            for ((label, x, y), scale) in images.iter().zip(scales) {
                let width = (f64::from(label.width()) * scale).round_ties_even() as u32;
                let height = (f64::from(label.height()) * scale).round_ties_even() as u32;
                let resized =
                    imageops::resize(label, width, height, imageops::FilterType::Triangle);
                imageops::replace(&mut home, &resized, *x, *y);
            }
            home
        };
        assert_eq!(detector.detect(&make(&[1.0; 3])), Some(100));
        let small = make(&[0.9; 3]);
        assert_eq!(detector.detect(&small), Some(90));
        assert!(detector.check(&small, true)?);
        assert!(
            detector
                .check(&small, false)
                .unwrap_err()
                .to_string()
                .contains("90%")
        );
        for scales in [&[][..], &[0.9], &[1.0], &[1.0, 0.9], &[0.9, 0.9, 1.0]] {
            assert_eq!(detector.detect(&make(scales)), None, "{scales:?}");
        }
        Ok(())
    }
}
