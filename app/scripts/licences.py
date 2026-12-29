"""Collects the licence texts of everything that is built into the programs.
Use, from the folder app, after `npm ci` in ui:  python scripts/licences.py
Result: ../THIRD-PARTY-LICENSES.txt. Run it again when a dependency changes."""
import json, pathlib, re, subprocess

APP = pathlib.Path(__file__).resolve().parents[1]
TARGETS = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu", "x86_64-unknown-linux-musl"]
FILES = re.compile(r"^(licen[cs]e|copying|notice|copyright|unlicense|ofl)", re.I)


def texts(folder):
    return [f.read_text("utf-8", "replace").replace("\r\n", "\n").strip() for f in sorted(folder.iterdir()) if f.is_file() and FILES.match(f.name)]


def rust():
    found = {}
    for target in TARGETS:
        run = subprocess.run(["cargo", "metadata", "--format-version", "1", "--locked", "--filter-platform", target], cwd=APP, capture_output=True, check=True)
        meta = json.loads(run.stdout)
        own, names = set(meta["workspace_members"]), {p["id"]: p for p in meta["packages"]}
        nodes, todo, seen = {n["id"]: n for n in meta["resolve"]["nodes"]}, list(meta["workspace_members"]), set()
        while todo:
            one = todo.pop()
            if one in seen:
                continue
            seen.add(one)
            # Parts that are only used while testing are not shipped.
            todo += [d["pkg"] for d in nodes[one]["deps"] if any(k["kind"] != "dev" for k in d["dep_kinds"])]
        for one in seen - own:
            p = names[one]
            found[(p["name"], p["version"])] = (p["license"] or "see text", p["repository"] or "", texts(pathlib.Path(p["manifest_path"]).parent))
    return found


def screens():
    found, lock = {}, json.loads((APP / "ui/package-lock.json").read_text("utf-8"))
    for place, p in lock["packages"].items():
        if place and not p.get("dev"):
            folder = APP / "ui" / place
            if folder.is_dir():
                found[(place.split("node_modules/")[-1], p["version"])] = (p.get("license", "see text"), "", texts(folder))
    return found


parts = sorted({**rust(), **screens()}.items())
blocks = {}
for (name, version), (_, _, all_texts) in parts:
    for text in all_texts:
        blocks.setdefault(text, []).append(f"{name} {version}")
out = ["Corevoy contains the parts listed here. Each one keeps its own licence.", "The source code of every part is at the address next to its name, or at crates.io and npmjs.com.", ""]
out += [f"{name} {version}  |  {licence}" + (f"  |  {address}" if address else "") for (name, version), (licence, address, _) in parts]
for text, users in blocks.items():
    out += ["", "=" * 80, "Used by: " + ", ".join(users), "=" * 80, "", text]
(APP.parent / "THIRD-PARTY-LICENSES.txt").write_text("\n".join(out) + "\n", "utf-8", newline="\n")
print(len(parts), "parts,", len(blocks), "texts, without a text of their own:", ", ".join(n for (n, _), v in parts if not v[2]) or "none")
