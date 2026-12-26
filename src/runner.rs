//! Each job runs in a dedicated process group. Only local profiles choose programs.
mod active;
mod delegated;
mod game;
mod incidents;
mod recovery;
use crate::identity::{encode, field, random};
use crate::native::progress::Track;
use active::Active;
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

pub struct Worker {
    child: Option<Child>,
    timer: Option<(std::time::Instant, File)>,
    _pc_scratch: Option<tempfile::TempDir>,
    pub id: String,
}
impl Worker {
    pub fn launch(dir: &Path, cfg: &Value, job: &Value) -> Result<Self> {
        Self::tracked(dir, cfg, job, None)
    }
    fn tracked(dir: &Path, cfg: &Value, job: &Value, progress: Option<&Track>) -> Result<Self> {
        let id = encode(random::<16>()?);
        let file = File::create_new(dir.join(format!("{id}.log")))?;
        if job["engine"] == "mock" && job["action"] == "start" {
            let seconds = job["seconds"].as_f64().unwrap_or(1.);
            ensure!((0.0..=300.).contains(&seconds), "duration must be 0–300");
            writeln!(&file, "started {id}")?;
            return Ok(Self {
                child: None,
                _pc_scratch: None,
                timer: Some((
                    std::time::Instant::now() + Duration::from_secs_f64(seconds),
                    file,
                )),
                id,
            });
        }
        // An atomic upgrade can unlink the old binary. Keep each worker on
        // the same private protocol and code as its running supervisor.
        #[cfg(target_os = "linux")]
        let mut command = Command::new("/proc/self/exe");
        #[cfg(not(target_os = "linux"))]
        let mut command = Command::new(std::env::current_exe()?);
        // A timed-out or cancelled child cannot run its cleanup hooks.
        // Keep ownership in the supervisor until the worker has exited.
        let scratch = if job["engine"] == "maa"
            && matches!(cfg["maa_backend"].as_str(), Some("rrwl" | "x11"))
        {
            let temp = tempfile::Builder::new().prefix(".pc-").tempdir_in(dir)?;
            command.env("MAACLOUD_PC_TMP", temp.path().canonicalize()?);
            Some(temp)
        } else {
            None
        };

        command
            .arg("__worker")
            .env_remove("MAACLOUD_MODEL_TOKEN")
            .arg(std::process::id().to_string())
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(file.try_clone()?)
            .stderr(file);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut worker = Self {
            child: Some(command.spawn()?),
            timer: None,
            _pc_scratch: scratch,
            id,
        };
        worker
            .child
            .as_mut()
            .unwrap()
            .stdin
            .take()
            .unwrap()
            .write_all(&serde_json::to_vec(
                &json!({"local":cfg,"job":job,"id":worker.id,"progress":progress.map(Track::path)}),
            )?)?;
        Ok(worker)
    }
    pub fn done(&mut self) -> Result<Option<bool>> {
        if let Some((until, file)) = &mut self.timer {
            if *until > std::time::Instant::now() {
                return Ok(None);
            }
            writeln!(file, "finished")?;
            self.timer = None;
        }
        match &mut self.child {
            Some(child) => Ok(child.try_wait()?.map(|s| s.success())),
            None => Ok(Some(true)),
        }
    }
    pub fn stop(&mut self) -> Result<()> {
        if let Some((_, mut file)) = self.timer.take() {
            writeln!(file, "stopped")?;
            return Ok(());
        }
        if self.done()?.is_some() {
            return Ok(());
        }
        #[cfg(unix)]
        {
            use rustix::process::{Pid, Signal, kill_process_group};
            if let Some(pid) = Pid::from_raw(self.child.as_ref().unwrap().id() as i32) {
                let _ = kill_process_group(pid, Signal::TERM);
                for _ in 0..20 {
                    if self.done()?.is_some() {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = kill_process_group(pid, Signal::KILL);
            }
        }
        let child = self.child.as_mut().unwrap();
        child.kill()?;
        child.wait()?;
        Ok(())
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

// A visual diagnosis is an unverified suggestion for the operator. These
// decisions flag the incident for review and never dispatch a device action.
pub(crate) const VISUAL_REVIEWS: &[&str] = &[
    "review_network",
    "review_login",
    "review_update",
    "review_maintenance",
    "review_dialog",
];

pub struct Runner {
    pub dir: PathBuf,
    pub cfg: Value,
    pub(crate) session: Option<(Worker, bool)>,
    running: Option<Active>,
    progress: Option<Track>,
    game: Option<game::Game>,
    assistant: delegated::Assistant,
    recovery: Option<recovery::Recovery>,
    pub(crate) db: rusqlite::Connection,
}
/// A bounded display name only. Keep task options out of historical summaries.
pub(crate) fn job_label(job: &Value) -> String {
    let engine = job["engine"].as_str().unwrap_or_default();
    let name = match engine {
        "inspect" => job["target"].as_str(),
        "maafw" if job["preset"].is_string() => job["preset"].as_str(),
        "maa" => job["tasks"][0]["type"].as_str(),
        _ => job["tasks"][0]["name"].as_str(),
    };
    let mut label = engine.to_owned();
    if let Some(name) = name {
        label.push_str(" · ");
        label.extend(name.chars().filter(|c| !c.is_control()).take(64));
        if let Some(tasks) = job["tasks"].as_array()
            && tasks.len() > 1
        {
            label.push_str(&format!(" +{}", tasks.len() - 1));
        }
    }
    label
}

impl Runner {
    pub fn load(dir: &Path, mut cfg: Value) -> Result<Self> {
        ensure!(cfg.is_object(), "local.json must be an object");
        if let Some(limit) = cfg.get("stall_seconds") {
            ensure!(
                limit.as_u64().is_some_and(|n| (1..=86400).contains(&n)),
                "stall_seconds must be 1 to 86400"
            );
        }
        // Match the worker's node-local working directory during PI preflight.
        if let Some(project) = cfg["project"].as_str() {
            cfg["project"] = json!(std::path::absolute(dir.join(project))?);
        }
        if cfg.get("maa_backend").is_none() {
            cfg["maa_backend"] = "adb".into();
        }
        ensure!(
            matches!(cfg["maa_backend"].as_str(), Some("adb" | "x11" | "rrwl")),
            "maa_backend must be adb, x11 or rrwl"
        );
        ensure!(
            cfg.get("maa_pc_guard").is_none_or(Value::is_boolean),
            "maa_pc_guard must be a boolean"
        );
        if cfg["maa_backend"] == "x11" || cfg["backend"] == "x11" || cfg["video"] == "x11" {
            let spec = &cfg["x11"];
            ensure!(
                spec["title"].as_str().is_some_and(|s| !s.trim().is_empty()),
                "Set x11.title to the full window title in local.json on the node"
            );
            ensure!(
                ["id", "pid"]
                    .iter()
                    .all(|key| spec.get(*key).is_none_or(|v| v
                        .as_u64()
                        .is_some_and(|n| (1..=u32::MAX as u64).contains(&n))))
                    && spec.get("class").is_none_or(Value::is_string)
                    && spec.get("input").is_none_or(Value::is_boolean),
                "Invalid x11 configuration"
            );
        }
        if let Some(wait) = cfg.get("wait_ready_seconds") {
            ensure!(
                wait.as_u64().is_some_and(|v| v <= 600),
                "wait_ready_seconds must be an integer from 0 to 600"
            );
        }
        if cfg["maa"].is_string() {
            if cfg.get("maa_tasks").is_none() {
                cfg["maa_tasks"] = json!([
                    "Fight",
                    "StartUp",
                    "Recruit",
                    "Infrast",
                    "Mall",
                    "Award",
                    "Roguelike",
                    "Reclamation"
                ]);
            }
            ensure!(
                cfg["maa_tasks"].as_array().is_some_and(|a| a
                    .iter()
                    .all(|s| s.as_str().is_some_and(|name| !name.is_empty()))),
                "maa_tasks must contain task names"
            );
        }
        let assistant = delegated::Assistant::take(&mut cfg)?;
        let recovery = recovery::Recovery::take(dir, &mut cfg)?;
        let game = game::Game::load(dir, &mut cfg)?;
        fs::create_dir_all(dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
        }
        let db = rusqlite::Connection::open(dir.join("jobs.sqlite"))?;
        let version: i64 = db.query_one("PRAGMA user_version", [], |row| row.get(0))?;
        ensure!(version <= 2, "jobs database needs a newer agent");
        db.execute_batch("PRAGMA journal_mode=WAL;
        CREATE TABLE IF NOT EXISTS templates(name TEXT PRIMARY KEY,job TEXT NOT NULL,label TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS schedules(id TEXT PRIMARY KEY,next INTEGER,every INTEGER,remaining INTEGER,job TEXT,last TEXT);
        CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY,engine TEXT,state TEXT,started INTEGER,ended INTEGER);")?;
        if version == 0 {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                ALTER TABLE runs ADD COLUMN label TEXT;
                ALTER TABLE schedules ADD COLUMN label TEXT;
                PRAGMA user_version=1;
                COMMIT;",
            )?;
        }
        if version < 2 {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                ALTER TABLE schedules ADD COLUMN paused INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE schedules ADD COLUMN grace INTEGER NOT NULL DEFAULT 60;
                PRAGMA user_version=2;
                COMMIT;",
            )?;
        }
        incidents::install(&db)?;
        // An interrupted run might already have changed the game state.
        db.execute_batch(
            "BEGIN IMMEDIATE;
            UPDATE schedules SET paused=1 WHERE remaining>0 AND
               (last='claimed' OR last IN (SELECT id FROM runs WHERE state='running'));
            UPDATE schedules SET last='interrupted' WHERE last='claimed';
            UPDATE runs SET state='unknown' WHERE state='running';
            COMMIT;",
        )?;
        let runner = Self {
            dir: dir.canonicalize()?,
            cfg,
            assistant,
            recovery,
            session: None,
            running: None,
            progress: None,
            game,
            db,
        };
        runner.prepare_assistant()?;
        runner.check_probe()?;
        Ok(runner)
    }
    pub fn busy(&self) -> bool {
        self.running.is_some() || matches!(self.session, Some((_, true)))
    }
    pub fn tick(&mut self) -> Result<()> {
        if let Some(game) = &mut self.game {
            game.reap()?;
        }
        if let Some((worker, _)) = &mut self.session
            && worker.done()?.is_some()
        {
            self.session = None;
        }
        if let Some(w) = &mut self.running {
            if let Some(state) = w.poll(false)? {
                self.finish(state)?;
            } else if self.progress.as_mut().is_some_and(Track::refresh)
                && let Some(state) = w.poll(true)?
            {
                self.finish(if state == "cancelled" {
                    "stalled"
                } else {
                    state
                })?;
            }
        }
        Ok(())
    }
    fn finish(&mut self, state: &str) -> Result<()> {
        if let Some(w) = &self.running {
            let tx = self.db.transaction()?;
            tx.execute(
                "UPDATE runs SET state=?,ended=unixepoch() WHERE id=?",
                [state, &w.id],
            )?;
            if let Some(progress) = &mut self.progress {
                progress.refresh();
                tx.execute(
                    "UPDATE incidents SET phase=? WHERE id=?",
                    [progress.phase(), &w.id],
                )?;
                if matches!(state, "failed" | "stalled")
                    && let Some(policy) = &self.recovery
                {
                    tx.execute(
                        "INSERT INTO handoffs(id,looks,binding)
                         SELECT id,0,? FROM incidents WHERE id=?",
                        rusqlite::params![policy.binding(&self.cfg)?, w.id],
                    )?;
                }
            }
            if matches!(state, "timed_out" | "stalled") {
                tx.execute(
                    "UPDATE schedules SET paused=1 WHERE last=? AND remaining>0",
                    [&w.id],
                )?;
            }
            tx.commit()?;
        }
        self.running = None;
        self.progress = None;
        Ok(())
    }
    fn catalog(&self, job: Option<&Value>) -> Result<Value> {
        ensure!(
            self.cfg["project"].is_string(),
            "No local PI project configured"
        );
        crate::native::pi::catalog(&self.cfg, job)
    }
    pub(crate) fn validate_job(&self, req: &Value, check_device: bool) -> Result<Option<Duration>> {
        ensure!(req["action"] == "start", "expected start");
        let mut limit = None;
        for value in [self.cfg.get("max_run_seconds"), req.get("timeout")]
            .into_iter()
            .flatten()
        {
            let seconds = value
                .as_u64()
                .filter(|n| (1..=366 * 86400).contains(n))
                .ok_or_else(|| {
                    anyhow::anyhow!(
                        "Set the task timeout in whole seconds, from 1 second to 366 days"
                    )
                })?;
            limit = Some(seconds.min(limit.unwrap_or(seconds)));
        }
        let timeout = limit.map(Duration::from_secs);
        let engine = field(req, "engine")?;
        let inspect = engine == "inspect";
        let target = if inspect {
            field(req, "target")?
        } else {
            engine
        };
        match target {
            "adb" if inspect => ensure!(
                self.cfg["serial"].as_str().is_some_and(|s| !s.is_empty()),
                "Set the ADB serial in local.json on the node first"
            ),
            "rrwl" if inspect => ensure!(self.uses_rrwl(), "rrwl is disabled on this node"),
            "maa" => ensure!(
                self.cfg["maa"].is_string(),
                "MaaCore installation directory is not set"
            ),
            "maa_window" if inspect => ensure!(
                self.cfg["maa"].is_string() && self.cfg["maa_backend"] != "adb",
                "The classic MAA window backend is disabled on this node"
            ),
            "maafw" => ensure!(
                self.cfg["project"].is_string() && self.cfg["controller"].is_string(),
                "PI project or controller is not set"
            ),
            "mock" if !inspect => {
                ensure!(
                    req.get("seconds")
                        .is_none_or(|v| v.as_f64().is_some_and(|n| (0.0..=300.).contains(&n))),
                    "Mock task duration must be between 0 and 300 seconds"
                );
                return Ok(timeout);
            }
            _ => anyhow::bail!("unknown engine"),
        }
        if !inspect {
            if let Some(preset) = req.get("preset") {
                ensure!(
                    target == "maafw"
                        && preset.as_str().is_some_and(|s| !s.is_empty())
                        && req.get("tasks").is_none(),
                    "Select a single PI preset on its own"
                );
            } else {
                let tasks = req["tasks"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                    .ok_or_else(|| anyhow::anyhow!("Select a task or preset"))?;
                for task in tasks {
                    let (kind, args) = if target == "maa" {
                        ("type", "params")
                    } else {
                        ("name", "option")
                    };
                    ensure!(
                        !field(task, kind)?.is_empty()
                            && task.get(args).is_none_or(Value::is_object),
                        "Invalid task name or parameter format"
                    );
                    if target == "maa" {
                        ensure!(
                            self.cfg["maa_tasks"]
                                .as_array()
                                .is_some_and(|a| a.contains(&task["type"])),
                            "Node has not authorized this MaaCore task"
                        );
                        if self.cfg["maa_backend"] != "adb" {
                            ensure!(
                                task["type"] != "CloseDown"
                                    && task["params"]
                                        .get("start_game_enabled")
                                        .is_none_or(|v| v == false),
                                "Only the node can configure the launcher in window mode"
                            );
                        }
                    }
                }
            }
            let backend = if target == "maa" {
                "maa_backend"
            } else {
                "backend"
            };
            if check_device && self.cfg[backend] == "x11" {
                ensure!(
                    self.cfg["x11"]["input"] == true,
                    "Node has not authorized X11 input"
                );
            }
            let needs_adb = if target == "maa" {
                self.cfg["maa_backend"] == "adb"
            } else {
                self.catalog(Some(req))?["adb"] == true
            };
            if check_device && needs_adb {
                ensure!(
                    self.cfg["serial"].as_str().is_some_and(|s| !s.is_empty()),
                    "Set the ADB serial in local.json on the node first"
                );
            }
        }
        Ok(timeout)
    }
    fn uses_rrwl(&self) -> bool {
        ["backend", "video", "maa_backend"]
            .iter()
            .any(|k| self.cfg[*k] == "rrwl")
    }
    pub fn execute(&mut self, req: &Value) -> Result<Value> {
        self.tick()?;
        match field(req, "action")? {
            "offer" | "disconnect" => self.session(req),
            "schedule" | "unschedule" | "plans" | "pause" | "resume" | "skip" => self.schedule(req),
            "templates" | "template_save" | "template_get" | "template_delete" => {
                self.template(req)
            }
            "catalog" => self.catalog(None),
            "wake" => Ok(json!({"awake":true})),
            "acknowledge" => self.acknowledge(field(req, "id")?),
            "start" => {
                ensure!(!self.busy(), "instance busy");
                let engine = field(req, "engine")?;
                let timeout = self.validate_job(req, true)?;
                self.invalidate_observation();
                if let Some(game) = &mut self.game {
                    game.ensure(&mut self.cfg, req)?;
                }
                let progress = matches!(engine, "maa" | "maafw")
                    .then(|| Track::new(&self.dir, self.cfg["stall_seconds"].as_u64()))
                    .transpose()?;
                let worker = Worker::tracked(&self.dir, &self.cfg, req, progress.as_ref())?;
                let worker = Active::new(worker, timeout)?;
                self.db.execute(
                    "INSERT INTO runs(id,engine,state,started,label) VALUES(?,?,'running',unixepoch(),?)",
                    rusqlite::params![worker.id, engine, job_label(req)],
                )?;
                let reply = json!({"id":worker.id,"state":"running"});
                self.running = Some(worker);
                self.progress = progress;
                Ok(reply)
            }
            "stop" => {
                if let Some(w) = &mut self.running {
                    ensure!(req["id"] == w.id, "run ID mismatch");
                    if let Some(state) = w.poll(true)? {
                        self.finish(state)?;
                    }
                }
                Ok(json!({"idle":true}))
            }
            "status" => {
                let mut q = self.db.prepare(
                    "SELECT id,engine,state,r.started,ended,label,a.run IS NOT NULL
                              FROM runs r LEFT JOIN assistant_starts a ON a.run=r.id
                              ORDER BY r.rowid DESC LIMIT 30",
                )?;
                let rows = q
                    .query_map([], |r| {
                        Ok(json!({
                            "id":r.get::<_,String>(0)?,
                            "engine":r.get::<_,String>(1)?,
                            "label":r.get::<_,Option<String>>(5)?,
                            "assistant":r.get::<_,bool>(6)?,
                            "state":r.get::<_,String>(2)?,
                            "started":r.get::<_,i64>(3)?,
                            "ended":r.get::<_,Option<i64>>(4)?
                        }))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(json!({
                    "plans":self.schedule(&json!({"action":"plans"}))?,
                    "templates":self.templates()?,
                    "incidents":self.incident_history()?,
                    "runs":rows,"busy":self.busy(),
                    "session_id":self.session.as_ref().map(|(worker, _)| &worker.id),
                    "maa":self.cfg["maa"].is_string(),"maafw":self.cfg["project"].is_string(),
                    "video":self.cfg["video"],"control":self.control_enabled(),
                    "rrwl":self.uses_rrwl(),
                    "game_launch":self.game.is_some(),
                    "maa_backend":self.cfg["maa_backend"],
                    "maa_input":self.cfg["maa_backend"]!="x11" || self.cfg["x11"]["input"]==true,
                    "maa_tasks": self.cfg["maa_tasks"],
                    "controller":self.cfg["controller"],"adb":self.cfg["serial"].as_str().is_some_and(|s| !s.is_empty())
                }))
            }
            "log" => {
                let id = field(req, "id")?;
                ensure!(crate::identity::valid(id), "invalid run ID");
                let mut f = File::open(self.dir.join(format!("{id}.log")))?;
                f.seek(SeekFrom::Start(f.metadata()?.len().saturating_sub(65536)))?;
                let mut bytes = vec![];
                f.take(65536).read_to_end(&mut bytes)?;
                Ok(json!({"log":String::from_utf8_lossy(&bytes)}))
            }
            _ => anyhow::bail!("unknown action"),
        }
    }
}
