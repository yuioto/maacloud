"""PI v2 imports and option resolution for a locally installed project."""

import json
import re
from pathlib import Path


def jsonc(path):
    source = Path(path).read_text(encoding="utf-8-sig")
    quoted = r'"(?:[^"\\]|\\.)*"'
    clean = re.sub(
        quoted + r"|//[^\n]*|/\*[\s\S]*?\*/", lambda m: m[0] if m[0][0] == '"' else " ", source
    )
    clean = re.sub(quoted + r"|,(?=\s*[}\]])", lambda m: m[0] if m[0][0] == '"' else "", clean)
    return json.loads(clean)


def manifest(root):
    root = Path(root).resolve()
    pi = jsonc(root / "interface.json")
    if pi.get("interface_version") != 2:
        raise ValueError("ProjectInterface v2 required")
    pi.setdefault("option", {})
    pi.setdefault("task", [])
    loaded = set()

    def many(x):
        return x if isinstance(x, list) else [x]

    pi["pretask"] = many(pi.get("pretask", []))

    def load(name):
        path = (root / name).resolve()
        if not path.is_relative_to(root):
            raise ValueError("import outside project")
        if path in loaded:
            return
        loaded.add(path)
        part = jsonc(path)
        for child in part.get("import", []):
            load(child)
        pi["pretask"].extend(many(part.get("pretask", [])))
        for key in ("task", "preset", "group", "setting", "global_option"):
            pi.setdefault(key, []).extend(part.get(key, []))
        pi.setdefault("option", {}).update(part.get("option", {}))

    for name in pi.get("import", []):
        load(name)
    return pi


def named(items, name):
    for item in items:
        if item["name"] == name:
            return item
    raise ValueError(f"unknown project item: {name}")


def active(item, controller, resource):
    return (not item.get("controller") or controller in item["controller"]) and (
        not item.get("resource") or resource in item["resource"]
    )


def password_option(spec):
    return any(field.get("password") is True for field in spec.get("inputs", []))


def checkbox_values(spec, choices):
    """PI merges checked options in declaration order, independent of click order."""
    if not isinstance(choices, list) or not all(isinstance(v, str) for v in choices):
        raise ValueError("checkbox requires an array of names")
    low = spec.get("min_count", 0)
    high = spec.get("max_count", len(spec["cases"]))
    if type(low) is not int or type(high) is not int or not 0 <= low <= high <= len(spec["cases"]):
        raise ValueError("invalid checkbox limits")
    names = {c["name"] for c in spec["cases"]}
    selected = set(choices)
    if not selected <= names or len(selected) != len(choices):
        raise ValueError("unknown or duplicate checkbox selection")
    if not low <= len(selected) <= high:
        raise ValueError(f"select {low}–{high} items")
    return [c["name"] for c in spec["cases"] if c["name"] in selected]


def merge(dst, src):
    for key, value in src.items():
        if isinstance(value, dict):
            if not isinstance(dst.get(key), dict):
                dst[key] = {}
            merge(dst[key], value)
        else:
            dst[key] = value


def keycode(key, backend):
    key = key.strip().upper()
    if backend == "Adb":
        table = {c: i + 29 for i, c in enumerate("ABCDEFGHIJKLMNOPQRSTUVWXYZ")}
        table.update({str(i): 7 + i for i in range(10)})
        table.update(CTRL=113, SHIFT=59, ALT=57, SPACE=62, ENTER=66, ESC=111)
        f1 = 131
    elif backend in ("WlRoots", "Linux", "RRWL", "Custom"):
        table = {
            c: i + b
            for row, b in (
                ("QWERTYUIOP", 16),
                ("ASDFGHJKL", 30),
                ("ZXCVBNM", 44),
                ("1234567890", 2),
            )
            for i, c in enumerate(row)
        }
        table.update(CTRL=29, SHIFT=42, ALT=56, SPACE=57, ENTER=28, ESC=1)
        if key in ("F11", "F12"):
            return 87 if key == "F11" else 88
        f1 = 59
    else:
        table = {c: ord(c) for c in "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789"}
        table.update(CTRL=17, SHIFT=16, ALT=18, SPACE=32, ENTER=13, ESC=27)
        f1 = 112
    table.update({f"F{i + 1}": f1 + i for i in range(12)})
    if key not in table:
        raise ValueError("unsupported shortcut " + key)
    return table[key]


def use_win32_vk(ctrl):
    kind = ctrl["type"]
    return (
        kind in ("WlRoots", "Linux") and ctrl.get(kind.lower(), {}).get("use_win32_vk_code") is True
    )


def window_keymap(ctrl):
    """Convert both fixed pipeline keys and PI hotkeys at the input boundary."""
    if not use_win32_vk(ctrl) and ctrl["type"] != "Win32":
        return None
    keys = list("ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789")
    keys.extend(f"F{i}" for i in range(1, 13))
    keys.extend(("ESC", "CTRL", "SHIFT", "ALT", "SPACE", "ENTER"))
    mapping = {keycode(k, "Win32"): keycode(k, "Linux") for k in keys}
    # VK_LSHIFT..VK_RMENU, Backspace, Tab and the four arrow keys.
    mapping.update(enumerate((42, 54, 29, 97, 56, 100), 0xA0))
    mapping.update({0x08: 14, 0x09: 15, 0x25: 105, 0x26: 103, 0x27: 106, 0x28: 108})
    return mapping


def interpolate(obj, fields):
    if isinstance(obj, dict):
        return {k: interpolate(v, fields) for k, v in obj.items()}
    if isinstance(obj, list):
        return [interpolate(v, fields) for v in obj]
    if not isinstance(obj, str):
        return obj
    component = r"\.(primary|modifier\d+|modifiers\[\d+\])"
    short = re.fullmatch(r"\{([^{}]+)\}" + component, obj) or re.fullmatch(
        r"\{([^{}]+)" + component + r"\}", obj
    )
    if short:
        key = f"{short[1]}.{short[2]}"
        if key not in fields:
            raise ValueError(f"missing hotkey component {key}")
        return fields[key]
    if obj.startswith("{") and obj.endswith("}") and obj[1:-1] in fields:
        return fields[obj[1:-1]]
    return re.sub(r"\{([^{}]+)\}", lambda m: str(fields.get(m[1], m[0])), obj)


def resolve(pi, controller, resource, item, global_values=None, preset=False):
    task = named(pi["task"], item["name"])
    ctrl = named(pi["controller"], controller)
    res = named(pi["resource"], resource)
    if not active(task, controller, resource) or not active(res, controller, resource):
        raise ValueError("task or resource incompatible with controller")
    result = {}
    values = {**(global_values or {}), **item.get("option", {})}
    used = set()

    def apply(key, stack=()):
        if key in stack:
            raise ValueError("cyclic option")
        opt = pi["option"][key]
        if not active(opt, controller, resource):
            return
        if password_option(opt):
            raise PermissionError("PI password inputs are not supported")
        used.add(key)
        kind = opt.get("type", "select")
        value = values.get(key, opt.get("default_case"))
        if kind in ("input", "hotkey"):
            fields = {}
            for spec in opt.get("inputs", opt.get("hotkeys", [])):
                name = spec["name"]
                text = str((value or {}).get(name, spec.get("default", "")))
                if spec.get("verify") and not re.fullmatch(spec["verify"], text):
                    raise ValueError(f"invalid input {name}")
                if kind == "hotkey":
                    backend = "Win32" if use_win32_vk(ctrl) else ctrl["type"]
                    codes = [keycode(k, backend) for k in text.split("+")]
                    fields[name] = fields[name + ".primary"] = codes[-1]
                    for i, code in enumerate(codes[:-1]):
                        fields[f"{name}.modifier{i + 1}"] = code
                        fields[f"{name}.modifiers[{i}]"] = code
                else:
                    cast = {
                        "int": int,
                        "float": float,
                        "bool": lambda x: json.loads(x.lower()),
                        "string": str,
                    }[spec.get("pipeline_type", "string")]
                    fields[name] = cast(text)
            merge(result, interpolate(opt.get("pipeline_override", {}), fields))
        elif kind in ("switch", "select", "checkbox"):
            cases = opt["cases"]
            if value is None:
                value = [] if kind == "checkbox" else cases[0]["name"]
            choices = checkbox_values(opt, value) if kind == "checkbox" else [value]
            for name in choices:
                case = named(cases, name)
                merge(result, case.get("pipeline_override", {}))
                for child in case.get("option", []):
                    apply(child, (*stack, key))
        else:
            raise ValueError(f"unsupported option {kind}")
        for child in opt.get("option", []):
            apply(child, (*stack, key))

    for key in pi.get("global_option", []) + res.get("option", []) + ctrl.get("option", []):
        apply(key)
    merge(result, task.get("pipeline_override", {}))
    for key in task.get("option", []):
        apply(key)
    unknown = set(item.get("option", {})) - used
    if unknown and not preset:
        raise ValueError(f"inactive options: {sorted(unknown)}")
    return task["entry"], result


def task_plan(pi, controller, resource, job):
    protected = {key for key, opt in pi.get("option", {}).items() if password_option(opt)}
    supplied = [job.get("global", {}), *job.get("pretask", {}).values()]
    supplied.extend(item.get("option", {}) for item in job.get("tasks", []))
    if any(protected.intersection(values) for values in supplied):
        raise PermissionError("PI password inputs are not supported")
    selected = named(pi["preset"], job["preset"]) if "preset" in job else {}
    if not active(selected, controller, resource):
        raise ValueError("preset not supported by this controller")
    items = selected["task"] if selected else job["tasks"]
    plan = []
    for item in items:
        if not item.get("enabled", True):
            continue
        if selected and not active(named(pi["task"], item["name"]), controller, resource):
            print("skipping incompatible task", item["name"])
            continue
        plan.append(resolve(pi, controller, resource, item, job.get("global", {}), bool(selected)))
    if not plan:
        raise ValueError("no compatible enabled tasks")
    return selected, plan
