"""MaaFramework host. Only explicitly trusted local projects may launch agents."""
import os
import subprocess
from pathlib import Path


def framework(cfg, job):
    from maa.resource import Resource
    from maa.toolkit import Toolkit
    from maa.tasker import Tasker
    from maa.agent_client import AgentClient
    root = Path(cfg["project"]).resolve()
    pi = manifest(root)
    controller = cfg["controller"]
    ctrl = named(pi["controller"], controller)
    resource = cfg.get("resource", pi["resource"][0]["name"])
    res = named(pi["resource"], resource)
    print(pi["name"], pi.get("version"), len(pi["task"]), "tasks", len(pi["option"]), "options")
    if not Toolkit.init_option(Path.cwd()):
        raise RuntimeError("toolkit initialization")
    bundle = Resource()
    if cfg.get("cpu", True):
        bundle.use_cpu()
    for path in res["path"] + ctrl.get("attach_resource_path", []):
        if not bundle.post_bundle(root / path).wait().succeeded:
            raise RuntimeError(f"resource loading failed: {path}")
    if job["engine"] == "inspect":
        print("resources ready")
        return
    items = named(pi["preset"], job["preset"])["task"] if "preset" in job else job["tasks"]
    plan = [resolve(pi, controller, resource, t, job.get("global", {})) for t in items
            if t.get("enabled", True)]
    if not plan:
        raise ValueError("empty task list")
    display = None
    if cfg.get("backend") == "rrwl" or ctrl["type"] == "RRWL":
        display = Display(cfg)
        device = rrwl_controller(display)
    elif ctrl["type"] == "Adb":
        from maa.controller import AdbController
        device = AdbController(cfg.get("adb", "adb"), cfg["serial"], config=cfg.get("device_config"))
    elif ctrl["type"] == "Win32":
        from maa.controller import Win32Controller
        from maa.define import MaaWin32ScreencapMethodEnum as Screen, MaaWin32InputMethodEnum as Input
        w = ctrl["win32"]
        device = Win32Controller(int(cfg["hwnd"]), Screen[w["screencap"]],
                                 Input[w["mouse"]], Input[w["keyboard"]])
    else:
        raise ValueError("no installed adapter for " + ctrl["type"])
    if not device.post_connection().wait().succeeded:
        raise RuntimeError("controller connection failed")
    tasker = Tasker()
    clients, children = [], []
    try:
        agents = pi.get("agent", [])
        if agents and not cfg.get("trust_agents"):
            raise PermissionError("local trust_agents required for project subprocesses")
        for spec in agents if isinstance(agents, list) else [agents]:
            client = AgentClient()
            clients.append(client)
            client.set_timeout(15000)
            if not client.bind(bundle):
                raise RuntimeError("agent bind")
            program = (root / spec["child_exec"]).resolve()
            if not program.is_relative_to(root):
                raise ValueError("agent outside project")
            children.append(subprocess.Popen([program, *spec.get("child_args", []), client.identifier],
                                             cwd=root, stdin=subprocess.DEVNULL))
            if not client.connect():
                raise RuntimeError("agent connection failed")
        if not tasker.bind(bundle, device) or not tasker.inited:
            raise RuntimeError("tasker binding")
        for entry, override in plan:
            print("starting", entry)
            if not tasker.post_task(entry, override).wait().succeeded:
                raise RuntimeError("task failed: " + entry)
            print("completed", entry)
    finally:
        for client in clients:
            client.disconnect()
        for process in children:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=2)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait()
        if display:
            display.release()
