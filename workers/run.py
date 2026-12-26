"""Input comes from the local supervisor. No remote process arguments."""
import json
import sys
import time

message = json.load(sys.stdin)
local, job = message["local"], message["job"]
if job["engine"] == "mock":
    duration = float(job.get("seconds", 1))
    if not 0 <= duration <= 300:
        raise ValueError("invalid duration")
    print("started", message["id"])
    time.sleep(duration)
    print("finished")
else:
    raise ValueError("engine unavailable")
