import json
from contextlib import redirect_stdout
from pathlib import Path
from typing import TYPE_CHECKING

# These helpers are embedded together by the Rust host.
if TYPE_CHECKING:
    from workers.pi import active, jsonc, manifest, named, password_option, task_plan

import sys

request = json.load(sys.stdin)
cfg = request["local"]
root = Path(cfg["project"])
pi = manifest(root)
ctrl = cfg["controller"]
res = cfg.get("resource", pi["resource"][0]["name"])
controller_type = named(pi["controller"], ctrl)["type"]
needs_adb = cfg.get("backend") != "rrwl" and controller_type == "Adb"
if cfg.get("backend") == "x11" and controller_type not in ("Custom", "WlRoots", "Linux", "Win32"):
    print(json.dumps({"error": "X11 requires a desktop controller"}))
    sys.exit()

# Validate persisted and immediate jobs against the installed manifest. This
# path must not load native libraries, launch agents or contact a device.
if request.get("job") is not None:
    try:
        with redirect_stdout(sys.stderr):
            task_plan(pi, ctrl, res, request["job"])
    except PermissionError:
        print(json.dumps({"error": "PI password fields are not supported. Sign in locally first"}))
    except (ValueError, TypeError, KeyError, IndexError, AttributeError):
        print(json.dumps({"error": "Check that the PI task, options, resource and controller match"}))
    else:
        print(json.dumps({"adb": needs_adb}))
    sys.exit()

lang = pi.get("languages", {}).get(cfg.get("language", "zh_cn"))
labels = jsonc(root / lang) if lang else {}


def subset(item):
    keys = ("name", "default", "default_case", "type", "option", "min_count", "max_count")
    out = {k: item[k] for k in keys if k in item}
    key = item.get("label", "")
    label = labels.get(key[1:]) if key.startswith("$") else key
    out["label"] = label or item.get("name", "")
    if password_option(item):
        return {"label": out["label"], "locked": True}
    for child in ("cases", "inputs", "hotkeys"):
        if child in item:
            out[child] = [subset(x) for x in item[child]]
    return out


def available(x):
    return active(x, ctrl, res)


print(
    json.dumps(
        {
            "name": pi["name"],
            "controller": ctrl,
            "adb": needs_adb,
            "tasks": [subset(t) for t in pi["task"] if available(t)],
            "presets": [
                subset(p)
                for p in pi.get("preset", [])
                if available(p)
                and any(
                    available(named(pi["task"], t["name"]))
                    for t in p["task"]
                    if t.get("enabled", True)
                )
            ],
            "options": {k: subset(v) for k, v in pi.get("option", {}).items() if available(v)},
        },
        ensure_ascii=False,
    )
)
