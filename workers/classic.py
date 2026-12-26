"""MaaCore ABI adapter. Paths and ADB serial always come from local policy."""

import ctypes as C
import json
import os
import threading
import time
from pathlib import Path


def classic(cfg, job):
    root = Path(cfg["maa"]).resolve()
    if os.name == "nt":
        _dll_path = os.add_dll_directory(str(root))
    core = C.CDLL(str(root / ("MaaCore.dll" if os.name == "nt" else "libMaaCore.so")))
    text, handle, boolean, integer = C.c_char_p, C.c_void_p, C.c_uint8, C.c_int32
    callback = C.CFUNCTYPE(None, integer, text, handle)

    def api(name, result, *args):
        fn = getattr(core, "Asst" + name)
        fn.restype, fn.argtypes = result, list(args)
        return fn

    failures = []
    completed = threading.Event()

    @callback
    def event(code, details, _):
        if code in (0, 1, 10000, 10004):
            failures.append(code)
        if code == 3:
            completed.set()
        if code in (0, 1, 3, 10000, 10001, 10002, 10004):
            print("MaaCore event", code)

    print("MaaCore", api("GetVersion", text)().decode())
    if not api("SetUserDir", boolean, text)(os.fsencode(Path.cwd())):
        raise RuntimeError("MaaCore user directory")
    if not api("LoadResource", boolean, text)(os.fsencode(root)):
        raise RuntimeError("MaaCore resources")
    instance = api("CreateEx", handle, callback, handle)(event, None)
    if not instance:
        raise RuntimeError("MaaCore create")
    stop = api("Stop", boolean, handle)
    running = api("Running", boolean, handle)
    try:
        if job["engine"] == "inspect":
            print("MaaCore resources ready")
            return
        tasks = job["tasks"]
        allowed = cfg["maa_tasks"]
        if not tasks or any(t["type"] not in allowed for t in tasks):
            raise ValueError("task outside local policy")
        mode = cfg.get("maa_touch_mode", "adb")
        if mode not in ("adb", "minitouch", "maatouch", "MaaFwAdb"):
            raise ValueError("unknown local MaaCore touch mode")
        if not api("SetInstanceOption", boolean, handle, integer, text)(instance, 2, mode.encode()):
            raise RuntimeError("MaaCore touch mode unavailable")
        connect = api("Connect", boolean, handle, text, text, text)
        if not connect(
            instance,
            os.fsencode(cfg.get("adb", "adb")),
            cfg["serial"].encode(),
            cfg.get("adb_config", "General").encode(),
        ):
            raise RuntimeError("ADB connection failed")
        append = api("AppendTask", integer, handle, text, text)
        for t in tasks:
            if not append(instance, t["type"].encode(), json.dumps(t.get("params", {})).encode()):
                raise ValueError("MaaCore rejected task")
        if not api("Start", boolean, handle)(instance):
            raise RuntimeError("MaaCore start")
        while running(instance):
            time.sleep(0.2)
        # The message thread can deliver AllTasksCompleted after Running
        # changes to false. Require positive confirmation within a short bound.
        if not completed.wait(timeout=2) or failures:
            raise RuntimeError("MaaCore did not report success")
    finally:
        if running(instance):
            stop(instance)
        api("Destroy", None, handle)(instance)
