#!/usr/bin/env python3
"""Compiler probe for moving modules out of goat2-host-core (docs/design/adr-host-core-upward-mcp-bot-split.md).

The probe narrows Rust visibility in crates/goat2-host-core/src, runs
    cargo check -p goat2-host-core --lib --message-format json
and reads rustc's privacy errors back as a list of edges. It always restores the sources with
    git checkout -- crates/goat2-host-core/src
and refuses to start when that folder has local changes.

    python3 docs/design/adr-host-core-upward-probe.py paths
        lexical: every crate:: / super:: path in production files (comments, strings, cfg(test) items masked)
    python3 docs/design/adr-host-core-upward-probe.py backrefs SET... [--above SET...]
        every line outside SET that names an item inside SET (E0603 / E0624 / E0616); lines inside --above
        (a set that will sit above SET) are reported apart
    python3 docs/design/adr-host-core-upward-probe.py needs SET...
        what SET uses from the rest of the crate that is only pub(crate) / pub(super) today, in two passes:
        paths (items and modules), then members (methods in impl blocks, struct fields), because rustc stops
        checking method and field privacy once a path error is reported; then a lexical count of inner.<field>
        reads in SET (a child module of core sees Inner's private fields, so rustc cannot report those)

SET members are module paths relative to src without .rs (mcp/remote_dispatch, core/mcp_ops, bot) or one file
(bot/mod.rs). #[path] modules are resolved. Exit 0 when the probe ran; the counts are the output.
"""
import collections, json, os, re, subprocess, sys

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


ITEM_VIS = re.compile(r"(?m)^([ \t]*(?:#\[[^\]\n]*\][ \t]*)*)pub(\(crate\))?([ \t]+)(?=(?:async[ \t]+|const[ \t]+|unsafe[ \t]+|extern[ \t]+(?:\"C\"[ \t]+)?)*(?:fn|struct|enum|mod|use|const|static|type|trait|union)\b|r?#?" + IDENT + r"[ \t]*:(?!:))")


def rewrite(rel, fn):
    path = os.path.join(ROOT, rel)
    src = open(path, encoding="utf8").read()
    new = fn(src, mask(src))
    if new != src: open(path, "w", encoding="utf8").write(new)


def seal(specs):
    """Items of every SET file become pub(in crate::<its SET member>)."""
    for rel, mp in MODS.items():
        owner = member_of(rel, mp, specs)
        if owner is None or rel == "lib.rs": continue
        scope = "pub(in crate::" + "::".join(owner) + ")" if owner else "pub(crate)"
        # A one-file member (bot/mod.rs) keeps its child module declarations: those children are not in SET.
        keep_mods = rel in specs
        def fn(src, ms, scope=scope, keep_mods=keep_mods):
            out, last = [], 0
            for m in ITEM_VIS.finditer(ms):
                if keep_mods and re.match(r"pub(?:\(crate\))?[ \t]+mod\b", ms[m.start() + len(m.group(1)):]): continue
                s = m.start() + len(m.group(1)); e = s + 3 + (len(m.group(2)) if m.group(2) else 0)
                out += [src[last:s], scope]; last = e
            return "".join(out + [src[last:]])
        rewrite(rel, fn)


def open_rest(specs, members):
    """pub(crate) (and pub(super) of a depth-2 file) outside SET become pub(in crate::<a>::<b>)."""
    for rel, mp in MODS.items():
        if rel == "lib.rs" or not mp or member_of(rel, mp, specs) is not None: continue
        scope = "pub(in crate::" + "::".join(mp[:2]) + ")"
        def fn(src, ms, mp=mp, scope=scope):
            out, last = [], 0
            for m in re.finditer(r"\bpub\((crate|super)\)", ms):
                if m.group(1) == "super" and len(mp) != 2: continue
                if members:
                    ls = ms.rfind("\n", 0, m.start()) + 1
                    if m.start() == ls or ms[ls:m.start()].strip(): continue
                out += [src[last:m.start()], scope]; last = m.end()
            return "".join(out + [src[last:]])
        rewrite(rel, fn)


def cargo_check():
    proc = subprocess.run(["cargo", "check", "-p", "goat2-host-core", "--lib", "--message-format", "json"],
                          capture_output=True, text=True)
    out = []
    pfx = os.path.abspath(ROOT) + "/"
    for line in proc.stdout.splitlines():
        try: msg = json.loads(line)
        except ValueError: continue
        if msg.get("reason") != "compiler-message": continue
        d = msg["message"]
        if d["level"] != "error": continue
        prim = [s for s in d["spans"] if s.get("is_primary")]
        if not prim: continue
        f = os.path.abspath(prim[0]["file_name"])
        if not f.startswith(pfx): continue
        out.append({"code": (d.get("code") or {}).get("code"), "msg": d["message"],
                    "file": f[len(pfx):], "line": prim[0]["line_start"]})
    return out


def probe(mutate):
    if subprocess.run(["git", "status", "--porcelain", "--", ROOT], capture_output=True, text=True).stdout.strip():
        sys.exit(f"probe: {ROOT} has local changes; commit or stash them first")
    try:
        mutate()
        return cargo_check()
    finally:
        subprocess.run(["git", "checkout", "--", ROOT], check=True)


def label(err, byline):
    m = re.search(r"\x60([^\x60]+)\x60(?: of (?:struct|union) \x60([^\x60]+)\x60)?", err["msg"])
    name = m.group(1) if m else "?"
    if err["code"] == "E0624": return f"method {name}"
    if err["code"] == "E0616": return f"field {m.group(2) + '.' if m and m.group(2) else ''}{name}"
    # The longest lexical path on that line through the private item: rustc names the first private segment.
    cand = sorted((p for p in byline.get((err["file"], err["line"]), ()) if name in p.split("::")), key=len)
    key = cand[-1] if cand else name
    return key + (" [through a re-export]" if " import " in err["msg"] else "")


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
    inside = lambda f: member_of(f, MODS.get(f, default_mod(f)), specs) is not None
    if argv[0] == "backrefs":
        errs = [e for e in probe(lambda: seal(specs)) if e["code"] in ("E0603", "E0624", "E0616") and not inside(e["file"])]
        sites = collections.OrderedDict()
        for e in sorted(errs, key=lambda e: (e["file"], e["line"])):
            sites.setdefault((e["file"], e["line"]), set()).add(label(e, byline))
        up = {k: v for k, v in sites.items() if above and member_of(k[0], MODS.get(k[0], default_mod(k[0])), above) is not None}
        real = {k: v for k, v in sites.items() if k not in up and not all("re-export" in x for x in v)}
        reexp = {k: v for k, v in sites.items() if k not in up and k not in real}
        print(f"back-references into {' '.join(specs)}: {len(real)} lines in {len({k[0] for k in real})} files; "
              f"{len(reexp)} lines reach the item only through a re-export; {len(up)} lines are in --above")
        for (f, l), v in real.items(): print(f"  {f}:{l}  " + "; ".join(sorted(v)))
        for (f, l), v in reexp.items(): print(f"  re-export {f}:{l}  " + "; ".join(sorted(v)))
        return 0
    paths_pass = [e for e in probe(lambda: open_rest(specs, False)) if inside(e["file"]) and e["code"] == "E0603"]
    member_pass = [e for e in probe(lambda: open_rest(specs, True)) if inside(e["file"]) and e["code"] in ("E0624", "E0616")]
    for title, errs in (("crate-private items and modules", paths_pass), ("methods and fields", member_pass)):
        c = collections.defaultdict(set)
        for e in errs: c[label(e, byline)].add(f"{e['file']}:{e['line']}")
        print(f"{' '.join(specs)} needs {len(c)} {title} at {len({s for v in c.values() for s in v})} lines")
        for k, v in sorted(c.items(), key=lambda x: (-len(x[1]), x[0])): print(f"  {len(v):4}  {k}")
    # A child module of core sees core's private items, so rustc cannot flag its Inner reads: count them here.
    fields = collections.Counter()
    for rel in MODS:
        if not is_prod(rel) or not inside(rel): continue
        code = strip_cfg_test(mask(open(os.path.join(ROOT, rel), encoding="utf8").read()))
        for m in re.finditer(r"\binner\s*\.\s*(" + IDENT + r")\b(?!\s*\()", code): fields[m.group(1)] += 1
    print(f"{' '.join(specs)} reads {len(fields)} Inner fields at {sum(fields.values())} sites (lexical)")
    for k, v in fields.most_common(): print(f"  {v:4}  inner.{k}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

