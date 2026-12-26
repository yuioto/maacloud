//! Optional MaaCore v6.17.5 regression tests. Each child runs the real worker
//! against its parent's synthetic rrwl window, without a desktop or a device.
mod fight;

use super::*;
use image::{Rgba, RgbaImage, imageops};
use serde_json::json;
use std::{
    fs::Permissions,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process::{Child, Command, Stdio},
    sync::Mutex,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
enum Scene {
    Scale,
    Covered,
    Conflict,
    Defeat,
    Proxy,
    OneSeven,
}

fn frame(root: &Path, scene: Scene) -> Result<RgbaImage> {
    let dir = root.join("resource/template");
    let mut screen = RgbaImage::from_pixel(1280, 720, Rgba([65, 65, 65, 255]));
    match scene {
        Scene::Scale | Scene::Covered => {
            for (name, x, y) in [
                ("Terminal", 920, 145),
                ("Task", 738, 554),
                ("EnterInfrast", 950, 571),
            ] {
                let label = image::open(dir.join(format!("UiTheme/Default/{name}.png")))?;
                let small = |n: u32| (f64::from(n) * 0.9).round_ties_even() as u32;
                let reduced = label.resize_exact(
                    small(label.width()),
                    small(label.height()),
                    imageops::FilterType::CatmullRom,
                );
                imageops::replace(&mut screen, &reduced, x, y);
            }
        }
        Scene::Conflict => {
            let tile = image::open(dir.join("InfrastPic/InfrastOperConflictConfirm.png"))?;
            imageops::replace(
                &mut screen,
                &tile,
                1255 - i64::from(tile.width()),
                701 - i64::from(tile.height()),
            );
        }
        Scene::Proxy => {
            let tile = image::open(dir.join("Battle/BattleFlag/PrtsErrorConfirm.png"))?;
            imageops::replace(&mut screen, &tile, 125, 170);
        }
        Scene::Defeat | Scene::OneSeven => {}
    }
    Ok(screen)
}

fn worker(root: &Path, scene: Scene) -> Result<()> {
    let mut progress = progress::Track::new(Path::new("."), None)?;
    progress::connect(progress.path().to_str().context("progress path")?)?;
    let (task, params, expected) = match scene {
        Scene::Scale | Scene::Covered => (
            "StartUp",
            json!({"client_type":"Official","start_game_enabled":false}),
            Some("90%"),
        ),
        Scene::Conflict => (
            "Infrast",
            json!({"mode":0,"facility":["Mfg"]}),
            Some("staffing conflict"),
        ),
        Scene::Defeat => (
            "Fight",
            json!({"stage":"","times":2}),
            Some("Battle failed"),
        ),
        Scene::Proxy => (
            "Fight",
            json!({"stage":"","times":1}),
            Some("Auto-Deploy error"),
        ),
        Scene::OneSeven => (
            "Fight",
            json!({"stage":"1-7","times":1,"series":1,"medicine":0,"medicine_expire_days":0,"stone":0}),
            None,
        ),
    };
    let cfg =
        json!({"maa":root,"maa_tasks":[task],"maa_backend":"rrwl","socket":"rrwl.sock","window":1});
    let job = json!({"engine":"maa","tasks":[{"type":task,"params":params}]});
    let result = run_with(&cfg, &job, |tasks| {
        // Skip navigation only. Keep the production actions, callbacks and stops.
        let mut rules = rules::build(tasks);
        match scene {
            Scene::Conflict => {
                rules["InfrastBegin"] = json!({"next":["InfrastDormDoubleConfirmButton"]});
            }
            Scene::Defeat => {
                rules["FightBegin"] = json!({"next":["Fight@FightMissionFailed"]});
                rules["FightMissionFailed"]["algorithm"] = json!("JustReturn");
            }
            Scene::OneSeven => {
                // Start on the episode map. Leave Stage1-7 OCR and every
                // battle decision intact, skipping only the real battle wait.
                rules["StageBegin"] = json!({"next":[]});
                rules["1-7"] = json!({"sub":[]});
                rules["StartButton2WaitTime"] = json!({"postDelay":0});
            }
            _ => {}
        }
        rules
    });
    let Some(expected) = expected else {
        return result;
    };
    let error = result.err().context("MaaCore failed to stop")?;
    progress.refresh();
    let phase = match scene {
        Scene::Scale | Scene::Covered => "scale_mismatch",
        Scene::Conflict => "staffing_conflict",
        Scene::Defeat => "battle_failed",
        Scene::Proxy => "auto_deploy",
        Scene::OneSeven => unreachable!(),
    };
    ensure!(
        progress.phase() == phase,
        "expected {phase}, got {}",
        progress.phase()
    );
    ensure!(
        error.to_string().contains(expected),
        "expected {expected}, got {error:#}"
    );
    Ok(())
}

fn serve(
    listener: UnixListener,
    child: &mut Child,
    screen: &[u8],
    covered: usize,
    mut battle: Option<fight::Battle>,
) -> Result<()> {
    let start = Instant::now();
    let mut guard = None;
    let mut frames = 0;
    let blank = vec![0; screen.len()];
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(40),
            "MaaCore test timed out"
        );
        let (mut conn, _) = match listener.accept() {
            Ok(pair) => pair,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                if let Some(status) = child.try_wait()? {
                    ensure!(status.success(), "MaaCore worker exited with {status}");
                    ensure!(frames > covered, "worker never saw the test scene");
                    if let Some(battle) = battle {
                        battle.finish(child)?;
                    }
                    return Ok(());
                }
                thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        let timeout = Some(Duration::from_secs(3));
        conn.set_read_timeout(timeout)?;
        conn.set_write_timeout(timeout)?;
        let mut line = String::new();
        BufReader::new(&conn).read_line(&mut line)?;
        let req: Value = serde_json::from_str(&line)?;
        let reply: &[u8] = match (req["op"].as_str(), req["path"].as_str()) {
            (Some("guard"), None) if req["window"] == 1 && guard.is_none() => {
                guard = Some(conn.try_clone()?);
                &[]
            }
            (Some("read"), Some("/windows/1/info")) if guard.is_some() => {
                br#"{"mapped":true,"width":1280,"height":720}"#
            }
            (Some("read"), Some("/windows/1/frame.rgba")) if guard.is_some() => {
                frames += 1;
                if let Some(battle) = &mut battle {
                    battle.capture()
                } else if frames <= covered {
                    &blank
                } else {
                    screen
                }
            }
            (Some("write"), Some("/windows/1/input")) if guard.is_some() => {
                battle
                    .as_mut()
                    .context("unexpected window input")?
                    .input(req["data"].as_str().context("invalid input")?)?;
                &[]
            }
            _ => bail!("unexpected rrwl request"),
        };
        conn.write_all(&[0])?;
        conn.write_all(&(reply.len() as u32).to_be_bytes())?;
        conn.write_all(reply)?;
    }
}

fn check(scene: Scene) -> Result<()> {
    let root = Path::new(&env::var_os("MAA_ROOT").context("set MAA_ROOT to MaaCore v6.17.5")?)
        .canonicalize()?;
    if env::var_os("MAACLOUD_GUARD_CHILD").as_deref() == Some(env::current_dir()?.as_os_str()) {
        return worker(&root, scene);
    }

    // Do not load multiple copies of the OCR models at once under parallel libtest.
    static ONE_CORE: Mutex<()> = Mutex::new(());
    let _lock = ONE_CORE.lock().unwrap();
    let temp = tempfile::Builder::new()
        .permissions(Permissions::from_mode(0o700))
        .tempdir_in("/tmp")?;
    let dir = temp.path();
    let listener = UnixListener::bind(dir.join("rrwl.sock"))?;
    listener.set_nonblocking(true)?;
    let screen = frame(&root, scene)?;
    let battle = if matches!(scene, Scene::OneSeven) {
        Some(fight::Battle::new(&root)?)
    } else {
        None
    };
    // Hide the home screen through the first capture and PlayTools handshake.
    let covered = if matches!(scene, Scene::Covered) {
        3
    } else {
        0
    };
    let mut child = Command::new(env::current_exe()?)
        .args([
            "--exact",
            thread::current().name().unwrap(),
            "--ignored",
            "--nocapture",
        ])
        .current_dir(dir)
        .env_clear()
        .env("MAA_ROOT", root)
        .env("MAACLOUD_GUARD_CHILD", dir)
        .env("MAACLOUD_PC_TMP", dir)
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .stdin(Stdio::null())
        .stdout(if battle.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .spawn()?;
    let result = serve(listener, &mut child, &screen, covered, battle);
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn scale() -> Result<()> {
    check(Scene::Scale)
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn covered() -> Result<()> {
    check(Scene::Covered)
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn conflict() -> Result<()> {
    check(Scene::Conflict)
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn defeat() -> Result<()> {
    check(Scene::Defeat)
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn proxy() -> Result<()> {
    check(Scene::Proxy)
}

#[test]
#[ignore = "requires MAA_ROOT for MaaCore v6.17.5"]
fn one_seven() -> Result<()> {
    check(Scene::OneSeven)
}
