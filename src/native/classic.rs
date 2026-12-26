//! Run a single local MaaCore worker, one confirmed action at a time.
mod api;
mod events;
#[cfg(test)]
mod guard_tests;
mod rules;
mod staffing;
mod vision;

use super::desktop::Bridge;
use super::progress;
use anyhow::{Context, Result, bail, ensure};
use api::Api;
use events::Events;
use serde_json::Value;
use std::{env, path::Path};

fn checked_tasks<'a>(cfg: &Value, job: &'a Value) -> Result<&'a [Value]> {
    if job["engine"] == "inspect" {
        ensure!(
            matches!(job["target"].as_str(), Some("maa" | "maa_window")),
            "invalid MaaCore probe"
        );
        return Ok(&[]);
    }
    ensure!(job["engine"] == "maa", "invalid MaaCore job");
    let tasks = job["tasks"]
        .as_array()
        .filter(|a| !a.is_empty())
        .context("empty task list")?;
    let allowed = cfg["maa_tasks"]
        .as_array()
        .context("no local MaaCore tasks")?;
    for task in tasks {
        ensure!(
            task["type"].as_str().is_some_and(|s| !s.is_empty())
                && allowed.contains(&task["type"])
                && task.get("params").is_none_or(Value::is_object),
            "task outside local policy"
        );
        if matches!(cfg["maa_backend"].as_str(), Some("x11" | "rrwl")) {
            ensure!(
                task["type"] != "CloseDown"
                    && task["params"]
                        .get("start_game_enabled")
                        .is_none_or(|v| v == false),
                "Only the node can configure the launcher in window mode"
            );
        }
    }
    Ok(tasks)
}

fn prepare_window(bridge: &Bridge, root: &Path, tasks: &[Value]) -> Result<()> {
    let scale = vision::HomeScale::load(root)?;
    let inspect = tasks.is_empty();
    if !scale.check(&bridge.capture()?, inspect)? {
        if inspect {
            staffing::report(|| bridge.capture())?;
        } else if tasks[0]["type"] == "StartUp" {
            // An announcement may cover the home screen until StartUp clears it.
            bridge.watch(Some(Box::new(move |frame| scale.check(frame, false))))?;
        }
    }
    Ok(())
}

pub fn run(cfg: &Value, job: &Value) -> Result<()> {
    run_with(cfg, job, rules::build)
}

fn run_with(cfg: &Value, job: &Value, build_rules: impl FnOnce(&[Value]) -> Value) -> Result<()> {
    progress::phase("resources");
    let tasks = checked_tasks(cfg, job)?;
    let inspect = tasks.is_empty();
    let root =
        Path::new(cfg["maa"].as_str().context("missing MaaCore directory")?).canonicalize()?;
    let resources = match cfg.get("maa_resource_root") {
        Some(dir) => {
            Path::new(dir.as_str().context("invalid maa_resource_root")?).canonicalize()?
        }
        None => root.clone(),
    };
    let api = Api::open(&root)?;
    let version = api.version()?;
    println!("MaaCore {version}");
    api.set_user_dir(&env::current_dir()?)?;
    api.load(&resources)?;
    let pc = rules::enabled(cfg, version);
    let rules = if pc { build_rules(tasks) } else { Value::Null };
    let guard_rooms = rules.get("InfrastDormDoubleConfirmButton").is_some();
    let events = Events::new(rules.get("FightBegin").is_some(), guard_rooms);
    // Preserve both the overlay and the desktop connection through AsstDestroy
    // on every exit path, including hard stops raised by the callback.
    let _overlay = if rules.as_object().is_some_and(|m| !m.is_empty()) {
        let overlay = rules::overlay(&resources, rules)?;
        api.load(overlay.path())
            .context("Failed to load MaaCore PC recognition rules")?;
        println!("MaaCore PC recognition rules enabled");
        Some(overlay)
    } else {
        None
    };
    let mut bridge = None;
    let instance = api.create(events)?;
    if inspect && job["target"] == "maa" {
        println!("MaaCore resources ready");
        return Ok(());
    }
    let backend = cfg["maa_backend"].as_str().unwrap_or("adb");
    progress::phase("connection");
    let connected = match backend {
        "x11" | "rrwl" => {
            ensure!(
                backend != "x11" || inspect || cfg["x11"]["input"] == true,
                "X11 input disabled by local policy"
            );
            let window = bridge.insert(Bridge::new(cfg, !inspect)?);
            if pc && (inspect || tasks.iter().any(|t| t["type"] != "Custom")) {
                progress::phase("recognition");
                prepare_window(window, &resources, tasks)?;
                progress::phase("connection");
            }
            let address = window.start()?;
            let connected = instance.connect("MacPlayTools", "", &address, "MacBGR")?;
            window.check()?;
            connected
        }
        "adb" if !inspect => {
            let mode = cfg["maa_touch_mode"].as_str().unwrap_or("adb");
            ensure!(
                matches!(mode, "adb" | "minitouch" | "maatouch" | "MaaFwAdb"),
                "unknown local MaaCore touch mode"
            );
            instance.connect(
                mode,
                cfg["adb"].as_str().unwrap_or("adb"),
                cfg["serial"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .context("missing ADB serial")?,
                cfg["adb_config"].as_str().unwrap_or("General"),
            )?
        }
        _ => bail!("invalid MaaCore backend or probe"),
    };
    ensure!(connected, "{backend} connection failed");
    if inspect {
        instance.verify_frame()?;
        println!("MaaCore window ready {backend} 1280x720");
    } else {
        sequence(
            tasks,
            instance.events(),
            bridge.as_ref(),
            guard_rooms,
            |kind, params| instance.start(kind, params),
            || instance.running(),
        )?;
    }
    drop(instance);
    if let Some(window) = &bridge {
        window.check()?;
    }
    Ok(())
}

// MaaCore's native queue may advance after a failure. Do not enqueue the
// next action, even a second battle, until the previous result is verified.
fn sequence(
    tasks: &[Value],
    events: &Events,
    bridge: Option<&Bridge>,
    guard_rooms: bool,
    mut start: impl FnMut(&str, &str) -> Result<()>,
    mut running: impl FnMut() -> bool,
) -> Result<()> {
    for task in tasks {
        let kind = task["type"].as_str().context("missing task type")?;
        let params = task
            .get("params")
            .map_or_else(|| "{}".into(), Value::to_string);
        events.begin()?;
        progress::phase(match kind {
            "StartUp" => "startup",
            "Fight" => "battle",
            "Infrast" => "staffing",
            "Recruit" => "recruitment",
            "Mall" => "shopping",
            "Award" => "rewards",
            _ => "task",
        });
        start(kind, &params)?;
        while running() {
            events.poll()?;
            if let Some(window) = bridge {
                window.check()?;
            }
        }
        if let Some(window) = bridge {
            window.watch(None)?;
            window.check()?;
        }
        events.finish(kind == "StartUp")?;
        if kind == "Infrast"
            && guard_rooms
            && let Some(window) = bridge
            && !staffing::report(|| window.capture())?
        {
            println!("MaaCore could not verify staffing. Check the production rooms");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn validate_the_whole_queue_before_submitting_anything() {
        let cfg = json!({"maa_backend":"rrwl","maa_tasks":["StartUp","CloseDown","Award"]});
        let job = |task| json!({"engine":"maa","tasks":[{"type":"Award"},task]});
        assert!(
            checked_tasks(
                &cfg,
                &job(json!({"type":"StartUp","params":{"start_game_enabled":false}}))
            )
            .is_ok()
        );
        for task in [
            json!({"type":"StartUp","params":{"start_game_enabled":true}}),
            json!({"type":"CloseDown"}),
            json!({"type":"Custom"}),
            json!({"type":"Award","params":[]}),
        ] {
            assert!(checked_tasks(&cfg, &job(task)).is_err());
        }
    }

    #[test]
    fn stop_dispatch_on_first_failure_even_if_the_core_reports_completion() {
        let tasks = ["StartUp", "Fight", "Fight", "Award"].map(|kind| json!({"type":kind}));
        for (error, expected, reason) in [
            ("", 4, ""),
            ("StartUp", 1, "No further steps were sent"),
            ("FightMissionFailed", 2, "Battle failed"),
            ("FightMissionFailedAndStop", 2, "Battle failed"),
        ] {
            let events = Events::new(false, false);
            let mut calls = Vec::new();
            let result = sequence(
                &tasks,
                &events,
                None,
                false,
                |kind, params| {
                    calls.push(kind.to_string());
                    assert_eq!(params, "{}");
                    if error == "StartUp" {
                        events.receive(10000, b"{}");
                    } else if !error.is_empty() && kind == "Fight" {
                        let message = json!({"taskchain":"Fight","subtask":"ProcessTask","details":{"task":error}});
                        events.receive(20002, &serde_json::to_vec(&message)?);
                    }
                    events.receive(3, b"{}");
                    Ok(())
                },
                || false,
            );
            assert_eq!(calls, ["StartUp", "Fight", "Fight", "Award"][..expected]);
            if reason.is_empty() {
                result.unwrap();
            } else {
                assert!(result.unwrap_err().to_string().contains(reason));
            }
        }
    }

    #[test]
    fn interrupt_active_fight_without_waiting_for_another_attempt() {
        let events = Events::new(false, false);
        let mut polls = 0;
        let result = sequence(
            &[json!({"type":"Fight"})],
            &events,
            None,
            false,
            |_, _| {
                events.receive(20001,br#"{"taskchain":"Fight","subtask":"ProcessTask","details":{"task":"FightMissionFailed"}}"#);
                Ok(())
            },
            || {
                polls += 1;
                polls == 1
            },
        );
        assert!(result.unwrap_err().to_string().contains("Battle failed"));
        assert_eq!(polls, 1);
    }

    #[test]
    fn wait_for_the_final_callback_and_reset_between_tasks() {
        let events = Events::new(false, false);
        events.receive(3, b"{}");
        events.begin().unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(10));
                events.receive(10000, b"{}");
                events.receive(3, b"{}");
            });
            assert!(events.finish(false).is_err());
        });
    }
}
