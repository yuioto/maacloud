//! Opt-in, resource-only checks of a trusted local installation. No game or input.
use super::{service::provision, standalone::Ui};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{env, fs};

#[test]
#[ignore = "set MAACLOUD_LOCAL_CONFIG to a trusted local.json"]
fn installed() -> Result<()> {
    let path = env::var_os("MAACLOUD_LOCAL_CONFIG").context("set MAACLOUD_LOCAL_CONFIG")?;
    let data = fs::read(path)?;
    let cfg: Value = serde_json::from_slice(&data)?;
    let present = |key: &str| cfg[key].as_str().is_some_and(|s| !s.is_empty());
    let maa = present("maa");
    let maafw = present("project") && present("controller");
    ensure!(maa || maafw, "expected maa or both project and controller");

    // Keep test keys, logs and SQLite files separate from the real installation.
    let tmp = crate::dir::private()?;
    let local = provision(tmp.path(), "local")?;
    fs::write(local.join("local.json"), data)?;
    let ui = Ui::open(tmp.path(), false)?;
    if maafw {
        let catalog = ui.call(json!({"action":"catalog"}))?;
        let tasks = catalog["tasks"]
            .as_array()
            .context("catalog has no task list")?;
        ensure!(!tasks.is_empty(), "no compatible PI tasks");
        println!("{} compatible tasks", tasks.len());
    }
    for (target, enabled) in [("maa", maa), ("maafw", maafw)] {
        if !enabled {
            continue;
        }
        let id = ui.verify_run(json!({"action":"start","engine":"inspect","target":target}))?;
        let log = ui.call(json!({"action":"log","id":id}))?;
        ensure!(
            log["log"]
                .as_str()
                .is_some_and(|v| v.contains("resources ready")),
            "missing {target} readiness marker"
        );
        println!("{target} resources ready");
    }
    Ok(())
}
