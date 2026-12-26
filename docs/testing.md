# Verification

Run from the repository root. The standard tests require only Linux, a Rust build environment, and permission to use local loopback sockets. They run without starting a game or requiring installed engines.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --release
cargo build --locked --release
```

The tests cover signatures and receipt binding, incorrect recipients, tampering, expiration, replay, isolation between nodes, recovery, schedules, templates, local authorization, launcher process ownership, PI v2, desktop protocols, PC recognition safeguards, and media input. To test the library for third-party launchers separately, run `cargo test --locked -p game-launcher`.

## Native engines and launcher

Run these tests only with trusted local installations. The tested setup uses MaaCore v6.17.5, MaaEnd Linux v2.23.0, [rrwl](https://github.com/yuioto/rrwl), Xwayland, Zenity, and Chrome. Adjust the paths to match your installation. Run the tests in groups because they require different isolated environments.

```sh
export RRWL_BIN="$PWD/../rrwl/target/release/rrwl"
export MAA_ROOT=/opt/maa
export MAAEND_ROOT=/opt/MaaEnd
export MAAFW_BINARY_PATH="$MAAEND_ROOT/maafw"
export CHROME=/usr/bin/google-chrome-stable
cargo test --locked --release --test native -- --include-ignored
cargo test --locked --release --lib native::classic::guard_tests -- --ignored
cargo test --locked --release --test launch -- --ignored
```

- `native` clears PATH and verifies that both shared libraries can read resources without an interpreter. A missing configured engine causes an immediate failure.
- `guard_tests` runs real MaaCore in separate processes with synthetic frames. It covers a scale mismatch, the home screen appearing after an announcement clears, a staffing conflict, an Auto Deploy error, and defeat. All five cases stop before sending a click. The defeat case directly exercises the logic that runs after detection.
- Another `guard_tests` case replays 1-7 from the Episode 1 map, skipping navigation to the map and the battle wait. After the Auto Deploy click, the test returns one more frame with the box unchecked. The engine may proceed to squad selection only once the check mark appears. The test verifies input order, actual settlement callbacks, and the number of times the engine exits the results screen. It uses no account and provides no evidence of a real stage clear or item drops.
- `launch` uses temporary keys and signed tasks to control Zenity on a dedicated fullscreen rrwl display. The native Wayland and `rrwl run` cases clear PATH. The case where both engines share Xwayland puts only Xwayland and xkbcomp on PATH. The tests verify that checks, mock tasks, and invalid tasks never launch the program, two valid tasks reuse the same window, the node follows a new ID after the window closes, and the node stops its own foreground program on exit.
- The Xwayland case also sends a signed one-time schedule after closing the window, stops the coordinator, and verifies that the node independently opens a new window and completes the task. The CloudWeb case requires Chrome. It loads a local page with a temporary profile, uses PI to detect a color and click, then checks the actual browser title for a change.

## System tests

All test entry points use the Rust test harness. The system tests start isolated processes with temporary identities and directories. Cargo supplies the MaaCloud executable. Set `MAACLOUD` to an absolute path only to test another build.

For the full suite, use the environment above. The installed-project test also needs an existing trusted node configuration with absolute paths. To run without that configuration, omit the export and add `--skip installed::installed` after the final `--`.

```sh
export MAACLOUD_LOCAL_CONFIG="$PWD/state/agent/local/local.json"
cargo test --locked --release --lib pinned_x11_windows -- --ignored
cargo test --locked --release --test system -- --ignored --test-threads=1 --nocapture
```

You can select individual tests without running the rest. For example, the following checks require only Linux, a Rust toolchain and loopback access.

```sh
cargo test --locked --test system -- --ignored standalone:: network:: orphan::
```

| Test | What it checks |
| --- | --- |
| `standalone` | Runs the embedded service with an empty PATH, signs a mock job and reads the result. |
| `delegation`, `mcp` | Exercise private replies, revoked keys, incorrect routing, MCP initialization, tool validation, duplicate requests and cancellation. |
| `responder`, `recovery` | Use a deterministic chat completion fixture and synthetic ADB. Verify real MaaCore and MaaFW failures, offline model requests, schema-constrained replies, observation-only diagnosis, images over MCP stdio, device and permission changes, stale crops, one tap and a separate verification result. These tests check the integration and do not measure model accuracy. |
| `fleet` | Scale from zero, run two seats concurrently, drain both on shutdown and preserve schedules through relay outages and worker loss. Check sleeping nodes in a private Chrome profile. |
| `kubernetes` | Exercise the REST driver against a loopback API fixture that runs an actual worker with a temporary profile. Verify identity checks and delete preconditions without a cluster. |
| `network` | Tests separate nodes and relay, duplicate agents, encrypted receipts, password fields, device timeouts, relay restart and offline schedules. |
| `orphan` | Replaces a temporary binary, kills the original agent, uses a Linux pidfd to confirm worker exit and checks recovery. |
| `adb` | Uses MaaFramework to capture a synthetic 720p device and tap it. With `MAA_ROOT` set, runs an inert MaaCore step too. |
| `hosted` | Restarts the node with the relay offline. Two signed schedules fire at the same time and run serially on the same synthetic phone. Requires both engines. |
| `engines` | Runs a PI project in a dedicated rrwl window. Checks capture, clicks and input release on process death. Also exercises installed engines when configured. |
| `browser` | Tests a two-node WebRTC handover, late replies, held keys, forms, option limits, logs, saved recipes, schedule controls, ADB input and a 390-pixel viewport. |
| `desktop` | Checks that a signed job and a browser can control one X11 window without touching another, releasing held keys on disconnect and leaving an external window open. Send a recovery gesture through rrwl and X11, verify window coordinates and check that an existing rrwl input lease takes priority. |
| `installed` | Copies the node configuration into a temporary workspace and reads the PI catalog and engine resources without starting a game. |

The ADB fixture is a small Rust executable compiled with `rustc` in a temporary directory. It never contacts a phone. The browser tests start Chrome with a temporary profile and an inherited DevTools pipe. They use neither a personal browser profile nor a listening debugging port. The separate X11 test runs on a private Xwayland display and checks window selection, read-only access, remapping, resizing, coordinates and destruction.

### Extended checks

```sh
# Observe a real five-minute signed grant while holding down a key.
MAACLOUD_MEDIA_EXPIRY=1 cargo test --locked --release --test system browser::browser -- --ignored --nocapture

# Load both trusted native extensions from MaaEnd Linux v2.23.0.
MAAEND_AGENT_TEST=1 MAAFW_BINARY_PATH="$MAAEND_ROOT/maafw" \
  cargo test --locked --release --test system engines::engines -- --ignored --nocapture
```

The expiry test samples decoded video frames and records when the node releases input and when the browser can reconnect. The extension test loads MaaEnd resources in a temporary project and adds one test click. To test the standalone PI fixture against a different SDK, point `MAAFW_BINARY_PATH` at its native library directory.

On systems with EGL and DMA-BUF, export `RRWL_RENDER_NODE=/dev/dri/renderD128` before rerunning the display tests. Adjust the path to the local device. GPU-backed Xwayland tests also require DRI3.

The fixtures use synthetic input. Before running a game, perform the [read-only window check](engines.md#linux-windows). The suite does not verify live account outcomes, native Windows control, internet NAT traversal or multi-user deployments.
