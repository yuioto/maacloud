"""Opt-in check of a configured node. Only runs inspect, never starts a game."""

import json
import socket
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

from network import exe


def configured_targets(cfg):
    targets = []
    if cfg.get("maa"):
        targets.append("maa")
    if cfg.get("project") and cfg.get("controller"):
        targets.append("maafw")
    if not targets:
        raise ValueError("local.json must specify maa or both project and controller")
    return targets


def inspect(local):
    data = local.read_bytes()
    targets = configured_targets(json.loads(data))
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder)
        subprocess.run([exe, "provision", root, "local"], check=True)
        dest = root / "agent/local"
        dest.mkdir()
        (dest / "local.json").write_bytes(data)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        p = subprocess.Popen(
            [exe, "standalone", root, str(port)], stderr=subprocess.PIPE, text=True
        )
        try:
            for _ in range(8):
                line = p.stderr.readline()
                if line.startswith("Open "):
                    break
                if not line:
                    raise RuntimeError("could not start local endpoint")
            url, token = line.strip().split()[-1].split("/#")
            opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

            def action(**body):
                req = urllib.request.Request(
                    url + "/node/local",
                    json.dumps(body).encode(),
                    headers={"Origin": url, "Authorization": "Bearer " + token},
                )
                result = json.load(opener.open(req, timeout=20))
                if not result["ok"]:
                    raise RuntimeError(result.get("error"))
                return result["data"]

            if "maafw" in targets:
                catalog = action(action="catalog")
                print(
                    catalog["name"],
                    catalog["controller"],
                    len(catalog["tasks"]),
                    "compatible tasks",
                )
                assert catalog["tasks"]
            for target in targets:
                run = action(action="start", engine="inspect", target=target)
                for _ in range(40):
                    latest = action(action="status")["runs"][0]
                    assert latest["id"] == run["id"]
                    if latest["state"] != "running":
                        break
                    time.sleep(0.3)
                print(target, latest["state"])
                assert latest["state"] == "succeeded"
                assert "resources ready" in action(action="log", id=run["id"])["log"]
        finally:
            p.terminate()
            p.wait(timeout=10)


if __name__ == "__main__":
    inspect(Path(sys.argv[1]))
