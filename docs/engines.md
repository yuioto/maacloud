# Execution nodes and remote takeover

At startup, the Agent loads local.json from the node's working directory. No device is bound by default. Mock tasks can run immediately. The node administrator chooses all engines and launch settings. Keep real credentials, device addresses, and project resources out of the repository.

## Reuse an existing installation

Run `maacloud setup ROOT NODE` on the execution node. By default, the command only prints the configuration to the terminal. Review it, then append `--write` to the original command to create `ROOT/agent/NODE/local.json`. The command never runs discovered programs, installs dependencies, or overwrites existing configurations. If a node already has a local.json file, merge the fields you need from the preview and restart the Agent. The node name in standalone mode is `local`.

```sh
# For a running desktop game, start in read-only mode. Substitute your local paths
maacloud setup state local --maa /opt/maa \
  --x11 'Full window title'

# Use an existing local headless display and the maa-cli data directory
maacloud setup state local --maa auto \
  --rrwl "$XDG_RUNTIME_DIR/rrwl-play/control.sock" --window 1

# Reuse an existing PI project, its native libraries, and an Android device
maacloud setup state local --project /opt/MaaEnd/interface.json --controller ADB \
  --framework /opt/MaaEnd/maafw --serial 127.0.0.1:5555 --adb /usr/bin/adb
```

- `--maa` accepts the path to an installation directory, a library file, or an executable from the same installation. On Linux, `auto` follows the [maa-cli data directory conventions](https://github.com/MaaAssistantArknights/maa-cli/blob/main/crates/maa-dirs/src/lib.rs) to look for MAA_DATA_DIR, XDG_DATA_HOME/maa, or ~/.local/share/maa and uses the lib and resource directories inside it. For a custom resource directory, add `--maa-resource /path/to/resource`. When resources and libraries are installed separately, the generated maa_resource_root points to the parent of resource.
- `--project` accepts the project root or interface.json. Specify the controller name from the manifest. If the project bundles a maafw shared library, setup records its directory in framework_dir. Extensions, pre-tasks, and remote browser control are disabled by default. Authorize them locally on the node as needed. You can configure both engines in one command.
- `--framework` accepts an existing MaaFramework library directory or library file. If omitted, setup checks the project root, maafw, bin, lib, and `MAAFW_BINARY_PATH` in that order. Use “Inspect resources or devices” to verify the native library and resources. This check runs no project extensions.
- You can keep using your existing launcher or service to manage a game. The Agent connects to an authorized ADB device, an isolated rrwl window, or a specific window in the current X session. The first X11 connection is read-only by default. After verifying the target, use `--input` to generate a configuration that enables input. On rrwl and ADB, signed tasks can control the instance. Browser takeover requires separate local authorization.

After saving one of the sample configurations, run `maacloud standalone state`. For a separate node, follow [Pairing and deployment](deployment.md). Before the first run, stop any other automation controlling the same instance.

## Launch local games on demand

By default, the node connects only to games that are already running. To let scheduled tasks open the PC client, save a separate `game.json` file locally. The example below runs an existing foreground client on a dedicated rrwl display. Use absolute paths for your system. For native Wayland clients, you can remove `--xwayland`. With the node's `--game` option, you can also set `program` directly to the native Wayland client and keep only the client's arguments. The node selects the display from the control socket and clears the inherited X11 connection.

```json
{
  "program": "/opt/bin/rrwl",
  "args": ["run", "--xwayland", "--", "/opt/games/example/start"],
  "cwd": "/opt/games/example",
  "env": {"RRWL_INSTANCE": "play"}
}
```

```sh
# Keep the display running with a local service or in another terminal
RRWL_INSTANCE=play RRWL_LAYOUT=fullscreen /opt/bin/rrwl serve 1280 720

# Optional. Check the launch configuration separately in the foreground first
maacloud launch ./game.json

# Preview the configuration. After reviewing it, add --write to create a new node configuration
maacloud setup state local --maa /opt/maa \
  --rrwl "$XDG_RUNTIME_DIR/rrwl-play/control.sock" --game ./game.json
```

On an existing node, set `"game_profile":"/absolute/path/game.json"` in `local.json` and restart the Agent. The launch file can be up to 64 KiB. Only `program` is required. Arguments pass directly to the program without shell expansion. If you use a compatibility layer, reuse the foreground command, working directory, and environment you have verified locally. Put each argument in a separate entry in `args`. The file authorizes program execution, so restrict local read and write access and keep account credentials out of it. Third-party launchers can use [game-launcher](../crates/game-launcher/) directly.

- **rrwl** requires a dedicated fullscreen instance that reports `window_count` and `next_window_id` in `/output/info`. The node sets `RRWL_SOCKET` in the launch environment to the control socket path. Specifying `--window` pins the window ID. If omitted, the node initially reuses window 1 and follows a new ID only when launching on demand on an empty display. It refuses to switch when other windows are present. If an external window with a higher ID survives a node restart, verify it locally and bind it explicitly.
- **X11** uses an existing client or foreground launcher as `program`. Specify `--x11 'Full window title' --input --game ./game.json`. The node uses its existing DISPLAY and XAUTHORITY without pinning a window ID or PID. Even a hidden window with the same title blocks a duplicate launch. The node sends input only when it can identify a unique match.
- **Lifecycle** Bind both engines to the same window if they share a launch configuration. The node launches the game on demand only when an authorized, non-mock task starts. Checking resources, saving templates, creating schedules, and viewing never launch the game. Stopping a task leaves the game running. On a normal shutdown, the node stops the foreground process it launched. Existing windows remain under external control. Use a foreground program that stays running. Avoid launchers that immediately exit after spawning a background process.
- **Login and updates** Handle game login, updates, voice selection, and platform pop-ups locally. A ready window only confirms that the node can capture frames. First verify that your actual configuration reaches an interactive screen with the account signed in.

### CloudWeb browser instances

Web clients can use rrwl, an installed browser, and a PI custom controller. Adapt the following local launch configuration for the node's `--game` option by replacing the executable, dedicated profile directory, and page path. Give each instance its own browser profile so the browser on your personal desktop does not handle the request.

```json
{
  "program": "/usr/bin/google-chrome-stable",
  "args": [
    "--ozone-platform=wayland",
    "--no-first-run",
    "--disable-sync",
    "--user-data-dir=/home/games/profiles/web-01",
    "--app=file:///opt/games/web/index.html"
  ]
}
```

The node captures and controls only this display. The page URL and launch arguments come from a local file. Have the PI task look for a sign that the page is ready before clicking to avoid interacting with the browser's startup screen. The [isolated browser test](../tests/launch/cloudweb.rs) verifies this setup with a local page. It does not use any cloud gaming provider's account, login, or payment APIs.

## Wait for the device after boot

Optionally set `"wait_ready_seconds":90` on the node. Before starting a real task, the node waits for the bound Android device to finish booting, the specified rrwl window to be mapped, or the X11 window to become visible. The range is 0–600 seconds. The default is normally 0, which skips the wait, or 60 seconds when a local launch configuration is enabled. The wait counts toward the task timeout. Allow enough time for engine loading and execution as well. If the device stays unavailable, the node ends this run without switching devices or repeating any game actions already performed.

Under “Inspect resources or devices,” you can select a configured device individually. The corresponding commands are `{"action":"start","engine":"inspect","target":"adb"}` and `{"action":"start","engine":"inspect","target":"rrwl"}`. A standalone check allows five seconds by default if no wait is configured. Device checks read only the boot flag or window state. They do not check the game account, device lock state, or login status. The [ADB documentation](https://developer.android.com/tools/adb) explains that the system may still be booting after a device connects, so the check uses [Android's sys.boot_completed flag](https://android.googlesource.com/platform/system/core/+/refs/heads/main/rootdir/init.rc). If the device does not expose this property, you can keep the default setting.

## Classic MAA

Install the full MaaCore directory for your system, including the native library, its adjacent shared library dependencies, and resource. A separate Rust subprocess dynamically loads the [MaaCore C API](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.17.5/include/AsstCaller.h) without depending on MaaFramework. Authorize the Android device locally in advance and verify that it appears in `adb devices`. You can connect Redroid, Waydroid, and remote Android instances through an existing local ADB configuration.

```json
{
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

### Official server daily routine

If the node allows both StartUp and Award, select “CN daily routine” from the classic MAA dropdown. Select only the steps you need, review the generated task parameters, and run the routine once. Sign in to the game locally first. Open the game in advance unless you have configured on-demand launch. Handle login confirmations, agreements, or voice selection locally before proceeding.

The node sends one step at a time to MaaCore and waits for a success callback before sending the next. A failed or stopped step or a missing completion callback ends the routine. If the engine detects defeat, the node also tells it to stop the current task to prevent a native retry. Completed actions cannot be rolled back. Check remaining Sanity, proxy cards, and base status before running the routine again.

| Step | Selected by default | Behavior |
|---|---|---|
| StartUp | On | On desktop, controls only the bound window. Clear this option if you are already on the home screen |
| 1-7 | Off | One Auto Deploy run with the series count set to 1 |
| Current Annihilation | Off | One run that may consume a PRTS Annihilation Proxy Card. Check weekly progress in the game first |
| Credits | On | Visit friends, with shopping and credit battles disabled |
| Base | Off | MAA rotates staff automatically, changing assigned Operators. Drone acceleration and restocking are disabled |
| Mission rewards | On | Claim daily and weekly mission rewards only, excluding mail and recruitment rewards |

Both battle types disable Sanity Potions, expiring potions, and Originite Prime refills. The UI shows only steps allowed by the node. Saving a template preserves your current selections. Before creating a recurring schedule, check whether you want to repeat battles and shift changes.

The task log extracts task status, facility steps, pre-battle Sanity, and available settlement counts from [MaaCore callbacks](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.17.5/docs/zh-cn/protocol/callback-schema.md). It shows only predefined names and numbers within limited ranges, omitting accounts, Operator lists, and raw callbacks. A click on the friend visit entry, Claim Credits, or Collect All confirms only that the engine performed that step. Check the game to verify what you received. After a defeat, the node marks the run as failed even if the engine reports that the task chain completed. Debug files generated locally by third-party engines may contain sensitive data.

The default maa_touch_mode is adb. Depending on the device, you can switch to minitouch, maatouch, or MaaFwAdb. These alternatives may need to write helper programs to the device. Enable them only as needed.

## Linux windows

For Arknights on PC, first **set UI scale to 100%** under “Settings → Game” and use a 16:9 resolution such as 1280×720 or 1920×1080. A smaller mouse pointer can reduce obstruction. Set the window resolution and in-game scale separately. See the [MAA v6.17.5 PC requirements](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.17.5/src/MaaWpfGui/Res/Localizations/zh-cn.xaml#L1759-L1761). Sign in to the game locally.

### Who handles game recognition?

MaaCore recognizes the game screen and chooses actions. The local MaaCloud worker supplies frames and applies the resulting input to the selected window. The coordinator never sees those frames. The web console displays tasks, logs and session controls.

For the CN PC client on rrwl and X11, MaaCloud enables extra checks by default when the loaded MaaCore reports `v6.17.5`. The [stock battle sequence](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.17.5/resource/tasks/tasks.json#L1202-L1233) can reach Start without a positive match for the Auto-Deploy check mark. This matters on a PC layout where the proxy control may go unrecognized.

- The worker loads a temporary set of [MaaCore task rules](https://docs.maa.plus/en-us/protocol/task-schema.html) and template variants. MaaCore runs those rules, including OCR against the actual CN game labels. The installed resources stay unchanged.
- MaaCloud checks home-screen scale and visible staffing counts directly on the node. It also monitors MaaCore callbacks for failures that should stop later steps.

The checks cover selected daily tasks. Other languages, event stages, and alternative UI themes remain unverified.

### What the PC checks cover

- **UI scale checks** use the Terminal, Missions, and Base markers on the default theme's home screen. The node reports 90% or 100% only when at least two markers match and agree. Read-only capture logs the result. A regular task stops if the node detects 90%. If StartUp is the first step and an announcement covers the home screen, the node checks again during StartUp. Tasks containing only Custom steps skip this check. Verify the scale manually for unfamiliar layouts or if no message appears. The node never changes the scale automatically.
- **Regular stages** require a check for the Auto Deploy indicator before battle. If Auto Deploy is off, MaaCore tries to click “Auto Deploy” and proceeds only after confirming the check mark. Annihilation delegation requires recognition of both the card name and “Confirm use.” After settlement, the node checks for the Auto Deploy indicator again. If it has disappeared, the node leaves it unchecked. A missing indicator before the run limit is reached or an Auto Deploy error prompt causes the node to stop and report an error.
- **Daily and weekly rewards** are identified by the text on each tab. The rules limit consecutive clicks to dismiss pop-ups.
- **Base tasks** use a larger search area for the base entrance in the default theme to avoid opening the theme editor by mistake. The node adapts local templates for production facilities, Battle Records, and the “Work Status” label while preserving the original templates and the engine's staffing checks.
- **Automatic shift safeguards** require every Infrast step in the routine to explicitly specify `"mode":0`. When MaaCore detects the staffing entry for a Factory or Trading Post, it first tries to select “Unassigned.” The filter may stay active. If a reassignment conflict appears, the node blocks the second confirmation and stops. It also reports an error if shift confirmation is missing after entering a production room. A confirmation record only proves that the click step ran. Check staffing and production in the base overview after the first deployment or a resource change.
- **Vacancy notices** use the current frame after the automatic shift change above. You can also open the base overview in the game, scroll to the production area, keep the view still, and run “MaaCore · Window capture (read-only).” In the two tested overview layouts, normal and zoomed out, the log summarizes visible rooms and possible vacancies only if at least two level 3 Factories or Trading Posts are readable and staffing counts agree across two consecutive frames. Hidden or obscured rooms may be missed. The notice leaves the task result unchanged and never fills vacancies automatically. Even if it reports zero vacancies, verify unreadable rooms and actual production status.

### Using the installed rules unchanged

If your installation already includes its own adaptations, set `"maa_pc_guard":false` in the node's local.json to disable the PC recognition adjustments and scaling checks above. Other versions use the engine's original recognition rules by default. You can set this option to true after verifying that task names and resources are compatible. It has no effect on ADB or PI v2. The node also checks whether rrwl input is in use before starting. A viewing session may run concurrently.

For the first check, start the game manually on the node. For X11 or XWayland, the Agent must share a trusted X session with the game and have access to DISPLAY and its authorization file. The window adapter uses Rust's x11rb. Run `xprop _NET_WM_NAME WM_CLASS _NET_WM_PID`, click the target, and verify its full title. The following example enables only window inspection and viewing.

```json
{
  "maa": "/opt/maa",
  "maa_backend": "x11",
  "x11": {"title": "Replace with the full window title", "input": false},
  "wait_ready_seconds": 20,
  "video": "x11",
  "allow_control": false
}
```

1. In the console, open “Inspect resources or devices” and select “MaaCore · Window capture (read-only).” The corresponding request is `{"action":"start","engine":"inspect","target":"maa_window"}`. It connects to MaaCore and checks window capture without queuing any tasks. Then use “Watch” to verify the target and what it displays.
2. If multiple windows share the same title, add class, pid, or id to x11 to narrow the match. The last two are integers and may change after a restart. The node refuses to act unless it can identify a single visible window. The session pins the window and stops using it if its size, title, class, or process ID changes. Remote requests cannot supply window selectors.
3. After verification, set `"input":true` on the node to allow window tasks. Browser takeover also requires `"allow_control":true`. Restart the Agent after editing local.json. The node sends events directly to the window without moving the host pointer or changing focus. Some applications ignore these events. A dedicated display session is safer because X11 clients supply their own titles and PIDs, which cannot authenticate them.

Frame capture first tries to read the target window directly. If the window is partially off screen, the adapter tries to read its pixels through XComposite. If the server lacks support or the image is incomplete before the first repaint, move the window back on screen and check again. Start a new session after the window closes or is remapped.

Classic MAA uses ADB by default. If you set maa_backend to x11 or rrwl, use a local MaaCore build that supports [PlayTools v3](https://github.com/MaaAssistantArknights/MaaAssistantArknights/blob/v6.17.5/src/MaaCore/Controller/PlayToolsController.cpp). Version v6.17.5 has been verified. On Linux, the adapter uses an ephemeral loopback port and checks /proc/self/fd to confirm that the connection belongs to the current process. Window mode requires no serial. Set `"start_game_enabled":false` in StartUp. The adapter fits the window image into 1280×720 without stretching, fills unused space with black, maps touch coordinates back to the original image, and rejects touches in the padding. Prefer a 16:9 game window. At other aspect ratios, the game's interface may fall outside the recognition regions defined by MAA resources.

For rrwl, switch to `"maa_backend":"rrwl","video":"rrwl"` and identify the window with socket and window as described below. For PI v2, set `"backend":"x11"` or `"backend":"rrwl"` separately, using the same window and the project's controller and resource. X11 mode supports Custom, Linux, WlRoots, and Win32 desktop controllers. It provides frame capture, single-touch taps and drags, and common keys. Text input is unavailable. The node's local configuration manages game launch separately.

## MaaFramework and MaaEnd

The node uses the [MaaFramework Rust bindings](https://github.com/MaaXYZ/maa-framework-rs) to load native libraries dynamically for each project. The `maafw` directory bundled with **MaaEnd Linux v2.23.0** contains v5.13.0-beta.1, which connected successfully to both native extensions in that package during testing. A standalone PI v2 project was also tested with MaaFramework 6.0.0. Extension protocols can vary between versions. Loading resources successfully does not prove that extensions can connect. Prefer the library bundled with the project.

```json
{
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

The runtime looks for the directory containing `libMaaFramework.so` in `framework_dir` first, then in `MAAFW_BINARY_PATH`. An invalid explicit path causes an immediate error. With `trust_agents` enabled, the runtime can also use the project's `maafw` directory. To reuse an existing installation, point `setup --framework` at the SDK directory or its `bin` subdirectory, then check the generated `framework_dir`.

Verify the project's source before enabling `trust_agents`. Extension programs must reside in the project directory or at absolute paths listed in the node's `interpreters` mapping. Third-party projects with scripted extensions must still supply the appropriate interpreter. Pre-tasks must also be listed by name in `allow_pretasks` and selected in the task or preset.

MaaFramework selects ADB methods automatically by default. To require standard ADB capture and input, set `"adb_capture":"Encode"` and `"adb_input":"AdbShell"` on the node. See the [controller mappings](../src/native/framework/controllers.rs) for other values. These settings are independent of MaaCore's maa_touch_mode.

| Action | Example request |
|---|---|
| List locally available options | `{"action":"catalog"}` |
| Check resources | `{"action":"start","engine":"inspect","target":"maafw"}` |
| Run a preset | `{"action":"start","engine":"maafw","preset":"QuickDaily"}` |
| Task list | `{"action":"start","engine":"maafw","tasks":[{"name":"VisitFriends","option":{}}]}` |

The node supports a common subset of [ProjectInterface v2](https://maafw.com/docs/3.3-ProjectInterfaceV2/), including JSONC, import, nested options, resource overlays, presets, and external Agents. Checkbox groups enforce min_count and max_count and merge selections in the order declared in cases. Presets filter out disabled tasks and those incompatible with the controller. Manually entered lists report incompatible entries as errors. The JSON editor supports multiple tasks and the global and pretask objects. The hotkey table covers Latin letters, digits, F1–F12, and common modifiers. Input validation uses Rust regular expressions and reports unsupported lookaround and backreferences as errors. Coverage of upstream extensions and platform controllers is incomplete. The current build targets Linux. Native Win32 support still needs porting and verification.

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
  "project": "/path/to/maacloud/tests/fixture",
  "framework_dir": "/opt/MaaFramework/bin",
  "controller": "Desktop",
  "backend": "rrwl",
  "socket": "/run/user/1000/rrwl-demo/control.sock",
  "window": 1,
  "video": "rrwl",
  "allow_control": true
}
```

With backend set to rrwl, a custom controller captures the window and injects input. With MaaEnd's Wlroots profile, this adapter can replace the original controller and uses evdev key codes. rrwl defaults to Pixman, which suits applications that support wl_shm. Manage containers and game login locally.

### Dedicated GPU display

For hardware rendering, start a build with EGL and linear DMA-BUF support from the [rrwl](https://github.com/yuioto/rrwl) directory. Select a render node that matches your local permissions and graphics card. The client and compositor should use the same GPU.

```sh
# Terminal 1
RRWL_INSTANCE=play RRWL_LAYOUT=fullscreen RRWL_RENDER_NODE=/dev/dri/renderD128 \
  ./target/release/rrwl serve 1280 720
# Terminal 2. Replace the example command with a local foreground application
RRWL_INSTANCE=play ./target/release/rrwl run --xwayland -- vkcube --wsi xcb
# Terminal 3. Check the renderer, window ID, and socket directory
RRWL_INSTANCE=play ./target/release/rrwl read /output/info
RRWL_INSTANCE=play ./target/release/rrwl ls /windows
echo "$XDG_RUNTIME_DIR/rrwl-play/control.sock"
```

The example below points classic MAA and video at the same window. Set socket and window from the previous command's output and start with a read-only maa_window check. Remote takeover requires enabling allow_control separately. This setting leaves authorized automation tasks unrestricted.

```json
{
  "maa": "/opt/maa",
  "maa_backend": "rrwl",
  "video": "rrwl",
  "socket": "/run/user/1000/rrwl-play/control.sock",
  "window": 1,
  "allow_control": false
}
```

A rootful Xwayland instance occupies one rrwl window. Capture includes everything visible on that display, and input follows the display's focus and coordinates. Run only programs from the same trust group in each instance. If an application forwards its launch request to an existing desktop process, check the video first. `rrwl run` exits with the foreground process. Verify the window ID again after restarting the display.

### Viewing and taking control

Use a version of rrwl that supports `guard`. The input process opens a guard connection when it sends its first keyboard or mouse event. If it exits unexpectedly, the compositor releases the keys and mouse buttons held in that window. Operators should still avoid competing for the same seat. In the rrwl repository, run `cargo test --release --test headless apps::chrome -- --ignored` to verify that Chrome runs as a Wayland client, repaints, and accepts input.

Set video to rrwl, x11, or adb. Built-in str0m and OpenH264 handle media. The browser must support H.264. Video keeps its aspect ratio, with the longer side capped at 1280 pixels and the shorter side at 720, targeting up to 24 frames per second. Input uses the original window dimensions. By default, allow_control is off. When control is enabled, the browser puts the user-confirmed run ID in the signed offer's stop_run_id field. The node stops that task and transfers control in one request. If the ID has changed, the node refuses to stop the task. If the subsequent handshake fails, the task does not resume automatically. Click the video to give it keyboard focus. Desktop windows support left clicks, dragging, and common keys. ADB supports taps and swipes. After you disconnect or the session ends, the usual grace period still applies to other scheduled jobs that have fallen due. Each node accepts one video session at a time, for up to five minutes.

WebRTC uses only host candidates by default. You can set stun in local.json and set MAACLOUD_STUN separately when starting the UI. Use a trusted service's stun: URI. If a direct connection fails, video never falls back to a server relay. Connectivity across restrictive NATs is not guaranteed. TURN is currently unsupported. The coordinator has no media upload endpoint.
