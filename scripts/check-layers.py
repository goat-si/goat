#!/usr/bin/env python3
"""Layer check for the GOAT 2 Rust workspace (docs/structure/41_host_crates.md, PART_HOT section 7).

Every workspace crate declares its layer in Cargo.toml:

    [package.metadata.goat2]
    layer = 2
    same_layer_deps = ["goat2-host-kit"]   # optional

A crate may depend (normal, build or dev) only on crates of a lower layer, or on a crate of its own
layer that it lists in same_layer_deps. A missing layer is an error too.

    cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py
    python3 scripts/check-layers.py --manifests        # read Cargo.toml files directly (no cargo)
    python3 scripts/check-layers.py --manifests --json # machine output for pnpm check:ratchets

Exit 0 when clean, 1 on any violation or missing layer, 2 on bad input.
"""

import glob
import json
import os
import sys

DEP_TABLES = ("dependencies", "dev-dependencies", "build-dependencies")


def packages_from_metadata(meta):
    members = set(meta.get("workspace_members") or [])
    out = []
    for p in meta["packages"]:
        if members and p["id"] not in members:
            continue
        goat2 = (p.get("metadata") or {}).get("goat2") or {}
        deps = [(d["name"], d.get("kind") or "normal") for d in p.get("dependencies", [])]
        out.append({
            "name": p["name"],
            "manifest": os.path.relpath(p["manifest_path"], meta.get("workspace_root", os.getcwd())),
            "layer": goat2.get("layer"),
            "same_layer_deps": goat2.get("same_layer_deps") or [],
            "deps": deps,
        })
    return out


def _deps_of_table(table, workspace_deps):
    deps = []
    for kind in DEP_TABLES:
        for key, spec in (table.get(kind) or {}).items():
            # A dependency inherited with `workspace = true` takes its package (and any rename) from the root table.
            if isinstance(spec, dict) and spec.get("workspace") is True:
                inherited = workspace_deps.get(key)
                spec = inherited if isinstance(inherited, dict) else {}
            name = spec.get("package", key) if isinstance(spec, dict) else key
            deps.append((name, kind.replace("-dependencies", "").replace("dependencies", "normal")))
    return deps


def packages_from_manifests(root):
    try:
        import tomllib
    except ModuleNotFoundError:
        # Python < 3.11 (e.g. macOS /usr/bin/python3 3.9) has no tomllib: read the same workspace through cargo.
        import subprocess

        meta = subprocess.run(
            ["cargo", "metadata", "--format-version", "1", "--no-deps"],
            cwd=root, check=True, capture_output=True, text=True,
        ).stdout
        return packages_from_metadata(json.loads(meta))

    with open(os.path.join(root, "Cargo.toml"), "rb") as f:
        ws = tomllib.load(f)
    workspace_deps = ws.get("workspace", {}).get("dependencies", {})
    paths = []
    for pattern in ws.get("workspace", {}).get("members", []):
        paths.extend(sorted(glob.glob(os.path.join(root, pattern))))
    out = []
    for path in paths:
        manifest = os.path.join(path, "Cargo.toml")
        if not os.path.isfile(manifest):
            continue
        with open(manifest, "rb") as f:
            doc = tomllib.load(f)
        pkg = doc.get("package", {})
        goat2 = (pkg.get("metadata") or {}).get("goat2") or {}
        deps = _deps_of_table(doc, workspace_deps)
        for target in (doc.get("target") or {}).values():
            deps.extend(_deps_of_table(target, workspace_deps))
        out.append({
            "name": pkg["name"],
            "manifest": os.path.relpath(manifest, root),
            "layer": goat2.get("layer"),
            "same_layer_deps": goat2.get("same_layer_deps") or [],
            "deps": deps,
        })
    return out


def check(packages):
    layers = {p["name"]: p["layer"] for p in packages}
    missing, violations = [], []
    for p in sorted(packages, key=lambda p: p["name"]):
        layer = p["layer"]
        if not isinstance(layer, int) or isinstance(layer, bool):
            missing.append({"crate": p["name"], "manifest": p["manifest"]})
            continue
        seen = set()
        for dep, kind in p["deps"]:
            if dep not in layers or (dep, kind) in seen:
                continue
            seen.add((dep, kind))
            dep_layer = layers[dep]
            if not isinstance(dep_layer, int) or isinstance(dep_layer, bool):
                continue  # reported as missing on its own
            if dep_layer > layer:
                violations.append({
                    "crate": p["name"], "manifest": p["manifest"], "dep": dep, "kind": kind,
                    "detail": f"layer {layer} depends ({kind}) on {dep} (layer {dep_layer}): only lower layers",
                })
            elif dep_layer == layer and dep not in p["same_layer_deps"]:
                violations.append({
                    "crate": p["name"], "manifest": p["manifest"], "dep": dep, "kind": kind,
                    "detail": f"layer {layer} depends ({kind}) on {dep} of the same layer without listing it in same_layer_deps",
                })
        for listed in p["same_layer_deps"]:
            if layers.get(listed) != layer:
                violations.append({
                    "crate": p["name"], "manifest": p["manifest"], "dep": listed, "kind": "same_layer_deps",
                    "detail": f"same_layer_deps names {listed}, which is not a layer-{layer} workspace crate",
                })
    return missing, violations


def main(argv):
    as_json = "--json" in argv
    if "--manifests" in argv:
        if "--root" in argv:
            idx = argv.index("--root")
            if idx + 1 >= len(argv):
                print("check-layers: --root requires a directory argument", file=sys.stderr)
                return 2
            root = os.path.abspath(argv[idx + 1])
        else:
            root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
        packages = packages_from_manifests(root)
    else:
        try:
            meta = json.load(sys.stdin)
        except json.JSONDecodeError as err:
            print(f"check-layers: stdin is not cargo metadata JSON: {err}", file=sys.stderr)
            return 2
        packages = packages_from_metadata(meta)
    if not packages:
        print("check-layers: no workspace crates found", file=sys.stderr)
        return 2
    missing, violations = check(packages)
    if as_json:
        print(json.dumps({"crates": len(packages), "missing": missing, "violations": violations}))
    else:
        for m in missing:
            print(f"{m['manifest']}: {m['crate']} has no [package.metadata.goat2] layer")
        for v in violations:
            print(f"{v['manifest']}: {v['crate']}: {v['detail']}")
        status = "ok" if not missing and not violations else "FAILED"
        print(f"check-layers: {status}, {len(packages)} crates, {len(missing)} without a layer, {len(violations)} layer violations")
    return 1 if missing or violations else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
