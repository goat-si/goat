#!/usr/bin/env python3
"""Lift GOAT v1 files into apps/web/src/v1/ and inventory their imports (devlog 070, Revision A/A2).

  scripts/v1-lift.py            copy verbatim lifts and preserve recorded adaptations in scripts/v1-lift.d/*.txt,
                                write the inventory, alias map and mirrored bridge re-export files
  scripts/v1-lift.py --check    fail if a lifted file differs from v1 or its recorded adaptation, or an import is unresolved

Source: ~/Developer/goat at V1_REF (read with git show). Layout: apps/web/src/v1/<v1 repo path>.
v1 contracts, shared, client-runtime, provider-* and source-control-* package files live once, in the workspace package packages/v1/<pkg>
(mobile and the providers build and test them there): the lift checks them in place and never copies or writes them. A
module of such a package the web answers from the seam ("bridge:" line) gets no re-export file inside the package: the
lift lists it in apps/web/src/v1/workspace-bridges.json and apps/web/vite-plugin-v1.ts hands the seam module to every
import of it, the package's own relative imports included.
GOAT_V1_LIFT_SOURCE=<git dir> reads V1_REF from another checkout instead (CI: the workspace itself, after fetching V1_REF).
Every import of a lifted file is classified LIFT (target lifted), BRIDGE (seam module apps/web/src/v1/seam/<v1 path>,
reached through a one-line re-export at the mirrored path or an alias) or EXTERNAL (npm package, v1 lock version).
"""
import fnmatch, hashlib, json, os, re, subprocess, sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
V1 = os.path.expanduser(os.environ.get("GOAT_V1_LIFT_SOURCE") or "~/Developer/goat")
V1_REF = "916b5ccc1b2"
OUT = os.path.join(ROOT, "apps/web/src/v1")
SEAM = os.path.join(OUT, "seam")
INVENTORY = os.path.join(ROOT, "docs/v1-lift-inventory.md")
WEB = os.path.join(ROOT, "apps/web")
BASE_UI = os.path.join(WEB, "node_modules/@base-ui/react")
# Portal exports in @base-ui/react 1.9.0, from its published index.parts.d.mts files.
# Keep this pinned to the lockfile so a dependency update cannot silently skip detection.
BASE_UI_PORTAL_VERSION = "1.9.0"
BASE_UI_PORTAL_PARTS = frozenset({"alert-dialog", "autocomplete", "combobox", "context-menu", "dialog", "drawer", "menu", "navigation-menu", "popover", "preview-card", "select", "toast", "tooltip"})

def base_ui_portal_part(spec):
    """'@base-ui/react/<part>' whose parts render a Portal: lifted files reach it through seam/base-ui/<part>.ts,
    which mounts portals into the [data-v1][data-v1-portal] root (devlog 070 Revision A2.2)."""
    m = re.fullmatch(r"@base-ui/react/([a-z-]+)", spec)
    if not m: return None
    parts = os.path.join(BASE_UI, m.group(1), "index.parts.d.mts")
    if os.path.exists(parts):
        return m.group(1) if re.search(r"\bPortal\b", open(parts).read()) else None
    if os.path.isdir(BASE_UI):
        return None
    lock = open(os.path.join(ROOT, "pnpm-lock.yaml")).read()
    versions = set(re.findall(r"'@base-ui/react@([^'(:]+)", lock))
    if versions != {BASE_UI_PORTAL_VERSION}:
        sys.exit("v1-lift: update the pinned Base UI portal exports or install dependencies")
    return m.group(1) if m.group(1) in BASE_UI_PORTAL_PARTS else None

CSS_URL_RE = re.compile(r"""url\(\s*["']?(\.{1,2}/[^"')]+)["']?\s*\)""")

LIFT_D = os.path.join(ROOT, "scripts/v1-lift.d")

def read_lists():
    """Lift lists live in scripts/v1-lift.d/*.txt, one file per owning lane (timeline.txt = lane F,
    providers.txt = goat2_providers_ui). One v1 path per line; "dir:<path>" lifts a whole directory,
    "pkg:@goat/<pkg>/<subpath>" lifts a package export; "adapted:<path> <sha256>"
    verifies a checked-in adaptation instead of copying it; "bridge:<path>" never lifts that module (not even when a
    lifted file imports it or a pkg: line names it) and answers it from the seam module apps/web/src/v1/seam/<path>,
    and "bridge:<path> <sha256>" also pins that seam module's bytes;
    "split:<adapted path> <repo folder> <sha256>" names the GOAT 2 modules (under apps/web/src/v1/seam/) an adapted lift
    was split into: the lift scans their imports as part of that file, so the split keeps the aliases, bridges and
    re-exports, and the SHA-256 pins the folder (file names and bytes, split_digest) like the adapted: line pins the file;
    "#" starts a comment."""
    files, dirs, pkgs, adapted, bridged = [], [], set(), {}, set()
    for name in sorted(os.listdir(LIFT_D)):
        if not name.endswith(".txt"): continue
        for line in open(os.path.join(LIFT_D, name)):
            line = line.split("#", 1)[0].strip()
            if not line: continue
            if line.startswith("dir:"): dirs.append(line[4:].strip())
            elif line.startswith("pkg:"): pkgs.add(line[4:].strip())
            elif line.startswith("bridge:"):
                path, *pin = line[len("bridge:"):].split()
                bridged.add(path)
                if pin: BRIDGE_PINS[path] = pin[0]
            elif line.startswith("split:"):
                path, folder, *pin = line[len("split:"):].split()
                SPLITS.setdefault(path, []).append((folder, pin[0] if pin else None))
            elif line.startswith("adapted:"):
                path, digest = line.removeprefix("adapted:").split()
                files.append(path)
                adapted[path] = digest
            else: files.append(line)
    return files, dirs, pkgs, adapted, bridged

# "bridge:<path> <sha256>": the seam module answering <path> holds an adapted v1 lift (moved out of the deleted
# apps/web/src/v1/packages/ copy); its bytes are pinned like an adapted: record and the code-budget ratchets skip it
# (scripts/lib/ratchet-source.ts pinnedLiftSeamFiles).
BRIDGE_PINS = {}
# "split:<adapted v1 path> <repo folder> <sha256>": {adapted path: [(folder, pin)]} (read_lists).
SPLITS = {}
LIFT, LIFT_DIRS, LIFT_PKG, ADAPTED, BRIDGED = read_lists()

# v1 packages whose lifted files the web uses in place from packages/v1/<pkg> instead of a copy under
# apps/web/src/v1/packages/ (devlogs 2026-12-08-v1-packages-mirror-cleanup-phase1, -phase2 and -phase3; that folder is gone). They are checked like any
# lifted file (v1 bytes or an adapted: record) but never written, so packages/v1 stays owned by its own lanes and tests.
WORKSPACE_PKG_RE = re.compile(r"^packages/((?:provider|source-control)-[a-z-]+|contracts|shared|client-runtime)/")

def workspace_pkg(p):
    m = WORKSPACE_PKG_RE.match(p)
    return m is not None and os.path.isfile(os.path.join(ROOT, "packages/v1", m.group(1), "package.json"))

def mirror(p):
    """v1 apps/web/src/<X> -> <X>; v1 packages/... -> packages/... (layout shared with goat2_providers_ui).
    v1 apps/web/<X> outside src/ (gt.config.json) -> ../<X>, i.e. GOAT 2 apps/web/src/<X>: the folder a lifted
    file's relative import (v1 src/i18n/locales.ts: "../../gt.config.json") reaches from apps/web/src/v1/.
    A workspace package file (workspace_pkg) -> ../../../../packages/v1/<pkg>/..., its GOAT 2 workspace copy."""
    if workspace_pkg(p): return "../../../../packages/v1/" + p[len("packages/"):]
    if p.startswith("apps/web/src/"): return p[len("apps/web/src/"):]
    if p.startswith("apps/web/"): return "../" + p[len("apps/web/"):]
    return p

def repo_path(p):
    """Repository-relative GOAT 2 path of lifted v1 file p (the alias map's target)."""
    return "packages/v1/" + p[len("packages/"):] if workspace_pkg(p) else "apps/web/src/v1/" + mirror(p)

def seam_rel(p):
    """Seam module path (under apps/web/src/v1/seam/) answering v1 module p: v1 packages keep their v1 layout
    (seam/packages/<pkg>/...), app files their mirrored one."""
    return p if p.startswith("packages/") else mirror(p)

def git(*a):
    return subprocess.run(["git", "-C", V1, *a], capture_output=True, text=True, check=True).stdout
_batch = None
_blobs = {}
def show(p):
    """Blob bytes of v1 <V1_REF>:<p> through one long-lived `git cat-file --batch` (same bytes as `git show`);
    a missing path raises CalledProcessError like `git show` did."""
    global _batch
    if p in _blobs: return _blobs[p]
    if _batch is None:
        _batch = subprocess.Popen(["git", "-C", V1, "cat-file", "--batch"], stdin=subprocess.PIPE, stdout=subprocess.PIPE)
    _batch.stdin.write(f"{V1_REF}:{p}\n".encode()); _batch.stdin.flush()
    header = _batch.stdout.readline().decode().split()
    if len(header) < 3 or header[1] == "missing":
        raise subprocess.CalledProcessError(128, ["git", "show", f"{V1_REF}:{p}"])
    data = _batch.stdout.read(int(header[2])); _batch.stdout.read(1)
    _blobs[p] = data
    return data

FILES = set(git("ls-tree", "-r", "--name-only", V1_REF).split())

def lift_source(path):
    if path not in ADAPTED:
        return show(path)
    if path not in FILES:
        sys.exit(f"v1-lift: adapted source missing at {V1_REF}: {path}")
    dest = os.path.join(OUT, mirror(path))
    if not os.path.isfile(dest):
        sys.exit(f"v1-lift: adapted file missing: {dest}")
    with open(dest, "rb") as f:
        data = f.read()
    if hashlib.sha256(data).hexdigest() != ADAPTED[path]:
        sys.exit(f"v1-lift: adapted file differs from recorded SHA-256: {path}")
    return data

def split_parts():
    """{v1-layout path: file} of the modules in the "split:" folders. The v1-layout path (apps/web/src/<path under
    apps/web/src/v1/>) makes their relative imports resolve like an adapted lift's: v1 files by resolve_local, seam
    and GOAT 2 code by resolve_seam."""
    parts = {}
    for folders in SPLITS.values():
        for folder, _ in folders:
            for d, dirs, names in os.walk(os.path.join(ROOT, folder)):
                dirs.sort()
                for n in sorted(names):
                    if n.endswith((".ts", ".tsx")) and not re.search(r"\.(test|browser\.test)\.tsx?$", n):
                        parts["apps/web/src/" + os.path.relpath(os.path.join(d, n), OUT)] = os.path.join(d, n)
    return parts

def split_digest(folder):
    """SHA-256 over every file of a split: folder, in path order: its relative path, a NUL, its bytes, a NUL."""
    h = hashlib.sha256()
    root = os.path.join(ROOT, folder)
    for d, dirs, names in os.walk(root):
        dirs.sort()
        for n in sorted(names):
            full = os.path.join(d, n)
            h.update(os.path.relpath(full, root).replace(os.sep, "/").encode() + b"\0" + open(full, "rb").read() + b"\0")
    return h.hexdigest()

def pkg_exports(pkg):
    meta = json.loads(show(f"packages/{pkg}/package.json"))
    return meta.get("exports", {})
_exp = {}
def resolve_pkg(spec):
    name, _, sub = spec[len("@goat/"):].partition("/")
    if name not in _exp:
        try: _exp[name] = pkg_exports(name)
        except subprocess.CalledProcessError: _exp[name] = None
    exp = _exp[name]
    if exp is None: return None
    key = "./" + sub if sub else "."
    ent = exp.get(key)
    if isinstance(ent, dict): ent = ent.get("import") or ent.get("types") or ent.get("default")
    if not isinstance(ent, str): return None
    return os.path.normpath(f"packages/{name}/{ent}")

def resolve_local(base, spec):
    spec = spec.partition("?")[0]  # Vite asset queries select a transform, not a different source file.
    cand = "apps/web/src/" + spec[2:] if spec.startswith("~/") else os.path.normpath(os.path.join(os.path.dirname(base), spec))
    for ext in ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]:
        if cand + ext in FILES: return cand + ext
    return None

def resolve_seam(base, spec):
    """An owner-approved adaptation may import GOAT 2 code that has no v1 file. Resolved from the lifted file's real
    location (apps/web/src/v1/<mirror>), the import lands in one of three places; returns (kind, target) or (None, None):
      SEAM    inside apps/web/src/v1/seam/ (~/seam/goat2/timeline/webI18n): imported directly, so no re-export file;
      GOAT2   outside apps/web/src/v1/ (../../../i18n/index from components/pullRequest/): imported directly; a re-export
              "mirrored" there would overwrite GOAT 2 source (apps/web/src/i18n/index.ts);
      BRIDGE  elsewhere in apps/web/src/v1/, with a seam module at the same path under seam/: the generated
              re-export carries it like any v1 bridge."""
    spec = spec.partition("?")[0]
    origin = OUT if spec.startswith("~/") else os.path.dirname(os.path.join(OUT, mirror(base)))
    cand = os.path.normpath(os.path.join(origin, spec[2:] if spec.startswith("~/") else spec))
    for ext in ["", ".ts", ".tsx"]:
        path = cand + ext
        rel = os.path.relpath(path, OUT)
        if rel.startswith(".." + os.sep):
            if os.path.isfile(path): return "GOAT2", os.path.relpath(path, ROOT)
        elif rel.startswith("seam" + os.sep):
            if os.path.isfile(path): return "SEAM", os.path.relpath(path, ROOT)
        else:
            v1_path = rel if rel.startswith("packages" + os.sep) else "apps/web/src/" + rel
            if v1_path not in FILES and os.path.isfile(os.path.join(SEAM, rel)): return "BRIDGE", v1_path
    return None, None

BRIDGE_HEADERS = (b"// Bridge: v1 ", b"/* Bridge: v1 ")
SPEC_RE = re.compile(r"""(?:from|import)\s*\(?\s*["']([^"']+)["']""")
GLOB_RE = re.compile(r"""import\.meta\.glob(?:Eager)?\s*(?:<[^>]*>)?\s*\(\s*(\[[^\]]*\]|["'][^"']+["'])""")

def tree_importers(targets):
    """{target: {importer}} for the apps/web sources (src/ and the config files beside it) whose relative or ~/ imports,
    or import.meta.glob patterns, land on a target. Generated re-exports exist for lifted files only; any other code
    imports the seam module by its seam/ path."""
    found = {}
    sources = [os.path.join(WEB, n) for n in os.listdir(WEB) if n.endswith((".ts", ".mts"))]
    for d, dirs, names in os.walk(os.path.join(WEB, "src")):
        sources += [os.path.join(d, n) for n in names if n.endswith((".ts", ".tsx", ".mts"))]
    for p in sources:
        if p in targets: continue
        d = os.path.dirname(p)
        text = open(p, encoding="utf-8", errors="replace").read()
        for spec in SPEC_RE.findall(text):
            spec = spec.partition("?")[0]
            if spec.startswith("~/"): cand = os.path.join(OUT, spec[2:])
            elif spec.startswith("."): cand = os.path.normpath(os.path.join(d, spec))
            else: continue
            for ext in ["", ".ts", ".tsx", "/index.ts", "/index.tsx"]:
                if cand + ext in targets: found.setdefault(cand + ext, set()).add(os.path.relpath(p, ROOT))
        for group in GLOB_RE.findall(text):
            for pattern in re.findall(r"""["'](\.{1,2}/[^"']+|~/[^"']+)["']""", group):
                full = os.path.join(OUT, pattern[2:]) if pattern.startswith("~/") else os.path.normpath(os.path.join(d, pattern))
                for t in targets:
                    if fnmatch.fnmatch(t, full): found.setdefault(t, set()).add(os.path.relpath(p, ROOT))
    return found

def bridge_mirrors():
    """Generated re-export files on disk: every file under apps/web/src/v1/ (outside seam/) that starts with a bridge header."""
    found = set()
    for d, dirs, names in os.walk(OUT):
        if d == OUT and "seam" in dirs: dirs.remove("seam")
        for n in names:
            p = os.path.join(d, n)
            with open(p, "rb") as fh:
                if fh.read(16).startswith(BRIDGE_HEADERS): found.add(p)
    return found

# Side-effect imports (import "x";) count too: TypeScript does not resolve them, so only this scan catches a missing one.
IMPORT_RE = re.compile(r"""(?:^|\n)\s*(?:import|export)\s[^;=]*?from\s*["']([^"']+)["']|import\(\s*["']([^"']+)["']\s*\)|@import\s+["']([^"']+)["']|(?:^|
)\s*import\s*["']([^"']+)["']""", re.S)

# Pure modules lifted transitively when a lifted file imports them (logic only, no stores/runtime).
AUTO_LIFT = [r"^packages/shared/src/[^/]+\.ts$", r"^packages/client-runtime/src/work-log/[^/]+\.ts$",
             r"^packages/client-runtime/src/(clock|goatToolSummary|markdownImages|mediaSource|userMessage|worktreeSetup)\.ts$",
             r"^apps/web/src/components/chat/(timeline|turnThreadTargets)[A-Za-z]*\.ts$",
             r"^apps/web/src/(filePathDisplay|timestampFormat|session-logic|sessionTimelineVisibility|sessionRevert|types)\.ts$",
             r"^apps/web/src/lib/(observeResize|tickTextContent|visibleAnimation|windowControlsOverlay)\.ts$",
             # bot-work and source-control logic the model picker reaches (modelTraits -> threadExecution -> state/models)
             r"^packages/client-runtime/src/goatBot/[^/]+\.ts$",
             r"^packages/source-control-[a-z-]+/src/(shared/)?[^/]+\.ts$"]
# goatBot/index.ts is a barrel over the whole bot runtime; lifted files that import it get the seam barrel (face modules only).
AUTO_DENY = [r"/state/", r"Store\.ts$", r"environment", r"^packages/contracts/", r"\.(test|testkit|browser\.test)\.tsx?$", r"^packages/client-runtime/src/goatBot/index\.ts$"]
def auto_lift(p):
    return any(re.search(a, p) for a in AUTO_LIFT) and not any(re.search(d, p) for d in AUTO_DENY)

def lift_set():
    s = set(LIFT)
    # "dir:" lifts carry runtime files only. Tests that have a GOAT 2 runner are listed explicitly.
    for d in LIFT_DIRS: s |= {f for f in FILES if f.startswith(d + "/") and not re.search(r"\.(test|browser\.test)\.tsx?$", f)}
    for spec in LIFT_PKG:
        p = resolve_pkg(spec)
        if p: s.add(p)
    return s - BRIDGED

def lock_version(pkg):
    lock = show("pnpm-lock.yaml").decode()
    m = re.search(r"\n  apps/web:\n(.*?)\n  [a-z]", lock, re.S)
    block = m.group(1) if m else ""
    m2 = re.search(r"\n      '?" + re.escape(pkg) + r"'?:\n        specifier: ([^\n]+)\n        version: ([^\n(]+)", block)
    return m2.group(2).strip() if m2 else "?"

def expand(lifted):
    parts = split_parts()
    changed = True
    while changed:
        changed = False
        for f in sorted(lifted) + sorted(parts):
            if not f.endswith((".ts", ".tsx")): continue
            text = (open(parts[f], "rb").read() if f in parts else lift_source(f)).decode(errors="replace")
            for m in IMPORT_RE.finditer(text):
                spec = m.group(1) or m.group(2) or m.group(3) or m.group(4)
                tgt = None
                if spec.startswith("~/") or spec.startswith("."): tgt = resolve_local(f, spec)
                elif spec.startswith("@goat/"): tgt = resolve_pkg(spec)
                if tgt and tgt not in lifted and tgt not in BRIDGED and auto_lift(tgt):
                    lifted.add(tgt); changed = True
    return lifted

def main(check):
    lifted = expand(lift_set())
    rows, aliases, bridges, problems, workspace_bridges = [], {}, {}, [], {}
    relative_bridges = set()
    for p in sorted(BRIDGED):
        if p not in FILES: problems.append(f"bridge: line names no v1 file at {V1_REF}: {p}")
        if p in ADAPTED: problems.append(f"bridge: and adapted: lines both name {p}: a bridged module is never lifted")
        if p in BRIDGE_PINS:
            seam_file = os.path.join(SEAM, seam_rel(p))
            if not os.path.isfile(seam_file): problems.append(f"bridge not implemented: seam/{seam_rel(p)} (pinned by a bridge: line)")
            elif hashlib.sha256(open(seam_file, "rb").read()).hexdigest() != BRIDGE_PINS[p]:
                problems.append(f"seam module differs from its pinned SHA-256: seam/{seam_rel(p)} (record the change in the bridge: line for {p})")
    parts = split_parts()
    for path, folders in sorted(SPLITS.items()):
        if path not in ADAPTED: problems.append(f"split: line names no adapted: lift: {path}")
        for folder, pin in folders:
            if not os.path.isdir(os.path.join(ROOT, folder)) or not os.path.join(ROOT, folder).startswith(SEAM + os.sep):
                problems.append(f"split: folder is not a folder under apps/web/src/v1/seam/: {folder}")
            elif split_digest(folder) != pin:
                problems.append(f"split folder differs from its pinned SHA-256: {folder} (record {split_digest(folder)} in its split: line)")
    # Forge-helper imports some package roots that no browser lift imports. Its pkg entries
    # still need aliases because the helper consumes the generated web alias map.
    helper_list = os.path.join(LIFT_D, "forge_helper.txt")
    for line in open(helper_list):
        spec = line.split("#", 1)[0].strip()
        if not spec.startswith("pkg:"):
            continue
        spec = spec[4:].strip()
        target = resolve_pkg(spec)
        if target is None:
            problems.append(f"unresolved forge-helper package export {spec}")
        else:
            aliases[spec] = repo_path(target) if target in lifted else ("apps/web/src/v1/seam/" + seam_rel(target))
    externals = {}
    def scan(f, text):
        """Classify the imports of lifted file (or split part) f into rows, aliases, bridges and externals."""
        for m in IMPORT_RE.finditer(text):
            spec = m.group(1) or m.group(2) or m.group(3) or m.group(4)
            if spec.startswith("~/") or spec.startswith("."):
                tgt = resolve_local(f, spec) if not spec.endswith(".css") else os.path.normpath(os.path.join(os.path.dirname(f), spec))
                kind = None
                if tgt is None and (f in ADAPTED or f in parts): kind, tgt = resolve_seam(f, spec)
                if tgt is None: problems.append(f"unresolved {spec} in {f}"); continue
                if kind in ("SEAM", "GOAT2"):  # direct import of GOAT 2 code: nothing to generate
                    rows.append((f, spec, kind, tgt)); continue
                kind = "LIFT" if tgt in lifted else "BRIDGE"
                if kind == "BRIDGE":
                    bridges.setdefault(tgt, set()).add(f)
                    relative_bridges.add(tgt)
                rows.append((f, spec, kind, tgt))
            elif spec.startswith("@goat/"):
                tgt = resolve_pkg(spec)
                if tgt is None: problems.append(f"unresolved package export {spec} in {f}"); continue
                kind = "LIFT" if tgt in lifted else "BRIDGE"
                aliases[spec] = repo_path(tgt) if kind == "LIFT" else ("apps/web/src/v1/seam/" + seam_rel(tgt))
                if kind == "BRIDGE": bridges.setdefault(tgt, set()).add(f)
                rows.append((f, spec, kind, tgt))
            elif spec in ("tailwindcss",) or spec.startswith("tailwindcss/"):
                rows.append((f, spec, "EXTERNAL", "tailwindcss"))
            else:
                pkg = "/".join(spec.split("/")[:2]) if spec.startswith("@") else spec.split("/")[0]
                externals[pkg] = externals.get(pkg) or lock_version(pkg)
                part = base_ui_portal_part(spec)
                if part:
                    seam_part = os.path.join(SEAM, "base-ui", part + ".ts")
                    if not os.path.exists(seam_part): problems.append(f"bridge not implemented: seam/base-ui/{part}.ts (portal part {spec} used by {f})")
                    aliases[spec] = f"apps/web/src/v1/seam/base-ui/{part}.ts"
                    rows.append((f, spec, "BRIDGE", f"seam/base-ui/{part}.ts"))
                else:
                    rows.append((f, spec, "EXTERNAL", pkg))
        if f.endswith(".css"):
            for m in CSS_URL_RE.finditer(text):
                tgt = os.path.normpath(os.path.join(os.path.dirname(f), m.group(1)))
                if tgt not in lifted: problems.append(f"unlifted CSS asset {m.group(1)} in {f}")
                else: rows.append((f, m.group(1), "LIFT", tgt))
    for f in sorted(lifted):
        src = lift_source(f)
        dest = os.path.join(OUT, mirror(f))
        if f not in ADAPTED:  # Adaptations have already been checked and must never be overwritten.
            if workspace_pkg(f):  # checked in place in both modes; the lift never writes packages/v1
                if not os.path.exists(dest) or open(dest, "rb").read() != src:
                    problems.append(f"lifted file differs from v1: {f} (used in place at {repo_path(f)}: restore v1's bytes "
                                    "or record the change with an adapted: line in scripts/v1-lift.d)")
            elif check:
                if not os.path.exists(dest) or open(dest, "rb").read() != src:
                    problems.append(f"lifted file differs from v1: {f}")
            else:
                os.makedirs(os.path.dirname(dest), exist_ok=True)
                stale_bridge = os.path.exists(dest) and open(dest, "rb").read().startswith(b"// Bridge: v1 ")
                if os.path.exists(dest) and not stale_bridge and open(dest, "rb").read() != src and "--force" not in sys.argv:
                    sys.exit(f"v1-lift: {f} was changed locally; lifted files stay byte-identical (use --force to re-copy)")
                open(dest, "wb").write(src)
        if not f.endswith((".ts", ".tsx", ".css")): continue
        scan(f, src.decode())
    for f, file in sorted(parts.items()):
        scan(f, open(file, encoding="utf-8").read())
    # mirrored re-export files for relative/~ bridges; --check compares them with what write mode would write
    mirrors = {}
    for tgt in sorted(bridges):
        seam_file = os.path.join(SEAM, seam_rel(tgt))
        if workspace_pkg(tgt):
            # Its GOAT 2 file exists in packages/v1 and a re-export there would edit that package: the resolver hands the
            # seam module to every import of it instead (workspace-bridges.json, read by apps/web/vite-plugin-v1.ts).
            if not os.path.exists(seam_file):
                problems.append(f"bridge not implemented: seam/{seam_rel(tgt)} (used by {', '.join(sorted(bridges[tgt]))})")
            else: workspace_bridges[repo_path(tgt)] = "apps/web/src/v1/seam/" + seam_rel(tgt)
            continue
        if not os.path.exists(seam_file) and not tgt.startswith("packages/"):
            problems.append(f"bridge not implemented: seam/{seam_rel(tgt)} (used by {', '.join(sorted(bridges[tgt]))})")
        if tgt.startswith("packages/"):
            if not os.path.exists(seam_file): problems.append(f"bridge not implemented: seam/{seam_rel(tgt)}")
            # Aliases already resolve package imports; only relative imports need a mirror.
            if tgt not in relative_bridges: continue
        mirror_path = os.path.join(OUT, mirror(tgt))
        if os.path.relpath(mirror_path, OUT).startswith((".." + os.sep, "seam" + os.sep)):
            problems.append(f"bridge re-export would land outside the v1 tree or in seam/: {os.path.relpath(mirror_path, ROOT)} ({tgt})"); continue
        rel = os.path.relpath(seam_file, os.path.dirname(mirror_path))
        rel = rel if rel.startswith(".") else "./" + rel
        if tgt.endswith(".css"):
            body = f'/* Bridge: v1 {tgt} is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table). */\n@import "{rel}";\n'
        else:
            body = f'// Bridge: v1 {tgt} is replaced by the GOAT 2 seam (docs/PROVENANCE.md bridge table).\nexport * from "{rel}";\n'
            # export * does not forward a default export (v1 ChatMarkdown is imported as a default)
            if os.path.exists(seam_file) and re.search(r"^export default ", open(seam_file).read(), re.M):
                body += f'export {{ default }} from "{rel}";\n'
        mirrors[mirror_path] = body
    for mirror_path, body in sorted(mirrors.items()):
        shown = os.path.relpath(mirror_path, ROOT)
        if os.path.exists(mirror_path) and not open(mirror_path, "rb").read(16).startswith(BRIDGE_HEADERS):
            problems.append(f"bridge re-export would overwrite a non-bridge file: {shown}")
        elif check:
            if not os.path.exists(mirror_path) or open(mirror_path).read() != body:
                problems.append(f"bridge re-export missing or stale: {shown}: rerun scripts/v1-lift.py")
        else:
            os.makedirs(os.path.dirname(mirror_path), exist_ok=True)
            open(mirror_path, "w").write(body)
    orphans = bridge_mirrors() - set(mirrors)
    importers = tree_importers(orphans) if orphans else {}
    for orphan in sorted(orphans):
        shown = os.path.relpath(orphan, ROOT)
        if orphan in importers:  # code outside the lift reaches a generated file: it must import the seam module itself
            problems.append(f"bridge re-export no lifted file needs is imported by {', '.join(sorted(importers[orphan]))}: "
                            f"import seam/{os.path.relpath(orphan, OUT)} there, then rerun scripts/v1-lift.py ({shown})")
        elif check: problems.append(f"orphan bridge re-export (no lifted file imports it): {shown}: rerun scripts/v1-lift.py")
        else: os.remove(orphan); print(f"removed orphan bridge re-export {shown}")
    aliases["~"] = "apps/web/src/v1"
    inventory = [f"# 071 — v1 lift inventory (generated by scripts/v1-lift.py from goat {V1_REF})\n\n",
                 f"Lifted files: {len(lifted)}. Bridges: {len(bridges)}. Externals: {len(externals)}.\n\n",
                 "## Bridges (seam modules)\n\n| v1 path | used by |\n|---|---|\n"]
    inventory += [f"| {t} | {', '.join(sorted(os.path.basename(x) for x in bridges[t]))} |\n" for t in sorted(bridges)]
    inventory.append("\n## Externals (v1 lock version)\n\n| package | version |\n|---|---|\n")
    inventory += [f"| {p} | {v} |\n" for p, v in sorted(externals.items())]
    inventory.append("\n## Imports\n\n| file | import | kind | target |\n|---|---|---|---|\n")
    inventory += ["| " + " | ".join(r) + " |\n" for r in rows]
    # Every generated file: --check compares it with the tree, write mode writes it.
    generated = {os.path.join(OUT, "aliases.json"): json.dumps(dict(sorted(aliases.items())), indent=2) + "\n", INVENTORY: "".join(inventory)}
    generated[os.path.join(OUT, "workspace-bridges.json")] = json.dumps(
        {"//": "GENERATED by scripts/v1-lift.py: modules of the workspace packages the lift uses in place that the web answers "
               "from the seam, for every import of them (apps/web/vite-plugin-v1.ts); do not edit.",
         **dict(sorted(workspace_bridges.items()))}, indent=2) + "\n"
    generated.update({os.path.join(WEB, name): body for name, body in tsconfigs(aliases).items()})
    for path, body in generated.items():
        if check:
            if not os.path.exists(path) or open(path).read() != body: problems.append(f"{os.path.relpath(path, ROOT)} is stale: rerun scripts/v1-lift.py")
        else:
            os.makedirs(os.path.dirname(path), exist_ok=True)
            open(path, "w").write(body)
    for p in problems: print(p)
    print(f"v1-lift: {len(lifted)} lifted, {len(bridges)} bridges, {len(externals)} externals, {len(problems)} problems")
    if problems: sys.exit(1)

def tsconfigs(aliases):
    """apps/web/tsconfig.v1.paths.json: the alias map (aliases.json + the hand-written seam/npm-aliases.json) as TypeScript
    paths, the same map vite-plugin-v1.ts resolves with. Extended by tsconfig.v1.json (v1 compiler options, typechecks the
    v1 entry points GOAT 2 uses) and tsconfig.v1-all.json (the whole tree). Generated so there is no second copy."""
    rel = lambda p: "./" + os.path.relpath(os.path.join(ROOT, p), WEB)
    merged = dict(aliases)
    npm = os.path.join(SEAM, "npm-aliases.json")
    if os.path.exists(npm): merged.update({k: v for k, v in json.load(open(npm)).items() if k != "//"})
    paths = {"~/*": [rel(merged["~"]) + "/*"]}
    for k, v in sorted(merged.items()):
        if k != "~": paths[k] = [rel(v)]
    header = "GENERATED by scripts/v1-lift.py from src/v1/aliases.json and src/v1/seam/npm-aliases.json; do not edit."
    return {"tsconfig.v1.paths.json": json.dumps({"//": header, "compilerOptions": {"paths": paths}}, indent=2) + "\n"}

if __name__ == "__main__":
    main("--check" in sys.argv)
