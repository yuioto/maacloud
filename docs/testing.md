# Verification

Run these tests from the MaaCloud repository root. The tests generate credentials in temporary directories. Network tests require permission to create local TCP and Unix sockets.

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
python3 -m unittest discover -s tests
node --check web/app.js
cargo build --release --locked
export MAACLOUD=target/release/maacloud
python3 tests/standalone.py
python3 tests/network.py
# Linux with pidfd and Python os.pidfd_open support
python3 tests/orphan.py
```

- standalone clears PATH for the service process, starts the embedded coordinator, console, and execution node, and runs a mock task through the local authorization API.
- network starts separate processes, checks status, stops tasks, reads encrypted receipts, and verifies that the control plane's SQLite database contains none of the test plaintext. It keeps a simulated Android device in the booting state, confirms that the Python process started by a signed command is terminated on timeout, then checks device readiness again. The test also rejects a duplicate Agent, stops the coordinator, verifies that a local schedule completes offline, then restores the service and checks the run ID.
- Rust tests cover signatures, tampering, incorrect recipients, expiration, reply binding, replay, isolation between nodes, database restarts, authorization to save templates, offline scheduling, grace periods for late runs, pausing and resuming, and unexpected interruptions.
- orphan terminates only the temporary Agent it created, uses a pidfd to confirm that the worker also exits, then restarts the Agent, checks for the unknown state, and starts a new device probe. network also verifies that PI password defaults stay out of the catalog and that templates containing passwords cannot be saved.

## Real Wayland and browser tests

First build [rrwl](https://github.com/yuioto/rrwl) in release mode in a sibling directory, or set RRWL_BIN. Install Zenity, Chrome, and the Python test environment. Browser tests use a temporary profile and leave personal browsing data untouched.

```sh
python3.12 -m venv .venv
.venv/bin/python -m pip install -r requirements.txt playwright
export CHROME=/usr/bin/google-chrome-stable
.venv/bin/python tests/adb.py
.venv/bin/python tests/engines.py
.venv/bin/python tests/browser.py
```

The adb test uses a temporary script to simulate a 720p device and checks the screenshot and tap commands issued by the real MaaFramework engine. With MAA_ROOT set, it also invokes a real MaaCore Custom task using the AwardCheckSkip no-op from the v6.17.5 resources. No Android device is required.

To test unattended operation with real engines and a simulated device, run `MAA_ROOT=/opt/maa .venv/bin/python tests/hosted.py`. The same interpreter must be able to load MaaFramework, and the MAA installation must include the no-op above. The test uses the signed API to create two schedules due at the same time, stops the coordinator, and restarts the execution node. It then checks the temporary database and logs to verify that the tasks ran serially, each reported success, and the simulated device received the expected number of taps.

The engines test checks that an isolated rrwl window is mapped, runs DirectHit and Click through MaaFramework, then forcibly terminates the test process to verify that rrwl automatically releases input. The browser test switches between two nodes and checks forms, multi-select limits, saving and appending templates, creating daily schedules, pausing and resuming them, skipping one run, and keeping schedules intact after their templates are deleted. It also checks logs, WebRTC video, held keys and their release on disconnect, simulated Android taps, and the layout at 390 pixels wide. A schedule comes due while another task is running so the test can verify that it cannot interrupt a takeover and that the pending job can run after disconnection.

## Isolated XWayland windows

On Linux, install Xwayland and libxcb and reuse the browser test environment above. The tests use a private Xauthority file and a temporary rrwl display, so they require no actual game window. Before running them, verify that MAACLOUD and RRWL_BIN point to the builds under test.

```sh
.venv/bin/python -m unittest discover -s tests -v
.venv/bin/python tests/x11.py
.venv/bin/python tests/desktop.py
# With MaaCore v6.17.5 installed, also check the real window controller and a no-op
MAA_ROOT=/opt/maa .venv/bin/python tests/desktop.py
MAA_ROOT=/opt/maa .venv/bin/python tests/pc_guard.py
# Optional. On nodes with EGL and DMA-BUF, also require Xwayland to provide DRI3
RRWL_RENDER_NODE=/dev/dri/renderD128 .venv/bin/python tests/x11.py
RRWL_RENDER_NODE=/dev/dri/renderD128 MAA_ROOT=/opt/maa .venv/bin/python tests/desktop.py
MAA_ROOT=/opt/maa .venv/bin/python tests/engines.py
```

- Unit tests cover ownership of loopback connections, protocol framing, interrupted drags, aspect-preserving scaling, rejection of input in padded areas, and read-only checks. If your sandbox blocks TCP, rerun the tests with local loopback connections allowed and confirm that none were skipped.
- pc_guard runs separately with a local copy of MaaCore v6.17.5, NumPy, and Pillow. It simulates the home screen, Auto Deploy errors, and staffing conflict prompts in memory. It verifies that no click is sent on a scale mismatch, when the home screen is revealed after an obstruction clears, on a staffing conflict, on an Auto Deploy error, or after defeat. The defeat case directly exercises the logic that runs after detection. The test connects only to a loopback port owned by the same process. It requires no game, rrwl, or device.
- x11 checks colors, unique window matches, targeted input, read-only policy, windows partially off screen, remapping, resizing, and destruction. desktop uses temporary node keys, two isolated windows, and a test project to check MaaFramework clicks, browser video, and key release. With MAA_ROOT set, desktop also checks classic MAA frame capture and a no-op on XWayland, while engines checks the direct rrwl connection.
- To retest a real client locally, first disable input as described in [Window setup](engines.md#linux-windows), run the window capture check, and compare the Watch view with the original window. Real clients, screenshots, accounts, and temporary window IDs are excluded from the test fixtures. Read-only verification cannot establish compatibility with every stage, resolution, or unattended workflow.

## External projects

Run these tests only on trusted local projects. See [Runtime environment](engines.md) for details.

```sh
# Check classic MAA, PI v2, or both as configured, without starting a game
MAACLOUD=target/release/maacloud python3 tests/installed.py state/agent/local/local.json

# Optional. Test both MaaEnd Linux v2.23.0 extensions with matching Python bindings
export MAA_ROOT=/opt/maa
export MAAEND_ROOT=/opt/MaaEnd
export MAAFW_BINARY_PATH="$MAAEND_ROOT/maafw"
MAAEND_AGENT_TEST=1 /opt/fw512/bin/python tests/engines.py
```

The test loads MaaEnd resources into a temporary project directory, copies the extensions, and adds a test click without running a game workflow. During testing, the v5.13.0-beta.1 extensions reported that SaveDraw, SaveOnError, and DrawQuality were unsupported. This did not affect the connection or test click. This test does not cover recognition accuracy in real games, individual stage tasks, taking control of Windows applications, NAT traversal over the public internet, or multi-user deployments.
