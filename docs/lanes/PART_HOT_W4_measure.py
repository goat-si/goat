#!/usr/bin/env python3
"""Measurements behind docs/lanes/PART_HOT_W4.md. Python 3 stdlib plus rg; run from the repo root.

    python3 docs/lanes/PART_HOT_W4_measure.py inner    # Inner fields, sync primitives, fields per domain
    python3 docs/lanes/PART_HOT_W4_measure.py couple   # file x domain coupling of Inner field uses
    python3 docs/lanes/PART_HOT_W4_measure.py locks    # Inner locks acquired together in one fn
    python3 docs/lanes/PART_HOT_W4_measure.py modules  # host-core prod/test lines per module, Host naming, inbound refs
    python3 docs/lanes/PART_HOT_W4_measure.py deps     # host-core internal deps and the modules that name them
    python3 docs/lanes/PART_HOT_W4_measure.py tests    # host-core tests in files that build a whole Host
    python3 docs/lanes/PART_HOT_W4_measure.py forge    # apps/forge-helper/v1 against packages/v1
    python3 docs/lanes/PART_HOT_W4_measure.py seam     # apps/web/src/v1 imports that cross the seam

Lexical, like PART_HOT_W2_graph.py: test files (tests/, *_tests.rs, test_*) and a trailing
'#[cfg(test)] mod x {' block are dropped from production counts; no macro, alias or super:: resolution.
Domain tags are a judgement (DOMAIN below); change them and rerun to test another grouping.
"""
import collections, json, os, re, subprocess, sys

CORE = "crates/goat2-host-core/src"
MOD_RS = CORE + "/core/mod.rs"

DOMAIN = {}
for dom, names in {
    "Runs": "read_refreshes store gate_logs title_jobs title_running cards_tx card_forward live actors runtime waiters wait_mode promoted_waits inflight_waits child_reservations child_registrations fences dedupe held_queues in_flight fork_cleanup_claims command_lock change_fences publish_order search",
    "Engines": "sessions starting start_seq starts_settled retiring_engines retire_seq engine_groups_hook signin_links providers acp_registry usage_ledger settings appearance skills",
    "Mesh": "mesh fleet_work live_heads machine remote_links pen_service control_plane overflow_trigger pen_links fleet_observers remote_dispatch ssh_transport ssh_connector identity_probes goat_probe code_joins phones identity_alerts lan",
    "Bot": "bots bot inbox_feed bot_reconcile_lock slack scheduled_tasks",
    "Screen": "screen cell_journals site_notes ephemeral_scripts sandbox_probe screen_relay tab_port browser_preview_frames devices cursor cursor_phases computer_use_state computer_use_control_lock computer_use_stop_clock",
    "Forge": "repository_keys storage_cleanup worktree_snapshots workspace_strategies workspace_extras preparations worktree_adoption_started checkpoints forge pr_watch_lock pr_sync_policy pr_watch_cache pr_watch_reads pr_watch_flushing projects project_clones project_scripts adoption_done",
    "Secrets": "secrets client_tokens approval_values memory_withdrawals memory_warned secret_reader passkey_backend secret_clock secret_requests secret_events secret_answers_in_flight memory",
    "Files": "files artifacts artifact_render artifact_updates artifact_write_order terminals terminal_token_secret assets uploads html_renders",
    "MCP": "mcp mcp_url tokens remote_mcp code_mode_probes turn_code_task_counts reply_inbox reply_inbox_clock external_mailboxes cell_recovery mcp_servers mcp_telemetry keys keys_refusal",
    "Pressure": "pressure pressure_now fleet_reading disk_reader disk_volumes disk_aliases disk_versions disk_retired disk_overflow disk_refresh pressure_refresh disk_sequence_floor resource_sampled pressure_feed",
    "Lifecycle": "doorbell opts sched fleet_updater auto_update auto_update_task stall shutting_down diagnostics tasks merge_tasks shutdown_lock merge_shutdown dev_import_lock",
}.items():
    for n in names.split():
        DOMAIN[n] = dom

LOCK = re.compile(r"\b(Mutex|RwLock)<")
SYNC = re.compile(r"Mutex|RwLock|Semaphore|Notify|watch::|broadcast::|mpsc::|Atomic|OnceLock|OnceCell")


def rg_files(root, *globs):
    args = ["rg", "--files", root] + [x for g in globs for x in ("-g", g)]
    return subprocess.check_output(args).decode().split()


def is_test(p):
    return bool(re.search(r"(^|/)tests?(/|\.rs$)|_tests?\.rs$|/test_", p))


def prod_text(p):
    t = open(p).read()
    cut = re.search(r"\n#\[cfg\(test\)\]\s*\nmod \w+ \{", t)
    return t[: cut.start()] if cut else t


def module(p):
    return p[len(CORE) + 1 :].split("/")[0].replace(".rs", "")


def inner_fields():
    lines = open(MOD_RS).read().split("\n")
    start = next(i for i, l in enumerate(lines) if l.startswith("pub struct Inner {"))
    fields, cur, depth = [], None, 0
    for i in range(start + 1, len(lines)):
        s = lines[i].strip()
        if s == "}" and cur is None:
            break
        if not s or s.startswith("//") or s.startswith("#["):
            continue
        cur = (i + 1, s) if cur is None else (cur[0], cur[1] + " " + s)
        t = cur[1]
        if t.count("<") == t.count(">") and t.endswith(","):
            name = re.match(r"(?:pub(?:\([a-z]+\))? )?([a-z_0-9]+):", t).group(1)
            fields.append((cur[0], name, t))
            cur = None
    return start + 1, fields


def uses():
    names = {f[1] for f in inner_fields()[1]}
    pat = re.compile(r"\binner\.([a-z_][a-z_0-9]*)")
    out = {}
    for p in rg_files(CORE, "*.rs"):
        if is_test(p):
            continue
        c = collections.Counter(f for f in pat.findall(prod_text(p)) if f in names)
        if c:
            out[p] = c
    return out


def cmd_inner():
    line, fields = inner_fields()
    missing = [f[1] for f in fields if f[1] not in DOMAIN]
    assert not missing, f"fields without a domain tag: {missing}"
    vis = collections.Counter(
        "pub(crate)" if t.startswith("pub(crate)") else "pub" if t.startswith("pub ") else "private" for _, _, t in fields
    )
    print(f"struct Inner at {MOD_RS}:{line}, last field at line {fields[-1][0]}")
    print(f"fields {len(fields)} (cfg(test): 2), visibility {dict(vis)}")
    locks = [f for f in fields if LOCK.search(f[2])]
    print(f"fields whose type names Mutex/RwLock: {len(locks)}; fields naming any sync primitive: {sum(1 for f in fields if SYNC.search(f[2]))}")
    names = {f[1] for f in fields}
    fac = {"production": [0, set(), set()], "test": [0, set(), set()]}
    for p in rg_files("crates/goat2-host/src", "*.rs") + rg_files("crates/goat2-host/tests", "*.rs"):
        kind = "test" if is_test(p) or p.startswith("crates/goat2-host/tests") else "production"
        for f in re.findall(r"\binner\.([a-z_][a-z_0-9]*)", open(p).read()):
            if f in names:
                fac[kind][0] += 1
                fac[kind][1].add(f)
                fac[kind][2].add(p)
    for kind, (sites, used, files) in fac.items():
        print(f"goat2-host {kind}: {sites} inner.<field> sites in {len(files)} files naming {len(used)} Inner fields {sorted(used)}")
    cnt = collections.Counter(DOMAIN[f[1]] for f in fields)
    lc = collections.Counter(DOMAIN[f[1]] for f in locks)
    print("domain fields locks")
    for d, n in cnt.most_common():
        print(f"  {d:10} {n:3} {lc[d]:3}")


def cmd_couple():
    u = uses()
    implhost = set(subprocess.check_output(["rg", "-l", r"^impl Host\b", CORE]).decode().split())
    rows = []
    for p, c in u.items():
        doms = collections.Counter()
        for f, k in c.items():
            doms[DOMAIN[f]] += k
        rows.append((p, len(doms), sum(c.values()), doms, p in implhost))
    print(f"prod files naming an Inner field: {len(rows)}; impl Host files: {len(implhost)}")
    print("files by number of domains touched:", sorted(collections.Counter(r[1] for r in rows).items()))
    tot = collections.Counter()
    for r in rows:
        tot.update(r[3])
    print("Inner field uses per domain:", tot.most_common(), "total", sum(tot.values()))
    print("hubs (5+ domains):")
    for r in sorted(rows, key=lambda r: (-r[1], -r[2])):
        if r[1] >= 5:
            print(f"  {r[0][len(CORE)+1:]} domains={r[1]} uses={r[2]}{' impl Host' if r[4] else ''}")


def cmd_locks():
    _, fields = inner_fields()
    locks = {f[1] for f in fields if LOCK.search(f[2])}
    acq = re.compile(r"inner\.([a-z_0-9]+)\s*\.\s*(?:lock|read|write|try_lock)\s*\(")
    pairs, ex, fn1, fn2 = collections.Counter(), {}, 0, 0
    for p in rg_files(CORE, "*.rs"):
        if is_test(p):
            continue
        for ch in re.split(r"\n\s*(?:pub(?:\([a-z]+\))?\s+)?(?:async\s+)?fn\s", prod_text(p)):
            s = {f for f in acq.findall(ch) if f in locks}
            fn1 += bool(s)
            fn2 += len(s) > 1
            for a in s:
                for b in s:
                    if a < b:
                        pairs[(a, b)] += 1
                        ex.setdefault((a, b), p[len(CORE) + 1 :])
    cross = {k: v for k, v in pairs.items() if DOMAIN[k[0]] != DOMAIN[k[1]]}
    print(f"fns taking an Inner lock: {fn1}; taking 2+ distinct: {fn2}; lock pairs: {len(pairs)}, cross-domain: {len(cross)}")
    for (a, b), v in sorted(pairs.items(), key=lambda x: -x[1]):
        tag = "X" if (a, b) in cross else "="
        print(f"  {tag} {a}({DOMAIN[a]}) + {b}({DOMAIN[b]}) fns={v} e.g. {ex[(a, b)]}")


def cmd_modules():
    loc, tloc, nf, named = collections.Counter(), collections.Counter(), collections.Counter(), collections.Counter()
    texts = {}
    H = re.compile(r"\bHost\b|\bInner\b|crate::core\b")
    for p in rg_files(CORE, "*.rs"):
        t = open(p).read()
        m = module(p)
        if is_test(p):
            tloc[m] += t.count("\n")
            continue
        pt = prod_text(p)
        texts[p] = pt
        loc[m] += pt.count("\n")
        tloc[m] += t.count("\n") - pt.count("\n")
        nf[m] += 1
        named[m] += bool(H.search(pt))
    print(f"prod lines {sum(loc.values())} in {sum(nf.values())} files; test lines {sum(tloc.values())}")
    print("module prod test files files_naming_Host inbound_refs")
    for m, n in loc.most_common():
        if n < 100:
            continue
        inb = sum(len(re.findall(r"crate::" + m + r"\b", t)) for p, t in texts.items() if module(p) != m)
        print(f"  {m:22} {n:6} {tloc[m]:6} {nf[m]:4} {named[m]:4} {inb:5}")


def cmd_deps():
    toml = open("crates/goat2-host-core/Cargo.toml").read()
    deps = re.findall(r"^(goat2-[a-z0-9-]+)", toml.split("[dependencies]")[1].split("\n[")[0], re.M)
    dev = re.findall(r"^(goat2-[a-z0-9-]+)", toml.split("[dev-dependencies]")[1], re.M)
    print(f"goat2-host-core internal [dependencies] {len(deps)}, [dev-dependencies] {len(dev)}")
    texts = {p: open(p).read() for p in rg_files(CORE, "*.rs")}
    for d in deps:
        ident = d.replace("-", "_")
        prod = collections.Counter()
        test = 0
        for p, t in texts.items():
            k = len(re.findall(r"\b" + ident + r"\b", t))
            if k and is_test(p):
                test += k
            elif k:
                prod[module(p)] += k
        print(f"  {d:28} prod_modules={len(prod):2} test_refs={test:3} {dict(prod.most_common(4))}")


def cmd_tests():
    C = re.compile(r"Host::open(_with_factories|_with_text_generator)?\s*\(|test_support::start_thread|server::start_with_engine")
    a, b, files, hfiles = collections.Counter(), collections.Counter(), 0, 0
    for p in rg_files(CORE, "*.rs"):
        t = open(p).read()
        n = len(re.findall(r"#\[(?:tokio::)?test", t))
        if not n:
            continue
        files += 1
        a[module(p)] += n
        if C.search(t):
            b[module(p)] += n
            hfiles += 1
    print(f"test fns {sum(a.values())} in {files} files; in the {hfiles} files that build a whole Host: {sum(b.values())}")
    for m, n in a.most_common(12):
        print(f"  {m:16} {n:4} {b[m]:4}")


def cmd_forge():
    root = "apps/forge-helper/v1"
    count = sum(len(names) for _, _, names in os.walk(root))
    print(f"{root}: {count} files")
    if not os.path.exists(root + "/manifest.json"):
        return  # W4 F2 deleted the copy; the helper runs on packages/v1
    m = json.load(open(root + "/manifest.json"))
    kind = {e["path"]: e["kind"] for e in m["entries"]}
    print(f"manifest pin {m['pin']}, entries {len(m['entries'])}: {dict(collections.Counter(kind.values()))}, testOnly {sum(1 for e in m['entries'] if e.get('testOnly'))}")
    same, diff = 0, collections.Counter()
    for e in m["entries"]:
        a = os.path.join(root, e["path"])
        b = "packages/v1/" + e["path"][len("packages/") :]
        if not os.path.exists(b):
            diff["missing in packages/v1"] += 1
        elif open(a, "rb").read() == open(b, "rb").read():
            same += 1
        else:
            out = subprocess.run(["diff", b, a], capture_output=True, text=True).stdout
            diff[e["kind"]] += 1
            diff[e["kind"] + " +/- lines"] += sum(1 for l in out.splitlines() if l[:2] in ("< ", "> "))
    print(f"byte-identical to packages/v1: {same}; differing: {dict(diff)}")
    rel, files = 0, set()
    for e in m["entries"]:
        if e["kind"] != "verbatim" or e.get("testOnly") or not e["path"].endswith(".ts"):
            continue
        for l in open(os.path.join(root, e["path"])).read().split("\n"):
            mm = re.search(r"from\s+[\"'](\.[^\"']+)[\"']", l)
            if mm and kind.get(os.path.normpath(os.path.join(os.path.dirname(e["path"]), mm.group(1)))) in ("adapted", "bridge"):
                rel += 1
                files.add(e["path"])
    print(f"production verbatim files importing an adapted/bridge sibling by relative path: {len(files)} ({rel} imports)")


IMP = re.compile(r"""(?:import|export)\s[^'";]*?from\s*['"]([^'"]+)['"]|import\s*\(\s*['"]([^'"]+)['"]\s*\)|^\s*import\s*['"]([^'"]+)['"]""", re.M)


def cmd_seam():
    web, v1 = "apps/web/src", "apps/web/src/v1"
    inward, outward = [], []
    for p in rg_files(web, "*.ts", "*.tsx"):
        t = open(p).read()
        in_v1, in_seam = p.startswith(v1 + "/"), p.startswith(v1 + "/seam/")
        test = bool(re.search(r"\.test\.tsx?$|/__tests__/", p))
        for m in IMP.finditer(t):
            s = next(x for x in m.groups() if x)
            if s.startswith("."):
                tgt = os.path.normpath(os.path.join(os.path.dirname(p), s))
            elif s.startswith("~/"):
                tgt = os.path.normpath(os.path.join(v1 if in_v1 else web, s[2:]))
            else:
                continue
            line = t[: m.start()].count("\n") + 1
            inside = tgt == v1 or tgt.startswith(v1 + "/")
            if not in_v1 and inside:
                inward.append((p, line, s, test))
            if in_v1 and not in_seam and not inside and tgt.startswith(web):
                outward.append((p, line, s, test))
    for name, rows in (("GOAT 2 -> src/v1 internals (not @v1/surfaces or @v1/hint-tooltip)", inward), ("lifted (non-seam) src/v1 -> GOAT 2 app code", outward)):
        files = {r[0] for r in rows}
        prod = {r[0] for r in rows if not r[3]}
        print(f"{name}: {len(rows)} imports in {len(files)} files ({len(prod)} production)")
        for r in rows:
            print(f"  {r[0]}:{r[1]} {r[2]}{' (test)' if r[3] else ''}")


if __name__ == "__main__":
    cmds = {k[4:]: v for k, v in globals().items() if k.startswith("cmd_")}
    if len(sys.argv) != 2 or sys.argv[1] not in cmds:
        sys.exit(__doc__)
    cmds[sys.argv[1]]()

