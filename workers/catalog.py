import json
from pathlib import Path
from typing import TYPE_CHECKING

# These helpers are embedded together by the Rust host.
if TYPE_CHECKING:
    from workers.pi import active, jsonc, manifest, named

import sys

cfg = json.load(sys.stdin)
root = Path(cfg["project"])
pi = manifest(root)
lang = pi.get("languages", {}).get(cfg.get("language", "zh_cn"))
labels = jsonc(root / lang) if lang else {}
ctrl = cfg["controller"]
res = cfg.get("resource", pi["resource"][0]["name"])


def subset(item):
    keys = ("name", "default", "default_case", "type", "option", "min_count", "max_count")
    out = {k: item[k] for k in keys if k in item}
    key = item.get("label", "")
    label = labels.get(key[1:]) if key.startswith("$") else key
    out["label"] = label or item.get("name", "")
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
