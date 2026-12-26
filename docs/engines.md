# Execution nodes and remote takeover

At startup, the Agent loads local.json from the node's working directory. No device is bound by default. Mock tasks can run immediately. If you need Python 3.12, use an isolated environment and absolute paths. Keep real credentials, device addresses, and project resources out of the repository.

## Wait for the device after boot

Optionally set `"wait_ready_seconds":90` on the node. Before starting a real task, the node waits for the bound Android device to finish booting or the specified rrwl window to be mapped. The range is 0–600 seconds. The default of 0 skips the wait. The wait counts toward the task timeout. Allow enough time for engine loading and execution as well. If the device stays unavailable, the node ends this run without switching devices or repeating any game actions already performed.

Under “Inspect resources or devices,” you can select a configured device individually. The corresponding commands are `{"action":"start","engine":"inspect","target":"adb"}` and `{"action":"start","engine":"inspect","target":"rrwl"}`. A standalone check allows five seconds by default if no wait is configured. Device checks read only the boot flag or window state. They do not check the game account, device lock state, or login status. The [ADB documentation](https://developer.android.com/tools/adb) explains that the system may still be booting after a device connects, so the check uses [Android's sys.boot_completed flag](https://android.googlesource.com/platform/system/core/+/refs/heads/main/rootdir/init.rc). If the device does not expose this property, you can keep the default setting.

## Classic MAA

Install the full MaaCore directory for your system, including the native library, its adjacent shared library dependencies, and resource. This integration uses ctypes from the Python standard library and has no MaaFramework dependency. Authorize the Android device locally in advance and verify that it appears in `adb devices`. You can connect Redroid, Waydroid, and remote Android instances through an existing local ADB configuration.

```json
{
  "python": "/usr/bin/python3",
  "maa": "/opt/maa",
  "adb": "/usr/bin/adb",
  "serial": "127.0.0.1:5555",
  "adb_config": "General",
  "maa_touch_mode": "adb",
  "maa_tasks": ["StartUp", "Fight", "Recruit", "Infrast", "Mall", "Award"]
}
```

First check resources with `{"action":"start","engine":"inspect","target":"maa"}`. This operation only creates and releases an instance. The following task runs 1-7 once.

```json
{"action":"start","engine":"maa","tasks":[{"type":"Fight","params":{"stage":"1-7","times":1}}]}
```

The console shows only the task types allowed by the node. Sanity farming defaults to one run with zero Sanity Potions and zero Originite Prime. The recruitment example only evaluates tags. Switching tasks regenerates the JSON parameters. Check the client version and task details before starting. Available parameters and stages depend on the [MAA integration API](https://docs.maa.plus/zh-cn/protocol/integration.html) and the local version.

The default maa_touch_mode is adb. Depending on the device, you can switch to minitouch, maatouch, or MaaFwAdb. These alternatives may need to write helper programs to the device. Enable them only as needed.

## MaaFramework and MaaEnd

```sh
python3.12 -m venv .venv
.venv/bin/python -m pip install -r requirements.txt
```

Most projects can use the environment above. The extensions in **MaaEnd Linux v2.23.0** require protocol 7. For testing, we created a separate Python environment, installed `maafw==5.12.3 numpy==2.5.5`, and pointed framework_dir to MaaEnd's bundled maafw directory (v5.13.0-beta.1). The default native libraries in standalone installations of maafw 5.13.1 and 6.0.0 use protocols 8 and 9 respectively. They can load resources successfully but cannot connect to these extensions. Match other versions to the corresponding distribution.

```json
{
  "worker_python": "/opt/fw512/bin/python",
  "media_python": "/opt/media/bin/python",
  "project": "/opt/MaaEnd",
  "framework_dir": "/opt/MaaEnd/maafw",
  "controller": "ADB",
  "resource": "官服",
  "serial": "127.0.0.1:5555",
  "adb": "/usr/bin/adb",
  "trust_agents": true,
  "cpu": true,
  "language": "zh_cn"
}
```

If worker_python or media_python is unset, the node uses python, then falls back to python3. Most projects can omit framework_dir. Enable trust_agents only after verifying the sources of the local package and its subprocesses. Allowed project programs reside in the project directory. Explicitly map interpreters to absolute paths in the node's local interpreters field, for example `{"python":"/opt/worker/bin/python"}`. Pre-tasks must be listed by name in allow_pretasks and selected in the task or preset.

MaaFramework selects ADB methods automatically by default. To require standard ADB capture and input, set `"adb_capture":"Encode"` and `"adb_input":"AdbShell"` on the node. Both fields use enum names from the installed MaaFramework Python bindings and are independent of MaaCore's maa_touch_mode.

| Action | Example request |
|---|---|
| List locally available options | `{"action":"catalog"}` |
| Check resources | `{"action":"start","engine":"inspect","target":"maafw"}` |
| Run a preset | `{"action":"start","engine":"maafw","preset":"QuickDaily"}` |
| Task list | `{"action":"start","engine":"maafw","tasks":[{"name":"VisitFriends","option":{}}]}` |

The node supports a common subset of [ProjectInterface v2](https://maafw.com/docs/3.3-ProjectInterfaceV2/), including JSONC, import, nested options, resource overlays, presets, and external Agents. Checkbox groups enforce min_count and max_count and merge selections in the order declared in cases. Presets filter out disabled tasks and those incompatible with the controller. Manually entered lists report incompatible entries as errors. The JSON editor supports multiple tasks and the global and pretask objects. The hotkey table covers Latin letters, digits, F1–F12, and common modifiers. Coverage of upstream extensions, option validation methods, and platform controllers is incomplete. Win32 binds to a local hwnd and requires separate verification on Windows.

Before saving a template, creating a schedule, or starting a task, the Agent checks the task list locally against the current PI manifest. This check runs without launching the game or extensions and cannot guarantee a successful run. The UI hides values for options marked `password:true` and currently rejects input for these fields. Sign in locally on the device. Keep passwords out of JSON, names, and ordinary parameters. Regular tasks, templates, and execution logs are stored in plaintext on the node.

When a WlRoots or Linux controller declares `use_win32_vk_code`, the adapter converts both fixed keys and dynamic hotkeys to rrwl evdev key codes. It supports key combination placeholders such as `{K}.primary` and `{K}.modifier1`. It rejects missing modifiers and unmapped virtual keys. Native evdev codes and browser input pass through unchanged.

## rrwl and browsers

```sh
RRWL_INSTANCE=demo RRWL_LAYOUT=fullscreen rrwl serve 1280 720
# Start a software-rendered Wayland application in another terminal as the same user
WAYLAND_DISPLAY=wayland-rrwl-demo GDK_BACKEND=wayland GSK_RENDERER=cairo zenity --info --text=Demo
RRWL_INSTANCE=demo rrwl watch
```

When using the repository's test project, adjust the paths for your system. The test clicks only in the upper-left corner of the isolated test window.

```json
{
  "python": "/opt/media/bin/python",
  "project": "/path/to/maacloud/tests/fixture",
  "controller": "Desktop",
  "backend": "rrwl",
  "socket": "/run/user/1000/rrwl-demo/control.sock",
  "window": 1,
  "video": "rrwl",
  "allow_control": true
}
```

With backend set to rrwl, a custom controller captures the window and injects input. With MaaEnd's Wlroots profile, this adapter can replace the original controller and uses evdev key codes. rrwl supports only wl_shm clients, so some games that require a GPU cannot run directly on it. A browser using software rendering can connect as a regular Wayland application. The platform does not automatically start containers or browsers or sign in to games.

Use a version of rrwl that supports `guard`. The input process opens a guard connection when it sends its first keyboard or mouse event. If it exits unexpectedly, the compositor releases the keys and mouse buttons held in that window. Operators should still avoid competing for the same seat. In the rrwl repository, run `scripts/check-web.py` to verify that Chrome runs as a Wayland client, repaints, and accepts input.

Set video to rrwl or adb. By default, allow_control is off. When control is enabled, the browser puts the user-confirmed run ID in the signed offer's stop_run_id field. The node stops that task and transfers control in one request. If the ID has changed, the node refuses to stop the task. If the subsequent handshake fails, the task does not resume automatically. Click the video to give it keyboard focus. rrwl supports left clicks, dragging, and common keys. ADB supports taps and swipes. After you disconnect or the session ends, the usual grace period still applies to other scheduled jobs that have fallen due. Each node accepts one video session at a time, for up to five minutes.

WebRTC uses only host candidates by default. You can set stun in local.json and set MAACLOUD_STUN separately when starting the UI. Use a trusted service's stun: URI. If a direct connection fails, video never falls back to a server relay. Connectivity across restrictive NATs is not guaranteed. TURN is currently unsupported. The coordinator has no media upload endpoint.
