// Contract tests for scripts/ci-lidge-target-cache.sh and repository-wide GitHub Actions cache eviction guards.
// Guarantees self-hosted `lidge` jobs and pull requests never upload to GitHub's shared 10 GB Actions cache
// (preventing LRU eviction of native Windows release caches) and proves slot-local isolation + bounded disk caps.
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

NodeTest.test("wire-budget.yml restricts rust-cache saves to refs/heads/goat2", () => {
  const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "wire-budget.yml"), "utf8");
  NodeAssert.match(yml, /uses: Swatinem\/rust-cache@[0-9a-f]{40}[^\n]*\n\s+with:\n\s+key: wire-budget\n\s+save-if: \$\{\{ github\.ref == 'refs\/heads\/goat2' \}\}/);
});
