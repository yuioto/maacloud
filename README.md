# MaaCloud

Run classic MAA or MaaFramework ProjectInterface v2 projects on your own devices. The coordinator manages the node registry, heartbeats, and encrypted message delivery. Execution nodes run tasks. The trusted client handles signing, decryption, and display. Remote video uses a direct WebRTC connection.

## Try standalone mode

On Linux x86_64, install a Rust 2024 toolchain, C/C++ build tools, CMake, and pkg-config before running the following commands.

```sh
cargo build --locked --release
./target/release/maacloud standalone
```

Open the local link printed in the terminal and choose a mock task under “New task”. When it finishes, click “Log”. By default, MaaCloud stores identities and the database in the state subdirectory of the current directory. The UI listens on 127.0.0.1:8787. Use `maacloud standalone /path/to/state 8790` to change the directory and port. Keep the link and local files private.

A single executable bundles the web UI, SQLite, Rust node adapters, and a WebRTC video encoder. Both the runtime and tests use Rust. The execution node uses locally installed engine libraries, project resources, extensions, ADB, or display services as needed. The repository excludes games, accounts, and third-party engines.

If you already have MAA or MaaEnd, [reuse your local installation with maacloud setup](docs/engines.md#reuse-an-existing-installation). For an existing Linux game window, choose X11, XWayland, or rrwl in the [local window settings](docs/engines.md#linux-windows). Test read-only capture first and verify the target before enabling input. By default, you keep using your own launcher. You can also configure the node to [launch local games on demand](docs/engines.md#launch-local-games-on-demand) without linking a gaming platform account.

## Unattended operation

Prepare the authorized device and game environment, check the resources, then verify the task with one manual run. Save the task as a node template and append steps for the same engine as needed. Expand “Schedule”, choose the first run time and “Daily for 30 days”, then review the runtime limit and grace period before saving the schedule. As long as the execution node and device remain available, runs continue even if you close the web page or temporarily lose the coordinator. After a timeout or unexpected interruption, check the device before resuming the schedule.

## User guides

- [Fixed and elastic workers on local hosts, cloud VMs and Kubernetes](docs/workers.md)
- [Offline and managed incident response, MCP agents and visual recovery](docs/agents.md)
- [Directory layout, database, communication, and roadmap](docs/architecture.md)
- [Pairing, remote deployment, command line, and scheduling](docs/deployment.md)
- [Classic MAA, MaaEnd, rrwl, and WebRTC](docs/engines.md)
- [Standalone Rust launcher library and third-party launcher examples](crates/game-launcher/)
- [Security boundaries and message formats](docs/security.md)
- [Testing and compatibility](docs/testing.md)
- [Unattended automation projects and design trade-offs](docs/alternatives.md)

## Design

| Process | Stored state | Network |
|---|---|---|
| serve | SQLite WAL, last-seen times for nodes, transport credential hashes, and a short-lived queue of encrypted messages | HTTP, with external HTTPS termination required across machines |
| agent | Authorization keys, device settings, run history, offline schedules, and logs | Polls the coordinator and connects over WebRTC on demand |
| fleet | A list of enrolled seats and a concurrency cap | Runs fixed and on-demand agents on a trusted host or manages isolated Kubernetes Pods |
| ui / call | Local signing and decryption keys, node public keys | The client connects directly to the node for media and sends commands through the coordinator |
| mcp / respond | Separate optional delegated identities | A user agent or control-plane service requests only the operations authorized by the node |

Each node binds to one execution instance. Use distinct configurations and instance names for multiple instances. Each instance runs only one task at a time. Stop automation before taking control of input. The user signs schedule authorizations, which the node stores locally. The coordinator alone cannot forge new commands, though the control plane can refuse delivery. The security design has yet to undergo an independent audit.

The current implementation is suitable for personal self-hosting trials on trusted devices. It includes one-way offline pairing, one operator identity per node, HTTP short polling, and SQLite. It provides no public multi-tenant management, TURN relay service, or remote API for arbitrary command execution.

## License

The original platform code is dual-licensed under MIT or Apache-2.0. Dependencies and external projects retain their own licenses. The build compiles the [MaaFramework Rust bindings](https://github.com/MaaXYZ/maa-framework-rs) (LGPL-3.0) into the executable, which loads the engine dynamically at runtime. The video encoder uses OpenH264 built from source. Before redistributing binaries, read the [bindings license](https://github.com/MaaXYZ/maa-framework-rs/blob/main/LICENSE.md) and the [OpenH264 FAQ](https://www.openh264.org/faq.html) and check the applicable licensing terms. Follow the terms of use for your games and devices.
