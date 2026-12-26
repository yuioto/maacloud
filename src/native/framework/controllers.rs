use super::{path_text, window::Window};
use crate::native::{
    display::{Display, wait_ready},
    pi::Project,
};
use anyhow::{Context, Result, bail, ensure};
use maa_framework::{
    common::{AdbInputMethod as Input, AdbScreencapMethod as Camera},
    controller::{AdbControllerBuilder, Controller},
};
use serde_json::{Value, json};
use std::path::Path;

fn adb(cfg: &Value, dir: &Path) -> Result<Controller> {
    let capture = match cfg["adb_capture"].as_str().unwrap_or("Default") {
        "Default" => Camera::DEFAULT,
        "All" => Camera::ALL,
        "EncodeToFileAndPull" => Camera::ENCODE_TO_FILE_AND_PULL,
        "Encode" => Camera::ENCODE,
        "RawWithGzip" => Camera::RAW_WITH_GZIP,
        "RawByNetcat" => Camera::RAW_BY_NETCAT,
        "MinicapDirect" => Camera::MINICAP_DIRECT,
        "MinicapStream" => Camera::MINICAP_STREAM,
        "EmulatorExtras" => Camera::EMULATOR_EXTRAS,
        _ => bail!("unknown adb_capture"),
    };
    let input = match cfg["adb_input"].as_str().unwrap_or("Default") {
        "Default" => Input::DEFAULT,
        "All" => Input::ALL,
        "AdbShell" => Input::ADB_SHELL,
        "MinitouchAndAdbKey" => Input::MINITOUCH_AND_ADB_KEY,
        "Maatouch" => Input::MAATOUCH,
        "EmulatorExtras" => Input::EMULATOR_EXTRAS,
        _ => bail!("unknown adb_input"),
    };
    let serial = cfg["serial"]
        .as_str()
        .filter(|s| !s.is_empty())
        .context("missing ADB serial")?;
    let data = cfg
        .get("device_config")
        .cloned()
        .unwrap_or_else(|| json!({}));
    ensure!(data.is_object(), "expected device_config object");
    // MaaEnd places the agent next to the library. SDK and wheel layouts
    // also put it beside bin/ or beside the package directory.
    let tools = dir
        .ancestors()
        .take(3)
        .map(|p| p.join("MaaAgentBinary"))
        .find(|p| p.is_dir())
        .unwrap_or_else(|| dir.join("MaaAgentBinary"));
    Ok(
        AdbControllerBuilder::new(cfg["adb"].as_str().unwrap_or("adb"), serial)
            .screencap_methods(capture.bits())
            .input_methods(input.bits())
            .config(&data.to_string())
            .agent_path(path_text(&tools)?)
            .build()?,
    )
}

fn win32(cfg: &Value, spec: &Value) -> Result<Controller> {
    use maa_framework::sys::*;
    ensure!(
        cfg!(windows),
        "Win32 requires a Windows node or a local window adapter"
    );
    let hwnd = cfg["hwnd"]
        .as_u64()
        .filter(|v| *v > 0)
        .context("local Win32 hwnd required")?;
    let capture = match spec["screencap"].as_str().context("missing screencap")? {
        "GDI" => MaaWin32ScreencapMethod_GDI,
        "FramePool" => MaaWin32ScreencapMethod_FramePool,
        "DXGI_DesktopDup" => MaaWin32ScreencapMethod_DXGI_DesktopDup,
        "DXGI_DesktopDup_Window" => MaaWin32ScreencapMethod_DXGI_DesktopDup_Window,
        "PrintWindow" => MaaWin32ScreencapMethod_PrintWindow,
        "ScreenDC" => MaaWin32ScreencapMethod_ScreenDC,
        "Foreground" => MaaWin32ScreencapMethod_Foreground,
        "Background" => MaaWin32ScreencapMethod_Background,
        _ => bail!("unknown Win32 screencap"),
    };
    let input = |key: &str| -> Result<u64> {
        let value = match spec[key].as_str().context("missing Win32 input")? {
            "Seize" => MaaWin32InputMethod_Seize,
            "SendMessage" => MaaWin32InputMethod_SendMessage,
            "PostMessage" => MaaWin32InputMethod_PostMessage,
            "LegacyEvent" => MaaWin32InputMethod_LegacyEvent,
            "PostThreadMessage" => MaaWin32InputMethod_PostThreadMessage,
            "SendMessageWithCursorPos" => MaaWin32InputMethod_SendMessageWithCursorPos,
            "PostMessageWithCursorPos" => MaaWin32InputMethod_PostMessageWithCursorPos,
            "SendMessageWithWindowPos" => MaaWin32InputMethod_SendMessageWithWindowPos,
            "PostMessageWithWindowPos" => MaaWin32InputMethod_PostMessageWithWindowPos,
            "Interception" => MaaWin32InputMethod_Interception,
            "AnchoredTouch" => MaaWin32InputMethod_AnchoredTouch,
            _ => bail!("unknown Win32 input"),
        };
        Ok(value.into())
    };
    Ok(Controller::new_win32(
        usize::try_from(hwnd)? as *mut _,
        capture.into(),
        input("mouse")?,
        input("keyboard")?,
    )?)
}

pub(super) fn open(cfg: &Value, dir: &Path, project: Project) -> Result<Controller> {
    let kind = project.controller["type"]
        .as_str()
        .context("missing controller type")?;
    let backend = cfg["backend"]
        .as_str()
        .unwrap_or(if kind == "RRWL" { "rrwl" } else { "" });
    match backend {
        "rrwl" | "x11" => {
            ensure!(
                backend != "x11" || cfg["x11"]["input"] == true,
                "X11 input disabled by local policy"
            );
            wait_ready(cfg, backend, false)?;
            let window = Window::new(Display::open(cfg, backend)?, project)?;
            Ok(Controller::new_custom(window)?)
        }
        "" | "adb" if kind == "Adb" => {
            wait_ready(cfg, "adb", false)?;
            adb(cfg, dir)
        }
        "" | "win32" if kind == "Win32" => win32(cfg, &project.controller["win32"]),
        _ => bail!("no installed adapter for {kind}"),
    }
}
