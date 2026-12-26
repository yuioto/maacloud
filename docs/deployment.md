# Distributed deployment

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

## Command line

```sh
url=http://127.0.0.1:8080
profile=state/client/home.secret.json
maacloud seen "$url" "$profile"
maacloud call "$url" "$profile" '{"action":"status"}'
maacloud call "$url" "$profile" '{"action":"start","engine":"mock","seconds":5}'
maacloud call "$url" "$profile" '{"action":"log","id":"RUN_ID"}'
maacloud call "$url" "$profile" '{"action":"stop","id":"RUN_ID"}'
maacloud call "$url" "$profile" '{"action":"plans"}'
maacloud call "$url" "$profile" '{"action":"unschedule","id":"PLAN_ID"}'
maacloud call "$url" "$profile" - < private-task.json
```

Pass sensitive configuration through standard input to keep it out of process arguments and shell history. A start receipt only confirms that a run record exists. Check status and log for the final result. The log endpoint returns the last 64 KiB, and the UI lists the 30 most recent runs. The execution node stores task status and logs locally and returns them in encrypted form only on request.

## Scheduling and failures

`schedule` takes first (a future Unix timestamp in seconds), every (interval in seconds), count (number of runs), and job (a complete start command). Use an interval of 0 for a single run. Repeating schedules require at least 60 seconds between runs, allow up to 365 runs, and must end within 366 days. The node calculates times using absolute timestamps. Fixed intervals ignore daylight saving changes. Schedules take effect locally and work offline. A busy node waits. It skips backlogged runs if the delay exceeds 60 seconds or spans multiple periods. Removing a schedule leaves active tasks running.

The agent backs off for 1–8 seconds between reconnection attempts. Commands expire within 60 seconds of creation. After a timeout, check the status before retrying. The control plane can redeliver after 10 seconds. The node records the command ID durably before execution, so a crash can leave a command unexecuted. On restart, the node marks unfinished runs as unknown. Check the device manually before deciding whether to continue.

## Backup and revocation

Protect the client and node private keys, along with plaintext schedules, task logs, SQLite databases, and WAL files in the node directory. For a consistent backup, stop the processes first or use SQLite’s online backup mechanism. Restoring an old deduplication database loses command records created since the backup. Run history and logs have no automatic archiving. Set a retention policy based on the machine’s storage capacity.

To revoke access, first disable the old agent on the execution node and check existing schedules and running child processes. Then remove the corresponding credentials from the relay. Pair again with a new node name and three fresh configuration files. Deleting credentials only on the control plane leaves offline authorizations valid. This version lacks online multi-party approval, permission levels across users, and automatic key rotation.
