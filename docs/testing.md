# Verification

Run from the repository root. The standard tests require only Linux, a Rust build environment, and permission to use local loopback sockets. They run without starting a game or requiring installed engines.

```sh
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --release
cargo build --locked --release
node --check web/app.js
```

The tests cover signatures and receipt binding, incorrect recipients, tampering, expiration, replay, isolation between nodes, recovery, schedules, templates, local authorization, launcher process ownership, PI v2, desktop protocols, PC recognition safeguards, and media input. To test the library for third-party launchers separately, run `cargo test --locked -p game-launcher`.

## Native engines and launcher

Run these tests only with trusted local installations. They require MaaCore v6.17.5, MaaEnd Linux v2.23.0, [rrwl](https://github.com/yuioto/rrwl), Xwayland, and Zenity. Adjust the paths to match your installation. Run the tests in groups because they require different isolated environments.

```sh
export MAACLOUD="$PWD/target/release/maacloud"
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

## Optional system and browser tests

Only the test tools require Python. These cases use Python 3.12, temporary identities, simulated devices, and a temporary browser profile. No physical phone is connected. Point `MAAFW_BINARY_PATH` to the existing MaaFramework native library directory. The standalone example project was also tested with 6.0.0. Browser tests require a local Chrome installation. X11 tests require Xwayland. Keep the other environment variables from above.

```sh
python3.12 -m venv .venv-tests
.venv-tests/bin/python -m pip install -r tests/requirements.txt
export CHROME=/usr/bin/google-chrome-stable
for test in standalone network orphan adb hosted engines browser x11 desktop
do
    .venv-tests/bin/python "tests/$test.py" || break
done
```

- `standalone` starts the embedded services with an empty PATH and runs a mock task. `network` checks separate deployments, duplicate Agents, encrypted receipts, password field protection, device readiness timeouts, coordinator restarts, and offline schedules. `orphan` first replaces a temporary copy of the executable and verifies that the running node can still start tasks. It then forcibly terminates that node, uses a pidfd to confirm that the task subprocess exits, and checks recovery and a read-only probe.
- `adb` simulates a 720p device and checks MaaFramework screenshots and taps. With MAA_ROOT set, it also runs MaaCore's AwardCheckSkip no-op. `hosted` requires both engines. It disconnects the coordinator, restarts the execution node, and verifies that two signed schedules due at the same time run one after the other.
- `engines` runs a PI test project in an isolated rrwl window. It checks DirectHit, Click, read-only probes, and input release after an unexpected process exit. With MAA_ROOT set, it also tests a MaaCore no-op and the task queue.
- `browser` checks switching between two nodes, forms, multi-select limits, combining templates, pausing and resuming schedules, skipping a run, logs, WebRTC video, key release, simulated Android taps, exclusive control, and the layout at 390 pixels wide.
- Running `MAACLOUD_MEDIA_EXPIRY=1 .venv-tests/bin/python tests/browser.py` also keeps a takeover session open for five minutes. The test holds a key down, checks that the decoded frame count keeps increasing, and records when the node releases the key and when the browser is ready to reconnect.
- `x11` runs native Rust tests on a dedicated Xwayland display. It checks hidden windows, colors, unique matches, targeted input, read-only policy, windows spanning screens, remapping, resizing, and destruction. `desktop` uses two windows to verify browser clicks, key release on disconnect, reuse of existing windows, and ownership of external windows after the node exits.

If EGL and DMA-BUF are available, set `RRWL_RENDER_NODE=/dev/dri/renderD128` before starting the display, then run `launch`, `engines`, `x11`, and `desktop`. Adjust the path for your device. The Xwayland tests require DRI3.

## Existing installations and extensions

```sh
# Use absolute paths in the local configuration. Only read the task catalog and check resources
.venv-tests/bin/python tests/installed.py state/agent/local/local.json

# Both native extensions bundled with MaaEnd Linux v2.23.0
MAAEND_AGENT_TEST=1 MAAFW_BINARY_PATH="$MAAEND_ROOT/maafw" \
  .venv-tests/bin/python tests/engines.py
```

The extension test loads MaaEnd resources into a temporary project directory, copies the extensions, and adds a test click. The test fixtures exclude real clients, screenshots, accounts, and window IDs. Before retesting a real game, run the [read-only window check](engines.md#linux-windows). These tests cannot verify every game scenario, takeover of native Windows applications, NAT traversal over the public internet, or multi-user deployments.
