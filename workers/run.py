"""Input comes from the local supervisor. No remote process arguments."""

from typing import TYPE_CHECKING

# These helpers are embedded together by the Rust host.
if TYPE_CHECKING:
    from workers.classic import classic
    from workers.display import wait_ready
    from workers.framework import framework

import json
import sys

message = json.load(sys.stdin)
local, job = message["local"], message["job"]
if job["engine"] == "inspect" and job.get("target") in ("adb", "rrwl"):
    wait_ready(local, job["target"], probe=True)
elif job["engine"] == "maa" or (
    job["engine"] == "inspect" and job.get("target") in ("maa", "maa_window")
):
    if job["engine"] == "maa" or job.get("target") == "maa_window":
        wait_ready(local, local.get("maa_backend", "adb"))
    classic(local, job)
elif job["engine"] in ("maafw", "inspect"):
    framework(local, job)
else:
    raise ValueError("engine unavailable")
