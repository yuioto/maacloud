//! A synthetic first-episode map, selection, squad and settlement.
//! Every transition is driven by input from the real PlayTools client.
use super::*;
use std::io::Read;

fn numbers(screen: &mut RgbaImage, x: i64, y: i64, text: &str, scale: u32) {
    let mut tile = RgbaImage::from_pixel(text.len() as u32 * 6, 7, Rgba([24, 24, 24, 255]));
    for (offset, c) in text.bytes().enumerate() {
        let glyph = match c {
            b'0' => [14, 17, 17, 17, 17, 17, 14],
            b'1' => [4, 12, 4, 4, 4, 4, 14],
            b'6' => [14, 16, 16, 30, 17, 17, 14],
            b'7' => [31, 1, 2, 4, 4, 8, 8],
            b'-' => [0, 0, 0, 31, 0, 0, 0],
            b'/' => [1, 2, 2, 4, 8, 8, 16],
            _ => unreachable!(),
        };
        for (row, bits) in glyph.into_iter().enumerate() {
            for col in 0..5 {
                if bits & (16 >> col) != 0 {
                    tile.put_pixel(offset as u32 * 6 + col, row as u32, Rgba([255; 4]));
                }
            }
        }
    }
    let tile = imageops::resize(
        &tile,
        tile.width() * scale,
        tile.height() * scale,
        imageops::FilterType::CatmullRom,
    );
    imageops::replace(screen, &tile, x, y);
}

pub(super) struct Battle {
    screens: [RgbaImage; 5],
    step: usize,
    phase: u8,
    stale: bool,
    shown: bool,
}

impl Battle {
    pub(super) fn new(root: &Path) -> Result<Self> {
        let templates = root.join("resource/template");
        let tile = |name: &str| -> Result<_> {
            Ok(image::open(templates.join(format!("Battle/{name}.png")))?.to_rgba8())
        };
        let empty = || RgbaImage::from_pixel(1280, 720, Rgba([24, 24, 24, 255]));
        let mut map = empty();
        numbers(&mut map, 448, 205, "1-7", 4);
        let mut off = empty();
        let proxy = tile("UsePrts/UsePrts")?;
        imageops::replace(&mut off, &proxy, 1124, 570);
        // Keep the action label, replacing the template's unrelated -15 cost.
        let start = tile("StartButton/StartButton1")?;
        let label = imageops::crop_imm(&start, 0, 0, start.width(), 48).to_image();
        imageops::replace(&mut off, &label, 1035, 620);
        imageops::replace(&mut off, &tile("Sanity/StageSanityCost")?, 1135, 674);
        numbers(&mut off, 1140, 27, "100/100", 3);
        numbers(&mut off, 1180, 678, "-6", 2);
        let mut on = off.clone();
        imageops::replace(&mut on, &tile("UsePrts/UsePrtsSuccess")?, 1040, 557);
        imageops::replace(&mut on, &tile("Series/FightSeries-Icon")?, 968, 582);
        numbers(&mut on, 995, 580, "1", 3);
        let mut squad = empty();
        imageops::replace(&mut squad, &tile("StartButton/StartButton2")?, 1056, 370);

        let mut result = empty();
        imageops::replace(&mut result, &tile("BattleFlag/EndOfAction")?, 3, 292);
        imageops::replace(
            &mut result,
            &tile("StageDrops/StageDrops-Stars-3")?,
            80,
            296,
        );
        numbers(&mut result, 172, 72, "1-7", 4);
        let label = imageops::resize(&proxy, 85, 28, imageops::FilterType::Triangle);
        imageops::replace(&mut result, &label, 100, 379);
        numbers(&mut result, 187, 382, "1", 3);

        // One ordinary Orirock Cube drop with a translucent quantity label.
        let mut ore = image::open(templates.join("items/30012.png"))?.to_rgba8();
        for (x, y, p) in ore.enumerate_pixels_mut() {
            if (32..94).contains(&x) && (73..99).contains(&y) {
                for c in &mut p.0[..3] {
                    *c = (*c as f32 * 0.41) as u8;
                }
            }
        }
        imageops::replace(&mut result, &ore, 166, 520);
        numbers(&mut result, 218, 597, "1", 2);
        for x in 150..=288 {
            result.put_pixel(x, 636, Rgba([255; 4]));
            result.put_pixel(x, 637, Rgba([255; 4]));
        }
        imageops::replace(
            &mut result,
            &tile("StageDrops/StageDrops-DropType-Normal")?,
            180,
            641,
        );
        Ok(Self {
            screens: [map, off, on, squad, result],
            step: 0,
            phase: 0,
            stale: true,
            shown: false,
        })
    }

    pub(super) fn capture(&mut self) -> &[u8] {
        // A click alone is not proof of activation. Delay the visible mark
        // for one capture, with the blue start button present throughout.
        if self.step == 2 && std::mem::take(&mut self.stale) {
            return &self.screens[1];
        }
        self.shown = true;
        &self.screens[if self.step == 5 { 1 } else { self.step }]
    }

    pub(super) fn input(&mut self, data: &str) -> Result<()> {
        let Some(&(x, y, w, h)) = [
            (425, 190, 120, 60),   // 1-7
            (1098, 558, 171, 63),  // proxy
            (1010, 625, 260, 61),  // blue start
            (1056, 370, 135, 280), // squad confirmation
            (1000, 20, 270, 50),   // exit settlement
        ]
        .get(self.step) else {
            bail!("unexpected repeat input")
        };
        ensure!(
            self.shown,
            "input before confirmation at step {}",
            self.step
        );
        match (
            self.phase,
            data.split_ascii_whitespace().collect::<Vec<_>>().as_slice(),
        ) {
            (0 | 2, ["motion", px, py]) => {
                ensure!(
                    (x..=x + w).contains(&px.parse::<i32>()?)
                        && (y..=y + h).contains(&py.parse::<i32>()?),
                    "wrong target at step {}: {data}",
                    self.step
                );
            }
            (1, ["button", "272", "down"]) => {}
            (3, ["button", "272", "up"]) => {
                self.step += 1;
                self.shown = false;
            }
            _ => bail!("unexpected input sequence"),
        }
        self.phase = (self.phase + 1) % 4;
        Ok(())
    }

    pub(super) fn finish(self, child: &mut Child) -> Result<()> {
        let mut output = String::new();
        child.stdout.take().unwrap().read_to_string(&mut output)?;
        ensure!(
            self.step == 5 && self.shown,
            "did not exit exactly one settlement"
        );
        let events: Vec<_> = output
            .lines()
            .filter_map(|line| line.strip_prefix("MaaCore Fight "))
            .collect();
        assert_eq!(
            events,
            [
                "started",
                "clicked Auto-Deploy",
                "detected the Auto-Deploy check mark",
                "Sanity before battle 100/100",
                "battles completed in this batch 1",
                "completed"
            ]
        );
        Ok(())
    }
}
