//! Fit the window into MaaCore's 16:9 coordinate system without stretching.
use anyhow::{Result, ensure};
use image::{
    Rgba, RgbaImage,
    imageops::{self, FilterType},
};

pub const WIDTH: u32 = 1280;
pub const HEIGHT: u32 = 720;

pub struct Viewport {
    source: (u32, u32),
    fitted: (u32, u32),
    offset: (u32, u32),
}

impl Viewport {
    pub fn new((w, h): (u32, u32)) -> Self {
        let scale = (WIDTH as f64 / w as f64).min(HEIGHT as f64 / h as f64);
        let fit = |n| ((n as f64 * scale).round_ties_even() as u32).max(1);
        let fitted = (fit(w), fit(h));
        Self {
            source: (w, h),
            fitted,
            offset: ((WIDTH - fitted.0) / 2, (HEIGHT - fitted.1) / 2),
        }
    }

    pub fn render(&self, frame: RgbaImage) -> Result<RgbaImage> {
        ensure!(frame.dimensions() == self.source, "window size changed");
        if self.source == (WIDTH, HEIGHT) {
            return Ok(frame);
        }
        let (w, h) = self.fitted;
        let fit = imageops::resize(&frame, w, h, FilterType::Triangle);
        if self.fitted == (WIDTH, HEIGHT) {
            return Ok(fit);
        }
        let mut out = RgbaImage::from_pixel(WIDTH, HEIGHT, Rgba([0, 0, 0, 255]));
        imageops::replace(&mut out, &fit, self.offset.0.into(), self.offset.1.into());
        Ok(out)
    }

    pub fn point(&self, x: u32, y: u32) -> Result<(i32, i32)> {
        let (ox, oy) = self.offset;
        let (w, h) = self.fitted;
        ensure!(
            (ox..ox + w).contains(&x) && (oy..oy + h).contains(&y),
            "touch in window padding"
        );
        let map = |v, n, m| (((2u32 * v + 1) * n) / (2u32 * m)) as i32;
        Ok((map(x - ox, self.source.0, w), map(y - oy, self.source.1, h)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_pillarbox_and_maps_pixel_centers() {
        let view = Viewport::new((960, 600));
        assert!(view.point(63, 20).is_err());
        assert_eq!(view.point(64, 0).unwrap(), (0, 0));
        assert_eq!(view.point(1215, 719).unwrap(), (959, 599));
        assert!(view.point(1216, 200).is_err());
        let view = Viewport::new((2560, 1440));
        assert_eq!(view.point(1279, 719).unwrap(), (2559, 1439));
        assert!(view.point(1280, 719).is_err());
    }
    #[test]
    fn pads_black_and_rejects_resize() {
        let view = Viewport::new((320, 120));
        assert!(view.render(RgbaImage::new(321, 120)).is_err());
        let img = view
            .render(RgbaImage::from_pixel(320, 120, Rgba([1, 2, 3, 255])))
            .unwrap();
        assert_eq!(img.dimensions(), (1280, 720));
        assert_eq!(img.get_pixel(400, 119).0, [0, 0, 0, 255]);
        assert_eq!(img.get_pixel(400, 120).0, [1, 2, 3, 255]);
        assert!(view.point(1, 600).is_err());
    }
}
