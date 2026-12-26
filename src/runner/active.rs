//! Bound a timed worker even while the agent is waiting on HTTP or WebRTC.
use super::Worker;
use anyhow::{Result, anyhow};
use std::{
    sync::mpsc::{self, RecvTimeoutError, Sender},
    thread::{Builder, JoinHandle},
    time::{Duration, Instant},
};

pub(super) struct Active {
    pub(super) id: String,
    task: Task,
}

enum Task {
    Direct(Worker, Option<Instant>),
    Timed(Sender<()>, Option<JoinHandle<Result<&'static str>>>),
}

fn supervise(
    mut worker: Worker,
    deadline: Instant,
    stop: mpsc::Receiver<()>,
) -> Result<&'static str> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            worker.stop()?;
            return Ok("timed_out");
        }
        if let Some(ok) = worker.done()? {
            return Ok(if ok { "succeeded" } else { "failed" });
        }
        if stop.recv_timeout(left.min(Duration::from_millis(25))) != Err(RecvTimeoutError::Timeout)
        {
            worker.stop()?;
            return Ok("cancelled");
        }
    }
}

impl Active {
    pub(super) fn new(worker: Worker, limit: Option<Duration>) -> Result<Self> {
        let id = worker.id.clone();
        let deadline = limit.map(|d| Instant::now() + d);
        let task = if let Some(end) = deadline
            && worker.child.is_some()
        {
            let (tx, rx) = mpsc::channel();
            let handle = Builder::new().spawn(move || supervise(worker, end, rx))?;
            Task::Timed(tx, Some(handle))
        } else {
            Task::Direct(worker, deadline)
        };
        Ok(Self { id, task })
    }

    pub(super) fn poll(&mut self, cancel: bool) -> Result<Option<&'static str>> {
        match &mut self.task {
            Task::Direct(w, deadline) => {
                // A mock has a known finish instant, even if we poll it late.
                if let (Some(end), Some((finish, _))) = (deadline, &w.timer)
                    && *finish > *end
                    && Instant::now() >= *end
                {
                    w.stop()?;
                    return Ok(Some("timed_out"));
                }
                if let Some(ok) = w.done()? {
                    return Ok(Some(if ok { "succeeded" } else { "failed" }));
                }
                if cancel {
                    w.stop()?;
                    return Ok(Some("cancelled"));
                }
                Ok(None)
            }
            Task::Timed(stop, handle) => {
                if cancel {
                    let _ = stop.send(());
                }
                if (cancel || handle.as_ref().is_some_and(|h| h.is_finished()))
                    && let Some(h) = handle.take()
                {
                    return h
                        .join()
                        .map_err(|_| anyhow!("worker monitor failed"))?
                        .map(Some);
                }
                Ok(None)
            }
        }
    }
}

impl Drop for Active {
    fn drop(&mut self) {
        if matches!(self.task, Task::Timed(_, Some(_))) {
            let _ = self.poll(true);
        }
    }
}

#[cfg(all(test, unix))]
#[test]
fn monitor_stops_worker_without_an_agent_poll() -> Result<()> {
    use std::{os::unix::process::CommandExt, process::Command};
    let scratch = tempfile::tempdir()?;
    let overlay = scratch.path().join("tasks.json");
    std::fs::write(&overlay, "{}")?;
    let worker = Worker {
        id: "test".to_owned(),
        child: Some(Command::new("sleep").arg("5").process_group(0).spawn()?),
        timer: None,
        _pc_scratch: Some(scratch),
    };
    let mut active = Active::new(worker, Some(Duration::from_millis(100)))?;
    // The agent thread could be waiting for the relay at this point.
    let Task::Timed(_, Some(handle)) = &active.task else {
        panic!()
    };
    let until = Instant::now() + Duration::from_secs(2);
    while !handle.is_finished() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(handle.is_finished());
    assert!(!overlay.exists());
    assert_eq!(active.poll(false)?, Some("timed_out"));
    Ok(())
}
