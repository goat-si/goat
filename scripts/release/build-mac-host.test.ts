// scripts/release/build-mac-host.sh: the fat LTO step of the macOS release host, its memory pressure gate and its thin
// fallback. cargo, sysctl and memory_pressure are fakes, so nothing is built. The fake values change only after the fake
// cargo has written its started file, so no check depends on how fast this machine is.
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import { GOAT2_CLI_BINARIES } from "./release-types.ts";
import { GOAT2_ASIDE_ACP_BINARY, GOAT2_SANDBOX_BINARY } from "./server-archive-layout.ts";

const ROOT = NodePath.join(import.meta.dirname, "../..");
const SCRIPT = NodePath.join(import.meta.dirname, "build-mac-host.sh");
const read = (path: string) => NodeFS.readFileSync(NodePath.join(ROOT, path), "utf8");

type Fakes = {
  readonly channel?: string;
  /** Arguments after the channel. */
  readonly args?: readonly string[];
  /** Shell that prints the pressure level. "$W/started" exists once the fat build runs. */
  readonly level?: string;
  readonly swap?: string;
  /** What the fake cargo rustc does after it has started. */
  readonly fat?: string;
  readonly env?: Record<string, string>;
  /** A GitHub job that started this many minutes ago. "?" is a job whose start cannot be read. */
  readonly jobMinutes?: number | "?";
};

function run(fakes: Fakes) {
  const work = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-mac-host-"));
  try {
    const bin = NodePath.join(work, "bin");
    NodeFS.mkdirSync(bin);
    const fake = (name: string, body: string) => NodeFS.writeFileSync(NodePath.join(bin, name), "#!/bin/bash\n" + body + "\n", { mode: 0o755 });
    fake("sysctl", 'case "$2" in\n*pressure_level) ' + (fakes.level ?? "echo 1") + " ;;\nvm.swapusage) mb=100; " + (fakes.swap ?? ":") +
      '; echo "total = 9000.00M  used = $mb.00M  free = 1.00M  (encrypted)" ;;\nesac');
    fake("memory_pressure", 'echo "System-wide memory free percentage: 42%"');
    // Birth time of the runner's event folder, as macOS prints it. The script must ask for that folder and not for the file.
    const born = typeof fakes.jobMinutes === "number" ? Math.floor(Date.now() / 1000) - fakes.jobMinutes * 60 : 0;
    fake("stat", 'if [ "$*" = "-f %B $W/_github_workflow" ]; then echo ' + born + "; else exit 1; fi");
    // Like cargo and the compiler wrapper: the compiler is a child of its own, which must end with the build.
    fake("cargo", 'echo "$*" >> "$W/calls"\necho "$RUSTFLAGS" >> "$W/flags"\nmkdir -p target/release\nif [ "$1" = rustc ]; then\n  sleep 300 & echo $! > "$W/compiler"\n  touch "$W/started"\n  ' +
      (fakes.fat ?? "echo fat > target/release/goat2-host") + '\n  rc=$?\n  kill "$(cat "$W/compiler")"\n  exit $rc\nfi\necho thin > target/release/goat2-host');
    NodeFS.mkdirSync(NodePath.join(work, "target/release"), { recursive: true });
    NodeFS.writeFileSync(NodePath.join(work, "target/release/goat2-host"), "stale\n");
    NodeFS.writeFileSync(NodePath.join(work, "target/release/goat2-host.form"), "fat 6\n");
    const result = NodeChild.spawnSync("bash", [SCRIPT, "--channel", fakes.channel ?? "nightly", ...(fakes.args ?? []), "--", "--config", "profile.release.codegen-units=1"], {
      cwd: work, encoding: "utf8", timeout: 60_000,
      env: {
        PATH: bin + ":/usr/bin:/bin", HOME: work, W: work, RUSTFLAGS: "-Cunwind-example", GITHUB_STEP_SUMMARY: NodePath.join(work, "summary"),
        GOAT2_FAT_LTO_POLL_SECONDS: "0.05", GOAT2_FAT_LTO_WAIT_SECONDS: "1", GOAT2_FAT_LTO_WINDOW_SECONDS: "1",
        ...(fakes.jobMinutes === undefined ? {} : { GITHUB_ACTIONS: "true", GITHUB_EVENT_PATH: NodePath.join(work, "_github_workflow/event.json") }), ...fakes.env,
      },
    });
    const file = (name: string) => (NodeFS.existsSync(NodePath.join(work, name)) ? NodeFS.readFileSync(NodePath.join(work, name), "utf8").trim() : null);
    const compiler = file("compiler");
    return { status: result.status, out: result.stdout + result.stderr, calls: file("calls")?.split("\n") ?? [], flags: file("flags")?.split("\n") ?? [], summary: file("summary"), host: file("target/release/goat2-host"), form: file("target/release/goat2-host.form"), compilerRuns: compiler !== null && alive(Number(compiler)) };
  } finally {
    NodeFS.rmSync(work, { recursive: true, force: true });
  }
}
function alive(pid: number): boolean {
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

const COMMON = "--release --locked -p goat2-host --bin goat2-host --config profile.release.codegen-units=1";
const FAT = "rustc " + COMMON + " -- -C lto=fat";
const THIN = "build -j 4 " + COMMON;
const RUNNING = '[ -e "$W/started" ]';
const skip = process.platform === "win32" ? "bash on POSIX" : false;

NodeTest.test("normal pressure builds the host with fat LTO and logs what memory did", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    const built = run({ channel });
    NodeAssert.equal(built.status, 0, built.out);
    NodeAssert.deepEqual(built.calls, [FAT]);
    NodeAssert.equal(built.host, "fat");
    NodeAssert.equal(built.summary, "- goat2-host: fat LTO, 4 bytes before signing");
    NodeAssert.equal(built.form, "fat 4");
    NodeAssert.match(built.out, /memory pressure level 1 at the start and 1 at most, swap grew by 0 MB, lowest free share 42%/);
  }
});

NodeTest.test("raised pressure before the step waits, and a level that becomes normal still gives a fat host", { skip }, () => {
  const built = run({ level: 'n=$(cat "$W/n" 2>/dev/null || echo 0); echo $((n + 1)) > "$W/n"; [ "$n" -lt 4 ] && echo 2 || echo 1', env: { GOAT2_FAT_LTO_WAIT_SECONDS: "30" } });
  NodeAssert.equal(built.status, 0, built.out);
  NodeAssert.deepEqual(built.calls, [FAT]);
  NodeAssert.match(built.out, /memory pressure level 2, 42% free/);
});

NodeTest.test("pressure that stays raised or cannot be read falls back to thin on Nightly and fails on Stable", { skip }, () => {
  for (const level of ["echo 2", "echo 4", "exit 1"]) {
    const nightly = run({ level });
    NodeAssert.equal(nightly.status, 0, nightly.out);
    NodeAssert.deepEqual(nightly.calls, [THIN]);
    NodeAssert.equal(nightly.host, "thin");
    NodeAssert.match(nightly.out, /::warning::goat2-host is built with thin LTO: memory pressure did not become normal/);
    NodeAssert.match(nightly.summary ?? "", /^- goat2-host: thin LTO, the fallback because memory pressure did not become normal .*, 5 bytes before signing$/);
    NodeAssert.ok(nightly.out.includes((nightly.summary ?? "-").slice(2)), "the log says the same");
    NodeAssert.deepEqual(nightly.flags, ["-Cunwind-example"], "the fallback keeps RUSTFLAGS, which carry the unwind flags");
    const stable = run({ level, channel: "stable" });
    NodeAssert.equal(stable.summary, null);
    NodeAssert.equal(nightly.form, "thin-fallback 5");
    NodeAssert.equal(stable.form, null, "the record of an earlier build is gone");
    NodeAssert.equal(stable.status, 1, stable.out);
    NodeAssert.deepEqual(stable.calls, []);
    NodeAssert.equal(stable.host, null, "the host of an earlier build is gone");
    NodeAssert.match(stable.out, /::error::goat2-host was not built with fat LTO/);
  }
});

NodeTest.test("lasting critical pressure or fast swap growth stops the fat build with its compiler", { skip }, () => {
  const cases: ReadonlyArray<readonly [Fakes, RegExp]> = [
    [{ level: RUNNING + " && echo 4 || echo 1" }, /memory pressure stayed critical for 1 s/],
    [{ swap: RUNNING + ' && { n=$(cat "$W/s" 2>/dev/null || echo 0); echo $((n + 1)) > "$W/s"; [ "$n" -gt 2 ] && mb=4300; }' }, /swap grew by more than 4096 MB within 1 s/],
  ];
  for (const [fakes, why] of cases) {
    const nightly = run({ ...fakes, fat: "sleep 300", env: { GOAT2_FAT_LTO_WINDOW_SECONDS: "1" } });
    NodeAssert.equal(nightly.status, 0, nightly.out);
    NodeAssert.deepEqual(nightly.calls, [FAT, THIN]);
    NodeAssert.equal(nightly.host, "thin");
    NodeAssert.match(nightly.out, why);
    NodeAssert.match(nightly.summary ?? "", why);
    NodeAssert.deepEqual(nightly.flags, ["-Cunwind-example", "-Cunwind-example"]);
    NodeAssert.equal(nightly.compilerRuns, false, "the compiler ended with the build");
    const stable = run({ ...fakes, fat: "sleep 300", channel: "stable" });
    NodeAssert.equal(stable.status, 1, stable.out);
    NodeAssert.deepEqual(stable.calls, [FAT]);
    NodeAssert.equal(stable.host, null);
  }
});

NodeTest.test("a short critical spike and slow swap growth do not stop the build", { skip }, () => {
  const built = run({
    level: RUNNING + ' && [ ! -e "$W/spiked" ] && { touch "$W/spiked"; echo 4; } || echo 1',
    swap: RUNNING + " && mb=4000", fat: 'while [ ! -e "$W/spiked" ]; do sleep 0.05; done; sleep 0.5; echo fat > target/release/goat2-host',
    env: { GOAT2_FAT_LTO_WINDOW_SECONDS: "30" },
  });
  NodeAssert.equal(built.status, 0, built.out);
  NodeAssert.deepEqual(built.calls, [FAT]);
  NodeAssert.match(built.out, /4 at most/);
});

NodeTest.test("a warning level that lasts longer than the critical limit does not stop the build", { skip }, () => {
  const built = run({
    level: RUNNING + ' && { echo x >> "$W/warned"; echo 2; } || echo 1',
    // Ends only after the script has read level 2 for more than twice its one second limit.
    fat: 'while [ ! -e "$W/warned" ]; do sleep 0.05; done; sleep 2.5; echo fat > target/release/goat2-host',
  });
  NodeAssert.equal(built.status, 0, built.out);
  NodeAssert.deepEqual(built.calls, [FAT]);
  NodeAssert.equal(built.host, "fat");
  NodeAssert.match(built.out, /memory pressure level 1 at the start and 2 at most/);
});

NodeTest.test("the thin fallback starts only with enough of the job left, and says so when it does not", { skip }, () => {
  const late = run({ level: "echo 2", jobMinutes: 156 });
  NodeAssert.equal(late.status, 1, late.out);
  NodeAssert.deepEqual(late.calls, []);
  NodeAssert.equal(late.host, null);
  NodeAssert.match(late.out, /::error::goat2-host was not built: memory pressure did not become normal .* too little time is left for the thin build\. The job has run 15[67] of 200 minutes/);
  const afterStop = run({ level: RUNNING + " && echo 4 || echo 1", fat: "sleep 300", jobMinutes: 156 });
  NodeAssert.equal(afterStop.status, 1, afterStop.out);
  NodeAssert.deepEqual(afterStop.calls, [FAT]);
  NodeAssert.match(afterStop.out, /::error::goat2-host was not built: memory pressure stayed critical/);
  const early = run({ level: "echo 2", jobMinutes: 150 });
  NodeAssert.equal(early.status, 0, early.out);
  NodeAssert.deepEqual(early.calls, [THIN]);
  const unknown = run({ level: "echo 2", jobMinutes: "?" });
  NodeAssert.equal(unknown.status, 0, unknown.out);
  NodeAssert.deepEqual(unknown.calls, [THIN]);
  NodeAssert.match(unknown.out, /::warning::The start of this job is unknown/);
  NodeAssert.equal(run({ jobMinutes: 156 }).host, "fat", "the check is only for the fallback");
});

NodeTest.test("the gate before the first step only waits, and Nightly goes on when it does not help", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    const normal = run({ channel, args: ["--gate-only"] });
    NodeAssert.equal(normal.status, 0, normal.out);
    NodeAssert.deepEqual(normal.calls, [], "it builds nothing");
    NodeAssert.equal(normal.summary, null);
  }
  const eased = run({ args: ["--gate-only"], level: 'n=$(cat "$W/n" 2>/dev/null || echo 0); echo $((n + 1)) > "$W/n"; [ "$n" -lt 4 ] && echo 4 || echo 1', env: { GOAT2_FAT_LTO_WAIT_SECONDS: "30" } });
  NodeAssert.equal(eased.status, 0, eased.out);
  NodeAssert.match(eased.out, /memory pressure is normal after/);
  // Late in the job as well: only the thin build of the host needs the time that is left.
  const nightly = run({ args: ["--gate-only"], level: "echo 2", jobMinutes: 199 });
  NodeAssert.equal(nightly.status, 0, nightly.out);
  NodeAssert.deepEqual(nightly.calls, []);
  NodeAssert.match(nightly.out, /::warning::The first step starts although memory pressure did not become normal/);
  const stable = run({ args: ["--gate-only"], level: "echo 2", channel: "stable" });
  NodeAssert.equal(stable.status, 1, stable.out);
  NodeAssert.match(stable.out, /::error::goat2-host was not built with fat LTO/);
});

NodeTest.test("both steps share one wait", { skip }, () => {
  // With 1000 s allowed, only the seconds that were already used can end this wait before the test's own time limit.
  const env = { GOAT2_FAT_LTO_WAIT_SECONDS: "1000" };
  const used = run({ args: ["--waited", "1000"], level: "echo 2", env });
  NodeAssert.equal(used.status, 0, used.out);
  NodeAssert.deepEqual(used.calls, [THIN]);
  NodeAssert.deepEqual(run({ args: ["--waited", "1000"], env }).calls, [FAT], "normal pressure starts at once, whatever was used");
  for (const bad of ["", "-1", "1.5", "x"]) NodeAssert.equal(run({ args: ["--waited", bad] }).status, 2, bad);
});

NodeTest.test("the job limit is the one of the macOS release job", () => {
  const workflow = read(".github/workflows/goat2-release.yml");
  const job = workflow.slice(workflow.indexOf("\n  desktop_mac:\n"));
  const limit = /\n    timeout-minutes: (\d+)\n/.exec(job)?.[1];
  NodeAssert.ok(workflow.includes("\n  desktop_mac:\n") && limit !== undefined);
  NodeAssert.ok(read("scripts/release/build-mac-host.sh").includes("\nJOB_LIMIT_MINUTES=" + limit + "\n"));
});

NodeTest.test("a cancelled build fails and never goes on to the thin fallback", { skip }, () => {
  // The fake cargo signals the script itself, so the signal always arrives at the same point: while the fat build runs, or
  // while the script is already ending it for memory.
  for (const [signal, status] of [["TERM", 143], ["INT", 130]] as const) {
    const cases: ReadonlyArray<Fakes> = [
      { level: RUNNING + " && echo 4 || echo 1", fat: "trap 'kill -" + signal + " $PPID; sleep 300' TERM; while :; do sleep 0.05; done" },
      { fat: "kill -" + signal + " $PPID; sleep 300" },
    ];
    for (const fakes of cases) {
      const cancelled = run(fakes);
      NodeAssert.deepEqual(cancelled.calls, [FAT], cancelled.out);
      NodeAssert.equal(cancelled.status, status, cancelled.out);
      NodeAssert.equal(cancelled.host, null);
      NodeAssert.equal(cancelled.form, null);
      NodeAssert.equal(cancelled.compilerRuns, false, "the compiler ended with the build");
      NodeAssert.match(cancelled.out, /::error::The goat2-host build was cancelled/);
    }
  }
});

NodeTest.test("a compile error fails every channel and never falls back", { skip }, () => {
  for (const channel of ["nightly", "stable"]) {
    const built = run({ channel, fat: "(exit 101)" });
    NodeAssert.equal(built.status, 101, built.out);
    NodeAssert.deepEqual(built.calls, [FAT]);
    NodeAssert.equal(built.host, null);
  }
  NodeAssert.equal(run({ channel: "dev" }).status, 2);
});

NodeTest.test("the two steps together build every shipped binary except the Pen node, which has its own script", () => {
  const list = /FIRST_STEP_ARGS=\((--bin .*)\)\n/.exec(read("scripts/build-dev-app.sh"))?.[1] ?? "";
  const first = [...list.matchAll(/--bin (\S+)/g)].map((match) => match[1]);
  NodeAssert.deepEqual([...first, "goat2-host"].sort(), [...GOAT2_CLI_BINARIES, GOAT2_SANDBOX_BINARY, GOAT2_ASIDE_ACP_BINARY].sort());
});

NodeTest.test("build-dev-app.sh builds the release host in the fat step and Dev in one thin step", () => {
  const script = read("scripts/build-dev-app.sh");
  const start = script.indexOf("FAT_LTO_HOST=on\n");
  const section = script.slice(start, script.indexOf('HOST_BIN="$REPO/target/release/goat2-host"\n'));
  NodeAssert.ok(start > 0 && section.length > 0);
  const work = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-mac-host-"));
  try {
    NodeFS.mkdirSync(NodePath.join(work, "scripts/release"), { recursive: true });
    NodeFS.writeFileSync(NodePath.join(work, "scripts/release/build-mac-host.sh"), 'echo "host $GOAT2_BUILD_VERSION $GOAT2_BUILD_COMMIT $*"\n');
    const calls = (channel: string, machine = "arm64", fat?: string, committed = "on") => {
      NodeFS.mkdirSync(NodePath.join(work, "target/release"), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(work, "target/release/goat2-host.form"), "fat 6\n");
      const ran = NodeChild.spawnSync("bash", ["-euo", "pipefail", "-c", 'cargo() { echo "cargo $*"; }\nsource() { :; }\nuname() { echo "$MACHINE"; }\nadd_unwind_flags() { :; }\nunwind_host_target() { :; }\n' + section.replace("FAT_LTO_HOST=on\n", "FAT_LTO_HOST=" + committed + "\n")], {
        cwd: work, encoding: "utf8",
        env: { PATH: process.env["PATH"] ?? "", HOME: work, REPO: work, CHANNEL: channel, BUILD_VERSION_ENV: "v1", SHA: "abc", MACHINE: machine, ...(fat === undefined ? {} : { GOAT2_FAT_LTO_HOST: fat }) },
      });
      if (ran.status === 2) return ran.stderr.trim();
      NodeAssert.ok(!NodeFS.existsSync(NodePath.join(work, "target/release/goat2-host.form")), "no record of an earlier build stays");
      NodeAssert.equal(ran.status, 0, ran.stderr);
      return ran.stdout.trim().split("\n").filter((line) => !line.startsWith("==>")).map((line) => line.replace(/--waited \d+ /, "--waited <s> "));
    };
    const profile = '--config profile.release.package.goat2-host.opt-level="s" --config profile.release.package.goat2-host.strip="symbols"';
    const first = "cargo build --release --locked -p goat2-host -p goat2-acp-mcp-bridge -p goat2-aside-acp -p goat2-screen-cell -p goat2-sandbox " + profile;
    const one = " --config profile.release.codegen-units=1";
    const announced = "::warning::goat2-host is built with thin LTO, because fat LTO is switched off. It is larger.";
    NodeAssert.deepEqual(calls("dev"), [first]);
    for (const channel of ["nightly", "stable"]) {
      NodeAssert.deepEqual(calls(channel, "arm64", undefined, "off"), [announced, first], "the committed switch brings back the one thin command");
      NodeAssert.deepEqual(calls(channel, "x86_64"), [first], "Apple silicon only");
    }
    NodeAssert.deepEqual(calls("dev", "arm64", "on"), [first], "Dev never builds fat");
    NodeAssert.deepEqual(calls("nightly", "arm64", "off"), [announced, first]);
    NodeAssert.match(String(calls("nightly", "arm64", "maybe")), /must be on or off/);
    // Stable never leaves the form of its commit, in either direction.
    NodeAssert.match(String(calls("stable", "arm64", "off")), /^::error::GOAT2_FAT_LTO_HOST=off is not for Stable/);
    NodeAssert.match(String(calls("stable", "arm64", "on", "off")), /^::error::GOAT2_FAT_LTO_HOST=on is not for Stable/);
    NodeAssert.deepEqual(calls("stable", "arm64", "on"), calls("stable"));
    for (const channel of ["nightly", "stable"]) {
      NodeAssert.deepEqual(calls(channel), [
        "host   --channel " + channel + " --gate-only",
        first + one + " --bin goat2 --bin goat2-acp-mcp-bridge --bin aside-acp --bin goat2-screen-cell --bin goat2-sandbox-exec",
        "host v1 abc --channel " + channel + " --waited <s> -- " + profile + one,
      ]);
    }
  } finally {
    NodeFS.rmSync(work, { recursive: true, force: true });
  }
});
