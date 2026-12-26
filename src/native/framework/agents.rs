//! Local project extensions. Only the manifest or an explicit operator
//! mapping may select a program, never a job or its option fields.
use super::super::pi::Project;
use anyhow::{Context, Result, bail, ensure};
use maa_framework::{agent_client::AgentClient, resource::Resource};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

fn program(root: &Path, cfg: &Value, name: &str) -> Result<PathBuf> {
    ensure!(
        cfg["trust_agents"] == true,
        "local trust_agents required for project subprocesses"
    );
    if let Some(mapped) = cfg["interpreters"].get(name) {
        let path = Path::new(mapped.as_str().context("invalid local interpreter")?);
        ensure!(
            path.is_absolute() && path.is_file(),
            "local interpreter path must be absolute"
        );
        return Ok(path.to_owned());
    }
    let path = root
        .join(name)
        .canonicalize()
        .context("missing project executable")?;
    ensure!(
        path.starts_with(root) && path.is_file(),
        "program outside trusted project"
    );
    Ok(path)
}

fn command(root: &Path, cfg: &Value, name: &str) -> Result<Command> {
    let mut cmd = Command::new(program(root, cfg, name)?);
    cmd.current_dir(root)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    Ok(cmd)
}

pub(super) struct Programs {
    steps: Vec<Command>,
    agents: Vec<Command>,
}

impl Programs {
    pub fn resolve(root: &Path, cfg: &Value, p: &Project, job: &Value) -> Result<Self> {
        let mut steps = Vec::new();
        for (name, args) in p.pretasks(cfg, job)? {
            let mut cmd = command(root, cfg, &name)?;
            cmd.args(args);
            steps.push(cmd);
        }
        let mut agents = Vec::new();
        let specs = match p.manifest.get("agent") {
            Some(Value::Array(v)) => v.as_slice(),
            Some(v) => std::slice::from_ref(v),
            None => &[],
        };
        for spec in specs {
            let mut cmd = command(
                root,
                cfg,
                spec["child_exec"].as_str().context("missing child_exec")?,
            )?;
            if let Some(args) = spec.get("child_args") {
                for arg in args.as_array().context("invalid child_args")? {
                    cmd.arg(arg.as_str().context("invalid child argument")?);
                }
            }
            agents.push(cmd);
        }
        Ok(Self { steps, agents })
    }

    pub fn prepare(&mut self) -> Result<()> {
        for program in &mut self.steps {
            let mut step = Process(program.spawn().context("pre-task could not run")?);
            let status = step
                .wait(Duration::from_secs(60))?
                .context("pre-task timed out")?;
            ensure!(status.success(), "pre-task failed");
        }
        Ok(())
    }

    pub fn connect(&mut self, resource: &Resource) -> Result<Vec<Agent>> {
        let mut all = Vec::new();
        for program in &mut self.agents {
            let mut client = AgentClient::new(None)?;
            client.set_timeout(15000)?;
            client.bind(resource.clone())?;
            let id = client
                .identifier()
                .filter(|s| !s.is_empty())
                .context("missing extension identifier")?;
            let child = Process(
                program
                    .arg(id)
                    .spawn()
                    .context("extension could not start")?,
            );
            if client.connect().is_err() {
                bail!("agent connection failed, check the bundled MaaFramework version");
            }
            all.push(Agent {
                client,
                _child: child,
            });
        }
        Ok(all)
    }
}

struct Process(Child);

impl Process {
    fn wait(&mut self, timeout: Duration) -> Result<Option<std::process::ExitStatus>> {
        let end = Instant::now() + timeout;
        while Instant::now() < end {
            if let Some(done) = self.0.try_wait()? {
                return Ok(Some(done));
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        Ok(None)
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if let Ok(None) = self.0.try_wait() {
            #[cfg(unix)]
            if let Some(pid) = rustix::process::Pid::from_raw(self.0.id() as i32) {
                let _ = rustix::process::kill_process(pid, rustix::process::Signal::TERM);
                if let Ok(Some(_)) = self.wait(Duration::from_secs(2)) {
                    return;
                }
            }
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

pub(super) struct Agent {
    client: AgentClient,
    _child: Process,
}

impl Drop for Agent {
    fn drop(&mut self) {
        let _ = self.client.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn extension_must_be_local_and_explicitly_trusted() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let root = tmp.path().join("project");
        std::fs::create_dir(&root)?;
        let inside = root.join("agent");
        std::fs::write(&inside, [])?;
        std::fs::write(tmp.path().join("outside"), [])?;
        let mut cfg = json!({});
        assert!(program(&root, &cfg, "agent").is_err());
        cfg["trust_agents"] = true.into();
        assert_eq!(program(&root, &cfg, "agent")?, inside);
        assert!(program(&root, &cfg, "../outside").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("../outside", root.join("link"))?;
            assert!(program(&root, &cfg, "link").is_err());
        }
        cfg["interpreters"] = json!({"runtime":"../outside"});
        assert!(program(&root, &cfg, "runtime").is_err());
        cfg["interpreters"]["runtime"] = json!(tmp.path().join("outside"));
        assert!(program(&root, &cfg, "runtime").is_ok());
        Ok(())
    }
}
