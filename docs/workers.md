# Fixed and elastic workers

A worker can live on a local machine, a trusted cloud host or a Kubernetes cluster. The owner keeps the signing client. The worker needs the game session, engine installation and node profile. A cloud operator with access to the worker or its persistent disk can see that account and its logs. Do not put them on an untrusted host.

One seat represents one enrolled node, its persistent data and its own device binding. The fleet scales the number of active seats. A busy account never gains a second copy. Game instances, ADB servers, render devices and external launchers retain their own lifecycle. The control relay runs no games and forwards no WebRTC video.

## Fixed node

Follow [pairing](deployment.md#pairing). On any execution host, use the existing command and the same `local.json` as a local installation.

```sh
maacloud agent https://relay.example.org /private/agent/home.secret.json
```

A fixed agent polls the relay and runs signed schedules offline. It can [reuse local installations](engines.md#reuse-an-existing-installation). Use a service manager for restart on host boot.

## Host process pool

Use this mode on a single machine or VM. For the [example configuration](../deploy/host.json), provision three independent seats. In this loopback example each command that runs a service uses its own terminal.

```sh
umask 077
maacloud provision state always
maacloud provision state day
maacloud provision state night
maacloud serve state/relay 127.0.0.1:8080
maacloud fleet http://127.0.0.1:8080 state/agent deploy/host.json
maacloud ui http://127.0.0.1:8080 state/client
```

Across machines use HTTPS, separate the three directories by role, and run the fleet on the execution host. Stop any standalone agent managing a seat before assigning it to a fleet. Keep the entire per-node directory on persistent storage, including the inbox, schedule database and lock files.

```json
{
  "fixed": ["always"],
  "elastic": ["day", "night"],
  "max_running": 2,
  "idle_seconds": 60,
  "poll_seconds": 2
}
```

* Fixed workers reserve capacity and restart on failure. Elastic workers share the remaining slots in rotation. Use an empty fixed list to scale all workers to zero. The lightweight fleet service stays up.
* Use 1–128 distinct seats. The total cap defaults to the number of fixed seats plus one when elastic seats exist. The cap must accommodate all fixed workers and at least one elastic worker if configured. Idle time is 1–86400 seconds. The polling interval is 1–10 seconds.
* A signed request including `{"action":"wake"}` or the console's **Wake node** button starts the selected seat on demand. Opening the console or refreshing an asleep node only reads presence. A static UI left open does not pin a worker.
* The host checks the next unpaused schedule locally, starting the process about five seconds ahead. This also works without the relay. Only an idle worker can retire. A running task, WebRTC session, pending reply, active local inference or fresh observation prevents idle shutdown. The node checks for new work again before leaving.
* To shut down a host fleet, send SIGTERM to the supervisor. It asks its children to drain and waits for tasks and media sessions to end. Use task timeouts for unattended jobs. A replacement supervisor respects the per-seat lock while old processes are exiting.

Capacity and startup time matter. The client waits up to 45 seconds. Signed tickets expire at 60 seconds. If a slot stays busy or a cold start takes longer, check status and execution history before doing anything else. Never blindly repeat an uncertain command. Use warm fixed seats for latency-sensitive tasks and set schedule grace periods to accommodate cold starts.

## Kubernetes workers

The optional driver starts a [Pod](https://kubernetes.io/docs/reference/kubernetes-api/core/pod-v1/) per active seat and uses the same worker executable. The cluster may then scale machines using its own autoscaler. MaaCloud itself creates no VMs and allocates no disks. Idle Pods exit using `restartPolicy: Never`. The controller only removes terminal Pods it owns and binds removal to the observed UID and resource version. Pending, terminating, unreachable or unrecognized Pods consume capacity until their state is known.

### Prepare the cluster

1. Build an image from the workspace root, for example `podman build -f deploy/Containerfile -t registry.example.org/maacloud:worker .`. The supplied image contains MaaCloud. Supply trusted engine libraries, games and adapters in your own image or mounted storage when needed. Set the worker image in [cluster.json](../deploy/cluster.json) and the controller image and relay URL in [controller.json](../deploy/controller.json). Use immutable images and keep credentials out of the build.
2. Prepare dedicated namespaces `maacloud-control` and `maacloud-workers`. Use a single controller replica. A service account allowed to create Pods can indirectly access volumes and other credentials in its namespace. Treat the Kubernetes controller as trusted infrastructure. Use admission policies, an isolated worker namespace and resource quotas. See [Kubernetes RBAC guidance](https://kubernetes.io/docs/concepts/security/rbac-good-practices/).
3. For each lower-case, DNS-compatible node name, prepare a distinct persistent volume claim named `maacloud-NODE` in the worker namespace. Prefer [ReadWriteOncePod](https://kubernetes.io/docs/concepts/storage/persistent-volumes/#access-modes) on supported CSI storage. Use a filesystem with reliable local locking and SQLite WAL semantics. The volume root mounts at `/state` and must be writable by the worker UID (10001 in the example image).
4. Copy the node profile to `/state/NODE.secret.json`, optional delegated public pins beside it, and the complete node directory to `/state/NODE/` on that volume. Do this privately while the old worker is stopped. Never mount one account volume on two workers. The worker gets no automatic Kubernetes service token.
5. On the provisioning machine, run `maacloud grant state NODE fleet` for each seat. Copy only `state/relay/NODE.fleet.secret.json` to the relay. Use `state/fleet/NODE.secret.json` for the scaler. A fleet profile can query queue demand only. It contains no signing or decryption key.

### Start the controller

The following example assumes the namespaces, worker volumes and images already exist. Review the manifests and cost limits before applying them. Run these commands from a trusted administrative host. The Secret directory must contain only the fleet profiles.

```sh
kubectl apply -f deploy/permissions.json
kubectl -n maacloud-control create secret generic maacloud-fleet-profiles --from-file=state/fleet
kubectl -n maacloud-control create configmap maacloud-fleet-config --from-file=deploy/cluster.json
kubectl apply -f deploy/controller.json
```

The controller runs `maacloud fleet URL /profiles /config/cluster.json`. It verifies the Kubernetes server against the configured CA bundle and reopens the [projected service token](https://kubernetes.io/docs/tasks/run-application/access-api-from-pod/) on each request. The optional `node_selector` and `resources` settings are passed to the generated Pod. The image must use MaaCloud as its entry point and run as a numeric non-root user.

The remote worker receives `agent URL /state/NODE.secret.json --idle-seconds N` for elastic seats. Upgrade the relay first. An active cloud worker renews a 15-second wake lease. If it disappears before sleeping, a replacement can check its persistent state even after the controller restarts. The fleet always checks Pod state before starting a replacement. Before sleeping the worker replaces the lease with one routing deadline, 30 seconds before the earliest unpaused schedule, or zero when no wake is needed.

Plans and logs stay on the volume. A sleeping Kubernetes seat depends on relay and cluster availability. When importing a volume that already has schedules, wake that seat once to register its deadline. A running worker continues executing local schedules during a relay outage. If a relay database is lost, wake each sleeping cloud worker once after restoring service.

Keep a single manager for a given pool and stop the old one before changing the roster. An already running Pod keeps its configuration until it terminates. Remove or replace long-running fixed Pods only after tasks and sessions have finished. Quotas and the fleet cap bound concurrent workers. A dishonest relay can still cause unnecessary wakes, delay work or withhold wake hints. Only verified commands or previously authorized local schedules can launch automation.
