// Contract tests for scripts/ci-lidge-target-cache.sh and repository-wide GitHub Actions cache eviction guards.
// Guarantees self-hosted `lidge` jobs and pull requests never upload to GitHub's shared 10 GB Actions cache
// (preventing LRU eviction of native Windows release caches) and proves slot-local isolation + bounded disk caps.
// Also guards the per-slot worker counts of scripts/ci-runner-env.sh (no hardcoded counts, every lidge job sized).
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";
import * as NodeURL from "node:url";

const REPO_ROOT = NodeURL.fileURLToPath(new URL("..", import.meta.url));
const SCRIPT_PATH = NodePath.join(REPO_ROOT, "scripts", "ci-lidge-target-cache.sh");
const WORKFLOWS_DIR = NodePath.join(REPO_ROOT, ".github", "workflows");
const XWIN_ACTION_PATH = NodePath.join(REPO_ROOT, ".github", "actions", "setup-cargo-xwin", "action.yml");

type ScriptRunResult = {
  readonly status: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly githubEnv: Record<string, string>;
};

function runCacheScript(envOverrides: Record<string, string>): ScriptRunResult {
  const tmp = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-cache-env-"));
  const envFile = NodePath.join(tmp, "github-env");
  NodeFS.writeFileSync(envFile, "");
  try {
    const res = NodeChild.spawnSync("bash", [SCRIPT_PATH], {
      env: {
        PATH: process.env["PATH"] ?? "",
        GITHUB_ENV: envFile,
        ...envOverrides,
      },
      encoding: "utf8",
    });
    const githubEnv: Record<string, string> = {};
    for (const line of NodeFS.readFileSync(envFile, "utf8").split("\n").filter(Boolean)) {
      const eq = line.indexOf("=");
      if (eq > 0) githubEnv[line.slice(0, eq)] = line.slice(eq + 1);
    }
    return { status: res.status, stdout: res.stdout, stderr: res.stderr, githubEnv };
  } finally {
    NodeFS.rmSync(tmp, { recursive: true, force: true });
  }
}

function parseWorkflowJobs(yml: string): Map<string, string> {
  const jobsIdx = yml.indexOf("\njobs:\n");
  if (jobsIdx < 0) return new Map();
  const blocks = new Map<string, string>();
  for (const block of yml.slice(jobsIdx).split(/\n(?=  [a-z0-9_-]+:\n)/).slice(1)) {
    const id = /^  ([a-z0-9_-]+):\n/.exec(block)?.[1];
    if (id) blocks.set(id, block);
  }
  return blocks;
}

function parseStepBlocks(jobBlock: string): string[] {
  const idx = jobBlock.indexOf("\n    steps:\n");
  if (idx < 0) return [];
  const body = jobBlock.slice(idx + "\n    steps:\n".length);
  return body
    .split(/\n(?=      - (?:name|uses|run|id): )/)
    .map((chunk) => chunk.trimEnd())
    .filter((chunk) => chunk.startsWith("      - "));
}

NodeTest.test("ci-lidge-target-cache.sh selects slot-local HOME target dir and clears ephemeral subdirs while preserving deps", () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-slot-"));
  try {
    const home = NodePath.join(root, "slot-01-home");
    const runnerTemp = NodePath.join(root, "runner-temp");
    const targetDir = NodePath.join(home, ".cache", "goat-ci-target");
    NodeFS.mkdirSync(NodePath.join(targetDir, "debug", "deps"), { recursive: true });
    NodeFS.mkdirSync(NodePath.join(targetDir, "tmp", "oracle"), { recursive: true });
    NodeFS.mkdirSync(NodePath.join(targetDir, "cargo-timings"), { recursive: true });
    NodeFS.mkdirSync(NodePath.join(targetDir, "wire-report"), { recursive: true });
    NodeFS.mkdirSync(NodePath.join(targetDir, "screen-cell-helper"), { recursive: true });
    NodeFS.mkdirSync(runnerTemp, { recursive: true });

    const depFile = NodePath.join(targetDir, "debug", "deps", "libserde-abc123.rlib");
    NodeFS.writeFileSync(depFile, "dep-bytes");
    NodeFS.writeFileSync(NodePath.join(targetDir, "tmp", "oracle", "old-bin"), "junk");

    const res = runCacheScript({
      HOME: home,
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "120",
    });
    NodeAssert.equal(res.status, 0, res.stderr);
    NodeAssert.equal(res.githubEnv["CARGO_TARGET_DIR"], targetDir);
    NodeAssert.ok(NodeFS.existsSync(depFile), "compiled dependency artifact must stay warm");
    for (const ephemeral of ["tmp", "cargo-timings", "wire-report", "screen-cell-helper"]) {
      NodeAssert.equal(NodeFS.existsSync(NodePath.join(targetDir, ephemeral)), false, `${ephemeral} must be cleared`);
    }
    NodeAssert.match(res.stdout, /action=kept/);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});

NodeTest.test("ci-lidge-target-cache.sh soft-prunes test executables over soft cap while keeping dependency libraries warm", () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-soft-"));
  try {
    const home = NodePath.join(root, "slot-02-home");
    const runnerTemp = NodePath.join(root, "runner-temp");
    const targetDir = NodePath.join(home, ".cache", "goat-ci-target");
    const depsDir = NodePath.join(targetDir, "debug", "deps");
    NodeFS.mkdirSync(depsDir, { recursive: true });
    NodeFS.mkdirSync(runnerTemp, { recursive: true });

    const rlib = NodePath.join(depsDir, "libtokio-111.rlib");
    const procMacro = NodePath.join(depsDir, "libserde_derive-222.so");
    const testExe = NodePath.join(depsDir, "goat2_host-333");
    NodeFS.writeFileSync(rlib, Buffer.alloc(2 * 1024 * 1024, 1));
    NodeFS.writeFileSync(procMacro, Buffer.alloc(1024 * 1024, 2));
    NodeFS.chmodSync(procMacro, 0o755);
    NodeFS.writeFileSync(testExe, Buffer.alloc(3 * 1024 * 1024, 3));
    NodeFS.chmodSync(testExe, 0o755);

    // Soft cap 4 MiB, hard cap 10 MiB: total is ~6 MiB -> prune testExe (3 MiB) -> remaining ~3 MiB <= hard cap.
    const res = runCacheScript({
      HOME: home,
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "120",
      GOAT_LIDGE_TARGET_SOFT_MB: "4",
      GOAT_LIDGE_TARGET_MAX_MB: "10",
    });
    NodeAssert.equal(res.status, 0, res.stderr);
    NodeAssert.equal(res.githubEnv["CARGO_TARGET_DIR"], targetDir);
    NodeAssert.equal(NodeFS.existsSync(testExe), false, "non-library test executable must be pruned");
    NodeAssert.equal(NodeFS.existsSync(rlib), true, "compiled dependency .rlib must be kept");
    NodeAssert.equal(NodeFS.existsSync(procMacro), true, "proc-macro .so must be kept");
    NodeAssert.match(res.stdout, /action=pruned/);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});

NodeTest.test("ci-lidge-target-cache.sh wipes target dir when over hard cap or below free-disk floor", () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-hard-"));
  try {
    const home = NodePath.join(root, "slot-03-home");
    const runnerTemp = NodePath.join(root, "runner-temp");
    const targetDir = NodePath.join(home, ".cache", "goat-ci-target");
    const depsDir = NodePath.join(targetDir, "debug", "deps");
    NodeFS.mkdirSync(depsDir, { recursive: true });
    NodeFS.mkdirSync(runnerTemp, { recursive: true });

    const bigDep = NodePath.join(depsDir, "libhuge-999.rlib");
    NodeFS.writeFileSync(bigDep, Buffer.alloc(4 * 1024 * 1024, 7));

    // Over hard cap even after prune (soft=1 MiB, max=2 MiB, rlib=4 MiB).
    const overCap = runCacheScript({
      HOME: home,
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "120",
      GOAT_LIDGE_TARGET_SOFT_MB: "1",
      GOAT_LIDGE_TARGET_MAX_MB: "2",
    });
    NodeAssert.equal(overCap.status, 0, overCap.stderr);
    NodeAssert.equal(NodeFS.existsSync(bigDep), false, "over-cap target dir must be wiped");
    NodeAssert.match(overCap.stdout, /action=wiped-over-cap/);

    // Low disk floor (free 15 GiB < 40 GiB floor).
    NodeFS.mkdirSync(depsDir, { recursive: true });
    NodeFS.writeFileSync(bigDep, "small");
    const lowDisk = runCacheScript({
      HOME: home,
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "15",
      GOAT_LIDGE_MIN_FREE_GB: "40",
    });
    NodeAssert.equal(lowDisk.status, 0, lowDisk.stderr);
    NodeAssert.equal(NodeFS.existsSync(bigDep), false, "low-disk target dir must be wiped");
    NodeAssert.match(lowDisk.stdout, /action=wiped-low-disk/);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});

const HAS_FLOCK = NodeChild.spawnSync("flock", ["--version"]).status === 0;

NodeTest.test("ci-lidge-target-cache.sh falls back to job-local RUNNER_TEMP when another process holds .cargo-lock", { skip: HAS_FLOCK ? false : "flock not installed" }, async () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-lock-"));
  let holder: NodeChild.ChildProcess | undefined;
  try {
    const home = NodePath.join(root, "shared-home");
    const runnerTemp = NodePath.join(root, "runner-temp");
    const targetDir = NodePath.join(home, ".cache", "goat-ci-target");
    NodeFS.mkdirSync(targetDir, { recursive: true });
    NodeFS.mkdirSync(runnerTemp, { recursive: true });
    const lockFile = NodePath.join(targetDir, ".cargo-lock");
    NodeFS.writeFileSync(lockFile, "");

    // Spawn a child that acquires an exclusive flock, emits READY on stdout, then waits for EOF on stdin.
    holder = NodeChild.spawn("flock", [lockFile, "bash", "-c", "echo READY; read -r _"], {
      stdio: ["pipe", "pipe", "pipe"],
    });
    await new Promise<void>((resolve, reject) => {
      let buf = "";
      holder!.stdout!.on("data", (chunk: Buffer) => {
        buf += chunk.toString("utf8");
        if (buf.includes("READY")) resolve();
      });
      holder!.on("error", reject);
      holder!.on("exit", (code) => {
        if (!buf.includes("READY")) reject(new Error(`lock holder exited early with ${code}`));
      });
    });

    const res = runCacheScript({
      HOME: home,
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "120",
    });
    NodeAssert.equal(res.status, 0, res.stderr);
    NodeAssert.equal(res.githubEnv["CARGO_TARGET_DIR"], NodePath.join(runnerTemp, "cargo-target"));
    NodeAssert.match(res.stdout, /::warning::lidge target cache: .*\.cargo-lock is held by another process/);
  } finally {
    if (holder) {
      holder.stdin?.end();
      holder.kill("SIGTERM");
      await new Promise<void>((resolve) => {
        if (holder!.exitCode !== null || holder!.signalCode !== null) resolve();
        else holder!.once("exit", () => resolve());
      });
    }
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});

NodeTest.test("ci-lidge-target-cache.sh falls back to job-local RUNNER_TEMP when HOME is missing or /", () => {
  const root = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-home-"));
  try {
    const runnerTemp = NodePath.join(root, "runner-temp");
    NodeFS.mkdirSync(runnerTemp, { recursive: true });
    const res = runCacheScript({
      HOME: "/",
      RUNNER_TEMP: runnerTemp,
      GOAT_LIDGE_FREE_GB_OVERRIDE: "120",
    });
    NodeAssert.equal(res.status, 0, res.stderr);
    NodeAssert.equal(res.githubEnv["CARGO_TARGET_DIR"], NodePath.join(runnerTemp, "cargo-target"));
    NodeAssert.match(res.stdout, /::warning::lidge target cache: HOME '\/' is unavailable/);
  } finally {
    NodeFS.rmSync(root, { recursive: true, force: true });
  }
});

NodeTest.test("all workflows: zero self-hosted or pull_request jobs can write to Swatinem/rust-cache", () => {
  const workflowFiles = NodeFS.readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f)).sort();
  let rustCacheCount = 0;

  for (const file of workflowFiles) {
    const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, file), "utf8");
    for (const [jobId, jobBlock] of parseWorkflowJobs(yml)) {
      const runsOnLine = /\n    runs-on: (.+)\n/.exec(jobBlock)?.[1] ?? "";
      const canRunSelfHosted = /self-hosted|lidge|mac-studio/.test(runsOnLine);
      const isPullRequestOnly = /\n    if: \$\{\{ !failure\(\) && !cancelled\(\) && github\.event_name == 'pull_request' && /.test(jobBlock);

      for (const step of parseStepBlocks(jobBlock)) {
        if (!step.includes("Swatinem/rust-cache@")) continue;
        rustCacheCount++;

        const saveIf = /\n          save-if: (.+)/.exec(step)?.[1]?.trim();
        NodeAssert.ok(saveIf, `${file}:${jobId} Swatinem/rust-cache must set an explicit save-if`);
        NodeAssert.ok(
          saveIf === "false" || saveIf === "${{ github.ref == 'refs/heads/goat2' }}",
          `${file}:${jobId} save-if must be false or refs/heads/goat2-only (got: ${saveIf})`,
        );

        if (isPullRequestOnly) {
          NodeAssert.equal(saveIf, "false", `${file}:${jobId} pull_request-only job must set save-if: false`);
        }

        if (canRunSelfHosted) {
          const stepIf = /\n        if: (.+)/.exec(step)?.[1]?.trim() ?? "";
          NodeAssert.match(
            stepIf,
            /runner\.environment == 'github-hosted'/,
            `${file}:${jobId} can run self-hosted so Swatinem/rust-cache must be gated by runner.environment == 'github-hosted'`,
          );
          NodeAssert.doesNotMatch(step, /-lidge\b/, `${file}:${jobId} must not keep legacy -lidge remote cache keys`);
        }
      }
    }
  }

  NodeAssert.ok(rustCacheCount >= 18, `expected to audit all Swatinem/rust-cache usages (found ${rustCacheCount})`);
});

NodeTest.test("ci.yml: every lidge Rust job uses slot-local target cache and release/warm jobs keep goat2 saves", () => {
  const ciYml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "ci.yml"), "utf8");
  const jobs = parseWorkflowJobs(ciYml);

  for (const jobId of ["rust-lint", "rust-tests", "windows-lint", "pr-rust-test", "pr-rust-clippy", "rust-crates"]) {
    const block = jobs.get(jobId);
    NodeAssert.ok(block, `ci.yml missing job ${jobId}`);
    const steps = parseStepBlocks(block);
    const lidgeStep = steps.find((s) => s.includes("scripts/ci-lidge-target-cache.sh"));
    NodeAssert.ok(lidgeStep, `ci.yml:${jobId} must configure slot-local Cargo target cache on self-hosted lidge`);
    NodeAssert.match(lidgeStep, /\n        if: \$\{\{ runner\.environment == 'self-hosted' \}\}\n/);
  }

  // Warm jobs must still save on refs/heads/goat2.
  for (const warmId of ["warm-hosted-rust-cache", "warm-windows-xbuild-cache", "warm-windows-native-cache"]) {
    const block = jobs.get(warmId) ?? "";
    NodeAssert.match(block, /\n          save-if: \$\{\{ github\.ref == 'refs\/heads\/goat2' \}\}\n/, `ci.yml:${warmId} must save on refs/heads/goat2`);
  }
});

NodeTest.test("setup-cargo-xwin action never writes remote Actions cache from PRs or self-hosted lidge", () => {
  const yml = NodeFS.readFileSync(XWIN_ACTION_PATH, "utf8");
  NodeAssert.match(yml, /if: \$\{\{ runner\.environment == 'github-hosted' && github\.ref == 'refs\/heads\/goat2' \}\}\n\s+uses: actions\/cache@[0-9a-f]{40}/);
  NodeAssert.match(yml, /if: \$\{\{ runner\.environment == 'github-hosted' && github\.ref != 'refs\/heads\/goat2' \}\}\n\s+uses: actions\/cache\/restore@[0-9a-f]{40}/);
  NodeAssert.match(yml, /HOME\/\.cache\/goat-ci\/xwin-cache-v0\.24\.2/);
});

// Pull requests only restore the SDK, so a job on goat2 has to save it, or each Windows check downloads it (median 8.7 minutes).
NodeTest.test("windows-sdk-cache.yml saves on goat2 the SDK entry that pull requests restore", () => {
  const action = NodeFS.readFileSync(XWIN_ACTION_PATH, "utf8");
  const field = (name: string) => [...action.matchAll(new RegExp("\\n        " + name + ": (.+)", "g"))].map((match) => match[1]);
  // The SDK folder alone, without the links cargo-xwin makes beside it for the runner's own LLVM.
  NodeAssert.deepEqual(field("path"), ["${{ runner.temp }}/xwin-cache/xwin", "${{ runner.temp }}/xwin-cache/xwin"]);
  const version = /cargo-xwin\/releases\/download\/(v[0-9.]+)\//.exec(action)?.[1];
  NodeAssert.ok(version);
  const key = "xwin-cache-" + version + "-x86_64-pc-windows-msvc";
  NodeAssert.deepEqual(field("key"), [key, key], "a new cargo-xwin gets an entry of its own");

  const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "windows-sdk-cache.yml"), "utf8");
  const job = parseWorkflowJobs(yml).get("save") ?? "";
  NodeAssert.match(yml, /\n  schedule:\n    - cron: "/, "an evicted entry comes back without a person");
  NodeAssert.match(yml, /\n    branches: \[goat2\]\n    paths:\n      - '\.github\/actions\/setup-cargo-xwin\/action\.yml'\n/);
  NodeAssert.doesNotMatch(yml, /pull_request|: write\b/);
  NodeAssert.match(job, /\n    if: github\.repository == 'goat-si\/goat' && github\.ref == 'refs\/heads\/goat2'\n/);
  NodeAssert.match(job, /\n    runs-on: ubuntu-latest\n/, "the runner kind of Fast Windows Rust check: the restored path is the same");
  const steps = parseStepBlocks(job);
  const setup = steps.findIndex((step) => step.includes("uses: ./.github/actions/setup-cargo-xwin"));
  const download = steps.findIndex((step) => step.includes("cargo xwin cache xwin\n"));
  NodeAssert.ok(setup > 0 && download > setup, "restore first, then download what is missing");
});

NodeTest.test("wire-budget.yml restricts rust-cache saves to refs/heads/goat2", () => {
  const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "wire-budget.yml"), "utf8");
  NodeAssert.match(yml, /uses: Swatinem\/rust-cache@[0-9a-f]{40}[^\n]*\n\s+with:\n\s+key: wire-budget\n\s+save-if: \$\{\{ github\.ref == 'refs\/heads\/goat2' \}\}/);
});

// The Gradle entry once grew from 1.15 GB to 5.33 GB: every *.gradle.kts change made a new key, and every save started from
// the restored older entry.
NodeTest.test("native-android.yml: the Gradle key is the dependency versions, and a saving run starts from no older entry", () => {
  const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "native-android.yml"), "utf8");
  const jobs = [...parseWorkflowJobs(yml).values()];
  const keys = [...yml.matchAll(/\n          key: (native-android-gradle-.*)\n/g)].map((match) => match[1]);
  NodeAssert.equal(keys.length, 2, "both jobs restore it");
  for (const key of keys) {
    NodeAssert.equal(key, "native-android-gradle-v2-${{ runner.os }}-${{ hashFiles('apps/mobile-android/gradle/libs.versions.toml', 'apps/mobile-android/gradle/wrapper/gradle-wrapper.properties') }}");
  }
  // Every fallback to an older entry is for pull requests, which never save.
  const fallbacks = [...yml.matchAll(/\n          restore-keys: (.*)\n/g)].map((match) => match[1] ?? "");
  NodeAssert.equal(fallbacks.length, 3);
  for (const fallback of fallbacks) NodeAssert.match(fallback, /^\$\{\{ github\.event_name == 'pull_request' && .+ \|\| '' \}\}$/);
  const saves = jobs.flatMap(parseStepBlocks).filter((step) => step.includes("uses: actions/cache/save@"));
  NodeAssert.equal(saves.length, 2);
  for (const step of saves) {
    NodeAssert.match(step, /\n        if: \$\{\{ github\.event_name != 'pull_request' && github\.ref == 'refs\/heads\/goat2' && steps\.[a-z-]+\.outputs\.cache-hit != 'true' \}\}\n/);
  }
  NodeAssert.doesNotMatch(yml, /uses: actions\/cache@/, "restore and save stay separate steps");
  // goat2 pushes start this hour-long build for a new key only.
  const push = /\n  push:\n([\s\S]*?)\n  workflow_dispatch:/.exec(yml)?.[1] ?? "";
  NodeAssert.deepEqual([...push.matchAll(/- '(.+)'/g)].map((match) => match[1]), [
    "apps/mobile-android/gradle/libs.versions.toml", "apps/mobile-android/gradle/wrapper/gradle-wrapper.properties", ".github/workflows/native-android.yml",
  ]);
});

NodeTest.test("jobs that can run self-hosted use the pnpm, Go and generic GitHub caches on hosted runners only", () => {
  const audited: string[] = [];
  for (const file of NodeFS.readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f)).sort()) {
    const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, file), "utf8");
    for (const [jobId, jobBlock] of parseWorkflowJobs(yml)) {
      const runsOn = /\n    runs-on: (.+)\n/.exec(jobBlock)?.[1] ?? "";
      if (!/self-hosted|lidge|mac-studio/.test(runsOn)) continue;
      for (const step of parseStepBlocks(jobBlock)) {
        const action = /uses: (actions\/(?:setup-node|setup-go|cache(?:\/\w+)?))@/.exec(step)?.[1];
        if (!action) continue;
        const label = file + ":" + jobId + " " + action;
        audited.push(label);
        if (action.startsWith("actions/cache")) {
          NodeAssert.match(step, /\n        if: .*runner\.environment == 'github-hosted'/, label);
          continue;
        }
        const cache = /\n          cache: (.+)/.exec(step)?.[1]?.trim();
        // setup-node caches nothing unless asked. setup-go caches unless told not to.
        if (cache === undefined && action === "actions/setup-node") continue;
        NodeAssert.ok(cache, label + " needs an explicit cache input");
        NodeAssert.ok(cache === "false" || /^\$\{\{ runner\.environment == 'github-hosted'(?: && [^|]+)?(?: && 'pnpm' \|\| '')? \}\}$/.test(cache), label + " cache: " + cache);
      }
    }
  }
  for (const label of ["goat2-release.yml:desktop_other actions/setup-node", "goat2-release.yml:desktop_other actions/setup-go"]) {
    NodeAssert.ok(audited.includes(label), label + " was not audited");
  }
});

const CLEANUP_YML = NodePath.join(WORKFLOWS_DIR, "pr-cache-cleanup.yml");
const HAS_JQ = NodeChild.spawnSync("jq", ["--version"]).status === 0;

/** Runs the cleanup step with a stub gh that serves `pages`, and returns the DELETE paths it was asked for. */
function runCleanup(prNumber: string, pages: unknown[], deleteReply = "exit 0") {
  const step = parseStepBlocks(parseWorkflowJobs(NodeFS.readFileSync(CLEANUP_YML, "utf8")).get("cleanup") ?? "")[0] ?? "";
  const script = step.slice(step.indexOf("\n        run: |\n") + "\n        run: |\n".length).replace(/^ {10}/gm, "");
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-pr-cache-"));
  try {
    const log = NodePath.join(dir, "log");
    NodeFS.writeFileSync(log, "");
    NodeFS.writeFileSync(NodePath.join(dir, "pages.json"), pages.map((page) => JSON.stringify(page)).join("\n"));
    NodeFS.writeFileSync(NodePath.join(dir, "gh"), [
      "#!/usr/bin/env bash",
      'if [ "$2" = "-X" ]; then echo "$3 $4" >> "$STUB_DIR/log"; ' + deleteReply + "; fi",
      'echo "GET $3" >> "$STUB_DIR/log"',
      'cat "$STUB_DIR/pages.json"',
    ].join("\n") + "\n", { mode: 0o755 });
    const res = NodeChild.spawnSync("bash", ["-c", script], {
      env: { PATH: dir + ":" + (process.env["PATH"] ?? ""), STUB_DIR: dir, REPO: "goat-si/goat", PR_NUMBER: prNumber },
      encoding: "utf8",
    });
    return { status: res.status, output: res.stdout + res.stderr, calls: NodeFS.readFileSync(log, "utf8").split("\n").filter(Boolean) };
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

NodeTest.test("pr-cache-cleanup.yml: trusted trigger, no code from anyone, actions: write only", () => {
  const yml = NodeFS.readFileSync(CLEANUP_YML, "utf8").replace(/^\s*#.*\n/gm, "");
  NodeAssert.match(yml, /\non:\n  pull_request_target:\n    types: \[closed\]\n\npermissions: \{\}\n/);
  NodeAssert.match(yml, /\n    permissions:\n      actions: write\n    steps:\n/);
  NodeAssert.doesNotMatch(yml, /\buses:|self-hosted|lidge/);
  NodeAssert.deepEqual([...yml.matchAll(/\$\{\{ (.+?) \}\}/g)].map((m) => m[1]), ["github.token", "github.repository", "github.event.pull_request.number"]);
});

NodeTest.test("pr-cache-cleanup.yml deletes only the closed pull request's caches", { skip: HAS_JQ ? false : "jq is not installed" }, () => {
  const entry = (id: number, ref: string) => ({ id, ref, key: "::error::k", size_in_bytes: 1048576 });
  const pages = [
    { actions_caches: [entry(1, "refs/pull/69/merge"), entry(2, "refs/heads/goat2"), entry(3, "refs/pull/690/merge")] },
    { actions_caches: [entry(4, "refs/pull/69/merge"), entry(5, "refs/pull/69/head")] },
  ];
  const list = "GET repos/goat-si/goat/actions/caches?ref=refs/pull/69/merge&per_page=100";
  const removed = [1, 4].map((id) => "DELETE repos/goat-si/goat/actions/caches/" + id);
  const ok = runCleanup("69", pages);
  NodeAssert.equal(ok.status, 0, ok.output);
  NodeAssert.deepEqual(ok.calls, [list, ...removed]);
  NodeAssert.match(ok.output, /deleted 2 caches of refs\/pull\/69\/merge \(2 MiB\)/);
  NodeAssert.doesNotMatch(ok.output, /::error::k/, "cache keys can hold fork text and are never printed");

  NodeAssert.deepEqual(runCleanup("69", [{ actions_caches: [] }]), { status: 0, output: "deleted 0 caches of refs/pull/69/merge (0 MiB)\n", calls: [list] });
  // Already evicted is fine. Any other failure is reported after every entry was tried.
  NodeAssert.equal(runCleanup("69", pages, 'echo "gh: Not Found (HTTP 404)" >&2; exit 1').status, 0);
  const denied = runCleanup("69", pages, 'echo "gh: Resource not accessible (HTTP 403)" >&2; exit 1');
  NodeAssert.equal(denied.status, 1);
  NodeAssert.deepEqual(denied.calls, [list, ...removed]);
  for (const bad of ["", "0", "7/merge", "7 8"]) NodeAssert.deepEqual(runCleanup(bad, pages).calls, [], "refuses " + JSON.stringify(bad));
});
const RUNNER_ENV_SCRIPT = NodePath.join(REPO_ROOT, "scripts", "ci-runner-env.sh");
const RUNNER_ENV_ACTION = "./.github/actions/prepare-runner-env";
const RUNNER_ENV_NAMES = ["CARGO_BUILD_JOBS", "RUST_TEST_THREADS", "VITEST_MAX_WORKERS", "GOMAXPROCS"];
const RUNNER_ENV_INPUTS = [
  ["slots", "LIDGE_RUNNER_SLOTS"],
  ...RUNNER_ENV_NAMES.map((name) => [name.toLowerCase().replaceAll("_", "-"), "CI_" + name] as const),
] as const;

/** Lines of a workflow or action that set a worker count to a literal number (YAML env or a shell assignment). */
function hardcodedWorkerCounts(yml: string): string[] {
  const literal = new RegExp("(?<![A-Z_])(?:" + RUNNER_ENV_NAMES.join("|") + ")(?:=|:\\s*)[\"']?\\d");
  return yml.split("\n").filter((line) => !/^\s*#/.test(line) && literal.test(line)).map((line) => line.trim());
}

/** Why a job with a lidge slot step is not sized by the action right after its checkout, or null when it is. */
function runnerEnvProblem(jobBlock: string): string | null {
  const steps = parseStepBlocks(jobBlock);
  const checkout = steps.findIndex((step) => /uses: actions\/checkout@/.test(step));
  if (checkout < 0) return "has no checkout step";
  const next = steps[checkout + 1] ?? "";
  if (!next.includes("uses: " + RUNNER_ENV_ACTION + "\n")) {
    return "does not run " + RUNNER_ENV_ACTION + " right after checkout";
  }
  const missing = RUNNER_ENV_INPUTS.filter(([input, name]) => !(next + "\n").includes("\n          " + input + ": ${{ vars." + name + " }}\n"));
  if (missing.length > 0) return "does not pass " + missing.map(([input]) => input).join(", ");
  return /\n        if: \$\{\{ runner\.environment == 'self-hosted'(?: && [^|]+)? \}\}/.test(next) ? null : "runs the action on hosted runners too";
}

NodeTest.test("ci-runner-env.sh passes its self-test", { skip: process.platform === "linux" ? false : "reads /proc and nproc" }, () => {
  const res = NodeChild.spawnSync("bash", [RUNNER_ENV_SCRIPT, "--self-test"], { encoding: "utf8" });
  NodeAssert.equal(res.status, 0, res.stdout + res.stderr);
});

NodeTest.test("no workflow or action hardcodes a worker count (#6777)", () => {
  const actions = NodePath.join(REPO_ROOT, ".github", "actions");
  const files = [
    ...NodeFS.readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f)).map((f) => NodePath.join(WORKFLOWS_DIR, f)),
    ...NodeFS.readdirSync(actions).map((dir) => NodePath.join(actions, dir, "action.yml")),
  ];
  for (const file of files) {
    NodeAssert.deepEqual(hardcodedWorkerCounts(NodeFS.readFileSync(file, "utf8")), [], NodePath.relative(REPO_ROOT, file) + ": use " + RUNNER_ENV_ACTION);
  }
  // The guard sees the forms it is meant to refuse.
  NodeAssert.equal(hardcodedWorkerCounts('            echo CARGO_BUILD_JOBS=8\n      GOMAXPROCS: "8"\n').length, 2);
  NodeAssert.deepEqual(hardcodedWorkerCounts("  # RUST_TEST_THREADS=8\n  CI_GOMAXPROCS: 8\n"), []);
});

NodeTest.test("every job that can run on a lidge slot runs prepare-runner-env right after checkout", () => {
  const audited: string[] = [];
  for (const file of NodeFS.readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f)).sort()) {
    const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, file), "utf8");
    for (const [jobId, block] of parseWorkflowJobs(yml)) {
      if (!/\n    runs-on: .*\blidge\b/.test(block)) continue;
      const label = file + ":" + jobId;
      audited.push(label);
      NodeAssert.equal(runnerEnvProblem(block), null, label);
      // A release job builds the released commit, which can be older than the action.
      if (file === "goat2-release.yml") NodeAssert.match(block, /hashFiles\('\.github\/actions\/prepare-runner-env\/action\.yml'\) != ''/, label);
    }
  }
  for (const label of ["ci.yml:rust-tests", "ci.yml:pr-web", "goat2-release.yml:host_xbuild", "goat2-release.yml:desktop_other"]) {
    NodeAssert.ok(audited.includes(label), label + " was not audited: " + audited.join(", "));
  }

  const good = parseWorkflowJobs(NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "ci.yml"), "utf8")).get("pr-web") ?? "";
  NodeAssert.match(runnerEnvProblem(good.replace("uses: " + RUNNER_ENV_ACTION, "uses: ./.github/actions/other")) ?? "", /right after checkout/);
  NodeAssert.match(runnerEnvProblem(good.replace("          slots: ${{ vars.LIDGE_RUNNER_SLOTS }}\n", "")) ?? "", /does not pass slots/);
  const action = NodeFS.readFileSync(NodePath.join(REPO_ROOT, ".github", "actions", "prepare-runner-env", "action.yml"), "utf8");
  for (const [input, name] of RUNNER_ENV_INPUTS) NodeAssert.ok(action.includes("        " + name + ": ${{ inputs." + input + " }}\n"), "action.yml must map " + input);
});
