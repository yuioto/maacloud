# Agent assistance and incident recovery

MAA or MaaFramework drives normal gameplay. A failed task, timeout, interrupted process, missed slot or optional stall detector can create an incident. The node records the engine phase and outcome separately from the private task log. The console shows open incidents under **Needs review**. Marking an incident reviewed closes the handoff without changing the original run or resuming a schedule.

Choose the smallest set of permissions you need. No model, delegated key, screen capture or recovery gesture is enabled by default.

| Mode | Where it runs | What to configure |
|---|---|---|
| Your own agent | Any MCP stdio host you trust, including one on a disconnected LAN with a local relay | An assistant grant and optional node permissions |
| Offline inference | On the execution node, including during relay outages | A loopback model in the node's local settings |
| Managed response | A separate process alongside the control plane or on another trusted host | A responder grant and optionally a local or remote model |
| Human review | Local signing client | Check the incident, watch the device or take control over WebRTC |

## Delegate a role

After [pairing](deployment.md#pairing), run the selected commands on your trusted provisioning machine. Keep the original client file there. You can enroll one assistant and one responder per node.

```sh
maacloud grant state home assistant
maacloud grant state home responder
```

For each selected role, distribute these three files over trusted channels.

| File for the assistant example | Destination |
|---|---|
| `state/assistant/home.secret.json` | The user's MCP host only |
| `state/agent/home.assistant.peer.json` | Beside the node profile, outside its working directory |
| `state/relay/home.assistant.secret.json` | Relay profile directory, contains a transport digest |

Replace `assistant` with `responder` for managed recovery. Keep the relay separate from the service that holds the responder secret, including OS users and directory permissions. The responder can select offered incident actions. It has no permission to initiate a normal job, obtain logs, edit templates, resume a plan or open WebRTC.

Restart the node to load changed pins and settings. To revoke a role, remove its public pin from the worker and restart it, remove the corresponding digest file at the relay and retire the delegated secret. For rotation, provision a fresh set after moving the old files out of the provisioning tree. Distinct signatures and reply encryption keep the two roles separate even if routing tokens are misused.

## Connect your own agent

Configure an [MCP stdio server](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) in the agent host. Use absolute paths and a separate entry for each node.

```json
{
  "mcpServers": {
    "home": {
      "command": "/opt/maacloud",
      "args": ["mcp", "https://relay.example.org", "/private/assistant/home.secret.json"]
    }
  }
}
```

The assistant starts with read access to a minimal overview and open incident metadata. It never receives raw engine logs, account data, task parameters or a full control credential through these tools. Screen content can carry sensitive data if you enable visual access below.

| Tool | Arguments | Effect |
|---|---|---|
| `node_overview` | None | Read busy state, approved aliases, permissions and the latest ten runs with incident decisions and outcomes |
| `incident` | None | Read the latest pending failure, phase and response choices |
| `observe` | `id` | Receive a permitted image crop, frame token, original crop size and named targets |
| `recover` | `id`, `frame`, `button` | Request a single approved tap and get a follow-up crop |
| `respond` | `id`, `decision` | Request `review`, `pause` or `probe` when offered, or flag a suspected cause from the latest observation |
| `run_job` | `name`, `request_id` | Start a fixed local job with no parameter overrides |
| `stop_job` | `id` | Stop only a currently running assistant job if permitted |

To opt in to actions, merge this example into `state/agent/home/local.json`. The jobs are fixed copies. Editing a UI template cannot change a delegate's permissions.

```json
{
  "assistant": {
    "allow_response": true,
    "jobs": {"smoke": {"action":"start","engine":"mock","seconds":3}},
    "allow_stop": true,
    "cooldown_seconds": 300,
    "daily_limit": 10
  }
}
```

Both permission flags default to false. Use up to 32 aliases. Aliases and request IDs use 1–48 ASCII letters, digits, underscores or hyphens. Reuse the same ID after an uncertain reply. Each new attempt consumes a slot before launch, even if it fails. The default per-alias cooldown is 300 seconds and the default shared limit is ten starts in a rolling 24 hours. Review actual game costs before adding real jobs. Never let an agent invent another ID to repeat an uncertain action.

An empty `choices` array means the assistant cannot use `respond`. Visual permissions are separate. If a recovery reply is lost, match the run ID in `node_overview` and check its `incident` field. A missing or unknown outcome requires manual inspection. Do not repeat the tap.

After an authorized observation, the same role has 30 seconds to select a suggestion from the crop's `reviews` list. The console labels possible network, login, update, maintenance and dialog issues for the owner. This also works when `buttons` is empty. These suggestions never issue input or change the schedule. A suggestion can be wrong. Inspect the device before acting on it.

## Handle failures automatically

An optional `stall_seconds` in the node's local settings stops an engine after 1–86400 seconds without recorded progress. Set it above the longest legitimate quiet period, including loading and battles. A native phase change, a completed MaaCore step or a successful MaaFW pipeline node counts as progress. Repeating successful steps may still loop. Use `max_run_seconds` as an independent upper bound. A timeout, stall or interruption pauses later slots of the affected schedule.

For rule-based response without a model, run the service with its own profile. It polls a single pending-work bit every ten seconds. It pauses an eligible failing schedule or flags the issue for review. Add `--once` to check once.

```sh
maacloud respond https://relay.example.org /private/responder/home.secret.json
```

For model assistance, supply the full URL of a compatible [chat completions endpoint](https://docs.ollama.com/api/openai-compatibility). This example uses an installed model on the same machine as the service.

```json
{
  "endpoint": "http://127.0.0.1:11434/v1/chat/completions",
  "model": "your-installed-model",
  "vision": false,
  "structured": false,
  "use_token": false
}
```

* For managed response, append the model file path to the service command before `--once`. Use HTTPS off host. To send a bearer credential, set `use_token` to true and provide `MAACLOUD_MODEL_TOKEN` to that process.
* For offline response, set `"local_model":"model.json"` in the node's local settings and place the file beside them. Only a loopback IP is accepted. Choose a locally installed model that runs without cloud forwarding. The node uses local inference during relay downtime. This takes precedence over advertising incidents to the managed service.
* Set `"structured":true` on servers that support [schema-constrained chat completions](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md). The request restricts the `decision` field to the offered choices. Other servers can use the default single-word response. An unsupported format, extra fields, truncated output or a refusal cannot authorize a tap. A valid format does not guarantee a correct choice.
* For a one-time readiness check, set `incident_probe` to `adb` or `rrwl` on a matching node. A failed check cannot start another check. A response cannot replay a failed task. Pausing requires the same failing schedule occurrence and expires after five minutes.

The model receives a short classification and the node's current choices. Only a request with multiple choices needs inference. Invalid replies, unavailable endpoints and timeouts fall back to the local rule. A valid response must still pass the node's current checks. Review the resulting state in the console.

### First offline setup

On a standalone node already configured for ADB, save the model example as `state/agent/local/model.json` and change the URL and model name to match your installed service. Merge these two fields into `state/agent/local/local.json`, preserving your other settings.

```json
{
  "local_model": "model.json",
  "incident_probe": "adb"
}
```

For a configured rrwl seat, use `"incident_probe":"rrwl"`. Restart `maacloud standalone`. The model can now request a readiness check on an eligible failure with no screenshot or tap permission. No extra signing profile is needed. Check **Needs review** for the original failure and the separate probe result. A successful probe only confirms device readiness.

The node reports a permitted model choice or a fallback in its process log without printing the prompt or answer. Test with a disposable device first. A small model may flag even an obvious dialog for manual review. For offline operation, preload the model and verify that its server works without network access.

## Optional visual handoff

Start with observation only. On a dedicated device, select a crop that excludes credentials, account details, chat and payment controls. This example uses a 280 × 200 region of a synthetic 1280 × 720 screen. **The sample coordinates are for the test fixture only.** Merge your own measured values into the node's local settings.

```json
{
  "backend": "adb",
  "recovery": {
    "roles": ["assistant"],
    "backend": "adb",
    "size": [1280, 720],
    "crop": [500, 200, 280, 200],
    "buttons": {}
  }
}
```

Use `assistant` for the user's MCP host, `local` for offline inference or `responder` for the managed service. Grant each explicitly. Both model modes also require `"vision":true` in the model file. A remote service and its model can see any authorized crop and target names. Images are never sent with routine status. The relay sees encrypted packets and routing metadata. A model host may retain its inputs.

* Configure the same backend as the failed engine, using `maa_backend` for classic MAA and an explicit `backend` for MaaFW. Supported values are `adb`, `rrwl` and `x11`. X11 input requires the existing local input permission.
* Crop coordinates are physical pixels from the top left, in x, y, width, height order. Optionally define up to eight fixed targets, such as `"buttons":{"dismiss":[70,40]}`, **relative to the crop**. Never authorize a location that can approve spending or a destructive action. A model can misunderstand a screen or be misled by text on it.
* Optionally provide `"expected":"ready.png"` in the recovery block. The image must exactly match the crop size. A pixel match after a tap yields `verified`. A changed picture alone yields `changed`. Other outcomes include `unchanged` and `unknown`. Verification applies to the image, never to completion of the original job.
* Only the latest failed or stalled engine run can permit a crop during the first five minutes. Eligible phases are startup, recognition, generic tasks, rewards and MaaFW pipelines. Timeouts, unknown results, PC scale mismatches, battle and staffing safeguards require human attention. A phase does not guarantee the contents of a screen.
* The device settings, recovery policy and expected image must still match the ones present at failure. Restarting with a new target or enabling a role later gives it no visual access to old failures. Use dedicated, stable device and window bindings. Moving an alias to a different physical device behind the same configuration cannot be detected reliably.
* The node checks the display, dimensions, exact crop pixels, role, incident and 30-second frame token again before input. A new job or WebRTC session invalidates the observation. At most three observation attempts and one tap are allowed per incident. The durable claim precedes input. Inspect the device manually on uncertainty. There is no automatic retry, arbitrary coordinate entry, free-form text input or automatic restart of the failed chain.
