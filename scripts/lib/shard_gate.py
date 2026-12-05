#!/usr/bin/env python3
"""Sharded long stage of the desk gate (docs/operations/landing-speed.md section 7 row 10).

scripts/lane-merge.sh --batch --shard <hosts> runs this instead of one serial "cargo test -p ...". Every machine
builds the test binaries for the exact candidate commit in its own worktree (the desk in its gate worktree, a shard
host in its fixed ~/Developer/goat2_shard), then a shared queue hands the test binaries out, heaviest first, to
every free slot. The verdict is one pass/fail with a log per test binary.

  run     the orchestrator (the desk). Starts the remote workers at once, so they build and run while the desk is
          still in its compile, cheap and clippy stages; starts the desk's own worker when --go-file appears.
  worker  builds and runs units on one machine; JSON lines on stdin/stdout ("@@SHARD " prefix).
  record  the cargo test runner the worker installs for one cargo pass: it writes down each test binary with the
          exact arguments, folder and environment cargo would run it with, and runs nothing.

Guarantees kept from the serial gate (lane-merge.sh gates() stage 3):
  * the same commit everywhere: a worker refuses a checkout whose HEAD is not --sha;
  * a unit is green only on exit code 0 AND at least one "test result: ok" line and no "test result: FAILED";
  * a red on a shard host is run again on the desk, and only the desk's result counts;
  * every red binary (up to GOAT2_MERGE_SHARD_RERUN_MAX, 6) is rerun alone, its failing tests three times on the
    desk with nothing else running; all three green = FLAKE (named, not blamed, the round stays green); otherwise it
    is red and the caller bisects as before;
  * with --cache-dir/--cache-key (lane-merge.sh --batch), each binary's result is recorded per hash of the Rust
    inputs, so a rerun on the same inputs keeps what passed (ResultCache) instead of starting over;
  * no shared CARGO_TARGET_DIR, no debug info (the repo's dev profile; CARGO_PROFILE_* and RUSTFLAGS are dropped),
    disk preflight and a load check on every shard host, Linux hosts refused for a macOS desk (cfg(target_os)
    changes the test set), never a load run on the owner's daily Mac, every child process group reaped.
Never prints process command lines or environments; recorded environments stay in 0600 files that are removed.
"""
import argparse
import base64
import json
import os
import platform
import queue
import re
import resource
import shlex
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time

PROTO = "@@SHARD "
# The owner's daily machine (AGENTS.md "Tests with a fake child": never load or flake runs there).
REFUSE_HOSTS = [h for h in os.environ.get("GOAT2_SHARD_REFUSE_HOSTS", "juns-MacBook-Pro").split(",") if h]
SCRUB_PREFIXES = ("GOAT2_", "GOAT_", "T3CODE_", "T3_ACP_MCP_", "CARGO_PROFILE_")
SCRUB_NAMES = {"ELECTRON_RUN_AS_NODE", "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR", "CARGO_INCREMENTAL",
               "RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTDOCFLAGS"}
KEEP_NAMES = {"GOAT2_MIN_FREE_GB", "GOAT2_WARN_FREE_GB", "GOAT_V1_LIFT_SOURCE"}
LOG_CAP = 2 * 1024 * 1024
RESULT_RE = re.compile(r"^test result: (ok|FAILED)\. (\d+) passed; (\d+) failed", re.M)
FAILED_RE = re.compile(r"^test (.+?) \.\.\. FAILED$", re.M)


def short_host():
    return socket.gethostname().split(".")[0]


def raise_open_files():
    """ssh sessions on macOS start with a 256 open-file limit, while the desks' GOAT shells have about a million;
    goat2-host tests then fail with "unable to open database file". Raise the soft limit as far as the OS allows."""
    soft, hard = resource.getrlimit(resource.RLIMIT_NOFILE)
    for want in (1048575, 245760, 184320, 65536, 10240):
        if want <= soft:
            return soft
        if hard != resource.RLIM_INFINITY and want > hard:
            continue
        try:
            resource.setrlimit(resource.RLIMIT_NOFILE, (want, hard))
            return want
        except (ValueError, OSError):
            continue
    return soft


def scrubbed_env(base=None):
    env = dict(os.environ if base is None else base)
    for k in list(env):
        if k in KEEP_NAMES:
            continue
        if k in SCRUB_NAMES or k.startswith(SCRUB_PREFIXES) or k.startswith("CARGO_TARGET_") and k.endswith("_RUNNER"):
            del env[k]
    return env


def cores_mem():
    cores = os.cpu_count() or 4
    mem_gb = 16
    try:
        if os.path.exists("/proc/meminfo"):
            with open("/proc/meminfo") as f:
                for line in f:
                    if line.startswith("MemTotal:"):
                        mem_gb = int(line.split()[1]) // 1048576
        else:
            mem_gb = int(subprocess.check_output(["sysctl", "-n", "hw.memsize"]).strip()) // 1073741824
    except Exception:
        pass
    return cores, mem_gb


def gate_budget(env):
    """lane-merge.sh gate_budget(): one cargo job per 4 GB (at most one per core), RUST_TEST_THREADS=4."""
    cores, mem_gb = cores_mem()
    per = int(os.environ.get("GOAT2_MERGE_GB_PER_JOB", "4") or 4)
    jobs = max(1, min(cores, mem_gb // per))
    threads = min(4, cores)
    env["CARGO_BUILD_JOBS"] = os.environ.get("GOAT2_MERGE_JOBS") or str(jobs)
    env["RUST_TEST_THREADS"] = os.environ.get("GOAT2_MERGE_TEST_THREADS") or str(threads)
    return env


def default_slots():
    """Test binaries run at once on one machine, each with RUST_TEST_THREADS=4: one per 8 cores and 24 GB."""
    cores, mem_gb = cores_mem()
    return max(1, min(cores // 8, mem_gb // 24))


def cap_log(data):
    if len(data) <= LOG_CAP:
        return data
    half = LOG_CAP // 2
    return data[:half] + b"\n\n[... %d bytes cut by the shard gate ...]\n\n" % (len(data) - LOG_CAP) + data[-half:]


def judge(rc, text):
    """(ok, failing test names, why): exit code 0 and final result lines that say ok, never FAILED."""
    results = RESULT_RE.findall(text)
    failed = sorted(set(FAILED_RE.findall(text)))
    if rc != 0:
        why = "exit code %s" % rc
    elif not results:
        why = "no final 'test result:' line"
    elif any(r[0] != "ok" for r in results):
        why = "a 'test result: FAILED' line"
    else:
        return True, [], ""
    return False, failed, why


# ----------------------------------------------------------------------------------------------- record (runner)

def cmd_record(a):
    rec = {"exe": a.exe, "args": a.args, "cwd": os.getcwd(), "env": dict(os.environ)}
    fd, path = tempfile.mkstemp(dir=a.dir, suffix=".json")
    with os.fdopen(fd, "w") as f:
        json.dump(rec, f)
    os.chmod(path, 0o600)
    return 0


# ------------------------------------------------------------------------------------------------------- worker

class Unavailable(Exception):
    """This machine cannot take part (busy, low disk, load, fetch); its units go to the other slots."""


class BuildRed(Exception):
    """The candidate's test binaries do not build: a real red, like a failing 'cargo test' build today."""


class Worker:
    def __init__(self, a):
        self.a = a
        self.out = os.fdopen(os.dup(1), "w", buffering=1)
        os.dup2(2, 1)  # stray prints (and children that inherit fd 1) go to stderr, never into the protocol
        self.lock = threading.Lock()
        self.children = set()
        self.cargo_lock = threading.Lock()
        self.units = {}
        self.tmp = None
        self.shard_lock = None
        self.root = None
        self.env = None
        self.cmds = queue.Queue()
        self.stopped = threading.Event()
        self.fault = ""

    def emit(self, obj):
        with self.lock:
            self.out.write(PROTO + json.dumps(obj) + "\n")
            self.out.flush()

    def note(self, msg):
        self.emit({"ev": "note", "msg": msg})

    def popen(self, argv, log, cwd=None, env=None):
        with self.lock:
            if self.stopped.is_set():
                raise Unavailable("told to stop")
            p = subprocess.Popen(argv, cwd=cwd or self.root, env=env or self.env, stdin=subprocess.DEVNULL,
                                 stdout=log, stderr=subprocess.STDOUT, start_new_session=True)
            self.children.add(p)
        return p

    def wait(self, p, timeout=None):
        try:
            return p.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            self.kill(p)
            p.wait()
            return None
        finally:
            with self.lock:
                self.children.discard(p)

    def kill(self, p):
        try:
            os.killpg(p.pid, signal.SIGTERM)
            try:
                p.wait(timeout=10)
            except subprocess.TimeoutExpired:
                os.killpg(p.pid, signal.SIGKILL)
        except (ProcessLookupError, PermissionError):
            pass

    def reap_all(self):
        with self.lock:
            kids = list(self.children)
        for p in kids:
            self.kill(p)

    def step(self, name, argv, exc, cwd=None, env=None, timeout=None):
        """Run one preparation command; on failure raise exc with the log tail."""
        logp = os.path.join(self.tmp, "prep-%s.log" % name)
        with open(logp, "wb") as log:
            t = time.time()
            rc = self.wait(self.popen(argv, log, cwd=cwd, env=env), timeout)
        with open(logp, "rb") as f:
            tail = f.read()[-6000:].decode("utf-8", "replace")
        if rc != 0:
            raise exc("%s failed (%s)\n%s" % (name, "timed out" if rc is None else "exit %s" % rc, tail))
        return time.time() - t

    def git(self, *args, cwd=None):
        return subprocess.run(["git"] + list(args), cwd=cwd or self.root, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE, universal_newlines=True)

    # -- preparation

    def prepare_remote(self):
        a = self.a
        home = os.path.expanduser("~")
        if os.path.isdir("/tmp/goat2-merge.lock"):
            raise Unavailable("a merge gate holds this machine's merge lock")
        try:
            os.mkdir("/tmp/goat2-shard.lock")
            self.shard_lock = "/tmp/goat2-shard.lock"
            with open(self.shard_lock + "/owner", "w") as f:
                f.write("%s pid %d\n" % (a.id, os.getpid()))
        except FileExistsError:
            raise Unavailable("another shard run holds /tmp/goat2-shard.lock here")
        cores = os.cpu_count() or 4
        waited = 0
        # Idle means: no cargo of anyone else running here (a desk round, a lane build, a review) and the 1-minute
        # load at most the core count (PART1 Fast merge item 5). pgrep -x prints process ids only.
        def busy():
            if subprocess.run(["pgrep", "-x", "cargo"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                return "cargo is running here (a desk round, lane build or review)"
            if os.getloadavg()[0] > cores:
                return "1-minute load %.1f is above %d cores" % (os.getloadavg()[0], cores)
            return None
        why = busy()
        while why:
            if waited >= a.load_wait:
                raise Unavailable("not idle after %d s: %s" % (waited, why))
            if waited == 0:
                self.note("not idle (%s): waiting up to %d s" % (why, a.load_wait))
            time.sleep(15)
            waited += 15
            why = busy()
        repo = os.path.join(home, "Developer", "goat2")
        wt = os.path.join(home, "Developer", "goat2_shard")
        if not os.path.isdir(os.path.join(repo, ".git")) and not os.path.isfile(os.path.join(repo, ".git")):
            raise Unavailable("no ~/Developer/goat2 repository here")
        if not os.path.exists(os.path.join(wt, ".git")):
            r = self.git("worktree", "add", "-q", "--detach", wt, a.sha, cwd=repo)
            if r.returncode != 0:
                raise Unavailable("could not create ~/Developer/goat2_shard: " + r.stderr.strip()[-400:])
        self.root = wt
        # Never reset or clean this worktree, not even at the end of a run: a change or untracked file there may be
        # someone else's. A dirty worktree makes this host skip shard rounds until the owner cleans it.
        st = self.git("status", "--porcelain")
        if st.returncode != 0:
            raise Unavailable("git status failed in ~/Developer/goat2_shard: " + st.stderr.strip()[-300:])
        dirt = st.stdout.strip()
        if dirt:
            raise Unavailable("~/Developer/goat2_shard has local changes or untracked files (%d paths); the shard tool "
                              "never discards them: the owner cleans that worktree" % len(dirt.splitlines()))
        r = self.git("checkout", "-q", "--detach", a.sha)
        if r.returncode != 0:
            raise Unavailable("git checkout failed: " + r.stderr.strip()[-400:])
        self.verify_head()
        env = scrubbed_env()
        # A non-interactive ssh login shell often lacks what the desks' GOAT shells have on PATH (cargo on macmini,
        # Homebrew's go on macbookpro2: goat2-host's seam_contracts needs go). Append the usual tool folders.
        path = env.get("PATH", "").split(os.pathsep)
        for d in (os.path.join(home, ".cargo", "bin"), "/opt/homebrew/bin", "/usr/local/bin", os.path.join(home, "go", "bin")):
            if os.path.isdir(d) and d not in path:
                path.append(d)
        env["PATH"] = os.pathsep.join(p for p in path if p)
        self.env = gate_budget(env)
        pre = os.path.join(wt, "scripts", "disk-preflight.sh")
        if os.path.exists(pre):
            self.step("disk-preflight", ["bash", pre], Unavailable, timeout=300)
        self.step("pnpm-install", ["pnpm", "install", "--frozen-lockfile"], Unavailable, timeout=1200)

    def verify_head(self):
        head = self.git("rev-parse", "HEAD").stdout.strip()
        if head != self.a.sha:
            raise Unavailable("HEAD is %s, not the candidate %s" % (head[:11], self.a.sha[:11]))
        st = self.git("status", "--porcelain", "--untracked-files=no")
        if st.returncode != 0 or st.stdout.strip():
            raise Unavailable("the checkout of %s is not clean" % self.a.sha[:11])

    def prepare_local(self):
        self.root = os.path.abspath(self.a.root)
        self.verify_head()
        self.env = scrubbed_env()
        for k in ("CARGO_BUILD_JOBS", "RUST_TEST_THREADS"):  # lane-merge.sh gate_budget exported them
            if k in os.environ:
                self.env[k] = os.environ[k]
        if "RUST_TEST_THREADS" not in self.env:
            gate_budget(self.env)

    def build_units(self):
        """Build every test binary in scope with one cargo pass whose runner only records each binary."""
        a = self.a
        exc = Unavailable if a.remote else BuildRed
        meta = json.loads(subprocess.check_output(["cargo", "metadata", "--format-version", "1", "--no-deps"],
                                                  cwd=self.root, env=self.env, stdin=subprocess.DEVNULL))
        members = set(meta["workspace_members"])
        pk = {p["name"]: p for p in meta["packages"] if p["id"] in members}
        crates = sorted(pk) if a.workspace else a.crates
        missing = [c for c in crates if c not in pk]
        if missing:
            raise exc("crates not in the workspace: " + " ".join(missing))
        t0 = time.time()
        if "goat2-host" in crates and "goat2-screen-cell" in pk:
            self.step("build-screen-cell", ["cargo", "build", "-q", "-p", "goat2-screen-cell"], exc)
        if "goat2-parity" in crates and "goat2-host" in pk:
            self.step("build-host-bins", ["cargo", "build", "-q", "-p", "goat2-host", "--bins"], exc)
        triple = None
        vv = subprocess.check_output(["rustc", "-vV"], cwd=self.root, env=self.env, universal_newlines=True)
        for line in vv.splitlines():
            if line.startswith("host: "):
                triple = line[6:].strip()
        if not triple:
            raise exc("rustc -vV printed no host triple")
        recdir = os.path.join(self.tmp, "rec")
        os.makedirs(recdir, mode=0o700)
        script = os.path.abspath(__file__)
        if " " in script or " " in recdir or " " in sys.executable:
            raise exc("the shard tool path holds a space; cargo splits the runner on spaces")
        env = dict(self.env)
        env["CARGO_TARGET_%s_RUNNER" % triple.upper().replace("-", "_").replace(".", "_")] = \
            "%s %s record %s" % (sys.executable, script, recdir)
        sel = ["--workspace"] if a.workspace else [x for c in crates for x in ("-p", c)]
        # --tests = lib, bins and integration tests (every target with test = true); doc tests are units of their
        # own below, examples are compiled by the gate's cargo check --all-targets.
        argv = ["cargo", "test", "--locked", "--no-fail-fast", "--tests", "--message-format=json-render-diagnostics"]
        argv += sel + (["--"] + a.test_args if a.test_args else [])
        logp = os.path.join(self.tmp, "prep-cargo-test-build.log")
        jsonp = os.path.join(self.tmp, "cargo-test-build.json")
        with open(logp, "wb") as log, open(jsonp, "wb") as js:
            with self.lock:
                if self.stopped.is_set():
                    raise Unavailable("told to stop")
                p = subprocess.Popen(argv, cwd=self.root, env=env, stdin=subprocess.DEVNULL, stdout=js, stderr=log,
                                     start_new_session=True)
                self.children.add(p)
            rc = self.wait(p)
        if self.stopped.is_set():
            raise Unavailable("told to stop")
        if rc != 0:
            with open(logp, "rb") as f:
                raise exc("cargo test (build) failed, exit %s\n%s" % (rc, f.read()[-8000:].decode("utf-8", "replace")))
        build_secs = time.time() - t0
        artifacts = {}
        with open(jsonp) as f:
            for line in f:
                try:
                    m = json.loads(line)
                except ValueError:
                    continue
                if m.get("reason") == "compiler-artifact" and m.get("executable") and m.get("profile", {}).get("test"):
                    pkg_dir = os.path.dirname(m["manifest_path"])
                    name = next((n for n, p in pk.items() if os.path.dirname(p["manifest_path"]) == pkg_dir), None)
                    kind = m["target"]["kind"][0]
                    kind = "lib" if kind in ("lib", "rlib", "dylib", "proc-macro", "cdylib", "staticlib") else kind
                    artifacts[os.path.realpath(m["executable"])] = "%s:%s:%s" % (name, kind, m["target"]["name"])
        base = scrubbed_env(self.env)
        for fn in sorted(os.listdir(recdir)):
            with open(os.path.join(recdir, fn)) as f:
                rec = json.load(f)
            key = artifacts.get(os.path.realpath(rec["exe"]))
            if key is None:
                raise exc("cargo ran a test binary the build did not report: " + os.path.basename(rec["exe"]))
            # Only what cargo itself adds (CARGO_*, the dylib path, [env] config) is kept; never printed.
            extra = {k: v for k, v in rec["env"].items() if base.get(k) != v and not k.endswith("_RUNNER")}
            self.units[key] = {"kind": "bin", "exe": rec["exe"], "args": rec["args"], "cwd": rec["cwd"], "extra": extra}
        shutil.rmtree(recdir, ignore_errors=True)
        if len(self.units) != len(artifacts):
            raise exc("cargo built %d test binaries but ran %d" % (len(artifacts), len(self.units)))
        # Doc tests: one unit, one cargo call with the same package selection as the build above. A cargo call per
        # crate (-p X --doc) resolves features for that crate alone and rebuilds dependencies: measured 25-50 s per
        # crate on macbookpro2 (460 s for 26 crates), against seconds for the whole selection at once.
        if any(t.get("doctest") and "lib" in t["kind"] for c in crates for t in pk[c]["targets"]):
            self.units["*:doc:all"] = {"kind": "doc", "sel": sel}
        return build_secs

    # -- running

    def run_unit(self, key, extra_args, tag):
        u = self.units[key]
        safe = re.sub(r"[^A-Za-z0-9_.-]", "_", key)
        logp = os.path.join(self.tmp, "logs", "%s%s.log" % (safe, tag))
        os.makedirs(os.path.dirname(logp), exist_ok=True)
        t = time.time()
        with open(logp, "wb") as log:
            if u["kind"] == "doc":
                argv = ["cargo", "test", "--locked", "--no-fail-fast", "--doc"] + u["sel"]
                targs = list(self.a.test_args) + extra_args
                if targs:
                    argv += ["--"] + targs
                with self.cargo_lock:  # one cargo at a time in this checkout (cargo locks the build folder)
                    rc = self.wait(self.popen(argv, log), self.a.unit_timeout)
            else:
                env = dict(self.env)
                env.update(u["extra"])
                rc = self.wait(self.popen([u["exe"]] + u["args"] + extra_args, log, cwd=u["cwd"], env=env),
                               self.a.unit_timeout)
        secs = time.time() - t
        with open(logp, "rb") as f:
            data = f.read()
        text = data.decode("utf-8", "replace")
        if rc is None:
            ok, failed, why = False, sorted(set(FAILED_RE.findall(text))), "timed out after %d s" % self.a.unit_timeout
        else:
            ok, failed, why = judge(rc, text)
        return ok, failed, why, secs, cap_log(data), rc

    def handle(self, cmd):
        key = cmd["key"]
        fault = self.fault
        try:
            if cmd["cmd"] == "run":
                if "die" in fault:
                    os._exit(1)
                if "slow" in fault:
                    time.sleep(3)
                ok, failed, why, secs, log, rc = self.run_unit(key, [], "")
                if "red" in fault:
                    ok, why = False, "test fault: reported red"
                if "green" in fault:
                    ok, failed, why = True, [], ""
                text = log.decode("utf-8", "replace")
                # complete: one test harness ran to its end and failed only in the tests it names (exit 0 or libtest's
                # 101, exactly one result line whose failure count equals the named failures). Only then may a later
                # run count it green when exactly those tests are skipped. The doc-test unit runs one harness per
                # crate and can fail to compile a doc test, so it never qualifies: it reruns.
                results = RESULT_RE.findall(text)
                complete = (self.units[key]["kind"] != "doc" and rc in (0, 101) and len(results) == 1
                            and int(results[0][2]) == len(failed) and not why.startswith("timed out"))
                self.emit({"ev": "result", "key": key, "ok": ok, "failed": failed, "why": why, "secs": round(secs, 2),
                           "complete": complete, "log": base64.b64encode(log).decode()})
            elif cmd["cmd"] == "rerun":
                tests = list(cmd.get("tests") or [])
                passes, logs = 0, []
                for i in range(cmd.get("times", 3)):
                    # libtest takes one name with --exact: each failing test runs on its own, and each must run
                    # (at least one passed test) and pass; no names (a crash, a timeout) reruns the whole binary.
                    green = True
                    for j, t in enumerate(tests or [None]):
                        extra = ["--exact", t] if t else []
                        ok, failed, why, secs, log, _ = self.run_unit(key, extra, ".rerun%d.%d" % (i + 1, j + 1))
                        passed = sum(int(m[1]) for m in RESULT_RE.findall(log.decode("utf-8", "replace")))
                        if not ok or (t and passed < 1):
                            green = False
                        logs.append(base64.b64encode(log).decode())
                    passes += 1 if green else 0
                self.emit({"ev": "rerun", "key": key, "passes": passes, "times": cmd.get("times", 3), "logs": logs})
        except Exception as e:  # an internal error on one unit: the orchestrator treats it as infrastructure
            self.emit({"ev": "error", "key": key, "why": "%s: %s" % (type(e).__name__, e)})

    def read_commands(self):
        """stdin, from the start: a quit or a closed link (the desk exited, the ssh link dropped) stops the worker
        at once, also in the middle of its preparation; every child process group is killed."""
        for line in sys.stdin:
            try:
                cmd = json.loads(line)
            except ValueError:
                continue
            if cmd.get("cmd") == "quit":
                break
            self.cmds.put(cmd)
        self.stopped.set()
        self.reap_all()
        self.cmds.put(None)

    def main(self):
        a = self.a
        host = short_host()
        if host in REFUSE_HOSTS and not os.environ.get("GOAT2_MERGE_SHARD_ALLOW_THIS_HOST"):
            self.emit({"ev": "unavailable", "why": "%s is the owner's daily machine: no load runs there" % host})
            return 0
        # scripts/test-shard-gate.sh only: a fake shard host that misbehaves (never honoured outside the fixture)
        self.fault = os.environ.get("GOAT2_SHARD_TEST_FAULT", "") if os.environ.get("GOAT2_MERGE_SHARD_ALLOW_THIS_HOST") else ""
        nofile = raise_open_files()
        self.tmp = tempfile.mkdtemp(prefix="goat2-shard-%s-" % a.id)
        os.chmod(self.tmp, 0o700)
        # Before any work: the orchestrator drops a host of another OS or a stale tool at once, before it builds.
        self.emit({"ev": "hello", "host": host, "os": platform.system()})
        threading.Thread(target=self.read_commands, daemon=True).start()

        def on_signal(signum, frame):
            self.reap_all()
            self.cleanup()
            os._exit(143)
        signal.signal(signal.SIGTERM, on_signal)
        signal.signal(signal.SIGHUP, on_signal)
        try:
            t = time.time()
            if a.remote:
                self.prepare_remote()
            else:
                self.prepare_local()
            prep = time.time() - t
            build = self.build_units()
            listed = sorted(self.units) + (["aa:test:phantom"] if "extra-unit" in self.fault else [])
            self.emit({"ev": "ready", "host": host, "os": platform.system(), "sha": a.sha, "slots": a.slots,
                       "units": listed, "prep_secs": round(prep, 1), "build_secs": round(build, 1),
                       "nofile": nofile})
        except Unavailable as e:
            if not self.stopped.is_set():
                self.emit({"ev": "unavailable", "why": str(e)})
            self.reap_all()
            self.cleanup()
            return 0
        except BuildRed as e:
            if not self.stopped.is_set():
                self.emit({"ev": "build_red", "why": str(e)})
            self.reap_all()
            self.cleanup()
            return 0
        while True:
            cmd = self.cmds.get()
            if cmd is None:
                break
            threading.Thread(target=self.handle, args=(cmd,), daemon=True).start()
        self.reap_all()
        self.cleanup()
        return 0

    def cleanup(self):
        if self.tmp:
            shutil.rmtree(self.tmp, ignore_errors=True)
            self.tmp = None
        if self.shard_lock:
            shutil.rmtree(self.shard_lock, ignore_errors=True)
            self.shard_lock = None
        if self.a.remote and os.path.basename(__file__).startswith("shard_gate-"):
            try:
                os.unlink(os.path.abspath(__file__))
            except OSError:
                pass


def cmd_worker(a):
    return Worker(a).main()


# ------------------------------------------------------------------------------------------------- orchestrator

class Conn:
    """One worker: the desk's own (a child process) or a shard host's (through ssh)."""

    def __init__(self, name, argv, events, stdin_file=None, env=None):
        self.name = name
        self.slots = 1
        self.busy = set()
        self.ready = False
        self.dead = False
        self.units = None
        self.local = stdin_file is None and name == "local"
        self.started = time.time()
        self.ready_at = None
        self.p = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                                  universal_newlines=True, bufsize=1, start_new_session=True, env=env)
        self.err = []
        threading.Thread(target=self._read, args=(events,), daemon=True).start()
        threading.Thread(target=self._read_err, daemon=True).start()

    def _read(self, events):
        for line in self.p.stdout:
            if line.startswith(PROTO):
                try:
                    events.put((self, json.loads(line[len(PROTO):])))
                except ValueError:
                    pass
        events.put((self, {"ev": "eof"}))

    def _read_err(self):
        for line in self.p.stderr:
            self.err.append(line.rstrip("\n"))
            del self.err[:-40]

    def send(self, obj):
        try:
            self.p.stdin.write(json.dumps(obj) + "\n")
            self.p.stdin.flush()
            return True
        except (BrokenPipeError, ValueError, OSError):
            return False

    def close(self, grace=20):
        try:
            self.send({"cmd": "quit"})
            self.p.stdin.close()
        except Exception:
            pass
        try:
            self.p.wait(timeout=grace)
        except subprocess.TimeoutExpired:
            try:
                os.killpg(self.p.pid, signal.SIGTERM)
                self.p.wait(timeout=10)
            except Exception:
                try:
                    os.killpg(self.p.pid, signal.SIGKILL)
                except Exception:
                    pass


def ssh_base(host):
    return ["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15",
            "-o", "ServerAliveCountMax=8", host]


class Startup:
    """Processes started while bringing remote workers up (git push, the tool upload): reaped on shutdown, and no
    worker is registered once shutdown began."""

    def __init__(self):
        self.lock = threading.Lock()
        self.procs = set()
        self.stopping = False
        self.pushed = []      # (host, ref) the candidate was pushed to; the ref is deleted at the end

    def run(self, argv, timeout, stdin=subprocess.DEVNULL, cwd=None, env=None):
        with self.lock:
            if self.stopping:
                raise RuntimeError("shutting down")
            p = subprocess.Popen(argv, stdin=stdin, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd, env=env,
                                 universal_newlines=True, start_new_session=True)
            self.procs.add(p)
        try:
            _, err = p.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            kill_group(p)
            _, err = p.communicate()
        finally:
            with self.lock:
                self.procs.discard(p)
        return p.returncode, err or ""

    def stop(self):
        with self.lock:
            self.stopping = True
            procs = list(self.procs)
        for p in procs:
            kill_group(p)

    def remove_refs(self, root):
        """Delete the candidate ref this run pushed into each shard host's repository (best effort, in parallel)."""
        def rm(host, ref):
            try:
                subprocess.run(["git", "push", "-q", "--no-verify", "%s:Developer/goat2" % host, ":" + ref], cwd=root,
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                               timeout=30, env=dict(os.environ, GIT_SSH_COMMAND=" ".join(ssh_base("")[:-1])))
            except Exception:
                pass
        ths = [threading.Thread(target=rm, args=hr, daemon=True) for hr in self.pushed]
        for th in ths:
            th.start()
        for th in ths:
            th.join(timeout=35)


def kill_group(p):
    try:
        os.killpg(p.pid, signal.SIGTERM)
        try:
            p.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def start_remote(host, a, run_id, events, out, startup):
    """Push the candidate into the host's ~/Developer/goat2, upload this tool, start its worker over ssh."""
    desk = short_host()
    ref = "refs/goat2-shard/%s" % re.sub(r"[^A-Za-z0-9_.-]", "_", desk)
    rc, err = startup.run(["git", "push", "-q", "--force", "--no-verify", "%s:Developer/goat2" % host,
                           "%s:%s" % (a.sha, ref)], 600, cwd=a.root,
                          env=dict(os.environ, GIT_SSH_COMMAND=" ".join(ssh_base("")[:-1])))
    if rc != 0:
        if startup.stopping:
            return None
        out("shard %s: skipped, could not push the candidate there: %s" % (host, err.strip()[-300:]))
        return None
    with startup.lock:
        startup.pushed.append((host, ref))
    remote_tool = "~/.cache/goat2/scratch/shard/shard_gate-%s.py" % run_id
    with open(os.path.abspath(__file__), "rb") as f:
        rc, err = startup.run(ssh_base(host) + ["mkdir -p ~/.cache/goat2/scratch/shard && cat > %s" % remote_tool],
                              120, stdin=f)
    if rc != 0:
        if startup.stopping:
            return None
        out("shard %s: skipped, could not upload the shard tool: %s" % (host, err.strip()[-300:]))
        return None
    inner = ["python3", remote_tool, "worker", "--remote", "--id", run_id, "--sha", a.sha,
             "--slots", str(a.remote_slots or 0), "--unit-timeout", str(a.unit_timeout), "--load-wait",
             str(a.load_wait)]
    inner += ["--workspace"] if a.workspace else [x for c in a.crates for x in ("--crate", c)]
    inner += ["--"] + a.test_args
    # The host's own login shell gives its PATH (cargo, pnpm, kache); ~ expands there. zsh on the Macs, bash on Linux
    # (where the worker then reports its OS and is dropped).
    cmd = 'exec "${SHELL:-/bin/sh}" -lc ' + shlex.quote(" ".join(shlex.quote(x) if not x.startswith("~/") else x for x in inner))
    with startup.lock:
        if not startup.stopping:
            return Conn(host, ssh_base(host) + [cmd], events, stdin_file=False)
    # shutdown began between the upload and the start: remove the uploaded copy (the worker would have removed it)
    try:
        subprocess.run(ssh_base(host) + ["rm -f %s" % remote_tool], stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                       stderr=subprocess.DEVNULL, timeout=20)
    except Exception:
        pass
    return None


def weights_path():
    """Measured seconds per test binary on this machine (heaviest first next time); fixtures point it elsewhere."""
    return os.environ.get("GOAT2_MERGE_SHARD_WEIGHTS") or os.path.expanduser("~/.cache/goat2/shard-weights.json")


def load_weights(paths):
    w = {}
    for p in paths:
        try:
            with open(p) as f:
                w.update(json.load(f))
        except (OSError, ValueError):
            pass
    return w


class ResultCache:
    """Per-binary results of earlier runs on this machine, keyed by the hash of the candidate's Rust inputs (every
    path outside lane-merge.sh's RUST_FREE; --cache-key). A run on the same Rust inputs keeps a binary's earlier
    result: a green one when the skip list then was a subset of today's (skipping more tests cannot make it red), a
    red one that ran to its end when every failing test is now skipped (it counts green, nothing reruns). Written
    after every result, so a round that is stopped (to add a skip, or because goat2 moved) resumes where it was."""

    def __init__(self, directory, key, skips, selection):
        # Results are kept per package selection too: the doc-test unit runs the selection's doc tests, and cargo's
        # feature unification can build a binary differently for another selection.
        self.skips = set(skips)
        self.path = os.path.join(directory, "units-%s.json" % key) if directory and key else None
        self.selection = selection
        self.data = {"by_selection": {}}
        if self.path:
            try:
                os.makedirs(directory, exist_ok=True)
            except OSError:
                self.path = None   # no place to keep results: this run keeps nothing and reuses nothing
        if self.path:
            try:
                with open(self.path) as f:
                    loaded = json.load(f)
                if isinstance(loaded.get("by_selection"), dict):
                    self.data = loaded
            except (OSError, ValueError, AttributeError):
                pass
        self.mine = self.data["by_selection"].setdefault(selection, {"list": [], "results": {}})

    def listing(self):
        return self.mine["list"] if self.path else []

    def set_listing(self, units):
        if self.path:
            self.mine["list"] = sorted(units)
            self.save()

    def covered(self, name):
        return any(s in name for s in self.skips)   # libtest --skip is a substring match

    def valid(self, key):
        e = self.mine["results"].get(key) if self.path else None
        if not e or not set(e.get("skips", [])) <= self.skips:
            return None
        if e["ok"]:
            return dict(e, why=e.get("why") or "")
        if e.get("complete") and e.get("failed") and all(self.covered(f) for f in e["failed"]):
            return dict(e, ok=True, why="red earlier only in tests now skipped (%s)" % ", ".join(e["failed"][:5]))
        return None

    def put(self, key, ok, failed, why, secs, complete, flake=False):
        if not self.path:
            return
        self.mine["results"][key] = {"ok": ok, "failed": failed, "why": why, "secs": secs, "complete": complete,
                                   "flake": flake, "skips": sorted(self.skips)}
        self.save()

    def save(self):
        if not self.path:
            return
        tmp = self.path + ".%d.tmp" % os.getpid()
        try:
            with open(tmp, "w") as f:
                json.dump(self.data, f)
            os.replace(tmp, self.path)
        except OSError:
            try:
                os.unlink(tmp)
            except OSError:
                pass


def test_skips(test_args):
    return [test_args[i + 1] for i, x in enumerate(test_args[:-1]) if x == "--skip"]


def cmd_run(a):
    t0 = time.time()
    os.makedirs(a.out, exist_ok=True)
    out_lock = threading.Lock()

    def out(msg):
        with out_lock:
            print("[%4ds] %s" % (time.time() - t0, msg), flush=True)

    run_id = "%s-%d" % (a.sha[:12], os.getpid())
    events = queue.Queue()
    conns = []
    hosts = [h for h in a.hosts.split(",") if h]
    local_slots = default_slots()
    remotes = []
    for h in hosts:
        if h == "local" or h.startswith("local:"):
            if ":" in h:
                local_slots = max(1, int(h.split(":", 1)[1]))
        else:
            remotes.append(h)
    if a.slots:
        local_slots = a.slots
    desk_os = platform.system()
    selection = "workspace" if a.workspace else ",".join(sorted(set(a.crates)))
    cache = ResultCache(a.cache_dir, a.cache_key, test_skips(a.test_args), selection)
    known_units = cache.listing()
    if known_units and all(cache.valid(k) for k in known_units):
        # Every binary of this selection passed before on the same Rust inputs (or failed only in tests now
        # skipped): nothing to build or run.
        with open(os.path.join(a.out, "summary.tsv"), "w") as f:
            for k in sorted(known_units):
                e = cache.valid(k)
                f.write("ok\t%.1f\tcache\t%s\t%s\n" % (e.get("secs", 0.0), k, e["why"]))
        for k in sorted(known_units):
            if not cache.mine["results"][k]["ok"]:
                out("resume: %s counts green: %s" % (k, cache.valid(k)["why"]))
        out("resume: all %d test binaries passed before on the same Rust inputs (key %s); nothing reruns"
            % (len(known_units), a.cache_key))
        out("shard verdict: GREEN (%d units, all from earlier runs); logs in %s" % (len(known_units), a.out))
        return 0

    stopping = {"flag": False}
    startup = Startup()
    starters = []

    def shutdown(signum=None, frame=None):
        if stopping["flag"]:
            return
        stopping["flag"] = True
        startup.stop()        # kills a push or upload still running; no worker registers after this
        for th in starters:
            th.join(timeout=15)
        for c in conns:
            c.close(grace=5)
        startup.remove_refs(a.root)
        if signum is not None:
            out("shard: stopped by signal %d; every worker was told to quit and reaped" % signum)
            os._exit(143)
    signal.signal(signal.SIGTERM, shutdown)
    signal.signal(signal.SIGINT, shutdown)

    for h in remotes:
        if h.startswith("test-remote") and os.environ.get("GOAT2_MERGE_SHARD_ALLOW_THIS_HOST"):
            # scripts/test-shard-gate.sh: a worker on this machine that the orchestrator treats as a shard host;
            # "test-remote-<faults>" (extra-unit, slow, red, die joined by +) makes it misbehave.
            faults = h[len("test-remote"):].lstrip("-").replace("+", ",")
            argv = [sys.executable, os.path.abspath(__file__), "worker", "--id", run_id + "-t", "--sha", a.sha,
                    "--root", a.root, "--slots", "1", "--unit-timeout", str(a.unit_timeout)]
            argv += ["--workspace"] if a.workspace else [x for c in a.crates for x in ("--crate", c)]
            argv += ["--"] + a.test_args
            conns.append(Conn(h, argv, events, stdin_file=False, env=dict(os.environ, GOAT2_SHARD_TEST_FAULT=faults)))
            continue
        def go(h=h):
            try:
                c = start_remote(h, a, run_id, events, out, startup)
                if c is not None:
                    conns.append(c)
            except Exception as e:
                if not startup.stopping:
                    out("shard %s: skipped, %s: %s" % (h, type(e).__name__, e))
        th = threading.Thread(target=go, daemon=True)
        th.start()
        starters.append(th)

    weights = load_weights([os.path.join(os.path.dirname(os.path.abspath(__file__)), "shard-weights.json"),
                            weights_path()])
    local = None
    units = None          # the authoritative unit list (the desk's)
    pending = []          # keys waiting for a slot, heaviest last (pop from the end)
    done = {}             # key -> result dict (the counting one)
    remote_red = set()    # keys red on a shard host, queued again for the desk
    owner = {}            # key -> conn running it
    rerun_max = int(os.environ.get("GOAT2_MERGE_SHARD_RERUN_MAX", "6") or 6)
    reruns = {"started": False, "queue": [], "active": None, "results": {}}
    kept = []             # keys counted from earlier runs (ResultCache)
    persisted = set()     # keys whose result this run wrote to the cache
    host_secs = {}
    build_red = None

    def order(keys):
        return sorted(keys, key=lambda k: (weights.get(k, 5.0), k))

    def write_log(c, key, b64, tag=""):
        d = os.path.join(a.out, re.sub(r"[^A-Za-z0-9_.-]", "_", c.name))
        os.makedirs(d, exist_ok=True)
        p = os.path.join(d, re.sub(r"[^A-Za-z0-9_.-]", "_", key) + tag + ".log")
        with open(p, "wb") as f:
            f.write(base64.b64decode(b64))
        return p

    def apply_cache():
        """Take every waiting binary with a valid earlier result off the queue: it counts as it was."""
        for k in list(pending):
            e = cache.valid(k)
            if e is None:
                continue
            pending.remove(k)
            done[k] = {"ok": True, "failed": e.get("failed", []), "why": e["why"], "secs": e.get("secs", 0.0),
                       "host": "cache", "log": None}
            kept.append(k)
            if e["why"]:
                out("resume: %s counts green: %s" % (k, e["why"]))

    def dispatch():
        live = [c for c in conns if c.ready and not c.dead]
        progress = True
        while pending and progress:
            progress = False
            for c in sorted(live, key=lambda c: (len(c.busy) / max(1, c.slots), not c.local)):
                if not pending:
                    break
                if len(c.busy) >= c.slots:
                    continue
                # a unit that went red on a shard host runs again on the desk only
                idx = None
                for i in range(len(pending) - 1, -1, -1):
                    k = pending[i]
                    if (c.local or k not in remote_red) and (units is None or k in c.units):
                        idx = i
                        break
                if idx is None:
                    continue
                k = pending.pop(idx)
                if c.send({"cmd": "run", "key": k}):
                    c.busy.add(k)
                    owner[k] = c
                    progress = True
                else:
                    pending.append(k)
                    c.dead = True

    def drop(c, why):
        if c.dead and not c.busy:
            return
        c.dead = True
        # tell it to quit and close the link, so the host stops building or testing for this round at once
        threading.Thread(target=c.close, kwargs={"grace": 10}, daemon=True).start()
        back = list(c.busy)
        c.busy.clear()
        for k in back:
            owner.pop(k, None)
            pending.append(k)
        pending.sort(key=lambda k: (weights.get(k, 5.0), k))
        out("shard %s: dropped (%s)%s" % (c.name, why, "; %d units go back to the queue" % len(back) if back else ""))

    go_started = False
    finished = False
    last_progress = time.time()
    while not finished:
        if units is not None and time.time() - last_progress >= 60:
            last_progress = time.time()
            out("shard progress: %d of %d units done, %d running, %d waiting; hosts %s" % (
                len(set(done) & units), len(units), len(owner), len(pending),
                ", ".join("%s %d/%d" % (o.name, len(o.busy), o.slots) for o in conns if o.ready and not o.dead)))
        if not go_started and (not a.go_file or os.path.exists(a.go_file)):
            go_started = True
            argv = [sys.executable, os.path.abspath(__file__), "worker", "--id", run_id, "--sha", a.sha,
                    "--root", a.root, "--slots", str(local_slots), "--unit-timeout", str(a.unit_timeout)]
            argv += ["--workspace"] if a.workspace else [x for c in a.crates for x in ("--crate", c)]
            argv += ["--"] + a.test_args
            local = Conn("local", argv, events)
            conns.append(local)
            out("shard local: building the test binaries on the desk (%d slots)" % local_slots)
        try:
            c, ev = events.get(timeout=1.0)
        except queue.Empty:
            if a.go_file and not go_started and os.path.exists(os.path.join(os.path.dirname(a.go_file), "stop")):
                out("shard: the gate stopped before the long stage")
                break
            continue
        kind = ev.get("ev")
        if c.dead and kind != "eof":
            continue  # a dropped host is out of this round: nothing it sends afterwards counts
        if kind == "hello":
            if ev["os"] != desk_os:
                c.send({"cmd": "quit"})
                drop(c, "%s host for a %s desk: cfg(target_os) gives a different test set" % (ev["os"], desk_os))
        elif kind == "note":
            out("shard %s: %s" % (c.name, ev["msg"]))
        elif kind == "unavailable":
            out("shard %s: unavailable: %s" % (c.name, ev["why"].strip().splitlines()[0][:300]))
            c.dead = True
            if c.local:
                out("shard: the desk itself is unavailable: " + ev["why"][-2000:])
                shutdown()
                return 6
        elif kind == "build_red":
            # Only the desk's build counts; a shard host's build failure only drops that host.
            if c.local:
                build_red = ev["why"]
                out("shard local: the test binaries do not build on the desk:\n" + ev["why"][-6000:])
                finished = True
            else:
                drop(c, "its build failed: " + ev["why"].splitlines()[0][:200])
        elif kind == "ready":
            c.ready_at = time.time()
            if ev["sha"] != a.sha:
                drop(c, "it reports %s, not the candidate" % ev["sha"][:11])
                continue
            if ev["os"] != desk_os:
                drop(c, "%s host for a %s desk: cfg(target_os) gives a different test set" % (ev["os"], desk_os))
                continue
            c.units = set(ev["units"])
            c.slots = ev["slots"] if c.local else (ev["slots"] or 1)
            out("shard %s: ready after %d s (prep %d s, build %d s): %d units, %d slots, open-file limit %s" % (
                c.name, c.ready_at - c.started, ev["prep_secs"], ev["build_secs"], len(c.units), c.slots,
                ev.get("nofile", "?")))
            if c.local:
                units = set(c.units)
                # results of a host whose unit list differs from the desk's do not count
                for o in conns:
                    if o is not c and o.units is not None and o.units != units:
                        drop(o, "its unit list differs from the desk's (%d vs %d)" % (len(o.units), len(units)))
                for k, r in list(done.items()):
                    src = next((o for o in conns if o.name == r["host"]), None)
                    if r["host"] != "local" and (src is None or src.units != units):
                        del done[k]
                known = set(done) | set(owner) | set(pending)
                pending.extend(k for k in units - known)
                pending[:] = [k for k in pending if k in units]
                pending.sort(key=lambda k: (weights.get(k, 5.0), k))
                apply_cache()
                cache.set_listing(units)
                # Results that arrived before the desk's unit list was known are written only now, and only from
                # hosts whose list matched it (the others were dropped above and their results removed).
                for k, r in done.items():
                    if r["host"] != "cache" and k not in persisted:
                        cache.put(k, r["ok"], r["failed"], r["why"], r["secs"], r.get("complete", False))
                        persisted.add(k)
                if kept:
                    out("resume: %d of %d test binaries kept from earlier runs on the same Rust inputs (key %s)"
                        % (len(set(kept) & units), len(units), a.cache_key))
            elif units is None and not pending and not done:
                pending.extend(order(c.units))
                apply_cache()
            elif units is None and c.units != set(pending) | set(done) | set(owner):
                drop(c, "its unit list differs from the first shard host's")
                continue
            elif units is not None and c.units != units:
                drop(c, "its unit list differs from the desk's (%d vs %d)" % (len(c.units), len(units)))
                continue
            c.ready = True
        elif kind == "result":
            k = ev["key"]
            c.busy.discard(k)
            if owner.get(k) is not c:
                continue  # not the run this unit is waiting for (requeued meanwhile): never counts
            owner.pop(k, None)
            p = write_log(c, k, ev["log"])
            host_secs[c.name] = host_secs.get(c.name, 0.0) + ev["secs"]
            if not ev["ok"] and not c.local:
                out("shard %s: RED %s (%s); running it again on the desk" % (c.name, k, ev["why"]))
                remote_red.add(k)
                pending.append(k)
            else:
                done[k] = {"ok": ev["ok"], "failed": ev["failed"], "why": ev["why"], "secs": ev["secs"],
                           "host": c.name, "log": p, "complete": ev.get("complete", False)}
                if units is not None:
                    cache.put(k, ev["ok"], ev["failed"], ev["why"], ev["secs"], ev.get("complete", False))
                    persisted.add(k)
                if not ev["ok"]:
                    out("shard %s: RED %s (%s)%s" % (c.name, k, ev["why"],
                        ": " + ", ".join(ev["failed"][:5]) if ev["failed"] else ""))
        elif kind == "rerun":
            for i, b in enumerate(ev["logs"]):
                write_log(c, ev["key"], b, ".rerun%d" % (i + 1))
            reruns["results"][ev["key"]] = ev
            reruns["active"] = None
            out("shard: isolated reruns of %s: %d of %d green" % (ev["key"], ev["passes"], ev["times"]))
        elif kind == "error":
            out("shard %s: internal error on %s: %s" % (c.name, ev.get("key"), ev["why"]))
            if c.local:
                shutdown()
                return 6
            drop(c, "internal error")
        elif kind == "eof":
            if c.local and not finished:
                out("shard local: the desk's worker exited early: " + " | ".join(c.err[-5:]))
                shutdown()
                return 6
            drop(c, "its link closed" + (": " + " | ".join(c.err[-3:]) if c.err else ""))

        if units is not None and not pending and not owner and set(done) >= units:
            # Every red binary (up to GOAT2_MERGE_SHARD_RERUN_MAX) is retried alone, one at a time, on the desk with
            # nothing else running: three greens make it a flake, never a restarted round.
            reds = sorted(k for k in units if not done[k]["ok"])
            if not reruns["started"]:
                reruns["started"] = True
                if len(reds) > rerun_max:
                    out("shard: %d red test binaries, more than %d: no isolated reruns (a real breakage)"
                        % (len(reds), rerun_max))
                else:
                    reruns["queue"] = list(reds)
            if reruns["active"] is None and reruns["queue"]:
                if local is None or local.dead:
                    shutdown()
                    return 6
                k = reruns["queue"].pop(0)
                # Named tests rerun alone only when the red proved its failures are exactly those (one complete
                # harness, see the worker's "complete"); anything else (the doc-test unit, a crash, a doc test that
                # does not compile next to a named failure) reruns the whole unit each time.
                tests = done[k]["failed"] if done[k].get("complete") else []
                out("shard: red %s%s: rerunning it alone 3 times on the desk" % (
                    k, " (%s)" % ", ".join(tests[:5]) if tests else ""))
                reruns["active"] = k
                if not local.send({"cmd": "rerun", "key": k, "tests": tests, "times": 3}):
                    shutdown()
                    return 6
                continue
            if reruns["active"] is not None:
                continue
            finished = True
        dispatch()

    shutdown()
    for th in starters:
        th.join(timeout=1)
    wall = time.time() - t0
    if build_red is not None:
        out("shard verdict: RED (the candidate's test binaries do not build)")
        return 1
    if units is None:
        out("shard verdict: COULD NOT RUN (the desk never got ready)")
        return 6
    reds = sorted(k for k in units if not done[k]["ok"])
    flakes = []
    for k in list(reds):
        rr = reruns["results"].get(k)
        if rr and rr["passes"] == rr["times"]:
            flakes.append(k)
            reds.remove(k)
            r = done[k]
            cache.put(k, True, r["failed"], "flake: failed once, passed 3 isolated reruns", r["secs"],
                      r.get("complete", False), flake=True)
    # per-unit summary, one line each: verdict, seconds, host, unit, failing tests
    with open(os.path.join(a.out, "summary.tsv"), "w") as f:
        for k in sorted(units):
            r = done[k]
            f.write("%s\t%.1f\t%s\t%s\t%s\n" % ("FLAKE" if k in flakes else "ok" if r["ok"] else "RED", r["secs"],
                                                r["host"], k, ",".join(r["failed"])))
    try:
        cache = weights_path()
        os.makedirs(os.path.dirname(cache), exist_ok=True)
        w = load_weights([cache])
        w.update({k: done[k]["secs"] for k in units})
        with open(cache, "w") as f:
            json.dump(w, f, indent=0, sort_keys=True)
    except OSError:
        pass
    per_host = {}
    for k in units:
        h = done[k]["host"]
        per_host.setdefault(h, [0, 0.0])
        per_host[h][0] += 1
        per_host[h][1] += done[k]["secs"]
    out("shard timing: wall %d s; unit time %d s in total; %s" % (
        wall, sum(done[k]["secs"] for k in units),
        ", ".join("%s %d units / %d s" % (h, n, s) for h, (n, s) in sorted(per_host.items()))))
    for k in reds:
        r = done[k]
        out("RED %s on %s (%s)%s; log %s" % (k, r["host"], r["why"],
            ": failing " + ", ".join(r["failed"][:10]) if r["failed"] else "", r["log"]))
        with open(r["log"], "rb") as f:
            tail = f.read()[-4000:].decode("utf-8", "replace")
        print("---- tail of %s ----\n%s\n---- end ----" % (k, tail), flush=True)
    for k in flakes:
        r = done[k]
        out("FLAKE (not blamed): %s%s failed once on %s and passed 3 isolated reruns; report it to a deflake lane"
            % (k, " (%s)" % ", ".join(r["failed"][:5]) if r["failed"] else "", r["host"]))
    out("shard verdict: %s (%d units%s); logs in %s" % (
        "RED" if reds else "GREEN", len(units), ", %d red" % len(reds) if reds else "", a.out))
    return 1 if reds else 0


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    sub = ap.add_subparsers(dest="cmd")
    r = sub.add_parser("run")
    r.add_argument("--sha", required=True)
    r.add_argument("--root", required=True)
    r.add_argument("--hosts", default="local")
    r.add_argument("--out", required=True)
    r.add_argument("--go-file")
    r.add_argument("--slots", type=int, default=int(os.environ.get("GOAT2_MERGE_SHARD_SLOTS", "0") or 0))
    r.add_argument("--remote-slots", type=int, default=int(os.environ.get("GOAT2_MERGE_SHARD_REMOTE_SLOTS", "0") or 0))
    r.add_argument("--unit-timeout", type=int, default=int(os.environ.get("GOAT2_MERGE_SHARD_UNIT_TIMEOUT", "1800")))
    r.add_argument("--load-wait", type=int, default=180)
    r.add_argument("--workspace", action="store_true")
    r.add_argument("--crate", dest="crates", action="append", default=[])
    r.add_argument("--cache-dir", help="per-binary results of earlier runs (lane-merge.sh GOAT2_MERGE_CACHE_DIR)")
    r.add_argument("--cache-key", help="hash of the candidate's Rust inputs (lane-merge.sh rust_key)")
    r.add_argument("test_args", nargs="*")
    w = sub.add_parser("worker")
    w.add_argument("--id", required=True)
    w.add_argument("--sha", required=True)
    w.add_argument("--root", default=".")
    w.add_argument("--remote", action="store_true")
    w.add_argument("--slots", type=int, default=0)
    w.add_argument("--unit-timeout", type=int, default=1800)
    w.add_argument("--load-wait", type=int, default=180)
    w.add_argument("--workspace", action="store_true")
    w.add_argument("--crate", dest="crates", action="append", default=[])
    w.add_argument("test_args", nargs="*")
    rc = sub.add_parser("record")
    rc.add_argument("dir")
    rc.add_argument("exe")
    rc.add_argument("args", nargs=argparse.REMAINDER)
    a = ap.parse_args()
    if a.cmd == "run":
        if not a.workspace and not a.crates:
            ap.error("run needs --workspace or at least one --crate")
        return cmd_run(a)
    if a.cmd == "worker":
        if not a.slots:
            a.slots = default_slots()
        return cmd_worker(a)
    if a.cmd == "record":
        return cmd_record(a)
    ap.print_help()
    return 2


if __name__ == "__main__":
    sys.exit(main())

