#!/usr/bin/env python3
"""PART_HOT Wave 2: non-test module graph of crates/goat2-host/src. Run from the repo root:

    python3 docs/lanes/PART_HOT_W2_graph.py summary          # lines, Host users, SCCs
    python3 docs/lanes/PART_HOT_W2_graph.py edges core,ws     # who a module calls / who calls it
    python3 docs/lanes/PART_HOT_W2_graph.py host mcp,ws       # non-test files that name Host
    python3 docs/lanes/PART_HOT_W2_graph.py files 'mcp>core'  # files behind one edge
    python3 docs/lanes/PART_HOT_W2_graph.py syms 'ws>core'    # crate::core::... paths ws names

Drops #[cfg(test)] items and test files (*_tests.rs, tests.rs, tests/, host_tests.rs, test_ping.rs),
then counts crate::<module> references, plain and grouped (use crate::{a::.., b::..}). Lexical:
it does not resolve super:: paths or aliases, and 'syms' lists only plain crate::a::b paths (not
grouped imports), so treat counts as a lower bound (PART_HOT_W2 §1.4 lists what review found)."""
import collections
import pathlib
import re
import sys

root = pathlib.Path('crates/goat2-host/src')
lib = (root / 'lib.rs').read_text()
mods = set(re.findall(r'(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;', lib))
WAVE_1C = set('assets files html_render screen cursor memory search cua projects forge terminal'.split())
# The facade's Host type; '(?<!:)' keeps url::Host (update.rs, connect.rs) out.
HOST = re.compile(r'&\s*Host\b|(?<!:)\bHost\s*::|(?<!:):\s*Host\b|\bimpl\s+Host\b|\bcrate::core::Host\b')


def module_of(p):
    rel = p.relative_to(root)
    return rel.parts[0] if len(rel.parts) > 1 else p.stem


def is_test_file(p):
    parts = p.relative_to(root).parts
    return (p.name.endswith('_tests.rs') or p.name in ('tests.rs', 'test_ping.rs')
            or 'tests' in parts[:-1])


def strip_tests(text):
    out, lines, i = [], text.splitlines(), 0
    while i < len(lines):
        if re.match(r'\s*#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]', lines[i]):
            j, depth, opened = i + 1, 0, False
            while j < len(lines):
                s = lines[j]
                depth += s.count('{') - s.count('}')
                opened = opened or '{' in s
                if (opened and depth <= 0) or (not opened and s.rstrip().endswith(';')):
                    break
                j += 1
            i = j + 1
            continue
        out.append(lines[i])
        i += 1
    return '\n'.join(out)


def targets(text):
    c = collections.Counter(m for m in re.findall(r'\bcrate::(\w+)', text) if m in mods)
    for grp in re.findall(r'\bcrate::\{([^;]*?)\};', text, re.S):
        for name in re.findall(r'(?:^|[,{\s])(\w+)\s*(?=::|,|\}|$)', grp):
            if name in mods:
                c[name] += 1
    return c


edges = collections.defaultdict(collections.Counter)
files_by = collections.defaultdict(set)
syms_by = collections.defaultdict(collections.Counter)
lines = collections.Counter()
test_lines = collections.Counter()
host_files = collections.defaultdict(list)
for p in sorted(root.rglob('*.rs')):
    m, t = module_of(p), p.read_text(errors='replace')
    n = len(t.splitlines())
    lines[m] += n
    if is_test_file(p):
        test_lines[m] += n
        continue
    body = strip_tests(t)
    test_lines[m] += n - len(body.splitlines())
    for b, k in targets(body).items():
        if b != m:
            edges[m][b] += k
            files_by[(m, b)].add(str(p.relative_to(root)))
    for b, rest in re.findall(r'\bcrate::(\w+)::((?:\w+::)*\w+)', body):
        if b in mods and b != m:
            syms_by[(m, b)][rest] += 1
    if HOST.search(body):
        host_files[m].append(str(p.relative_to(root)))


def scc(nodes):
    g = {a: {b for b in edges[a] if b in nodes} for a in nodes}
    ix, low, st, on, res = {}, {}, [], set(), []
    sys.setrecursionlimit(10000)

    def visit(v):
        ix[v] = low[v] = len(ix)
        st.append(v)
        on.add(v)
        for w in g[v]:
            if w not in ix:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], ix[w])
        if low[v] == ix[v]:
            grp = []
            while True:
                w = st.pop()
                on.discard(w)
                grp.append(w)
                if w == v:
                    break
            res.append(sorted(grp))

    for v in sorted(nodes):
        if v not in ix:
            visit(v)
    return sorted(res, key=lambda x: (-len(x), x))


mode = sys.argv[1] if len(sys.argv) > 1 else 'summary'
if mode == 'summary':
    print('module lines test_lines non_test files_naming_Host')
    for m, n in sorted(lines.items(), key=lambda x: -x[1]):
        print(m, n, test_lines[m], n - test_lines[m], len(host_files[m]))
    print('total', sum(lines.values()), sum(test_lines.values()))
    for label, nodes in (('SCC now', set(lines)), ('SCC after 1c', set(lines) - WAVE_1C)):
        print(label + ' (non-test, size > 1):')
        for g in scc(nodes):
            if len(g) > 1:
                print(' ', len(g), ', '.join(g))
elif mode == 'edges':
    for a in sys.argv[2].split(','):
        print(a, '->', dict(edges[a].most_common()))
        print(a, '<-', {x: edges[x][a] for x in sorted(edges) if a in edges[x]})
elif mode == 'host':
    for m in sys.argv[2].split(','):
        print(m, host_files[m])
elif mode == 'files':
    a, b = sys.argv[2].split('>')
    print(sorted(files_by[(a, b)]))
elif mode == 'syms':
    a, b = sys.argv[2].split('>')
    print(dict(syms_by[(a, b)].most_common()))
