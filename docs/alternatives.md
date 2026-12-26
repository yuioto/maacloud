# Unattended automation projects and design trade-offs

This comparison draws on public project documentation as of 2026-12-26. The table reflects each project’s stated capabilities. We neither signed in to third-party services with real accounts nor deployed each project for testing. Public documentation alone cannot establish whether a complete self-hosted backend is available or an online service is still operating. Verify each separately.

## Which projects can run unattended long term?

The test is whether, after setup, users can walk away and the next task will still start, run, and finish on its own. Also consider who maintains the device, how duplicate actions are prevented, and who checks the game state after a failure.

| Project | Automation scope and prerequisites | MaaCloud design choices |
|---|---|---|
| [arknights-server](https://github.com/hukaixukai/arknights-server) | Self-hosted MAA + ReDroid on Linux. Starts Android on schedule and stops the container afterward. Supports multiple accounts, screen mirroring, base shifts, and optional notifications | The closest match for a low-power home node. We use readiness checks and on-demand remote control. Local tools manage container startup and shutdown so the agent needs no access to the full container management API |
| [Ark Knight](https://github.com/Lax/arkknight) | Uses MAA to switch accounts and verify the UID, then hands base management to mower. Accounts must already be signed in. Rotates accounts by time window, priority, and time slice, with timeouts and backoff after failures | We use task time limits and pause on faults. Shared account switching requires both engines to reliably verify the active identity. For now, each node has its own device |
| [MaaDailyDuty](https://github.com/MYQFJ23333/MaaDailyDuty) | Coordinates scheduled Windows startup with a user session, checks running windows, runs MAA and MaaEnd in sequence, limits successful daily runs, then cleans up processes and shuts down | We use startup readiness checks, time limits, and duplicate prevention. The platform leaves the computer running because it may have other work to do |
| [AUTO-MAS scheduling](https://doc.auto-mas.top/docs/task-scheduler.html) and [MaaEnd configuration](https://doc.auto-mas.top/docs/script-guide/maaend.html) | Queues multiple local automation projects to run on a schedule or at startup. The documentation warns that overlapping triggers can start a project twice | We support saved task templates and combining steps for the same engine. On restart, the node checks only existing schedules to avoid triggering an extra run. Use separate schedules for different engines for now |
| [maa_docker](https://github.com/CoronaAustralis/maa_docker/blob/master/readme.md) and [MAA-FnOS](https://github.com/mydanyi/MAA-FnOS) | Bring your own Android device or emulator. Use a web UI to manage persistent task groups, schedule runs, or view history | We store templates and history on the node. Editing a template leaves authorized schedules unchanged so the next run is unaffected |
| [Inquisition](https://github.com/AegirTech/Inquisition) | An ArkLights-based cloud control backend for multiple devices with task dispatch, load balancing, logging, and push notifications | A useful reference for device pools. We currently bind signed authorizations to specific nodes. The coordinator cannot redirect a task to another machine |
| [Closure Studio](https://github.com/closure-studio/ReadMe) | Public documentation describes cloud-based daily automation for multiple accounts without a user-supplied device, including base management, Sanity use, and mission reward collection | We take inspiration from the simplified daily setup. Users manage their own devices and game credentials. The coordinator never receives login passwords |

**For long-term automation on your own machine, start with device management in arknights-server and Ark Knight. To run both Arknights and Endfield, look first at AUTO-MAS and MaaDailyDuty.** Both use cases can share scheduling, status, and logs. Each engine remains responsible for game recognition, base strategy, and task-specific parameters.

## What related projects solve

- Useful references include ordered custom tasks and run summaries in [maa-cli](https://docs.maa.plus/zh-cn/manual/cli/usage.html) and dynamic configuration and scheduling in [MFAAvalonia](https://github.com/MaaXYZ/MFAAvalonia/blob/master/README.md). The dashboard shows a preview of task parameters, run duration, and logs. Multiple-selection limits and merge order follow [PI v2](https://maafw.com/docs/3.3-ProjectInterfaceV2/).
- [Wolf](https://github.com/games-on-whales/wolf) and [Neko](https://github.com/m1k1o/neko) demonstrate containerized desktop streaming and remote control from a browser. They offer useful comparisons for display and input handling. Currently rrwl uses software rendering, and the browser connects directly to the node. Hardware codecs and multi-user sharing are outside the current scope.

## What MaaCloud can automate today

1. Prepare the device, local permissions, engine, project package, and a game session that is already signed in. Use “Inspect resources or devices” to verify the binding. Each node runs one automation task at a time.
2. Save templates, combine steps, then sign and send a schedule. The daily shortcut preselects 30 runs. Schedules have an end date and a limit of 365 runs, so renew them for long-term use. Authorized schedules remain active when the coordinator or browser shuts down.
3. When work is due, the node selects the latest valid time slot. You can configure how long to wait for device startup, the total runtime limit, and the grace period for a late start. Watch the screen during a run or stop the task to take control. A timeout or unknown result pauses further runs on the affected schedule for review. Ordinary failures stay in the history with no automatic retry for that run.

More complete unattended operation requires long-term testing on real devices. If offline devices cause most failures, prioritize local adapters for starting and stopping instances. If game updates or expired logins cause most failures, prioritize optional encrypted alerts. Shared account pools, automatic updates to executable code, unconditional retries, and automatic shutdown are deferred. Each requires extra permissions or a reliable way to tell whether a task has already changed the game state.

See [distributed deployment and recovery](deployment.md), [engine integration](engines.md), and [test coverage](testing.md).
