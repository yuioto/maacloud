"""Executed before the job or video worker in a private process group."""

import os
import signal
import sys
import threading
import time


def watch_agent(parent):
    # No group signal is allowed unless the agent gave us our own group.
    if os.getpgrp() != os.getpid():
        raise RuntimeError("worker needs its own process group")
    import fcntl

    # An agent restart must not grant control while an old worker is alive.
    lease = open("workers.lock", "ab")
    fcntl.flock(lease, fcntl.LOCK_SH | fcntl.LOCK_NB)
    if os.getppid() != parent:
        raise RuntimeError("agent exited before worker startup")

    def monitor():
        while os.getppid() == parent:
            time.sleep(0.2)
        os.killpg(os.getpid(), signal.SIGKILL)

    threading.Thread(target=monitor, daemon=True).start()
    return lease


if os.name == "posix":
    _agent_lease = watch_agent(int(sys.argv.pop()))
