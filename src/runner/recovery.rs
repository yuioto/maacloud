//! Optional visual handoff for one failed job. No remote coordinates.
use crate::{
    identity::{encode, field, random, valid},
    native::display::Display,
};
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use image::{DynamicImage, ImageFormat, RgbaImage, imageops};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Cursor,
    path::Path,
    time::{Duration, Instant},
};

#[derive(Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    roles: Vec<String>,
    backend: String,
    size: [u32; 2],
    crop: [u32; 4],
    #[serde(default)]
    buttons: BTreeMap<String, [u32; 2]>,
    expected: Option<String>,
}

struct Observation {
    id: String,
    role: String,
    token: String,
    window: String,
    taken: Instant,
    pixels: [u8; 32],
}

pub(super) struct Recovery {
    policy: Policy,
    expected: Option<[u8; 32]>,
    frame: Option<Observation>,
}

fn digest(image: &RgbaImage) -> [u8; 32] {
    Sha256::digest(image.as_raw()).into()
}

fn image_data(frame: RgbaImage) -> Result<String> {
    let mut out = Cursor::new(Vec::new());
    let image = DynamicImage::ImageRgba8(frame);
    let small = if image.width() > 512 || image.height() > 320 {
        image.thumbnail(512, 320)
    } else {
        image
    };
    DynamicImage::ImageRgb8(small.to_rgb8()).write_to(&mut out, ImageFormat::Png)?;
    ensure!(out.get_ref().len() < 600_000, "oversized screen crop");
    Ok(STANDARD.encode(out.into_inner()))
}

impl Recovery {
    pub(super) fn observed(&self, role: &str, id: &str) -> bool {
        self.frame.as_ref().is_some_and(|frame| {
            frame.id == id && frame.role == role && frame.taken.elapsed() < Duration::from_secs(30)
        })
    }

    // A sleeping worker may restart with a different device, target list or
    // reference image. Do not apply new permissions to a previous failure.
    pub(super) fn binding(&self, cfg: &Value) -> Result<[u8; 32]> {
        let data = serde_json::to_vec(&(cfg, &self.policy, &self.expected))?;
        Ok(Sha256::digest(data).into())
    }

    pub(super) fn take(dir: &Path, cfg: &mut Value) -> Result<Option<Self>> {
        let Some(raw) = cfg.as_object_mut().and_then(|c| c.remove("recovery")) else {
            return Ok(None);
        };
        let p: Policy = serde_json::from_value(raw)?;
        ensure!(
            !p.roles.is_empty()
                && p.roles
                    .iter()
                    .all(|r| matches!(r.as_str(), "assistant" | "responder" | "local")),
            "invalid recovery roles"
        );
        ensure!(
            matches!(p.backend.as_str(), "adb" | "x11" | "rrwl"),
            "invalid recovery backend"
        );
        let [x, y, w, h] = p.crop;
        let [width, height] = p.size;
        ensure!(
            (1..=8192).contains(&width)
                && (1..=8192).contains(&height)
                && w > 0
                && h > 0
                && w <= width
                && h <= height
                && x <= width - w
                && y <= height - h,
            "invalid recovery crop"
        );
        ensure!(
            p.buttons.len() <= 8
                && p.buttons
                    .iter()
                    .all(|(name, [bx, by])| valid(name) && *bx < w && *by < h),
            "invalid recovery buttons"
        );
        let expected = if let Some(path) = &p.expected {
            let image = image::open(dir.join(path))?.into_rgba8();
            ensure!(
                image.dimensions() == (w, h),
                "expected image must match the crop dimensions"
            );
            Some(digest(&image))
        } else {
            None
        };
        Ok(Some(Self {
            policy: p,
            expected,
            frame: None,
        }))
    }

    pub(super) fn permits(&self, role: &str, event: &Value, cfg: &Value) -> bool {
        let backend = match event["engine"].as_str() {
            Some("maa") => cfg["maa_backend"].as_str(),
            Some("maafw") => cfg["backend"].as_str(),
            _ => None,
        };
        self.policy.roles.iter().any(|r| r == role)
            && backend == Some(&self.policy.backend)
            && matches!(event["kind"].as_str(), Some("failed" | "stalled"))
            && matches!(
                event["phase"].as_str(),
                Some("startup" | "recognition" | "task" | "rewards" | "pipeline")
            )
    }

    fn capture(&self, display: &mut Display) -> Result<RgbaImage> {
        let screen = display.capture()?;
        let [width, height] = self.policy.size;
        ensure!(
            screen.dimensions() == (width, height),
            "display size changed"
        );
        let [x, y, w, h] = self.policy.crop;
        Ok(imageops::crop_imm(&screen, x, y, w, h).to_image())
    }

    pub(super) fn observe(&mut self, cfg: &Value, role: &str, id: &str) -> Result<Value> {
        let mut display = Display::open(cfg, &self.policy.backend)?;
        let image = self.capture(&mut display)?;
        let pixels = digest(&image);
        let token = encode(random::<16>()?);
        let [_, _, w, h] = self.policy.crop;
        let ready = self.expected == Some(pixels);
        let data = json!({
            "id":id,"frame":token,"size":[w,h],"image":image_data(image)?,
            "buttons":if ready {json!({})}else{json!(self.policy.buttons)},"expected":ready
        });
        self.frame = Some(Observation {
            id: id.into(),
            role: role.into(),
            token,
            window: display.name(),
            taken: Instant::now(),
            pixels,
        });
        Ok(data)
    }

    // Hold the same display (and the rrwl input guard) across revalidation,
    // durable claim and the single tap. A changed crop requires a new look.
    pub(super) fn apply(
        &mut self,
        cfg: &Value,
        role: &str,
        req: &Value,
        claim: impl FnOnce() -> Result<()>,
    ) -> Result<Value> {
        let id = field(req, "id")?;
        let token = field(req, "frame")?;
        let [bx, by] = *self
            .policy
            .buttons
            .get(field(req, "button")?)
            .context("unauthorized button")?;
        let frame = self.frame.as_ref().context("no observation")?;
        ensure!(
            frame.id == id
                && frame.role == role
                && frame.token == token
                && self.expected != Some(frame.pixels),
            "wrong observation"
        );
        let frame = self.frame.take().unwrap();
        let mut display = Display::open(cfg, &self.policy.backend)?;
        display.guard_input()?;
        ensure!(
            display.name() == frame.window
                && digest(&self.capture(&mut display)?) == frame.pixels
                && frame.taken.elapsed() < Duration::from_secs(30),
            "stale observation"
        );
        let [x, y, _, _] = self.policy.crop;
        claim()?;
        display.motion((x + bx) as i32, (y + by) as i32)?;
        display.press("button", 272, true)?;
        display.press("button", 272, false)?;
        std::thread::sleep(Duration::from_millis(500));
        let after = self.capture(&mut display)?;
        let pixels = digest(&after);
        let outcome = if self.expected == Some(pixels) {
            "verified"
        } else if pixels == frame.pixels {
            "unchanged"
        } else {
            "changed"
        };
        Ok(json!({"outcome":outcome,"image":image_data(after)?}))
    }
}

impl super::Runner {
    pub(crate) fn awaiting_recovery(&self) -> bool {
        self.recovery
            .as_ref()
            .and_then(|r| r.frame.as_ref())
            .is_some_and(|frame| frame.taken.elapsed() < Duration::from_secs(30))
    }

    pub(crate) fn invalidate_observation(&mut self) {
        if let Some(recovery) = &mut self.recovery {
            recovery.frame = None;
        }
    }

    pub(super) fn handoff(&mut self, role: &str, req: &Value, apply: bool) -> Result<Value> {
        let id = field(req, "id")?;
        let event = self.incident(role)?;
        ensure!(
            event["id"] == id && event["visual"] == true,
            "no active visual handoff"
        );
        let policy = self.recovery.as_mut().context("visual handoff disabled")?;
        let mut cfg = self.cfg.clone();
        for key in ["socket", "adb"] {
            if let Some(name) = cfg[key].as_str()
                && (key == "socket" || name.contains('/'))
            {
                cfg[key] = json!(self.dir.join(name));
            }
        }
        if !apply {
            let n = self.db.execute(
                "UPDATE handoffs SET looks=looks+1 WHERE id=? AND looks<3",
                [id],
            )?;
            ensure!(n == 1, "observation budget exhausted");
            let mut result = policy.observe(&cfg, role, id)?;
            if role != "assistant" || self.assistant.allow_response {
                result["reviews"] = json!(super::VISUAL_REVIEWS);
            }
            return Ok(result);
        }
        let button = field(req, "button")?;
        let result=policy.apply(&cfg,role,req,|| {
            let tx=self.db.transaction()?;
            let n=tx.execute("UPDATE incidents SET actor=?,decision='recover',decided=unixepoch()
                WHERE id=? AND reviewed IS NULL AND decision IS NULL AND unixepoch()-raised BETWEEN 0 AND 300",[role,id])?;
            ensure!(n==1,"incident changed");
            let n=tx.execute("UPDATE handoffs SET button=?,outcome='unknown' WHERE id=? AND button IS NULL",[button,id])?;
            ensure!(n==1,"handoff already consumed");
            tx.commit()?;
            Ok(())
        })?;
        self.db.execute(
            "UPDATE handoffs SET outcome=? WHERE id=?",
            [field(&result, "outcome")?, id],
        )?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::Runner;

    #[test]
    fn suggested_causes_require_the_same_role_and_a_recent_visual_handoff() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let mut runner = Runner::load(
            temp.path(),
            json!({
                "backend":"adb","serial":"fixture","assistant":{"allow_response":true},
                "recovery":{"roles":["assistant","responder"],"backend":"adb",
                    "size":[1280,720],"crop":[100,100,8,8]}
            }),
        )?;
        runner.db.execute_batch(
            "
            INSERT INTO runs(id,engine,state,started) VALUES ('r','maafw','running',unixepoch());
            UPDATE runs SET state='failed' WHERE id='r';
            UPDATE incidents SET phase='pipeline' WHERE id='r';",
        )?;
        let binding = runner.recovery.as_ref().unwrap().binding(&runner.cfg)?;
        runner.db.execute(
            "INSERT INTO handoffs(id,looks,binding) VALUES('r',1,?)",
            [binding],
        )?;
        let request = json!({"action":"respond","id":"r","decision":"review_login"});
        assert!(runner.delegated("assistant", &request).is_err());
        let observation = |seconds| Observation {
            id: "r".into(),
            role: "assistant".into(),
            token: "fixture".into(),
            window: "adb".into(),
            taken: Instant::now() - Duration::from_secs(seconds),
            pixels: [0; 32],
        };
        runner.recovery.as_mut().unwrap().frame = Some(observation(31));
        assert!(runner.delegated("assistant", &request).is_err());
        runner.recovery.as_mut().unwrap().frame = Some(observation(0));
        assert!(runner.delegated("responder", &request).is_err());
        assert!(runner.respond("assistant", "r", "review_invented").is_err());
        assert!(runner.awaiting_recovery());
        runner.delegated("assistant", &request)?;
        assert!(!runner.awaiting_recovery());
        assert!(!runner.needs_response()?);
        assert!(runner.delegated("assistant", &request).is_err());
        let row = runner.execute(&json!({"action":"status"}))?["incidents"][0].take();
        assert_eq!(row["decision"], "review_login");
        assert_eq!(row["actor"], "assistant");
        assert!(row["outcome"].is_null());
        Ok(())
    }
}
