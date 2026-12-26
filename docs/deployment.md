# Distributed deployment

For fixed cloud nodes, process pools or Kubernetes, see [worker deployment](workers.md).
For MCP and model-assisted incident handling, see [agent assistance](agents.md).

## Pairing

Generate separate credentials for each node on a trusted offline machine. Names must be 1–48 characters long and may contain only ASCII letters, digits, underscores, and hyphens. Never upload the entire state directory to the server.

```sh
umask 077
maacloud provision state home
maacloud provision state lab
```

| File | Where to store it |
|---|---|
| state/relay/home.secret.json | Coordinator server. Contains only the node name and hashes of the two transport tokens |
| state/client/home.secret.json | Your signing client. Contains the client private keys, node public keys, and client token |
| state/agent/home.secret.json | The home node. Contains the node private keys, authorized client public keys, and node token |

Distribute each role’s file separately over a trusted file transfer channel. Both relay and client can manage multiple sets of credentials. Use different node names, working directories, and local device bindings for each instance to prevent two automation processes from competing for the same seat.

## Processes

```sh
# Coordinator server
maacloud serve state/relay 127.0.0.1:8080

# Execution node
maacloud agent https://relay.example.org state/agent/home.secret.json

# Your computer
maacloud ui https://relay.example.org state/client 8787
```

For single-machine testing, use http://127.0.0.1:8080. Across machines, terminate HTTPS in front of the coordinator, for example with Caddy’s `reverse_proxy 127.0.0.1:8080`. Forward Authorization, Content-Length, and the request body. Disable response caching and limit connections, request rates, and request sizes. Never expose the UI through a public reverse proxy. The UI listens only on 127.0.0.1. Its access link includes a session token that changes on restart. Use a trusted local machine and trusted browser extensions. Restrict access to terminal logs.

Run one agent per node. The first run creates state/agent/home/. Configure local.json there and restart the agent to apply changes. Standalone mode uses state/agent/local/. Prefer absolute paths throughout. Keep each node’s state directory separate to avoid overwriting another node’s state.

Use [setup](engines.md#reuse-an-existing-installation) to select installed engines and games. A typical node needs only the MaaCloud executable and its local resources. If you enable [on-demand launch](engines.md#launch-local-games-on-demand), the service account needs access to the display socket, game, and launch configuration. Have the display service ready before the agent starts. Schedules trigger only locally authorized tasks. Clients cannot change the launch path.

### Unattended deployment

Use “Inspect resources or devices” to verify the engine and bound device, then run a low-risk task manually and check the logs and video. Once verified, create a schedule and keep the agent and device available. Local authorizations survive closing the web page or shutting down the coordinator. An offline node cannot receive new commands, including pause and stop.

On Linux, an existing process manager can supervise the agent. The optional systemd user service example below assumes the files are in the maacloud directory under the user’s home directory. Adjust the paths and domain to your environment. Manage this node state on only one machine.

```ini
[Unit]
Description=MaaCloud home agent

[Service]
Type=simple
WorkingDirectory=%h/maacloud
ExecStart=%h/maacloud/maacloud agent https://relay.example.org %h/maacloud/state/agent/home.secret.json
Restart=on-failure
RestartSec=5s
UMask=0077

[Install]
WantedBy=default.target
```

Save this file as `~/.config/systemd/user/maacloud-agent.service`, then run `systemctl --user daemon-reload` and `systemctl --user enable --now maacloud-agent.service`. Check the status with `systemctl --user status maacloud-agent.service`. The user service lifetime depends on local login and linger settings. To run after logout, first check that the device, user runtime directory, and graphical session can all remain available independently. This example leaves system wake-up, emulator startup, and game login to you.

### Updating a single executable

On Linux, place the new file in the same directory as the executable. Check its source, permissions, and version, then replace the executable atomically by renaming the new file. Keep the existing state directory and local installations. Until restarted, a running node uses `/proc/self/exe` to launch task processes with its own version. Restart when no tasks or remote control sessions are active, reopen the UI, and check that the node is online. Stop any nodes using an engine or game resources before updating them.

## Command line

```sh
url=http://127.0.0.1:8080
profile=state/client/home.secret.json
maacloud seen "$url" "$profile"
maacloud call "$url" "$profile" '{"action":"status"}'
maacloud call "$url" "$profile" '{"action":"start","engine":"mock","seconds":5}'
maacloud call "$url" "$profile" '{"action":"log","id":"RUN_ID"}'
maacloud call "$url" "$profile" '{"action":"stop","id":"RUN_ID"}'
maacloud call "$url" "$profile" '{"action":"disconnect","id":"SESSION_ID"}'
maacloud call "$url" "$profile" '{"action":"plans"}'
maacloud call "$url" "$profile" '{"action":"pause","id":"PLAN_ID"}'
maacloud call "$url" "$profile" '{"action":"resume","id":"PLAN_ID"}'
maacloud call "$url" "$profile" '{"action":"unschedule","id":"PLAN_ID"}'
maacloud call "$url" "$profile" - < private-task.json
```

Pass sensitive configuration through standard input to keep it out of process arguments and shell history. A start receipt only confirms that a run record exists. Check status and log for the final result. The log endpoint returns the last 64 KiB, and the UI lists the 30 most recent runs. The execution node stores task status and logs locally and returns them in encrypted form only on request.

If the browser closes unexpectedly, check `session_id` in `status` to identify the video session. An empty value means there is no active session. To end viewing or remote control early, pass the current ID to `disconnect`. The node rejects attempts to disconnect a new session with an old ID. The web UI also clears closed connections when it refreshes the status.

## Reusing templates

Enter a name and select “Save recipe”. Each node can store up to 64 templates. Names must contain 1–48 characters and exclude control characters. You can prepare templates before binding a device. The node checks local permissions and required settings when you start a task or create a schedule. Loading a template only changes the editor. “Append steps” adds the selected tasks to the end of the current list and keeps the current time limit. Both templates must use the same engine and plain task lists. Configure presets, global options, or prerequisite tasks separately. Review the merged JSON before running.

Use `template_save`, `templates`, `template_get`, and `template_delete` through the signed API. For example, send `{"action":"template_save","name":"Dry run","job":{"action":"start","engine":"mock","seconds":2}}`. To overwrite a template with the same name, explicitly pass `"replace":true`. Reading or deleting a template requires only action and name. Saved schedules keep independent copies and remain authorized after template deletion.

## Scheduling and failures

Use the local time picker for the first run. “Daily for 30 days” sets a 1440-minute interval, 30 runs, and a 15-minute grace period. Check the first run time, time limit, and parameters, then click “Save schedule”. The command-line example below schedules a single offline dry run.

```sh
first=$(( $(date +%s) + 60 ))
maacloud call "$url" "$profile" - <<EOF
{"action":"schedule","first":$first,"count":1,"every":0,"grace":60,
 "job":{"action":"start","engine":"mock","seconds":3,"timeout":20}}
EOF
```

- `first` is a future Unix timestamp in seconds. `every` is the interval in seconds. Use 0 for a single run and at least 60 seconds for repeated runs. `count` ranges from 1 to 365. The final run must fall within 366 days of creation. Each node supports up to 100 unfinished schedules. Fixed intervals ignore daylight saving changes.
- `grace` sets the permitted delay in seconds, from 0 to 86400, with a default of 60. A busy, offline, powered-off, or manually controlled node may miss several time slots. When available again, it checks only the latest authorized slot that has come due and runs it only within the grace period. Skipped slots also count toward the limit. With 0, even a slight delay skips the run.
- Pausing or removing a schedule leaves running tasks active. Resuming skips slots missed during the pause. Use the separate stop action to end the current task.
- “Skip once” deducts only the displayed occurrence and keeps later times unchanged. When sending `{"action":"skip","id":"PLAN_ID","next":1800000000}` from the command line, replace next with the current value returned by plans. The node rejects the operation if the schedule has changed or is paused.
- `job.timeout` limits each run in seconds. A direct start command accepts the same timeout field. The node can set a cap in `local.json` using `max_run_seconds`. Both accept integers from 1 second to 366 days. The smaller limit applies. Omitting both leaves the runtime unlimited. A separate thread monitors real tasks and the node records their status on the next poll. A timeout sets the state to `timed_out` and pauses the remaining runs on that schedule. An ordinary failure leaves the next run scheduled and triggers no automatic retry of the current run.
- The optional node setting `stall_seconds` adds a separate no-progress limit for native tasks. A stalled task pauses the schedule. An authorized responder can pause future slots after a failure. The owner reviews and resumes plans explicitly.

The agent backs off for 1–8 seconds between reconnection attempts. Commands expire within 60 seconds of creation. If a client request times out, check the status first. The control plane can redeliver after 10 seconds. The node records the command ID durably before execution, so a crash can leave a command unexecuted. On restart, the node marks unfinished runs as unknown and pauses the remaining runs of associated schedules. Check the device, any leftover processes, and the game state before deciding whether to resume.

When a schedule comes due, the node rechecks local permissions and startup conditions. If the node has revoked task permissions or the display service is unavailable, for example, see “Last log” in the schedule for the reason. The node records a brief error and counts that time slot as claimed. If writing the log fails, only the startup failure flag remains.

On Unix nodes, workers hold a shared device lock and monitor their parent process. If the agent exits unexpectedly, each worker terminates its own process group. A new agent refuses to start while an old worker is still running. Wait for the old process to exit and try again. Never delete the lock file directly.

## Backup and revocation

Protect the client and node private keys, along with plaintext schedules, task logs, SQLite databases, and WAL files in the node directory. For a consistent backup, stop the processes first or use SQLite’s online backup mechanism. Restoring an old deduplication database loses command records created since the backup. Run history and logs have no automatic archiving. Set a retention policy based on the machine’s storage capacity.

To revoke access, first disable the old agent on the execution node and check existing schedules and running child processes. Then remove the corresponding credentials from the relay. Pair again with a new node name and three fresh configuration files. Deleting credentials only on the control plane leaves offline authorizations valid. This version lacks online multi-party approval, permission levels across users, and automatic key rotation.
