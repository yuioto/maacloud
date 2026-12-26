//! Conservative, read-only checks for visible level-three production cards.
use anyhow::Result;
use image::{GrayImage, Luma, RgbaImage, imageops::crop_imm};

fn part(mask: &GrayImage, [x, y, right, bottom]: [f64; 4]) -> GrayImage {
    let scale = |f: f64, n| (f * f64::from(n)).round_ties_even() as u32;
    let (x, right) = (scale(x, mask.width()), scale(right, mask.width()));
    let (y, bottom) = (scale(y, mask.height()), scale(bottom, mask.height()));
    crop_imm(mask, x, y, right - x, bottom - y).to_image()
}

fn density(mask: &GrayImage) -> f64 {
    mask.as_raw().iter().filter(|&&pixel| pixel != 0).count() as f64 / mask.as_raw().len() as f64
}

fn read_digit(mask: &GrayImage, card_height: u32) -> Option<u8> {
    let (mut left, mut top) = mask.dimensions();
    let (mut right, mut bottom) = (0, 0);
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel[0] != 0 {
            left = left.min(x);
            right = right.max(x + 1);
            top = top.min(y);
            bottom = bottom.max(y + 1);
        }
    }
    if top >= bottom {
        return None;
    }
    let (w, h) = (right - left, bottom - top);
    let digit = crop_imm(mask, left, top, w, h).to_image();
    if !(0.18..=0.24).contains(&(f64::from(h) / f64::from(card_height)))
        || !(0.22..=0.68).contains(&density(&digit))
    {
        return None;
    }
    let ratio = f64::from(w) / f64::from(h);
    let ink = |x, y| digit.get_pixel(x, y)[0] != 0;
    if (0.33..=0.55).contains(&ratio)
        && (0..w).any(|x| (0..h).filter(|&y| ink(x, y)).count() as u32 * 10 >= 9 * h)
    {
        return Some(1);
    }
    if !(0.57..=0.85).contains(&ratio) {
        return None;
    }
    for row in [0, h - 3] {
        let columns = (0..w)
            .filter(|&x| (row..row + 3).any(|y| ink(x, y)))
            .count();
        if columns as u32 * 10 < 6 * w {
            return None;
        }
    }
    // Lower strokes occupy both sides for 0, left for 2, and right for 3.
    let start = (0.61 * f64::from(h)).round_ties_even() as u32;
    let end = (0.82 * f64::from(h)).round_ties_even() as u32;
    let strokes = |a, b| {
        let rows = (start..end).filter(|&y| (a..b).any(|x| ink(x, y))).count();
        rows as f64 / f64::from(end - start)
    };
    let left = strokes(0, w.div_ceil(3));
    let right = strokes(w - w / 3, w);
    if left >= 0.7 && right >= 0.7 {
        Some(0)
    } else if left >= 0.7 && right <= 0.3 {
        Some(2)
    } else if right >= 0.7 && left <= 0.3 {
        Some(3)
    } else {
        None
    }
}

fn card(frame: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Option<u8> {
    let mask = |capacity| {
        GrayImage::from_fn(w, h, |i, j| {
            let [r, g, b, _] = frame.get_pixel(x + i, y + j).0;
            let high = r.max(g).max(b);
            let on = if capacity {
                u16::from(r) + u16::from(g) + u16::from(b) > 270
            } else {
                high > 139 && high - r.min(g).min(b) > 68
            };
            Luma([u8::from(on)])
        })
    };
    let ink = mask(false);
    let marks = part(&ink, [0.53, 0.18, 0.65, 0.40]);
    let mut offset = 0;
    for i in 0..3 {
        let width = marks.width() / 3 + u32::from(i < marks.width() % 3);
        let mark = crop_imm(&marks, offset, 0, width, marks.height()).to_image();
        if density(&mark) < 0.41 {
            return None;
        }
        offset += width;
    }
    let person = density(&part(&ink, [0.755, 0.67, 0.786, 0.90]));
    let capacity = density(&part(&mask(true), [0.92, 0.735, 0.967, 0.90]));
    if !(0.45 < person && person < 0.92 && 0.18 < capacity && capacity < 0.55) {
        return None;
    }
    read_digit(&part(&ink, [0.797, 0.645, 0.87, 0.9]), h)
}

type Room = (usize, &'static str, u8);

fn visible(frame: &RgbaImage) -> Vec<Room> {
    if frame.dimensions() != (1280, 720) {
        return vec![];
    }
    for (tops, w, h, stripe) in [
        ([261, 367, 473], 197, 90, 20),
        ([289, 365, 441], 141, 64, 14),
    ] {
        let mut rooms = Vec::new();
        for (floor, y) in tops.into_iter().enumerate() {
            // Cards scroll sideways. Find a solid left stripe of the expected width.
            let mut columns = [[0u32; 1280]; 2];
            for row in frame.rows().skip(y as usize).take(h as usize) {
                for (i, pixel) in row.enumerate() {
                    let [r, g, b, _] = pixel.0;
                    columns[0][i] += u32::from(r > 223 && g > 164 && g < 237 && b < 48);
                    columns[1][i] += u32::from(r < 93 && g > 159 && b >= 216);
                }
            }
            for (name, counts) in ["Mfg", "Trade"].into_iter().zip(columns) {
                let mut start = 0;
                for (i, n) in counts.into_iter().chain([0]).enumerate() {
                    if n * 100 > 78 * h {
                        continue;
                    }
                    let end = i as u32;
                    let length = end - start;
                    if 7 * stripe <= 10 * length
                        && 10 * length <= 11 * stripe
                        && start + end >= stripe
                    {
                        let x = (start + end - stripe) / 2;
                        if x + w <= 1280
                            && let Some(n) = card(frame, x, y, w, h)
                        {
                            rooms.push((floor + 1, name, n));
                        }
                    }
                    start = end + 1;
                }
            }
        }
        if (2..=9).contains(&rooms.len()) {
            return rooms;
        }
    }
    vec![]
}

pub(super) fn report(mut capture: impl FnMut() -> Result<RgbaImage>) -> Result<bool> {
    let rooms = visible(&capture()?);
    if rooms.is_empty() || rooms != visible(&capture()?) {
        return Ok(false);
    }
    let missing = rooms.iter().map(|&(_, _, n)| 3 - n).sum::<u8>();
    println!(
        "MaaCore base view shows {} level 3 production rooms and {missing} possible vacancies",
        rooms.len()
    );
    for (floor, kind, count) in rooms {
        if count != 3 {
            let name = if kind == "Mfg" {
                "Factory"
            } else {
                "Trading Post"
            };
            println!("MaaCore base floor {floor} {name} {count}/3 needs review");
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    // Artificial shapes only. No game assets or screenshots are needed.
    fn overview(compact: bool, offset: u32) -> RgbaImage {
        let mut image = RgbaImage::new(1280, 720);
        let (top, w, h, step, stripe, left, digit_y, width, height) = if compact {
            (289, 141, 64, 151, 14, 113, 43, 9, 14)
        } else {
            (261, 197, 90, 212, 20, 158, 61, 12, 19)
        };
        let pos = |length: u32, f: f64| (f64::from(length) * f).round_ties_even() as u32;
        for n in 0..4 {
            let x = 70 + n * step + offset;
            let y = top + if n < 2 { 0 } else { pos(step, 0.5) };
            let color = if n < 2 {
                Rgba([255, 205, 0, 255])
            } else {
                Rgba([40, 200, 245, 255])
            };
            for j in 0..h {
                for i in 0..w {
                    let mark = (pos(h, 0.20)..pos(h, 0.38)).contains(&j)
                        && [0.54, 0.58, 0.62]
                            .iter()
                            .any(|&f| (pos(w, f)..pos(w, f + 0.03)).contains(&i));
                    let person = (digit_y..digit_y + height).contains(&j)
                        && (pos(w, 0.755)..pos(w, 0.78)).contains(&i);
                    if i < stripe || mark || person {
                        image.put_pixel(x + i, y + j, color);
                    }
                    let first = pos(h, 0.74);
                    let end = pos(h, 0.89);
                    if (first..end).contains(&j)
                        && (pos(w, 0.92)..pos(w, 0.96)).contains(&i)
                        && (j == first
                            || j == (first + end) / 2
                            || j == end - 1
                            || i == pos(w, 0.96) - 1)
                    {
                        image.put_pixel(x + i, y + j, Rgba([140, 140, 140, 255]));
                    }
                }
            }
            for j in 0..height {
                for i in 0..width {
                    let lower = j >= height / 2;
                    let right = i >= width - 2;
                    let stroke = if n == 1 {
                        (4..6).contains(&i) || (j >= height - 2 && (2..width - 1).contains(&i))
                    } else {
                        j < 2
                            || j >= height - 2
                            || (!lower && right)
                            || match n {
                                0 => i < 2 || right,
                                _ => {
                                    lower
                                        && (j < height / 2 + 2
                                            || if n == 2 { i < 2 } else { right })
                                }
                            }
                    };
                    if stroke {
                        image.put_pixel(x + left + i, y + digit_y + j, color);
                    }
                }
            }
        }
        image
    }

    #[test]
    fn both_layouts_and_horizontal_scroll() {
        for compact in [true, false] {
            for offset in [0, 56] {
                let frame = overview(compact, offset);
                assert_eq!(
                    visible(&frame),
                    [
                        (1, "Mfg", 0),
                        (1, "Mfg", 1),
                        (2, "Trade", 2),
                        (2, "Trade", 3)
                    ]
                );
            }
        }
    }

    #[test]
    fn reject_incomplete_cards_and_moving_frames() -> Result<()> {
        let frame = overview(true, 0);
        for (x, y) in [(145, 302), (176, 332), (182, 333), (200, 336)] {
            let mut broken = frame.clone();
            image::imageops::replace(&mut broken, &RgbaImage::new(14, 18), x, y);
            assert_eq!(visible(&broken).len(), 3);
        }
        assert!(visible(&RgbaImage::new(640, 360)).is_empty());
        assert!(report(|| Ok(frame.clone()))?);
        let mut changing = [frame, RgbaImage::new(1280, 720)].into_iter();
        assert!(!report(|| Ok(changing.next().unwrap()))?);
        Ok(())
    }
}
