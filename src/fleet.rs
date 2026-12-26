//! Reconcile named, persistent seats. Never clone an account to fill capacity.
mod host;
mod kubernetes;
#[cfg(test)]
mod tests;
use crate::{
    http::endpoint,
    identity::{field, read, valid},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::{
    collections::HashSet,
    path::Path,
    thread,
    time::{Duration, Instant},
};
use std::{
    fs,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    fixed: Vec<String>,
    elastic: Vec<String>,
    max_running: Option<usize>,
    idle_seconds: u64,
    poll_seconds: u64,
    kubernetes: Option<kubernetes::Settings>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            fixed: vec![],
            elastic: vec![],
            max_running: None,
            idle_seconds: 60,
            poll_seconds: 2,
            kubernetes: None,
        }
    }
}

impl Config {
    fn capacity(&self) -> Result<usize> {
        let mut unique = HashSet::new();
        ensure!(
            self.fixed
                .iter()
                .chain(&self.elastic)
                .all(|n| valid(n) && unique.insert(n)),
            "invalid or duplicate fleet node"
        );
        let min = self.fixed.len() + usize::from(!self.elastic.is_empty());
        let max = self.max_running.unwrap_or(min);
        ensure!(
            (1..=128).contains(&unique.len()) && (min..=unique.len()).contains(&max),
            "max_running must reserve fixed capacity and at least one elastic slot if configured"
        );
        ensure!(
            (1..=86400).contains(&self.idle_seconds) && (1..=10).contains(&self.poll_seconds),
            "invalid idle_seconds or poll_seconds"
        );
        Ok(max - self.fixed.len())
    }
}

#[derive(PartialEq)]
pub enum State {
    Running,
    Stopped,
    Failed,
}

pub trait Runtime {
    fn state(&mut self, node: &str) -> Result<State>;
    fn due(&self, _node: &str) -> Result<bool> {
        Ok(false)
    }
    fn start(&mut self, node: &str, idle: Option<u64>) -> Result<()>;
}

struct Seat {
    name: String,
    url: String,
    token: String,
    retry: Instant,
    failures: u8,
    restart: bool,
}

impl Seat {
    fn load(url: &str, root: &Path, name: &str, role: &str) -> Result<Self> {
        let p = read(&root.join(format!("{name}.secret.json")))
            .with_context(|| format!("missing {role} profile for {name}"))?;
        ensure!(
            p["node"] == name && p["role"] == role,
            "wrong {role} profile for {name}"
        );
        let prefix = if role == "fleet" { "fleet/" } else { "" };
        Ok(Self {
            name: name.into(),
            url: format!("{url}/v1/{name}/{prefix}demand"),
            token: field(&p, "token")?.into(),
            retry: Instant::now(),
            failures: 0,
            restart: false,
        })
    }
    fn failed(&mut self) {
        self.failures = (self.failures + 1).min(6);
        self.retry = Instant::now() + Duration::from_secs(1 << self.failures);
        self.restart = true;
        eprintln!("Worker {} unavailable. Retrying with backoff.", self.name);
    }
    fn eligible(&mut self, runtime: &mut dyn Runtime) -> Option<bool> {
        match runtime.state(&self.name) {
            Ok(State::Running) => None,
            Ok(State::Failed) => {
                self.failed();
                // A deletion request can still be pending. Release this
                // slot only after the driver confirms the worker is gone.
                None
            }
            Ok(State::Stopped) => Some(Instant::now() >= self.retry),
            Err(_) => {
                // Treat unknown capacity as occupied. Never replace a worker
                // just because a status request timed out.
                eprintln!("Unable to verify worker {}", self.name);
                None
            }
        }
    }
    fn demand(&self, http: &ureq::Agent) -> Result<bool> {
        let mut response = http
            .post(&self.url)
            .header("Authorization", format!("Bearer {}", self.token))
            .send(&[] as &[u8])?;
        ensure!(response.status() == 200, "capacity query rejected");
        let bytes = response.body_mut().with_config().limit(1).read_to_vec()?;
        ensure!(
            matches!(bytes.as_slice(), b"0" | b"1"),
            "invalid capacity response"
        );
        Ok(bytes == b"1")
    }
    fn start(&mut self, runtime: &mut dyn Runtime, idle: Option<u64>) {
        match runtime.start(&self.name, idle) {
            Ok(()) => {
                self.restart = false;
                eprintln!("Starting worker {}", self.name);
            }
            Err(_) => self.failed(),
        }
    }
}

pub struct Fleet {
    fixed: Vec<Seat>,
    elastic: Vec<Seat>,
    limit: usize,
    idle: u64,
    http: ureq::Agent,
}

impl Fleet {
    pub fn load(url: &str, root: &Path, config: &Config, role: &str) -> Result<Self> {
        ensure!(
            matches!(role, "agent" | "fleet"),
            "invalid fleet profile role"
        );
        let limit = config.capacity()?;
        let load = |list: &[String]| {
            list.iter()
                .map(|name| Seat::load(url, root, name, role))
                .collect::<Result<Vec<_>>>()
        };
        Ok(Self {
            fixed: load(&config.fixed)?,
            elastic: load(&config.elastic)?,
            limit,
            idle: config.idle_seconds,
            http: endpoint(url, 3)?,
        })
    }

    /// Trigger one capacity pass. A driver must identify an existing worker
    /// by its node name and reject conflicting starts.
    pub fn reconcile(&mut self, runtime: &mut dyn Runtime) {
        for seat in &mut self.fixed {
            if seat.eligible(runtime) == Some(true) {
                seat.start(runtime, None)
            }
        }
        let mut free = self.limit;
        let mut candidates = vec![];
        for (i, seat) in self.elastic.iter_mut().enumerate() {
            match seat.eligible(runtime) {
                None => free = free.saturating_sub(1),
                Some(true) => candidates.push(i),
                Some(false) => (),
            }
        }
        let mut rotate = 0;
        for batch in candidates.chunks(8) {
            if free == 0 {
                break;
            }
            // Start due local schedules even while the relay is unavailable.
            let ready = batch
                .iter()
                .map(|&i| {
                    let s = &self.elastic[i];
                    s.restart || runtime.due(&s.name).unwrap_or(true)
                })
                .collect::<Vec<_>>();
            let picks = thread::scope(|scope| {
                let mut checks = Vec::new();
                for (&i, due) in batch.iter().zip(ready) {
                    let s = &self.elastic[i];
                    let http = &self.http;
                    checks.push((
                        i,
                        scope.spawn(move || {
                            due || s.demand(http).unwrap_or_else(|_| {
                                eprintln!("Capacity query failed for {}", s.name);
                                false
                            })
                        }),
                    ));
                }
                checks
                    .into_iter()
                    .filter_map(|(i, h)| h.join().unwrap_or(false).then_some(i))
                    .collect::<Vec<_>>()
            });
            for i in picks.into_iter().take(free) {
                self.elastic[i].start(runtime, Some(self.idle));
                free -= 1;
                rotate = i + 1;
            }
        }
        self.elastic.rotate_left(rotate);
    }
}

pub fn run(url: &str, dir: &Path, path: &Path) -> Result<()> {
    let url = url.trim_end_matches('/');
    let cfg: Config = serde_json::from_slice(&fs::read(path)?)?;
    let stop = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(sig, Arc::clone(&stop))?;
    }
    let role = if cfg.kubernetes.is_some() {
        "fleet"
    } else {
        "agent"
    };
    let mut fleet = Fleet::load(url, dir, &cfg, role)?;
    let mut runtime: Box<dyn Runtime> = match cfg.kubernetes {
        Some(settings) => Box::new(kubernetes::Cluster::new(
            settings,
            url,
            cfg.fixed.iter().chain(&cfg.elastic),
        )?),
        None => Box::new(host::Host::new(url, dir)?),
    };
    eprintln!(
        "Fleet ready. Fixed {}, elastic capacity {}",
        fleet.fixed.len(),
        fleet.limit
    );
    while !stop.load(Ordering::Relaxed) {
        fleet.reconcile(runtime.as_mut());
        for _ in 0..cfg.poll_seconds * 10 {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}
