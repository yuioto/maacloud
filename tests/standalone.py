"""Run a single binary without a Python, Node or SQLite executable on PATH."""

import json
import os
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from pathlib import Path

from network import exe


def test(root):
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    child = subprocess.Popen(
        [exe, "standalone", root, str(port)],
        stderr=subprocess.PIPE,
        text=True,
        env={**os.environ, "PATH": ""},
    )
    try:
        for _ in range(8):
            line = child.stderr.readline()
            if line.startswith("Open "):
                break
            if child.poll() is not None:
                raise RuntimeError("server startup failed")
        url, token = line.strip().split()[-1].split("/#")
        opener = urllib.request.build_opener(urllib.request.ProxyHandler({}))

        def call(**request):
            r = urllib.request.Request(
                url + "/node/local",
                json.dumps(request).encode(),
                headers={"Origin": url, "Authorization": "Bearer " + token},
            )
            return json.load(opener.open(r, timeout=10))["data"]

        assert b"MaaCloud" in opener.open(url, timeout=5).read()
        # Neither a relay page nor an unauthenticated local caller may sign.
        for headers in (
            {"Origin": url},
            {"Origin": url, "Authorization": "Bearer wrong"},
            {"Origin": "https://relay.invalid", "Authorization": "Bearer " + token},
            {"Host": "other.invalid", "Origin": url, "Authorization": "Bearer " + token},
        ):
            invalid = urllib.request.Request(
                url + "/node/local", b'{"action":"start","engine":"mock"}', headers=headers
            )
            try:
                opener.open(invalid, timeout=5)
            except urllib.error.HTTPError as e:
                assert e.code == 400
            else:
                raise AssertionError("expected local authorization failure")
        assert call(action="status")["runs"] == []
        call(action="start", engine="mock", seconds=0.1)
        time.sleep(0.6)
        assert call(action="status")["runs"][0]["state"] == "succeeded"
        print("standalone smoke passed")
    finally:
        child.terminate()
        child.wait(timeout=10)


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as d:
        test(Path(d))
