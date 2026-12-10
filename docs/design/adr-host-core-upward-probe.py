#!/usr/bin/env python3
"""Compiler probe for moving modules out of goat2-host-core (docs/design/adr-host-core-upward-mcp-bot-split.md).

The probe narrows Rust visibility in crates/goat2-host-core/src, runs
    cargo check -p goat2-host-core --lib --message-format json
and reads rustc's privacy errors (E0603, E0624, E0616) back as a list of edges. It refuses to start when that folder
has local changes or another probe holds the lock, writes back the original of every file it rewrote (also on
SIGINT, SIGTERM and SIGHUP; a file someone changed during the run is left alone and reported), and exits 2 when
cargo check fails for any reason other than privacy, so a broken build never reads as zero edges. Files are written
atomically (temporary file, then rename). SIGKILL cannot be caught: after one, run
    git checkout -- crates/goat2-host-core/src
remove any *.probe-tmp file there, and remove the lock directory the probe names (goat2-host-core-probe.lock under
the git common directory).

    python3 docs/design/adr-host-core-upward-probe.py paths
        lexical: every crate:: / super:: path in production files (comments, strings, cfg(test) items masked)
    python3 docs/design/adr-host-core-upward-probe.py backrefs SET... [--above SET...]
        every line outside SET that names an item inside SET; lines inside --above (a set that will sit above SET)
        are reported apart. Every visibility in SET (pub, pub(crate), pub(super), pub(in ..)) becomes
        pub(in crate::<member>). Two passes: all items, then only indented ones (impl items, struct fields),
        because rustc can stop checking method and field privacy once a path error is reported
    python3 docs/design/adr-host-core-upward-probe.py needs SET...
        what SET uses from the rest of the crate that is wider than one two-segment module today (pub(crate),
        pub(super), pub(in crate[::x])), in the same two passes; then a lexical count of reads of struct Inner's
        fields in SET (a child module of core sees Inner's private fields, so rustc cannot report those)

SET members are module paths relative to src without .rs (mcp/remote_dispatch, core/mcp_ops, bot) or one file
(bot/mod.rs). #[path] modules are resolved. Exit 0 when the probe ran; the counts are the output.
"""
import collections, json, os, re, signal, subprocess, sys

ROOT = "crates/goat2-host-core/src"
IDENT = r"[A-Za-z_][A-Za-z0-9_]*"


def mask(text):
    """Comments and string/char literals become spaces of the same length (newlines kept)."""
    out, i, n = [], 0, len(text)
    while i < n:
        c = text[i]
        if text.startswith("//", i):
            j = text.find("\n", i); j = n if j < 0 else j
            out.append(" " * (j - i)); i = j; continue
        if text.startswith("/*", i):
            depth, j = 0, i
            while j < n:
                if text.startswith("/*", j): depth += 1; j += 2; continue
                if text.startswith("*/", j):
                    depth -= 1; j += 2
                    if depth == 0: break
                    continue
                j += 1
            out.append(re.sub(r"[^\n]", " ", text[i:j])); i = j; continue
        m = re.match(r'b?r(#*)"', text[i:i + 10])
        if m and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
            end = text.find('"' + m.group(1), i + len(m.group(0)))
            end = n if end < 0 else end + 1 + len(m.group(1))
            out.append(re.sub(r"[^\n]", " ", text[i:end])); i = end; continue
        if c == '"':
            j = i + 1
            while j < n and text[j] != '"': j += 2 if text[j] == "\\" else 1
            out.append(re.sub(r"[^\n]", " ", text[i:j + 1])); i = j + 1; continue
        if c == "'":
            m = re.match(r"'(\\.|\\u\{[0-9a-fA-F]+\}|[^\\'])'", text[i:i + 12])
            if m: out.append(" " * len(m.group(0))); i += len(m.group(0)); continue
        out.append(c); i += 1
    return "".join(out)


def strip_cfg_test(code):
    res = list(code)
    for m in re.finditer(r"#\[cfg\(test\)\]", code):
        depth, k = 0, m.end()
        while k < len(code):
            ch = code[k]
            if ch == "{": depth += 1
            elif ch == "}":
                depth -= 1
                if depth == 0: k += 1; break
            elif ch == ";" and depth == 0: k += 1; break
            k += 1
        for x in range(m.start(), k):
            if res[x] != "\n": res[x] = " "
    return "".join(res)


def is_prod(rel):
    return not (re.search(r"(?:^|/)tests?\.rs$", rel) or re.search(r"(?:_test|_tests|\.test)\.rs$", rel)
                or re.search(r"(?:^|/)test_", rel) or "/tests/" in "/" + rel)


def rust_files():
    for dp, _, fs in os.walk(ROOT):
        for f in sorted(fs):
            if f.endswith(".rs"): yield os.path.relpath(os.path.join(dp, f), ROOT)


def default_mod(rel):
    p = rel[:-3]
    if p.endswith("/mod"): p = p[:-4]
    return [] if p == "lib" else p.split("/")


def module_map():
    """file -> module path, following #[path] declarations (nested ones too)."""
    decls = []
    for rel in rust_files():
        txt = open(os.path.join(ROOT, rel), encoding="utf8").read()
        for m in re.finditer(r'#\[path\s*=\s*"([^"]+)"\]\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(' + IDENT + ')', txt):
            decls.append((rel, os.path.normpath(os.path.join(os.path.dirname(rel), m.group(1))), m.group(2)))
    override = {}
    for _ in range(5):
        for rel, target, name in decls:
            override[target] = (override.get(rel, default_mod(rel)) if rel != "lib.rs" else []) + [name]
    return {rel: override.get(rel, default_mod(rel)) for rel in rust_files()}


def member_of(rel, mp, specs):
    """The SET member that owns this file, or None."""
    for s in specs:
        if s.endswith(".rs"):
            if rel == s: return default_mod(s) if s not in MODS else MODS[s]
            continue
        segs = s.split("/")
        if mp[:len(segs)] == segs: return segs
    return None


def expand(code, start):
    def tree(i):
        while i < len(code) and code[i] in " \t\n": i += 1
        if i < len(code) and code[i] == "{":
            i += 1; acc = []
            while True:
                while i < len(code) and code[i] in " \t\n,": i += 1
                if i >= len(code) or code[i] == "}": return acc, i + 1
                sub, i = tree(i); acc.extend(sub)
        m = re.match(IDENT + r"|\*", code[i:])
        if not m: return [""], i
        seg = m.group(0); i += len(seg); j = i
        while j < len(code) and code[j] in " \t\n": j += 1
        if code.startswith("::", j):
            k = j + 2
            while k < len(code) and code[k] in " \t\n": k += 1
            if k < len(code) and (code[k] == "{" or re.match(IDENT + r"|\*", code[k:])):
                sub, i2 = tree(k)
                return [seg + "::" + s if s else seg for s in sub], i2
        return [seg], i
    return tree(start)[0]


def lexical_paths():
    rows = []
    for rel in rust_files():
        if not is_prod(rel): continue
        code = strip_cfg_test(mask(open(os.path.join(ROOT, rel), encoding="utf8").read()))
        mp = MODS[rel]
        for m in re.finditer(r"(?<![A-Za-z0-9_])(crate|super(?:\s*::\s*super)*)\s*::\s*", code):
            ups = m.group(1).count("super")
            if m.group(1) != "crate" and ups > len(mp): continue
            base = [] if m.group(1) == "crate" else mp[:len(mp) - ups]
            line = code.count("\n", 0, m.start()) + 1
            for p in expand(code, m.end()):
                rows.append((rel, line, "::".join(base + ([p] if p else []))))
    return rows


# Every visibility in masked code (pub is a reserved word, so each token is a visibility); pub(self) stays.
VIS_TOKEN = re.compile(r"\bpub\b(?:\s*\((?:crate|super|in\s+[^)]*)\))?")
WRITTEN = {}


def write_atomic(path, text):
    """Write through a temporary file and rename it over the target, so the file is never half written."""
    tmp = path + ".probe-tmp"
    with open(tmp, "w", encoding="utf8") as f: f.write(text)
    os.replace(tmp, path)


def rewrite(rel, fn):
    path = os.path.join(ROOT, rel)
    src = open(path, encoding="utf8").read()
    new = fn(src, mask(src))
    if new != src:
        # Registered before the write, so restore() knows the file even if a signal lands during it.
        WRITTEN[rel] = (WRITTEN[rel][0] if rel in WRITTEN else src, new)
        write_atomic(path, new)


def indented(ms, start):
    ls = ms.rfind("\n", 0, start) + 1
    return start > ls and not ms[ls:start].strip()


def seal(specs, members):
    """Every visibility of a SET file becomes pub(in crate::<its SET member>). The members pass touches only
    indented ones (impl items, struct fields), so no path error stops rustc before it checks methods and fields."""
    for rel, mp in MODS.items():
        owner = member_of(rel, mp, specs)
        if owner is None or rel == "lib.rs": continue
        scope = "pub(in crate::" + "::".join(owner) + ")"
        # A one-file member (bot/mod.rs) keeps its child module declarations: those children are not in SET.
        keep_mods = rel in specs
        def fn(src, ms, scope=scope, keep_mods=keep_mods):
            out, last = [], 0
            for m in VIS_TOKEN.finditer(ms):
                if members and not indented(ms, m.start()): continue
                if keep_mods and re.match(r"\s*mod\b", ms[m.end():]): continue
                out += [src[last:m.start()], scope]; last = m.end()
            return "".join(out + [src[last:]])
        rewrite(rel, fn)


# Visibilities wider than a file's two-segment module: pub(crate), pub(in crate), pub(in crate::<one segment>),
# and pub(super) of a file at depth one or two.
WIDE = re.compile(r"\bpub\s*\((crate|super|in\s+crate(?:\s*::\s*[A-Za-z_][A-Za-z0-9_]*)?)\s*\)")


def open_rest(specs, members):
    """Wide visibilities outside SET become pub(in crate::<a>::<b>) (the file's first two module segments)."""
    for rel, mp in MODS.items():
        if rel == "lib.rs" or not mp or member_of(rel, mp, specs) is not None: continue
        scope = "pub(in crate::" + "::".join(mp[:2]) + ")"
        def fn(src, ms, mp=mp, scope=scope):
            out, last = [], 0
            for m in WIDE.finditer(ms):
                if m.group(1) == "super" and len(mp) > 2: continue
                if members and not indented(ms, m.start()): continue
                out += [src[last:m.start()], scope]; last = m.end()
            return "".join(out + [src[last:]])
        rewrite(rel, fn)


PRIVACY = {"E0603", "E0624", "E0616"}


def base_builds():
    """The untouched base must build: then every error a probe causes comes from its visibility edits."""
    proc = subprocess.run(["cargo", "check", "-p", "goat2-host-core", "--lib"], capture_output=True, text=True)
    if proc.returncode != 0:
        sys.stderr.write(proc.stderr[-4000:])
        sys.exit("probe: cargo check -p goat2-host-core --lib fails on the untouched sources; no result")


def cargo_check():
    """Privacy errors of one cargo check, and the count of other host-core errors (each derived from a privacy
    error, since the base builds and the probe changed only visibility). Exits 2 on an error outside host-core's
    sources or a failed check without any privacy error, so a broken build never reads as zero edges."""
    proc = subprocess.run(["cargo", "check", "-p", "goat2-host-core", "--lib", "--message-format", "json"],
                          capture_output=True, text=True)
    out, other, cascade = [], [], 0
    pfx = os.path.abspath(ROOT) + "/"
    for line in proc.stdout.splitlines():
        try: msg = json.loads(line)
        except ValueError: continue
        if msg.get("reason") != "compiler-message": continue
        d = msg["message"]
        if d["level"] != "error": continue
        code = (d.get("code") or {}).get("code")
        prim = [s for s in d["spans"] if s.get("is_primary")]
        f = os.path.abspath(prim[0]["file_name"]) if prim else ""
        if code in PRIVACY and f.startswith(pfx):
            out.append({"code": code, "msg": d["message"], "file": f[len(pfx):], "line": prim[0]["line_start"]})
        elif f.startswith(pfx):
            cascade += 1
        elif code is not None or prim:
            other.append(f"{code} {f}:{prim[0]['line_start'] if prim else '?'} {d['message']}")
    if other or (proc.returncode != 0 and not out):
        sys.stderr.write(proc.stderr[-4000:])
        for o in other[:20]: sys.stderr.write("probe: unexpected error: " + o + "\n")
        sys.exit(f"probe: cargo check failed for a reason other than privacy (exit {proc.returncode}); no result")
    return out, cascade


def restore():
    """Write back the original of every file this run rewrote, unless someone changed it meanwhile."""
    for rel, (orig, new) in list(WRITTEN.items()):
        path = os.path.join(ROOT, rel)
        cur = open(path, encoding="utf8").read()
        if cur == new: write_atomic(path, orig)
        elif cur != orig: sys.stderr.write(f"probe: {rel} changed during the run; left as it is\n")
        if os.path.exists(path + ".probe-tmp"): os.remove(path + ".probe-tmp")
    WRITTEN.clear()


def probe(mutate):
    if subprocess.run(["git", "status", "--porcelain", "--", ROOT], capture_output=True, text=True).stdout.strip():
        sys.exit(f"probe: {ROOT} has local changes; commit or stash them first")
    lock = os.path.join(subprocess.run(["git", "rev-parse", "--git-common-dir"], capture_output=True, text=True).stdout.strip(),
                        "goat2-host-core-probe.lock")
    try: os.mkdir(lock)
    except FileExistsError: sys.exit(f"probe: another probe holds {lock}")
    def stop(signum, frame): raise SystemExit(f"probe: signal {signum}, sources restored")
    old = {s_: signal.signal(s_, stop) for s_ in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP)}
    try:
        mutate()
        return cargo_check()
    finally:
        restore()
        os.rmdir(lock)
        for s_, h in old.items(): signal.signal(s_, h)


def label(err, byline):
    m = re.search(r"\x60([^\x60]+)\x60(?: of (?:struct|union) \x60([^\x60]+)\x60)?", err["msg"])
    name = m.group(1) if m else "?"
    if err["code"] == "E0624": return f"method {name}"
    if err["code"] == "E0616": return f"field {m.group(2) + '.' if m and m.group(2) else ''}{name}"
    # The longest lexical path on that line through the private item: rustc names the first private segment.
    cand = sorted((p for p in byline.get((err["file"], err["line"]), ()) if name in p.split("::")), key=len)
    key = cand[-1] if cand else name
    return key + (" [through a re-export]" if " import " in err["msg"] else "")


def inner_field_names():
    code = mask(open(os.path.join(ROOT, "core/mod.rs"), encoding="utf8").read())
    m = re.search(r"\bstruct\s+Inner\s*\{", code)
    if not m: sys.exit("probe: struct Inner not found in core/mod.rs")
    names, depth, i = set(), 1, m.end()
    start = i
    while depth:
        ch = code[i]
        if ch in "{([<": depth += 1
        elif ch in "})]>" and code[i - 1] != "-": depth -= 1
        elif depth == 1 and ch == "\n":
            f = re.match(r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?(" + IDENT + r")\s*:(?!:)", code[start:])
            if f: names.add(f.group(1))
            start = i + 1
        i += 1
    return names


def split_args(argv):
    main, above, cur = [], [], None
    for a in argv:
        if a == "--above": cur = above; continue
        (cur if cur is not None else main).append(a)
    return main, above


def main(argv):
    global MODS
    if not os.path.isdir(ROOT): sys.exit("probe: run from the repository root")
    MODS = module_map()
    byline = collections.defaultdict(set)
    if not argv or argv[0] not in ("paths", "backrefs", "needs"): sys.exit(__doc__)
    rows = lexical_paths()
    for rel, line, p in rows: byline[(rel, line)].add(p)
    if argv[0] == "paths":
        tops = collections.Counter(p.split("::")[0] for _, _, p in rows)
        print(f"{len(rows)} crate paths in production files; by first segment: {dict(tops.most_common())}")
        return 0
    specs, above = split_args(argv[1:])
    base_builds()
    inside = lambda f: member_of(f, MODS.get(f, default_mod(f)), specs) is not None
    if argv[0] == "backrefs":
        (all_pass, c1), (member_pass, c2) = probe(lambda: seal(specs, False)), probe(lambda: seal(specs, True))
        errs = [e for e in all_pass + member_pass if not inside(e["file"])]
        sites = collections.OrderedDict()
        for e in sorted(errs, key=lambda e: (e["file"], e["line"])):
            sites.setdefault((e["file"], e["line"]), set()).add(label(e, byline))
        up = {k: v for k, v in sites.items() if above and member_of(k[0], MODS.get(k[0], default_mod(k[0])), above) is not None}
        real = {k: v for k, v in sites.items() if k not in up and not all("re-export" in x for x in v)}
        reexp = {k: v for k, v in sites.items() if k not in up and k not in real}
        print(f"back-references into {' '.join(specs)}: {len(real)} lines in {len({k[0] for k in real})} files; "
              f"{len(reexp)} lines reach the item only through a re-export; {len(up)} lines are in --above "
              f"(privacy errors: {len(all_pass)} + {len(member_pass)} members pass; derived errors ignored: {c1 + c2})")
        for (f, l), v in real.items(): print(f"  {f}:{l}  " + "; ".join(sorted(v)))
        for (f, l), v in reexp.items(): print(f"  re-export {f}:{l}  " + "; ".join(sorted(v)))
        for (f, l), v in up.items(): print(f"  above {f}:{l}  " + "; ".join(sorted(v)))
        return 0
    paths_pass = [e for e in probe(lambda: open_rest(specs, False))[0] if inside(e["file"]) and e["code"] == "E0603"]
    member_pass = [e for e in probe(lambda: open_rest(specs, True))[0] if inside(e["file"]) and e["code"] in ("E0624", "E0616")]
    for title, errs in (("crate-private items and modules", paths_pass), ("methods and fields", member_pass)):
        c = collections.defaultdict(set)
        for e in errs: c[label(e, byline)].add(f"{e['file']}:{e['line']}")
        print(f"{' '.join(specs)} needs {len(c)} {title} at {len({s for v in c.values() for s in v})} lines")
        for k, v in sorted(c.items(), key=lambda x: (-len(x[1]), x[0])): print(f"  {len(v):4}  {k}")
    # A child module of core sees core's private items, so rustc cannot flag its Inner reads: count them here,
    # only for names that are fields of struct Inner (core/mod.rs).
    inner_fields = inner_field_names()
    fields = collections.Counter()
    for rel in MODS:
        if not is_prod(rel) or not inside(rel): continue
        code = strip_cfg_test(mask(open(os.path.join(ROOT, rel), encoding="utf8").read()))
        for m in re.finditer(r"\binner\s*\.\s*(" + IDENT + r")\b(?!\s*\()", code):
            if m.group(1) in inner_fields: fields[m.group(1)] += 1
    print(f"{' '.join(specs)} reads {len(fields)} Inner fields at {sum(fields.values())} sites (lexical)")
    for k, v in fields.most_common(): print(f"  {v:4}  inner.{k}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

