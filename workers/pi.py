"""PI v2 imports and option resolution for a locally installed project."""
import json
import re
from pathlib import Path


def jsonc(path):
    source = Path(path).read_text(encoding="utf-8-sig")
    quoted = r'"(?:[^"\\]|\\.)*"'
    clean = re.sub(quoted + r'|//[^\n]*|/\*[\s\S]*?\*/',
                   lambda m: m[0] if m[0][0] == '"' else ' ', source)
    clean = re.sub(quoted + r'|,(?=\s*[}\]])',
                   lambda m: m[0] if m[0][0] == '"' else '', clean)
    return json.loads(clean)


def manifest(root):
    root = Path(root).resolve()
    pi = jsonc(root / "interface.json")
    if pi.get("interface_version") != 2:
        raise ValueError("ProjectInterface v2 required")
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
        for key in ("task", "preset", "group"):
            pi.setdefault(key, []).extend(part.get(key, []))
        pi.setdefault("option", {}).update(part.get("option", {}))

    for name in pi.get("import", []):
        load(name)
    return pi
