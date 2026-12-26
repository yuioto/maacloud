"""MaaFramework host. Only explicitly trusted local projects may launch agents."""

from typing import TYPE_CHECKING

# These helpers are embedded together by the Rust host.
if TYPE_CHECKING:
    from workers.display import Display, wait_ready, window_controller
    from workers.pi import (
        active,
        checkbox_values,
        manifest,
        named,
        password_option,
        task_plan,
        window_keymap,
    )
    from workers.x11 import X11Window

import json
import subprocess
from pathlib import Path


def program_path(root, name, cfg):
    if not cfg.get("trust_agents"):
        raise PermissionError("local trust_agents required for project subprocesses")
    # PATH interpreters require a specific operator-supplied absolute mapping.
    if name in cfg.get("interpreters", {}):
        path = Path(cfg["interpreters"][name])
        if path.is_absolute():
            return path
        raise ValueError("local interpreter path must be absolute")
    path = (root / name).resolve()
    if not path.is_relative_to(root):
        raise ValueError("program outside trusted project")
    return path


def prepare(root, pi, cfg, controller, resource, selections):
    for step in pi["pretask"]:
        if not active(step, controller, resource):
            continue
        name = step.get("name", step["exec"])
        if name not in selections:
            continue
        if name not in cfg.get("allow_pretasks", []):
            raise PermissionError("pre-task needs local approval: " + name)
        args = [program_path(root, step["exec"], cfg), *step.get("args", [])]
        chosen = selections.get(name, {})
        values = {}

        def collect(key):
            spec = pi["option"][key]
            if key in values or not active(spec, controller, resource):
                return
            if password_option(spec):
                raise PermissionError("PI password inputs are not supported")
            kind = spec.get("type", "select")
            if kind in ("input", "hotkey"):
                value = {
                    x["name"]: x.get("default", "")
                    for x in spec.get("inputs", spec.get("hotkeys", []))
                }
                value.update(chosen.get(key, {}))
            else:
                fallback = [] if kind == "checkbox" else spec["cases"][0]["name"]
                value = chosen.get(key, spec.get("default_case", fallback))
                if kind == "checkbox":
                    value = checkbox_values(spec, value)
            values[key] = value
            if "cases" in spec:
                for selected in value if isinstance(value, list) else [value]:
                    for child in named(spec["cases"], selected).get("option", []):
                        collect(child)
            for child in spec.get("option", []):
                collect(child)

        for key in step.get("option", []):
            collect(key)
        if step.get("option"):
            args.append(json.dumps(values, ensure_ascii=False, separators=(",", ":")))
        # Do not include the arguments in failures or logs.
        try:
            status = subprocess.run(
                args,
                cwd=root,
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=60,
                check=False,
            ).returncode
        except (OSError, subprocess.TimeoutExpired):
            raise RuntimeError("pre-task could not run: " + name) from None
        if status:
            raise RuntimeError("pre-task failed: " + name)


def framework(cfg, job):
    from maa.agent_client import AgentClient
    from maa.resource import Resource
    from maa.tasker import Tasker
    from maa.toolkit import Toolkit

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
    selected, plan = task_plan(pi, controller, resource, job)
    backend = cfg.get("backend")
    if backend == "x11":
        if cfg["x11"].get("input") is not True:
            raise PermissionError("X11 input disabled by local policy")
        if ctrl["type"] not in ("Custom", "WlRoots", "Linux", "Win32"):
            raise ValueError("X11 needs a desktop controller")
    elif ctrl["type"] == "RRWL":
        backend = "rrwl"
    if backend in ("rrwl", "x11"):
        wait_ready(cfg, backend)
    elif ctrl["type"] == "Adb":
        wait_ready(cfg, "adb")
    selection = job.get("pretask", {})
    if "pretask" in selected:
        selection = {
            t["name"]: t.get("option", {}) for t in selected["pretask"] if t.get("enabled", True)
        }
    prepare(root, pi, cfg, controller, resource, selection)
    display = None
    if backend in ("rrwl", "x11"):
        display = X11Window(cfg) if backend == "x11" else Display(cfg)
        device = window_controller(display, window_keymap(ctrl))
    elif ctrl["type"] == "Adb":
        from maa.controller import AdbController
        from maa.define import MaaAdbInputMethodEnum as AdbInput
        from maa.define import MaaAdbScreencapMethodEnum as AdbCapture

        device = AdbController(
            cfg.get("adb", "adb"),
            cfg["serial"],
            screencap_methods=AdbCapture[cfg.get("adb_capture", "Default")],
            input_methods=AdbInput[cfg.get("adb_input", "Default")],
            config=cfg.get("device_config"),
        )
    elif ctrl["type"] == "Win32":
        from maa.controller import Win32Controller
        from maa.define import MaaWin32InputMethodEnum as Input
        from maa.define import MaaWin32ScreencapMethodEnum as Screen

        w = ctrl["win32"]
        device = Win32Controller(
            int(cfg["hwnd"]), Screen[w["screencap"]], Input[w["mouse"]], Input[w["keyboard"]]
        )
    else:
        raise ValueError("no installed adapter for " + ctrl["type"])
    clients, children = [], []
    try:
        if backend == "rrwl":
            display.guard_input()
        if not device.post_connection().wait().succeeded:
            raise RuntimeError("controller connection failed")
        tasker = Tasker()
        agents = pi.get("agent", [])
        if agents and not cfg.get("trust_agents"):
            raise PermissionError("local trust_agents required for project subprocesses")
        for spec in agents if isinstance(agents, list) else [agents]:
            client = AgentClient()
            clients.append(client)
            client.set_timeout(15000)
            if not client.bind(bundle):
                raise RuntimeError("agent bind")
            program = program_path(root, spec["child_exec"], cfg)
            children.append(
                subprocess.Popen(
                    [program, *spec.get("child_args", []), client.identifier],
                    cwd=root,
                    stdin=subprocess.DEVNULL,
                )
            )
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
            display.close()
