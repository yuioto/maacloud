# Architecture and protocol

The Rust workspace contains the main MaaCloud program and a launcher library that other projects can use independently. For a distributed deployment, copy the same executable and the appropriate configuration to each role’s host. Standalone mode runs all three roles in one process with the same signatures, encrypted queue, and execution path.

## Source layout

| Path | Responsibility |
|---|---|
| src/main.rs | Command-line entry point |
| src/identity.rs, src/lib.rs, src/inbox.rs | Offline pairing, encryption, signature verification, and node-side deduplication |
| src/http.rs, src/queue.rs | HTTP protocol, short-lived message delivery, heartbeats, and leases |
| src/fleet.rs, src/fleet/ | Capacity reconciliation, process supervision and Kubernetes Pod management |
| src/agent.rs, src/runner.rs, src/schedule.rs, src/templates.rs | Exclusive node access, process management, offline schedules, and templates |
| src/mcp.rs, src/responder.rs, src/responder/ | Delegated MCP tools, managed incident response and offline model inference |
| src/native/progress.rs, src/runner/incidents.rs, src/runner/recovery.rs | Engine progress, one-shot response authorization and bounded visual handoff |
| src/ui.rs, web/ | Trusted local signing service and embedded web UI |
| crates/game-launcher, src/runner/game.rs | Local launch settings, process ownership, and window reuse |
| src/native/mod.rs | Child process entry point, node liveness monitoring, and device locking |
| src/media.rs, src/native/media/ | Session authorization, WebRTC, H.264 encoding, and input from the client |
| src/native/classic/ | MaaCore C API, callbacks, safeguards for PC recognition, and read-only staffing checks |
| src/native/desktop/ | PlayTools, image scaling, and click coordinate conversion |
| src/native/pi/, src/native/framework/ | PI v2 parsing, forms, MaaFW Rust bindings, and local extensions |
| src/native/display/ | Screen capture, input, and cleanup on disconnect for rrwl, X11, and ADB |
| tests/ | Rust unit tests, protocol tests, and acceptance tests with real processes and browsers |

The node runs engines and media sessions in private child processes of the same executable. Tasks and configuration pass through standard input. Each child owns its engine handles, so an abnormal exit leaves no engine libraries loaded in the coordinator or long-running node. The node terminates managed tasks when it exits. After an unexpected interruption, the restarted node uses file locks to keep an old task that is still exiting and a new task from controlling the device at the same time.

Game processes and task processes have separate lifetimes. With a locally configured launch file, the node checks whether the game is running before an authorized window task and starts it if needed. Without a launch file, it skips this step. A game process can serve multiple tasks. External launchers retain control of the windows they started.

## Persistence

The database uses SQLite in WAL mode. All timestamps are Unix seconds. Each node keeps its state in a separate directory.

| Owner | Table | Keys and fields |
|---|---|---|
| Coordinator relay.sqlite | nodes | node (primary key), seen (last poll time or zero during sleep), attention (optional incident hint), wake (optional routing deadline) |
| Coordinator relay.sqlite | packets | Composite primary key (node, id), expires, lease, fetched, encrypted command, encrypted reply |
| Node inbox.sqlite | processed_commands | id (primary key), expires. Committed with FULL synchronization before execution |
| Node jobs.sqlite | runs | id (primary key), engine, state, started, ended, label |
| Node jobs.sqlite | schedules | id (primary key), next, every, remaining, job, last, label, paused, grace |
| Node jobs.sqlite | templates | name (primary key), job, label |
| Node jobs.sqlite | assistant_starts | request (primary key), name, started, run. The claim survives uncertain starts |
| Node jobs.sqlite | incidents | id, engine, kind, phase, raised, actor, decision, decided, probe, reviewed |
| Node jobs.sqlite | handoffs | incident id, digest of the device settings and recovery policy, observation count, selected button and image verification outcome |

Pairing files are registered by node name. The coordinator keeps only the node name and token hashes for each role. It records the node’s online timestamp on the first poll. The node stores templates, schedule parameters, and logs locally in plaintext, protected by operating system permissions. Each run ID has its own log file. Log requests return encrypted replies. The template list in the UI shows only names and short summaries.

The node copies all task parameters when saving a schedule. Editing or deleting the template later leaves the signed and authorized schedule unchanged. Before execution, the node durably deducts the slots that have come due and sets last to claimed. On restart, an unfinished claim or an unknown run result pauses further runs on the affected schedules. The node uses user_version to migrate old tables in jobs.sqlite. Back up before upgrading. Before downgrading, check that the older version understands the database and how to interpret the schedules.

## Requests and replies

The coordinator accepts `POST /v1/{node}/{operation}` with the caller’s role-specific Bearer token. Commands and replies use binary packets. Ticket ID lookups use unpadded Base64URL. For deployments across machines, use HTTPS and keep the client, coordinator, and node clocks synchronized.

| Operation | Caller | Input | Output |
|---|---|---|---|
| submit | Client | Signed and encrypted command | Empty |
| poll | Node | Empty or ASCII 1 for a pending managed incident. Remote elastic workers use 2 or 3 respectively to renew a 15-second wake lease | One command with a 10-second lease, or empty |
| reply | Node | Signed and encrypted reply | Empty |
| result | Client | Ticket ID | Matching reply, or empty |
| {assistant,responder}/submit, {assistant,responder}/result | Corresponding delegate | Same encrypted wire format and ticket IDs | Same queue with identity-specific reply encryption |
| responder/attention | Responder | Empty | A pending-work hint. Only a verified incident can authorize a response |
| seen | Client | Empty or `state` | Last poll time, or `sleeping` for a state query after voluntary sleep |
| demand, fleet/demand | Node or fleet reader respectively | Empty | ASCII 1 for available work or a due wake, otherwise 0. No lease or heartbeat |
| sleep | Node | One big-endian 64-bit wake deadline, zero for no remote wake | ASCII 1 after checking for new work and recording idle state atomically. ASCII 0 keeps polling |

1. The client generates a random 16-byte ID and sets a validity period of up to 60 seconds. For each packet it performs a fresh ML-KEM-768 encapsulation, encrypts the request with ChaCha20-Poly1305, then signs it with ML-DSA-65.
2. The coordinator queues requests by node, keeping up to 64 unexpired tickets per node. It marks a ticket as fetched the first time result returns a nonempty reply. When the queue is full, a new request can replace the oldest ticket for that node whose reply has already been returned. This prevents frequent status checks from filling the queue. Tickets for running requests and replies awaiting collection remain until they expire. If all 64 tickets must be kept, the coordinator rejects new requests. Database upgrades treat existing tickets as unread.
3. The node verifies the signature with its locally pinned public key, checks the time and decrypted contents, records the ID durably, then executes the command according to local policy. A crash can leave a command unexecuted. After a timeout, the client should check the status first.
4. The node signs the encrypted result using a separate domain for replies. The client checks the node signature, decrypted contents, time, and complete original ticket. The fetched flag only means that the coordinator handled a read request. It cannot confirm that the client received the response. If a reply is lost, check the run history first to avoid duplicate actions. Long tasks return a run ID first. Query status and logs separately.
5. Video connections use the same encrypted requests to exchange SDP, with authorization bound to the DTLS fingerprint. Media and input travel directly between the browser and the node. See [security boundaries](security.md).

## Roadmap

Phase one provides standalone startup, signed commands, and mock execution. Phase two covers distributed deployment, exclusive access, reconnection, offline scheduling, and both engines. Phase three adds rrwl and ADB video capture and manual control. Each phase has its own [verification procedure](testing.md).

For a larger deployment, implement `RelayBackend` and pass it to `http::serve_with`. Preserve per-node isolation, atomic lease acquisition, idempotent handling of duplicate replies, and expiration behavior during migration. Node keys, device bindings, and video traffic can stay outside the shared backend. Multi-tenancy, authorization by multiple users, online key rotation, and NAT relays are deferred to future releases.
