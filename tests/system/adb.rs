//! Test both native controllers with an isolated, synthetic 720p Android device.
use super::engines::worker;
use anyhow::{Context, Result, ensure};
use flate2::{Compression, write::GzEncoder};
use image::{Rgba, RgbaImage};
use serde_json::{Value, json};
use std::{
    env,
    fs::{self, File, Permissions},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::Command,
    sync::OnceLock,
};

fn compile_adb() -> Result<Vec<u8>> {
    let tmp = crate::dir::private()?;
    let binary = tmp.path().join("adb");
    let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
        .args(["--edition=2024", "-Cstrip=symbols"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/system/fake_adb.rs"))
        .arg("-o")
        .arg(&binary)
        .output()
        .context("compile test ADB")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(fs::read(binary)?)
}

pub(crate) fn setup(dir: &Path) -> Result<Value> {
    // Only share the executable bytes. Each fixture has its own command log,
    // boot state, screenshots and worker PID markers next to its private copy.
    static BINARY: OnceLock<Result<Vec<u8>, String>> = OnceLock::new();
    let binary = BINARY
        .get_or_init(|| compile_adb().map_err(|e| format!("{e:#}")))
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let dir = dir.canonicalize()?;
    let adb = dir.join("adb");
    fs::write(&adb, binary)?;
    fs::set_permissions(&adb, Permissions::from_mode(0o700))?;

    let frame = RgbaImage::from_pixel(1280, 720, Rgba([87, 120, 50, 255]));
    frame.save(dir.join("frame.png"))?;
    let mut raw = GzEncoder::new(File::create(dir.join("frame.gz"))?, Compression::fast());
    for word in [frame.width(), frame.height(), 1, 0] {
        raw.write_all(&word.to_le_bytes())?;
    }
    raw.write_all(&frame)?;
    raw.finish()?;

    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixture");
    let mut pi: Value = serde_json::from_slice(&fs::read(fixture.join("interface.json"))?)?;
    pi["controller"] = json!([{"type":"Adb","name":"ADB"}]);
    pi["resource"][0]["path"] = json!([fixture.join("resource")]);
    fs::write(dir.join("interface.json"), serde_json::to_vec(&pi)?)?;
    Ok(json!({
        "project":dir, "adb":adb, "serial":"fixture", "controller":"ADB",
        "adb_input":"AdbShell", "adb_capture":"Encode", "wait_ready_seconds":5
    }))
}

#[test]
#[ignore = "set MAAFW_BINARY_PATH and optionally MAA_ROOT to trusted installations"]
fn adb() -> Result<()> {
    let temp = crate::dir::private()?;
    let dir = temp.path();
    let mut cfg = setup(dir)?;
    let log = dir.join("commands");
    if let Some(maa) = env::var_os("MAA_ROOT") {
        cfg["maa"] = json!(Path::new(&maa).canonicalize()?);
        cfg["maa_tasks"] = json!(["Custom"]);
        let task = json!({"type":"Custom","params":{"task_names":["AwardCheckSkip"]}});
        worker(dir, &cfg, json!({"engine":"maa","tasks":[task]}), None)?;
        ensure!(
            fs::read_to_string(&log)?.contains("screencap"),
            "MaaCore did not capture a frame"
        );
    }
    worker(
        dir,
        &cfg,
        json!({"engine":"maafw","tasks":[{"name":"Click"}]}),
        None,
    )?;
    let commands = fs::read_to_string(log)?;
    ensure!(
        commands.contains("-s fixture shell getprop sys.boot_completed"),
        "no readiness check"
    );
    ensure!(
        commands.contains("exec-out screencap -p"),
        "missing encoded capture"
    );
    ensure!(
        commands.contains("shell input tap 15 15"),
        "missing fixture tap"
    );
    ensure!(!commands.contains(" push "), "unexpected upload");
    Ok(())
}
