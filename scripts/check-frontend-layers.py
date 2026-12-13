#!/usr/bin/env python3
"""Frontend lattice layer check for GOAT 2 (Part 13 P13-0), the TypeScript sibling of scripts/check-layers.py.

scripts/frontend-layers.json gives every workspace package a layer and splits each app into its kit, its features
(src/features/<name>/, one unit each) and its shell (everything else). The layers form a DAG (the lattice):

    L0 contracts and pure leaves
    L1 @goat2/client               L2-leaf ui-tokens, i18n, motion, provider-icons, ...  (never L1)
    L1-lifted lifted GOAT 1 runtime packages, shrinking into L1
    L2-kit app ui, lib, hooks and shared app infrastructure
    L3 app features: other code imports a feature only through its index.ts barrel, and features never form a cycle
    L4 app shells

A unit may import only the layers its layer lists in may_import, a package of its own layer only when it names it in
same_layer_deps, never another app and never a package outside the lattice (ignore_packages). Every existing violation
is frozen in scripts/frontend-layer-allowlist.json: a violation that is not listed fails, and so does a listed one that
is gone (prune it), so the list only shrinks.

    python3 scripts/check-frontend-layers.py                  full scan (CI, pnpm check:frontend)
    python3 scripts/check-frontend-layers.py --changed <base> full scan, report the files changed since the merge base
                                                              with <base>, and fail when the allowlist, the layer config
                                                              or a frozen exemption list grew against it
    python3 scripts/check-frontend-layers.py --json           machine output for pnpm check:ratchets
    python3 scripts/check-frontend-layers.py --prune          drop stale allowlist entries (never adds one)
    python3 scripts/check-frontend-layers.py --init           write the allowlist from today's violations (only when
                                                              it does not exist yet)
    --root <dir>                                              check another tree (the tests' fixture repos)

Exit 0 when clean, 1 on a new violation, a stale or added allowlist entry, a loosened config, a grown exemption list or
a package without a layer, 2 on bad input.
"""

import argparse
import bisect
import collections
import json
import os
import posixpath
import re
import subprocess
import sys
import time

CONFIG = "scripts/frontend-layers.json"
ALLOWLIST = "scripts/frontend-layer-allowlist.json"
# Exemption lists the TypeScript ratchets read (scripts/lib/ratchet-source.ts, scripts/lib/ratchet-perf-safety.ts):
# like the allowlist they only shrink, and --changed is where a base is known.
LIFTED_FILES = "scripts/lifted-v1-package-files.json"
MOBILE_LAZY_IMPORTS = "scripts/mobile-lazy-import-allowlist.json"
ANDROID_EXPOVIEW_ALLOWLIST = "scripts/android-expoview-layout-allowlist.json"
REACT_COMPILER_BAILOUTS = "scripts/react-compiler-bailouts.json"

CODE_FILE = re.compile(r"\.[cm]?[jt]sx?$")
DECLARATION_FILE = re.compile(r"\.d\.[cm]?ts$")
# The same test, generated and build-output rules as scripts/lib/ratchet-source.ts.
TEST_CODE = re.compile(r"(?:\.(?:test|spec)\.[cm]?[jt]sx?$)|(?:(?:^|/)(?:test|tests|testUtils|testing|__tests__)/)")
GENERATED = re.compile(r"(?:(?:^|/)_?generated/)|(?:\.(?:gen|generated|graphql)\.[cm]?[jt]sx?$)")
IGNORED_DIRS = re.compile(r"(?:^|/)(?:dist|dist-electron|node_modules|build|coverage|\.vite-plus)/")

# The reader works on bytes (no decoding). It finds every import, export and require keyword with a plain substring
# search, then matches the statement there: import/export ... from "m" (default, namespace, named, type-only,
# re-export), side-effect import "m", import("m") and require("m"), with comments allowed anywhere between the tokens
# and a no-substitution template literal accepted as the specifier. A keyword inside a comment (MASKED) is skipped.
# scripts/lib/ratchet-lattice.ts compares every file with TypeScript's own pre-processor and fails when TypeScript
# reads a workspace import this reader missed.
GAP = rb"(?:\s|/\*(?:[^*]|\*(?!/))*\*/|//[^\n]*(?:\n|$))*"
# A specifier: no quote, newline or template substitution; a "$" is allowed when no "{" follows it.
SPEC = rb"(['\"`])((?:[^'\"`\n$]|\$(?!\{))[^'\"`\n$]*(?:\$(?!\{)[^'\"`\n$]*)*)\1"
BRACES = rb"\{(?:[^}/'\"]|/\*(?:[^*]|\*(?!/))*\*/|//[^\n]*\n|/(?![*/])|\"[^\"\n]*\"|'[^'\n]*')*\}"
STATIC_AT = re.compile(
    rb"(?:import|export)" + GAP + rb"(?:type(?![\w$])" + GAP + rb")?(?:[\w$]+" + GAP + rb"(?:," + GAP + rb")?)?"
    rb"(?:\*" + GAP + rb"(?:as(?![\w$])" + GAP + rb"[\w$]+" + GAP + rb")?|" + BRACES + GAP + rb")?from" + GAP + SPEC
)
BARE_AT = re.compile(rb"import" + GAP + SPEC)
CALL_AT = re.compile(rb"(?:import|require)" + GAP + rb"\(" + GAP + SPEC)
# declare module "../x" { ... } in a module augments (and depends on) that module.
DECLARE_AT = re.compile(rb"declare" + GAP + rb"module" + GAP + SPEC)
KEYWORDS = (b"import", b"export", b"require", b"declare")
NAME_BYTES = frozenset(b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_$")
# Comments, and the quoted strings that must be skipped whole so a "//" or "/*" inside one is not read as a comment.
# Template literals are not masked: a regex cannot follow their nested substitutions, and one wrong backtick would
# hide every import up to the next; a quoted string ends at its line, so a misread one cannot reach past it.
MASKED = re.compile(rb"//[^\n]*|/\*.*?\*/|\"(?:\\.|[^\"\\\n])*\"|'(?:\\.|[^'\\\n])*'", re.S)
QUOTES = frozenset(b"\"'")

RESOLVE_EXTENSIONS = (
    ".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs",
    ".ios.ts", ".ios.tsx", ".android.ts", ".android.tsx", ".native.ts", ".native.tsx", ".web.ts", ".web.tsx",
)
JS_TO_TS = {".js": (".ts", ".tsx"), ".jsx": (".tsx",), ".mjs": (".mts",), ".cjs": (".cts",)}
APP_ROLES = ("L2-kit", "L3", "L4")
OUTSIDE = "outside the lattice"


class ConfigError(Exception):
    pass


def git(root, *args):
    return subprocess.run(["git", *args], cwd=root, check=True, capture_output=True, encoding="utf-8").stdout


def load_json(path):
    with open(path, encoding="utf-8") as f:
        return json.load(f)


def check_config(config):
    layers = config.get("layers") or {}
    seen = []
    for name, spec in layers.items():
        for allowed in spec.get("may_import") or []:
            # A layer may name only layers declared before it, so the layer relation is a DAG by construction.
            if allowed not in seen:
                raise ConfigError(f"layer {name} may_import {allowed}, which is not declared before it")
        seen.append(name)
    for role in APP_ROLES:
        if role not in layers:
            raise ConfigError(f"layers has no {role} (the app kit, feature and shell layer)")
    packages = config.get("packages") or {}
    for name, spec in packages.items():
        if spec.get("layer") not in layers:
            raise ConfigError(f"package {name} has unknown layer {spec.get('layer')!r}")
        for dep in spec.get("same_layer_deps") or []:
            if (packages.get(dep) or {}).get("layer") != spec["layer"]:
                raise ConfigError(f"package {name} lists {dep} in same_layer_deps, which is not a {spec['layer']} package")
    return config


def workspace_packages(root, files):
    """name -> directory for every package.json directly under packages/ and apps/, and for an app's own module
    packages (apps/<app>/modules/<module>/package.json, e.g. the phone's native modules)."""
    out = {}
    for path in files:
        parts = path.split("/")
        top = len(parts) == 3 and parts[0] in ("packages", "apps")
        module = len(parts) == 5 and parts[0] == "apps" and parts[2] == "modules"
        if (top or module) and parts[-1] == "package.json":
            try:
                name = load_json(os.path.join(root, path)).get("name")
            except (OSError, ValueError):
                continue
            if name:
                out[name] = "/".join(parts[:-1])
    return out


class Lattice:
    def __init__(self, root, config, files):
        self.root = root
        self.config = config
        self.files = files
        self.file_set = set(files)
        self.layers = config["layers"]
        self.packages = config.get("packages") or {}
        self.ignored = set(config.get("ignore_packages") or [])
        self.apps = config.get("apps") or {}
        self.pkg_dirs = workspace_packages(root, files)
        self.dir_pkgs = {d: n for n, d in self.pkg_dirs.items()}
        # Longest package names first, so @goat2/client-runtime never resolves as @goat2/client.
        self.pkg_names = sorted(self.pkg_dirs, key=len, reverse=True)
        for app, spec in self.apps.items():
            # A prefix that matches nothing could be registered ahead and later take files out of the shell unseen.
            for prefix in list(spec.get("kit") or []) + ([spec["features"]] if spec.get("features") else []):
                full = spec["dir"] + "/" + prefix
                if not any(f.startswith(full) for f in files):
                    raise ConfigError(f"app {app}: {prefix} matches no file under {spec['dir']}")

    # Units -------------------------------------------------------------------------------------------------------
    def app_of(self, path):
        for app, spec in self.apps.items():
            if path.startswith(spec["dir"] + "/"):
                return app, spec
        return None, None

    def unit_of(self, path):
        """(unit, layer, app) of a repo file, or None outside the lattice."""
        if path.startswith("packages/"):
            pkg = self.dir_pkgs.get("/".join(path.split("/")[:2]))
            return self.package_unit(pkg) if pkg else None
        app, spec = self.app_of(path)
        if app is None:
            return None
        rel = path[len(spec["dir"]) + 1:]
        if any(rel.startswith(prefix) for prefix in spec.get("kit") or []):
            return (app + ":kit", "L2-kit", app)
        features = spec.get("features")
        if features and rel.startswith(features):
            rest = rel[len(features):]
            name = rest.split("/")[0] if "/" in rest else re.sub(r"\..*$", "", rest)
            return (app + ":features/" + name, "L3", app)
        return (app + ":shell", "L4", app)

    def package_unit(self, pkg):
        if pkg in self.ignored:
            return (pkg, OUTSIDE, None)
        app = next((a for a, s in self.apps.items() if self.pkg_dirs.get(pkg) == s["dir"]), None)
        if app is not None:
            return (app + ":shell", "L4", app)
        spec = self.packages.get(pkg)
        return (pkg, spec["layer"] if spec else None, None)

    def is_barrel(self, path, unit):
        app = unit.split(":")[0]
        features = self.apps[app]["dir"] + "/" + self.apps[app]["features"]
        rest = path[len(features):]
        return re.match(r"^[^/]+/index(?:\.(?:ios|android|native|web))?\.[cm]?[jt]sx?$", rest) is not None

    # Files ---------------------------------------------------------------------------------------------------------
    def scanned_files(self):
        roots = [d + "/" for n, d in self.pkg_dirs.items() if d.startswith("packages/") and n not in self.ignored]
        for spec in self.apps.values():
            roots.extend(spec["dir"] + "/" + scan for scan in spec.get("scan", ["src/"]))
        out = []
        for path in self.files:
            if not CODE_FILE.search(path) or DECLARATION_FILE.search(path):
                continue
            if TEST_CODE.search(path) or GENERATED.search(path) or IGNORED_DIRS.search(path):
                continue
            if any(path.startswith(r) for r in roots):
                out.append(path)
        return out

    # Imports -------------------------------------------------------------------------------------------------------
    def resolve_path(self, base):
        if base in self.file_set:
            return base
        stem, ext = posixpath.splitext(base)
        for swap in JS_TO_TS.get(ext, ()):
            if stem + swap in self.file_set:
                return stem + swap
        for ext in RESOLVE_EXTENSIONS:
            if base + ext in self.file_set:
                return base + ext
        for ext in RESOLVE_EXTENSIONS:
            if base + "/index" + ext in self.file_set:
                return base + "/index" + ext
        return None

    def resolve(self, importer, spec):
        """('file', path), ('package', name) or None for a module outside the workspace."""
        if spec.startswith("./") or spec.startswith("../") or spec in (".", ".."):
            base = posixpath.normpath(posixpath.join(posixpath.dirname(importer), spec))
            path = self.resolve_path(base)
            return ("file", path) if path else None
        app, app_spec = self.app_of(importer)
        if app is not None:
            for prefix, target in (app_spec.get("aliases") or {}).items():
                if spec.startswith(prefix):
                    path = self.resolve_path(posixpath.normpath(app_spec["dir"] + "/" + target + spec[len(prefix):]))
                    return ("file", path) if path else None
        for name in self.pkg_names:
            if spec == name or spec.startswith(name + "/"):
                directory = self.pkg_dirs[name]
                if directory.startswith("apps/"):
                    # An app, or one of its module packages, imported by name is a file of that app (its features
                    # keep their barrel rule): the subpath, else the package's index, else its folder.
                    rest = spec[len(name):]
                    path = self.resolve_path(directory + rest) if rest else None
                    return ("file", path or self.resolve_path(directory + "/index") or directory + "/package.json")
                return ("package", name)
        return None


def read_imports(text):
    """Module specifiers of one file (bytes): static and type-only imports, re-exports, side-effect imports, import()
    and typeof import(), require(), import x = require() and declare module augmentations, outside comments."""
    hits = []
    for keyword in KEYWORDS:
        pos = text.find(keyword)
        while pos != -1:
            end = pos + len(keyword)
            before = text[pos - 1] if pos > 0 else 32
            after = text[end] if end < len(text) else 32
            # 46 is ".": a member call (vi.importActual, x.require) is not a keyword, a spread (...require) is.
            member = before == 46 and text[max(0, pos - 3):pos] != b"..."
            if before not in NAME_BYTES and not member and after not in NAME_BYTES:
                hits.append((pos, keyword))
            pos = text.find(keyword, end)
    if not hits:
        return []
    starts, ends = [], []
    for m in MASKED.finditer(text):
        if text[m.start()] not in QUOTES:
            starts.append(m.start())
            ends.append(m.end())
    specs = []
    for pos, keyword in sorted(hits):
        k = bisect.bisect_right(starts, pos) - 1
        if k >= 0 and pos < ends[k]:
            continue  # inside a comment
        patterns = {b"import": (STATIC_AT, CALL_AT, BARE_AT), b"export": (STATIC_AT,), b"require": (CALL_AT,), b"declare": (DECLARE_AT,)}[keyword]
        for pattern in patterns:
            match = pattern.match(text, pos)
            if match:
                specs.append(match.group(2).decode("utf-8", "replace"))
                break
    return specs


def tarjan(nodes, edges):
    """Strongly connected components (iterative Tarjan)."""
    index, low, on_stack, stack, comps, counter = {}, {}, set(), [], [], [0]
    for start in sorted(nodes):
        if start in index:
            continue
        work = [(start, iter(sorted(edges.get(start, ()))))]
        index[start] = low[start] = counter[0]
        counter[0] += 1
        stack.append(start)
        on_stack.add(start)
        while work:
            node, children = work[-1]
            advanced = False
            for child in children:
                if child not in index:
                    index[child] = low[child] = counter[0]
                    counter[0] += 1
                    stack.append(child)
                    on_stack.add(child)
                    work.append((child, iter(sorted(edges.get(child, ())))))
                    advanced = True
                    break
                if child in on_stack:
                    low[node] = min(low[node], index[child])
            if advanced:
                continue
            work.pop()
            if work:
                parent = work[-1][0]
                low[parent] = min(low[parent], low[node])
            if low[node] == index[node]:
                comp = []
                while True:
                    item = stack.pop()
                    on_stack.discard(item)
                    comp.append(item)
                    if item == node:
                        break
                comps.append(sorted(comp))
    return comps


def list_files(root):
    files = [f for f in git(root, "ls-files", "-z", "--cached", "--others", "--exclude-standard").split("\0") if f]
    return sorted({f for f in files if os.path.isfile(os.path.join(root, f))})


def analyze(root, config):
    lattice = Lattice(root, config, list_files(root))
    app_dirs = {spec["dir"] for spec in lattice.apps.values()}
    missing = sorted(
        n for n, d in lattice.pkg_dirs.items()
        if n not in lattice.ignored and n not in lattice.packages and (
            d.startswith("packages/") or (d.count("/") == 1 and d not in app_dirs))
    )
    violations = {}
    sites = collections.Counter()
    unit_edges = collections.Counter()
    feature_edges = {}
    package_edges = {}
    scanned = lattice.scanned_files()
    edges = 0

    def add(kind, source, target, detail):
        key = f"{kind} {source} -> {target}"
        violations.setdefault(key, detail)
        sites[key] += 1

    imports = {}
    for importer in scanned:
        source = lattice.unit_of(importer)
        if source is None or source[1] is None:
            continue
        unit, layer, app = source
        with open(os.path.join(root, importer), "rb") as f:
            text = f.read()
        imports[importer] = read_imports(text)
        for spec in imports[importer]:
            resolved = lattice.resolve(importer, spec)
            if resolved is None:
                continue
            kind, value = resolved
            target = lattice.package_unit(value) if kind == "package" else lattice.unit_of(value)
            if target is None or target[0] == unit:
                continue
            t_unit, t_layer, t_app = target
            edges += 1
            if t_layer is None:
                continue  # a package without a layer is reported on its own
            if t_layer == OUTSIDE:
                add("layer", importer, t_unit, f"{unit} imports {t_unit}, a package outside the frontend lattice (ignore_packages)")
                continue
            if app is not None and t_app is not None and t_app != app:
                add("cross-app", importer, t_unit, f"{unit} imports another app ({t_unit})")
                continue
            if t_layer == layer:
                unit_edges[(unit, t_unit)] += 1
                if app is None and t_unit not in (lattice.packages.get(unit, {}).get("same_layer_deps") or []):
                    add("same-layer", importer, t_unit,
                        f"{unit} ({layer}) imports {t_unit} of its own layer without listing it in same_layer_deps")
                (package_edges if app is None else feature_edges).setdefault(unit, set()).add(t_unit)
            elif t_layer not in (lattice.layers[layer].get("may_import") or []):
                allowed = ", ".join(lattice.layers[layer].get("may_import") or []) or "nothing"
                add("layer", importer, t_unit, f"{unit} ({layer}) imports {t_unit} ({t_layer}): {layer} may import {allowed}")
                continue
            if t_layer == "L3" and kind == "file" and not lattice.is_barrel(value, t_unit):
                add("barrel", importer, t_unit, f"{unit} imports {value} past the {t_unit} barrel (index.ts)")

    for graph in (feature_edges, package_edges):
        nodes = set(graph) | {t for ts in graph.values() for t in ts}
        for comp in tarjan(nodes, graph):
            if len(comp) < 2:
                continue
            members = set(comp)
            for source in comp:
                for target in sorted(graph.get(source, ())):
                    if target in members:
                        key = f"cycle {source} -> {target}"
                        violations[key] = f"{source} -> {target} closes an import cycle of {len(comp)} units ({comp[0]}, ...)"
                        sites[key] = unit_edges[(source, target)]
    return {"files": len(scanned), "edges": edges, "missing": missing, "violations": violations, "sites": sites,
            "lattice": lattice, "imports": imports}


def read_allowlist(root):
    """entry -> the import sites it allows, or None when the allowlist does not exist."""
    path = os.path.join(root, ALLOWLIST)
    if not os.path.isfile(path):
        return None
    return {k: int(v) for k, v in (load_json(path).get("edges") or {}).items()}


def write_allowlist(root, entries):
    doc = {
        "//": "Frontend layer violations frozen by scripts/check-frontend-layers.py, each with its import sites. Entries "
              "only shrink: fix an import and lower or delete its line (--prune does it); nothing new is ever added.",
        "edges": {k: entries[k] for k in sorted(entries)},
    }
    with open(os.path.join(root, ALLOWLIST), "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(doc, indent=2) + "\n")


# --changed ---------------------------------------------------------------------------------------------------------
def at_base(root, merge_base, path):
    """The parsed JSON of path at merge_base, or None when it does not exist there; any other git error raises."""
    exists = subprocess.run(["git", "cat-file", "-e", f"{merge_base}:{path}"], cwd=root, capture_output=True)
    if exists.returncode != 0:
        return None
    return json.loads(git(root, "show", f"{merge_base}:{path}"))


def current(root, path):
    full = os.path.join(root, path)
    return load_json(full) if os.path.isfile(full) else None


def renames(root, merge_base):
    """old path -> new path for every file renamed since merge_base (committed, staged or in the working tree)."""
    out = {}
    fields = git(root, "diff", "-M", "-z", "--name-status", merge_base).split("\0")
    index = 0
    while index < len(fields) and fields[index]:
        status = fields[index]
        if status[0] in "RC":
            if status[0] == "R":
                out[fields[index + 1]] = fields[index + 2]
            index += 3
        else:
            index += 2
    return out


def changed_files(root, merge_base):
    names = set(git(root, "diff", "-z", "--name-only", merge_base).split("\0"))
    names |= set(git(root, "ls-files", "-z", "--others", "--exclude-standard").split("\0"))
    return {n for n in names if n}


def unit_moves(moved, lattice):
    """new unit -> old unit for every feature folder a rename moved whole: features/<old>/ has no file left and every
    file that left it landed in one new feature. Moving one file between two features that both stay, or splitting a
    feature in two, lends no allowlist budget."""
    destinations = {}
    for old, new in moved.items():
        before, after = lattice.unit_of(old), lattice.unit_of(new)
        if before and after and before[1] == "L3" and before[0] != after[0]:
            destinations.setdefault(before[0], set()).add(after[0] if after[1] == "L3" else None)
    if not destinations:
        return {}
    live = {u[0] for u in (lattice.unit_of(p) for p in lattice.files) if u}
    return {next(iter(news)): old for old, news in destinations.items()
            if old not in live and len(news) == 1 and None not in news}


def previous_keys(entry, moved, units):
    """The keys an entry may have had at the base when only its importer file or a feature folder was renamed."""
    kind, rest = entry.split(" ", 1)
    source, target = rest.split(" -> ", 1)
    back = {new: old for old, new in moved.items()}
    sources = {source, back.get(source, source), units.get(source, source)}
    targets = {target, units.get(target, target)}
    return [f"{kind} {s} -> {t}" for s in sources for t in targets]


def added_entries(before, after, moved, units):
    """Entries, or import sites of an entry, the allowlist gained against the base; a rename keeps its sites."""
    out = []
    for entry, count in sorted(after.items()):
        allowed = max(before.get(key, 0) for key in previous_keys(entry, moved, units))
        if count > allowed:
            out.append(f"{entry} ({count} import sites, base allows {allowed})")
    return out


def bootstrap_added(after, changed, lattice):
    """With no allowlist at the base, an entry may only freeze a violation the base already had: its importer (or, for
    a cycle, any file of its source unit) must be unchanged since the base."""
    changed_units = {u[0] for u in (lattice.unit_of(p) for p in changed) if u}
    out = []
    for entry in sorted(after):
        kind, rest = entry.split(" ", 1)
        source = rest.split(" -> ", 1)[0]
        if (kind == "cycle" and source in changed_units) or (kind != "cycle" and source in changed):
            out.append(f"{entry} (its importer changed in this change; the first allowlist freezes the base only)")
    return out


def config_loosening(before, after, files):
    """Every way the new layer config lets more imports through than the base config did."""
    out = []
    b_layers, a_layers = before.get("layers") or {}, after.get("layers") or {}
    for name, spec in a_layers.items():
        if name in b_layers:
            for extra in sorted(set(spec.get("may_import") or []) - set(b_layers[name].get("may_import") or [])):
                out.append(f"layer {name} may now import {extra}")
    b_pkgs, a_pkgs = before.get("packages") or {}, after.get("packages") or {}
    for name, spec in a_pkgs.items():
        if name not in b_pkgs:
            continue
        if spec.get("layer") != b_pkgs[name].get("layer"):
            out.append(f"package {name} moved from {b_pkgs[name].get('layer')} to {spec.get('layer')}")
        for extra in sorted(set(spec.get("same_layer_deps") or []) - set(b_pkgs[name].get("same_layer_deps") or [])):
            out.append(f"package {name} gained same_layer_deps {extra}")
    for extra in sorted(set(after.get("ignore_packages") or []) - set(before.get("ignore_packages") or [])):
        out.append(f"ignore_packages gained {extra}")
    b_apps, a_apps = before.get("apps") or {}, after.get("apps") or {}
    for app, b in b_apps.items():
        a = a_apps.get(app)
        if a is None:
            out.append(f"app {app} left the lattice")
            continue
        if a.get("dir") != b.get("dir"):
            out.append(f"app {app} changed dir from {b.get('dir')!r} to {a.get('dir')!r}")
        # Adding a features folder only makes code stricter (barrel and cycle rules); changing one is not.
        if b.get("features") is not None and a.get("features") != b.get("features"):
            out.append(f"app {app} changed features from {b.get('features')!r} to {a.get('features')!r}")
        for extra in sorted(set(a.get("kit") or []) - set(b.get("kit") or [])):
            out.append(f"app {app} kit gained {extra}")
        for gone in sorted(set(b.get("kit") or []) - set(a.get("kit") or [])):
            # A dropped kit prefix turns its files into shell, which may import features; one with no file left is gone.
            if any(f.startswith(b.get("dir", "") + "/" + gone) for f in files):
                out.append(f"app {app} kit lost {gone}")
        for gone in sorted(set(b.get("scan", ["src/"])) - set(a.get("scan", ["src/"]))):
            out.append(f"app {app} no longer scans {gone}")
        if (a.get("aliases") or {}) != (b.get("aliases") or {}):
            out.append(f"app {app} changed its aliases")
    return out


def lifted_paths(doc):
    return {d + rel for d, rels in ((doc or {}).get("files") or {}).items() for rel in rels}


def lazy_imports(doc):
    counts = collections.Counter()
    for entry in (doc or {}).get("entries") or []:
        counts[(entry["file"], entry["specifier"])] += int(entry.get("count", 1))
    return counts


def android_expoview_entries(doc):
    return {(entry["file"], entry["className"]) for entry in (doc or {}).get("entries") or []}


def react_compiler_bailouts(doc):
    return {str(k): str(v) for k, v in ((doc or {}).get("bailouts") or {}).items()}


def grown_lists(root, merge_base, moved, changed):
    """Entries the frozen exemption lists gained against merge_base (a renamed file keeps its entry). With no list at
    the base, the first list may only name files the base already had, unchanged."""
    out = []
    back = {new: prev for prev, new in moved.items()}
    now = lifted_paths(current(root, LIFTED_FILES))
    before = at_base(root, merge_base, LIFTED_FILES)
    if before is not None:
        old = lifted_paths(before)
        lifted_dirs = tuple((before.get("files") or {}).keys())
        for path in sorted(now - old):
            # A rename keeps the exemption only inside the lifted packages.
            if not path.startswith(lifted_dirs) or not any(new == path and prev in old for prev, new in moved.items()):
                out.append(f"{LIFTED_FILES}: {path}")
    elif now:
        dirs = sorted({"/".join(p.split("/")[:2]) for p in now})
        at = set(git(root, "ls-tree", "-r", "--name-only", merge_base, "--", *dirs).split("\n"))
        for path in sorted(now):
            if path not in at or path in changed:
                out.append(f"{LIFTED_FILES}: {path} (not an unchanged file of the base)")
    lazy_now = lazy_imports(current(root, MOBILE_LAZY_IMPORTS))
    before = at_base(root, merge_base, MOBILE_LAZY_IMPORTS)
    if before is not None:
        old = lazy_imports(before)
        for (path, spec), count in sorted(lazy_now.items()):
            allowed = old.get((path, spec), 0) + old.get((back.get(path), spec), 0)
            if count > allowed:
                out.append(f"{MOBILE_LAZY_IMPORTS}: {path} {spec} x{count} (base allows {allowed})")
    else:
        for (path, spec), count in sorted(lazy_now.items()):
            if path in changed:
                out.append(f"{MOBILE_LAZY_IMPORTS}: {path} {spec} x{count} (its file changed; the first list freezes the base only)")
    expo_now = android_expoview_entries(current(root, ANDROID_EXPOVIEW_ALLOWLIST))
    before = at_base(root, merge_base, ANDROID_EXPOVIEW_ALLOWLIST)
    if before is not None:
        old = android_expoview_entries(before)
        for path, cls in sorted(expo_now - old):
            prev = back.get(path)
            if prev is None or (prev, cls) not in old:
                out.append(f"{ANDROID_EXPOVIEW_ALLOWLIST}: {path}#{cls}")
    elif expo_now:
        dirs = sorted({"/".join(p.split("/")[:2]) for p, _ in expo_now})
        at = set(git(root, "ls-tree", "-r", "--name-only", merge_base, "--", *dirs).split("\n"))
        for path, cls in sorted(expo_now):
            if path not in at or path in changed:
                out.append(f"{ANDROID_EXPOVIEW_ALLOWLIST}: {path}#{cls} (not an unchanged file of the base)")
    rc_now = react_compiler_bailouts(current(root, REACT_COMPILER_BAILOUTS))
    before = at_base(root, merge_base, REACT_COMPILER_BAILOUTS)
    if before is not None:
        old = react_compiler_bailouts(before)
        for key, note in sorted(rc_now.items()):
            path, sep, fn = key.partition("#")
            prev = back.get(path)
            old_key = key if key in old else (f"{prev}#{fn}" if sep and prev and f"{prev}#{fn}" in old else None)
            if old_key is None:
                out.append(f"{REACT_COMPILER_BAILOUTS}: {key}")
            elif old[old_key] != note:
                out.append(f"{REACT_COMPILER_BAILOUTS}: {key} (reason note changed against base)")
    elif rc_now:
        paths = [k.partition("#")[0] for k in rc_now]
        dirs = sorted({"/".join(p.split("/")[:2]) for p in paths})
        at = set(git(root, "ls-tree", "-r", "--name-only", merge_base, "--", *dirs).split("\n"))
        for key in sorted(rc_now):
            path = key.partition("#")[0]
            if path not in at or path in changed:
                out.append(f"{REACT_COMPILER_BAILOUTS}: {key} (not an unchanged file of the base)")
    return out


def main(argv):
    started = time.monotonic()
    parser = argparse.ArgumentParser(description="Frontend lattice layer check (scripts/frontend-layers.json).")
    parser.add_argument("--root", default=os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
    parser.add_argument("--changed", metavar="BASE")
    parser.add_argument("--json", action="store_true")
    parser.add_argument("--prune", action="store_true")
    parser.add_argument("--init", action="store_true")
    parser.add_argument("--dump-imports", action="store_true", help="print each scanned file's module specifiers as JSON")
    args = parser.parse_args(argv)
    root = os.path.abspath(args.root)
    try:
        config = check_config(load_json(os.path.join(root, CONFIG)))
        report = analyze(root, config)
    except (ConfigError, OSError, ValueError, KeyError) as err:
        print(f"check-frontend-layers: bad config: {err}", file=sys.stderr)
        return 2
    except subprocess.CalledProcessError as err:
        print(f"check-frontend-layers: git failed: {err}", file=sys.stderr)
        return 2
    if args.dump_imports and not args.json:
        print(json.dumps(report["imports"]))
        return 0
    violations, sites = report["violations"], report["sites"]
    allowlist = read_allowlist(root)
    if args.init:
        if allowlist is not None:
            print(f"check-frontend-layers: {ALLOWLIST} exists; it only shrinks (--prune), never regrows", file=sys.stderr)
            return 2
        allowlist = {k: sites[k] for k in violations}
        write_allowlist(root, allowlist)
        print(f"check-frontend-layers: wrote {len(allowlist)} entries to {ALLOWLIST}")
    allowed = dict(allowlist or {})
    new = sorted(k for k in violations if k not in allowed)
    more = sorted(k for k in violations if k in allowed and sites[k] > allowed[k])
    stale = sorted(k for k in allowed if k not in violations or sites[k] < allowed[k])
    if args.prune and stale:
        allowed = {k: min(v, sites[k]) for k, v in allowed.items() if k in violations}
        write_allowlist(root, allowed)
        print(f"check-frontend-layers: pruned {len(stale)} stale entries in {ALLOWLIST}")
        stale = []
    added, loosened, grown, changed = [], [], [], None
    if args.changed is not None:
        try:
            merge_base = git(root, "merge-base", args.changed, "HEAD").strip()
            moved = renames(root, merge_base)
            changed = changed_files(root, merge_base)
            before = at_base(root, merge_base, ALLOWLIST)
            if before is not None:
                units = unit_moves(moved, report["lattice"])
                added = added_entries({k: int(v) for k, v in (before.get("edges") or {}).items()}, allowed, moved, units)
            else:
                added = bootstrap_added(allowed, changed, report["lattice"])
            base_config = at_base(root, merge_base, CONFIG)
            if base_config is not None:
                loosened = config_loosening(base_config, config, report["lattice"].files)
            grown = grown_lists(root, merge_base, moved, changed)
        except (subprocess.CalledProcessError, ValueError, KeyError, AttributeError) as err:
            print(f"check-frontend-layers: cannot compare with --changed {args.changed}: {err}", file=sys.stderr)
            return 2
    failed = bool(new or more or stale or added or loosened or grown or report["missing"])
    if args.json:
        print(json.dumps({
            "files": report["files"], "edges": report["edges"], "missing": report["missing"],
            "allowlist": [{"entry": k, "sites": v} for k, v in sorted(allowed.items())],
            "new": [{"entry": k, "detail": violations[k]} for k in new],
            "more": [{"entry": k, "sites": sites[k], "allowed": allowed[k]} for k in more],
            "stale": stale, "added": added, "loosened": loosened, "grown": grown,
            **({"imports": report["imports"]} if args.dump_imports else {}),
        }))
        return 1 if failed else 0

    def shown(entry):
        return changed is None or entry.startswith("cycle ") or entry.split(" ")[1] in changed

    for name in report["missing"]:
        print(f"{name}: workspace package without a layer in {CONFIG}")
    for entry in new:
        if shown(entry):
            print(f"NEW   {entry}\n      {violations[entry]}")
    hidden = sum(1 for e in new if not shown(e))
    if hidden:
        print(f"NEW   ... and {hidden} more outside the changed files (run without --changed to list them)")
    for entry in more:
        print(f"MORE  {entry}\n      {sites[entry]} import sites, the allowlist allows {allowed[entry]}: {violations[entry]}")
    for entry in stale:
        now = sites[entry] if entry in violations else 0
        print(f"STALE {entry}\n      {now} import sites left of {allowed[entry]}: lower or delete it in {ALLOWLIST} "
              f"(python3 scripts/check-frontend-layers.py --prune)")
    for entry in added:
        print(f"ADDED {entry}\n      the allowlist only shrinks: fix the import instead of listing it")
    for item in loosened:
        print(f"LOOSE {item}\n      {CONFIG} only tightens against the base; a new package entry is the one addition")
    for item in grown:
        print(f"GROWN {item}\n      frozen exemption lists only shrink")
    status = "FAILED" if failed else "ok"
    print(f"check-frontend-layers: {status}, {report['files']} files, {report['edges']} cross-unit imports, "
          f"{len(allowed)} allowlisted, {len(new)} new, {len(more)} with more sites, {len(stale)} stale, {len(added)} added to the allowlist, "
          f"{len(loosened)} config loosenings, {len(grown)} exemption list additions, "
          f"{len(report['missing'])} packages without a layer ({time.monotonic() - started:.2f}s)")
    return 1 if failed else 0


if __name__ == "__main__":
    # Windows text streams write "\r\n" for "\n" and encode with the ANSI code page: print LF and UTF-8 on every OS,
    # so pnpm check:ratchets, pnpm check:frontend and scripts/lib/frontend-layers.test.ts read the same bytes everywhere.
    for stream in (sys.stdout, sys.stderr):
        stream.reconfigure(encoding="utf-8", errors=stream.errors, newline="\n")
    sys.exit(main(sys.argv[1:]))
