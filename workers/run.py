"""Input comes from the local supervisor. No remote process arguments."""
import json
import sys

message = json.load(sys.stdin)
local, job = message["local"], message["job"]
if job["engine"] == "maa" or (job["engine"] == "inspect" and job.get("target") == "maa"):
    classic(local, job)
elif job["engine"] in ("maafw", "inspect"):
    framework(local, job)
else:
    raise ValueError("engine unavailable")
