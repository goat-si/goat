// scripts/release/build-linux-host.sh: the two steps of a Linux release host with fat LTO, its memory check and its
// fallback. cargo, cargo-zigbuild, /proc and the cgroup files are fakes, so nothing is built.
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import { GOAT2_CLI_BINARIES } from "./release-types.ts";
import { GOAT2_ASIDE_ACP_BINARY, GOAT2_SANDBOX_BINARY } from "./server-archive-layout.ts";

const SCRIPT = NodePath.join(import.meta.dirname, "build-linux-host.sh");
const X64 = "x86_64-unknown-linux-gnu";
const ARM64 = "aarch64-unknown-linux-gnu";
const GIB = 1024 ** 3;
const skip = process.platform === "win32" ? "bash on POSIX" : false;

type Fakes = {
  readonly target?: string;
  readonly channel?: string;
  readonly args?: readonly string[];
  /** GiB of the machine and what is available. The second value of available is read from the second look on. */
  readonly total?: number;
  readonly available?: readonly number[];
  /** A slice above the job, in GiB. */
  readonly slice?: { readonly max: number | "max"; readonly high: number | "max"; readonly used: number | null; readonly cache: number };
  readonly noCgroup?: boolean;
  readonly committed?: "on" | "off";
  readonly env?: Record<string, string>;
  /** Shell the fake cargo runs instead of building goat2-host in the second step. */
  readonly fat?: string;
};

function run(fakes: Fakes) {
  const work = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-linux-host-"));
  try {
    const target = fakes.target ?? X64;
    const put = (path: string, text: string, mode = 0o644) => {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(work, path)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(work, path), text, { mode });
    };
    const out = "target/" + target + "/release/";
    const log = 'echo "${0##*/} $* | LTO=${CARGO_PROFILE_RELEASE_LTO:-unset}" >> "$W/calls"\nmkdir -p "' + out + '"\n';
    put("bin/cargo", "#!/bin/bash\n" + log + 'case " $* " in *" --bin goat2 "*) ;; *) echo plain > "' + out + 'goat2-host" ;; esac\n', 0o755);
    put("bin/cargo-zigbuild", "#!/bin/bash\n" + log + (fakes.fat ?? 'echo fat > "' + out + 'goat2-host"') + "\n", 0o755);
    const [first, later] = fakes.available ?? [90];
    const meminfo = (gib: number) => "MemTotal: " + (fakes.total ?? 121) * 1048576 + " kB\nMemAvailable: " + gib * 1048576 + " kB\n";
    put("proc/meminfo", meminfo(first ?? 90));
    put("later", meminfo(later ?? first ?? 90));
    // The script sleeps only while it waits for memory.
    put("bin/sleep", '#!/bin/bash\ncp "$W/later" "$W/proc/meminfo"\n[ -z "$SIGNAL" ] || { kill -s "$SIGNAL" "$PPID"; exit 130; }\nexec /bin/sleep "$1"\n', 0o755);
    if (fakes.noCgroup !== true) put("proc/self/cgroup", "0::/ci.slice/job.service\n");
    if (fakes.slice !== undefined) {
      const { max, high, used, cache } = fakes.slice;
      const bytes = (value: number | "max") => (value === "max" ? "max" : String(value * GIB)) + "\n";
      put("cgroup/ci.slice/memory.max", bytes(max));
      put("cgroup/ci.slice/memory.high", bytes(high));
      if (used !== null) put("cgroup/ci.slice/memory.current", bytes(used));
      put("cgroup/ci.slice/memory.stat", "anon 1\nfile " + cache * GIB + "\n");
      put("cgroup/ci.slice/job.service/memory.max", "max\n");
    }
    put(out + "goat2-host", "stale\n");
    put(out + "goat2-host.form", "fat 6\n");
    let script = SCRIPT;
    if (fakes.committed === "off") {
      const text = NodeFS.readFileSync(SCRIPT, "utf8");
      NodeAssert.ok(text.includes("\nFAT_LTO_HOST=on\n"));
      put("script.sh", text.replace("\nFAT_LTO_HOST=on\n", "\nFAT_LTO_HOST=off\n"));
      script = NodePath.join(work, "script.sh");
    }
    const result = NodeChild.spawnSync("bash", [script, "--target", target, "--channel", fakes.channel ?? "nightly", ...(fakes.args ?? [])], {
      cwd: work, encoding: "utf8", timeout: 60_000,
      env: {
        PATH: NodePath.join(work, "bin") + ":/usr/bin:/bin", HOME: work, W: work, GITHUB_STEP_SUMMARY: NodePath.join(work, "summary"),
        CARGO_PROFILE_RELEASE_LTO: "false", GOAT2_FAT_LTO_PROC: NodePath.join(work, "proc"), GOAT2_FAT_LTO_CGROUPS: NodePath.join(work, "cgroup"),
        GOAT2_FAT_LTO_WAIT_SECONDS: "1", GOAT2_FAT_LTO_POLL_SECONDS: "0.05", ...fakes.env,
      },
    });
    const file = (name: string) => (NodeFS.existsSync(NodePath.join(work, name)) ? NodeFS.readFileSync(NodePath.join(work, name), "utf8").trim() : null);
    return { status: result.status, out: result.stdout + result.stderr, calls: file("calls")?.split("\n") ?? [], summary: file("summary"), host: file(out + "goat2-host"), form: file(out + "goat2-host.form") };
  } finally {
    NodeFS.rmSync(work, { recursive: true, force: true });
  }
}

const HOST = " -p goat2-host --features goat2-host/semantic-onnx-dynamic";
const ONE = " --config profile.release.codegen-units=1";
const oneStep = (target: string) => "cargo zigbuild --release --locked --target " + target + ".2.28" + HOST + " -p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox | LTO=false";
const firstStep = (target: string, extra = "") => "cargo zigbuild --release --locked" + extra + " --target " + target + ".2.28" + HOST + ONE +
  " --bin goat2 -p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox --bin goat2-acp-mcp-bridge --bin aside-acp --bin goat2-screen-cell --bin goat2-sandbox-exec | LTO=thin";
const fatStep = (target: string, extra = "", flags = "") => "cargo-zigbuild rustc --release --locked" + extra + " --target " + target + ".2.28" + HOST + ONE + " --bin goat2-host -- -C lto=fat" + flags + " | LTO=thin";
const NO_OUTLINER = " -C llvm-args=-enable-machine-outliner=never";

NodeTest.test("enough memory gives a fat host in two steps on both channels, and only arm64 turns the outliner off", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    for (const [target, flags] of [[X64, ""], [ARM64, NO_OUTLINER]] as const) {
      const built = run({ channel, target });
      NodeAssert.equal(built.status, 0, built.out);
      NodeAssert.deepEqual(built.calls, [firstStep(target), fatStep(target, "", flags)]);
      NodeAssert.equal(built.host, "fat");
      NodeAssert.equal(built.form, "fat 4");
      NodeAssert.equal(built.summary, "- goat2-host for " + target + ": fat LTO, 4 bytes");
    }
  }
  NodeAssert.deepEqual(run({ args: ["--timings"] }).calls, [firstStep(X64, " --timings"), fatStep(X64, " --timings")]);
});

NodeTest.test("memory that stays short falls back on Nightly and fails on Stable", { skip }, () => {
  for (const fakes of [{ available: [47] }, { total: 15, available: [12] }, { available: [0] }] as const) {
    const nightly = run(fakes);
    NodeAssert.equal(nightly.status, 0, nightly.out);
    NodeAssert.deepEqual(nightly.calls, [oneStep(X64)], "the build of before, with the LTO setting of the job");
    NodeAssert.equal(nightly.host, "plain");
    NodeAssert.equal(nightly.form, "thin-fallback 6");
    NodeAssert.match(nightly.out, /::warning::goat2-host is built without fat LTO: only \d+ GiB of memory were available/);
    NodeAssert.match(nightly.summary ?? "", /without fat LTO, the fallback because only .*, 6 bytes$/);
    const stable = run({ ...fakes, channel: "stable" });
    NodeAssert.equal(stable.status, 1, stable.out);
    NodeAssert.deepEqual(stable.calls, []);
    NodeAssert.equal(stable.host, null, "the host of an earlier build is gone");
    NodeAssert.equal(stable.form, null);
    NodeAssert.match(stable.out, /::error::goat2-host was not built with fat LTO: .*run it again on the lidge runners.*cut a Nightly from a commit with FAT_LTO_HOST=off/);
  }
});

NodeTest.test("a machine that is too small is not waited for, a busy one is", { skip }, () => {
  const small = run({ total: 15, available: [12], env: { GOAT2_FAT_LTO_WAIT_SECONDS: "3000", GOAT2_FAT_LTO_POLL_SECONDS: "3000" } });
  NodeAssert.equal(small.form, "thin-fallback 6", small.out);
  const busy = run({ available: [20, 60], env: { GOAT2_FAT_LTO_WAIT_SECONDS: "30" } });
  NodeAssert.equal(busy.form, "fat 4", busy.out);
  NodeAssert.match(busy.out, /20 GiB available of 121, 48 needed/);
});

NodeTest.test("the limits of the runners' slice count, and its file cache does not", { skip }, () => {
  const full = { max: 104, high: 96, used: 70, cache: 10 } as const;
  NodeAssert.match(run({ slice: full }).out, /goat2-host with fat LTO: 36 GiB available/);
  NodeAssert.equal(run({ slice: full }).form, "thin-fallback 6");
  NodeAssert.match(run({ slice: { ...full, cache: 40 } }).out, /goat2-host with fat LTO: 66 GiB available/);
  NodeAssert.match(run({ slice: { ...full, high: "max" } }).out, /goat2-host with fat LTO: 44 GiB available/);
  NodeAssert.match(run({ slice: { ...full, max: "max", high: "max" } }).out, /goat2-host with fat LTO: 90 GiB available/);
});

NodeTest.test("a limit whose use cannot be read counts as no memory", { skip }, () => {
  for (const fakes of [{ slice: { max: 104, high: 96, used: null, cache: 0 } }, { noCgroup: true }] as const) {
    const blind = run(fakes);
    NodeAssert.match(blind.out, /goat2-host with fat LTO: 0 GiB available of 121/);
    NodeAssert.equal(blind.form, "thin-fallback 6");
    NodeAssert.equal(run({ ...fakes, channel: "stable" }).status, 1);
  }
});

NodeTest.test("a compile error fails every channel and never falls back", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    const broken = run({ channel, fat: "exit 101" });
    NodeAssert.equal(broken.status, 101, broken.out);
    NodeAssert.equal(broken.calls.length, 2);
    NodeAssert.equal(broken.host, null);
    NodeAssert.equal(broken.form, null);
  }
});

NodeTest.test("the committed switch turns fat LTO off on both channels, whatever the memory", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    const off = run({ committed: "off", channel, available: [1] });
    NodeAssert.equal(off.status, 0, off.out);
    NodeAssert.deepEqual(off.calls, [oneStep(X64)]);
    NodeAssert.equal(off.form, "thin 6", "recorded as chosen, which is not the fallback");
  }
});

NodeTest.test("a cancelled job never goes on to the fallback", { skip }, () => {
  for (const signal of ["INT", "TERM"]) {
    // The fake sleep and the fake compiler signal the script, as GitHub does.
    const waiting = run({ available: [20], env: { GOAT2_FAT_LTO_WAIT_SECONDS: "30", SIGNAL: signal } });
    NodeAssert.notEqual(waiting.status, 0, waiting.out);
    NodeAssert.deepEqual(waiting.calls, []);
    const building = run({ fat: 'kill -s ' + signal + ' "$PPID"; exit 130' });
    NodeAssert.notEqual(building.status, 0, building.out);
    NodeAssert.equal(building.calls.length, 2);
    NodeAssert.equal(building.form, null);
  }
});

NodeTest.test("a wrong target or channel builds nothing", { skip }, () => {
  for (const fakes of [{ target: "x86_64-pc-windows-msvc" }, { channel: "canary" }, { args: ["--channel"] }, { args: ["--other"] }]) {
    const refused = run(fakes);
    NodeAssert.equal(refused.status, 2, refused.out);
    NodeAssert.deepEqual(refused.calls, []);
  }
});

NodeTest.test("the two steps together build every shipped binary except the Pen node, which has its own script", () => {
  const text = NodeFS.readFileSync(SCRIPT, "utf8");
  const built = [...text.matchAll(/^cargo.*$/gm)].flatMap(([line]) => [...line.matchAll(/--bin ([a-z0-9-]+)/g)].map((match) => match[1])).sort();
  NodeAssert.deepEqual(built, [...GOAT2_CLI_BINARIES, GOAT2_ASIDE_ACP_BINARY, GOAT2_SANDBOX_BINARY].sort());
});

NodeTest.test("both Linux release jobs call the script and hand its record to the size check", () => {
  const release = NodeFS.readFileSync(NodePath.join(import.meta.dirname, "../../.github/workflows/goat2-release.yml"), "utf8");
  const calls = release.match(/bash scripts\/release\/build-linux-host\.sh --target "\$RUST_TARGET" --channel "\$CHANNEL"/g) ?? [];
  NodeAssert.equal(calls.length, 2, "host_xbuild for linux-arm64 and desktop_other for linux-x64");
  NodeAssert.ok(release.includes('[ ! -f "$bin_dir/goat2-host.form" ] || names+=(goat2-host.form)\n'));

  // The size check of a Linux leg refuses a goat2-host whose record is lost. A commit without the script has none.
  const step = /- name: Check the host binary sizes\n(?:(?!- name:)[\s\S])*?MATRIX_KEY[\s\S]*?host-size\.ts "\$\{args\[@\]\}"\n/.exec(release)?.[0] ?? "";
  const body = step.slice(step.indexOf("run: |\n") + 7);
  const work = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-linux-size-"));
  try {
    const out = NodePath.join(work, "target", ARM64, "release");
    NodeFS.mkdirSync(out, { recursive: true });
    NodeFS.mkdirSync(NodePath.join(work, "scripts/release"), { recursive: true });
    const check = (platform: string, channel: string) => NodeChild.spawnSync("bash", ["-c", "node() { echo checked; }\n" + body], { cwd: work, encoding: "utf8", env: { PATH: "/usr/bin:/bin", PLATFORM: platform, CHANNEL: channel, MATRIX_KEY: "linux-arm64", RUST_TARGET: ARM64 } });
    NodeAssert.match(check("linux", "stable").stdout, /^checked$/m, "an older commit");
    NodeFS.writeFileSync(NodePath.join(work, "scripts/release/build-linux-host.sh"), "");
    for (const channel of ["nightly", "stable"]) {
      const lost = check("linux", channel);
      NodeAssert.equal(lost.status, 1);
      NodeAssert.match(lost.stdout, /::error::goat2-host\.form is missing/);
      NodeAssert.doesNotMatch(lost.stdout, /^checked$/m);
    }
    NodeAssert.match(check("windows", "nightly").stdout, /^checked$/m);
    NodeFS.writeFileSync(NodePath.join(out, "goat2-host.form"), "fat 4\n");
    NodeAssert.match(check("linux", "stable").stdout, /^checked$/m);
  } finally {
    NodeFS.rmSync(work, { recursive: true, force: true });
  }
});
