# game-launcher

A Rust library for launchers that run an existing game, compatibility tool
or wrapper. It has no dependency on MaaCloud, a storefront or a compositor.
Use a path dependency from another application.

```toml
[dependencies]
game-launcher = { path = "../maacloud/crates/game-launcher" }
```

## Run a local profile

```json
{
  "program": "/opt/games/demo/bin/game",
  "args": ["--windowed", "--profile", "Player One"],
  "cwd": "/opt/games/demo",
  "env": {"LANG": "en_US.UTF-8"}
}
```

Only `program` is required. Use absolute paths for the executable and
working directory. Arguments pass through literally, without shell expansion.
The child inherits the launcher's environment plus the configured overrides.
Keep secrets out of profiles, command lines and logs. Only open profiles from
a trusted local source. A profile can run code with the launcher's privileges.

```rust
use game_launcher::{Profile, Session, Start};
use std::{io, path::Path};

fn open_game(session: &mut Session, file: &Path, probe: impl FnOnce() -> io::Result<bool>)
    -> io::Result<Start>
{
    session.ensure(&Profile::read(file)?, probe)
}
```

Keep one `Session` per instance in the UI. The probe checks the configured
window when no owned process is running. Return an error if the display is
unavailable or the match is ambiguous. The possible outcomes are

- `Start::Attached` means an external instance was found. It is never stopped.
- `Start::Running` means the previously launched foreground process is alive.
- `Start::Spawned` means a new process was started with null standard streams.
  Wait for a usable window before sending actions.

Call `session.try_wait()` from the event loop to collect a completed child's
status once. Call `session.stop()` or drop the session to close a running
owned process. On Unix this first signals its process group. Use a foreground
command that lasts as long as the game. A daemonized or handed-off process
is outside the session's lifetime.

## Supply a display or custom I/O

Use `Profile::command()` for an ordinary `std::process::Command`, then
customize it before `Session::start(&mut command)` or `command.spawn()`.
With `Session::ensure_with` the same check can return `Ok(None)` to reuse
an existing window or `Ok(Some(command))` for a prepared program with
null standard streams. For example, [rrwl](https://github.com/yuioto/rrwl) provides
`ClientDisplay::connect(socket, Mode::Xwayland)` and
`display.configure(&mut command)`. Keep the display alive while the game runs.
The command-line equivalent uses `rrwl run --xwayland -- /absolute/game`.

For a minimal third-party launcher, add `rrwl = { path = "../rrwl" }`
beside the dependency above. Set `RRWL_SOCKET` to the private control socket
and run the launcher with the same `XDG_RUNTIME_DIR` as the compositor.
In this example `game.json` names the installed game directly.

```rust
use game_launcher::{Profile, Session};
use rrwl::launch::{ClientDisplay, Mode};
use std::{env, path::Path, thread, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let socket = env::var("RRWL_SOCKET")?;
    let mut display = ClientDisplay::connect(Path::new(&socket), Mode::Xwayland)?;
    let mut session = Session::default();
    let mut command = Profile::read("game.json")?.command()?;
    session.start(display.configure(&mut command))?;
    while session.try_wait()?.is_none() {
        display.check()?;
        thread::sleep(Duration::from_millis(100));
    }
    Ok(())
}
```

Use `Mode::Wayland` for a native client. To launch several X clients in
sequence, retain the same `display` while replacing the child command.

From the workspace root, `cargo test --locked -p game-launcher` tests the
library and `maacloud launch game.json` runs the same profile in the foreground.
See [node integration](../../docs/engines.md#launch-local-games-on-demand).
