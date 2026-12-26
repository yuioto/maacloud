//! Only a locally configured game can be started. It outlives individual jobs.
use anyhow::{Context, Result, ensure};
use game_launcher::{Profile, Session};
use serde_json::{Value, json};
use std::path::Path;

pub(super) struct Game {
    profile: Profile,
    backend: String,
    pinned: bool,
    session: Session,
}

impl Game {
    pub fn load(dir: &Path, cfg: &mut Value) -> Result<Option<Self>> {
        let Some(path) = cfg.get("game_profile") else {
            return Ok(None);
        };
        let name = path
            .as_str()
            .filter(|s| !s.is_empty())
            .context("invalid game_profile")?;
        let mut profile = Profile::read(dir.join(name)).context("invalid local game profile")?;
        let backends = [("maa", "maa_backend"), ("project", "backend")]
            .into_iter()
            .filter(|(engine, _)| cfg[*engine].is_string())
            .map(|(_, key)| cfg[key].as_str().unwrap_or_default())
            .collect::<Vec<_>>();
        let backend = *backends
            .first()
            .context("game_profile requires a local engine")?;
        ensure!(
            matches!(backend, "rrwl" | "x11") && backends.iter().all(|b| *b == backend),
            "game_profile requires all engines to use the same rrwl or X11 window"
        );
        let backend = backend.to_owned();
        if backend == "x11" {
            let x = &cfg["x11"];
            ensure!(
                x["input"] == true && x.get("pid").is_none() && x.get("id").is_none(),
                "X11 automatic launch requires input enabled and a window title. Leave the PID and window ID unset"
            );
            ensure!(
                !profile.env.contains_key("DISPLAY") && !profile.env.contains_key("XAUTHORITY"),
                "X11 automatic launch must use DISPLAY and XAUTHORITY from the node"
            );
        } else {
            let socket = cfg["socket"]
                .as_str()
                .filter(|s| !s.is_empty())
                .context("Automatic launch requires an rrwl control socket")?;
            let socket = std::path::absolute(dir.join(socket))?;
            profile.env.insert(
                "RRWL_SOCKET".into(),
                socket.to_str().context("invalid socket")?.into(),
            );
            cfg["socket"] = json!(socket);
            ensure!(
                cfg.get("window")
                    .is_none_or(|v| v.as_u64().is_some_and(|id| id > 0)),
                "invalid rrwl window"
            );
        }
        if cfg.get("wait_ready_seconds").is_none() {
            cfg["wait_ready_seconds"] = 60.into();
        }
        ensure!(cfg["wait_ready_seconds"] != 0, "Automatic launch requires a window readiness timeout");
        for key in ["maa", "maa_resource_root", "framework_dir"] {
            if let Some(path) = cfg[key].as_str() {
                cfg[key] = json!(std::path::absolute(dir.join(path))?);
            }
        }
        Ok(Some(Self {
            profile,
            backend,
            pinned: cfg.get("window").is_some(),
            session: Session::default(),
        }))
    }

    pub fn reap(&mut self) -> Result<()> {
        self.session.try_wait()?;
        Ok(())
    }

    pub fn ensure(&mut self, cfg: &mut Value, job: &Value) -> Result<()> {
        match job["engine"].as_str() {
            Some("maafw") => crate::native::preflight_game(cfg, job)?,
            Some("maa") => {
                let dir = Path::new(cfg["maa"].as_str().context("missing MaaCore directory")?);
                ensure!(
                    dir.join(libloading::library_filename("MaaCore")).is_file(),
                    "MaaCore missing"
                );
            }
            _ => return Ok(()),
        }
        self.session.ensure(&self.profile, || {
            crate::native::game_present(cfg, &self.backend, self.pinned)
        })?;
        Ok(())
    }
}
