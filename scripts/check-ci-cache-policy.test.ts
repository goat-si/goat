// Contract tests for scripts/ci-lidge-target-cache.sh and repository-wide GitHub Actions cache eviction guards.
// Guarantees self-hosted `lidge` jobs and pull requests never upload to GitHub's shared 10 GB Actions cache
// (preventing LRU eviction of native Windows release caches) and proves slot-local isolation + bounded disk caps.
// Also guards the per-slot worker counts of scripts/ci-runner-env.sh (no hardcoded counts, every lidge job sized).
import * as NodeAssert from "node:assert/strict";
import * as NodeCrypto from "node:crypto";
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
  for (const warmId of ["warm-hosted-rust-cache", "warm-hosted-windows-cache", "warm-windows-xbuild-cache", "warm-windows-native-cache"]) {
    const block = jobs.get(warmId) ?? "";
    NodeAssert.match(block, /\n          save-if: \$\{\{ github\.ref == 'refs\/heads\/goat2' \}\}\n/, `ci.yml:${warmId} must save on refs/heads/goat2`);
  }
});

// rust-cache builds its key from the shared key, the toolchain and every CARGO*, CC*, CFLAGS*, CXX*, CMAKE* and RUST* variable.
// An entry is never replaced, so the jobs that check some crates must not write it.
NodeTest.test("ci.yml: the warm jobs write the caches of the Fast Rust checks under the key the checks restore", () => {
  const jobs = parseWorkflowJobs(NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "ci.yml"), "utf8"));
  const cacheStep = (jobId: string) => parseStepBlocks(jobs.get(jobId) ?? "").find((step) => step.includes("uses: Swatinem/rust-cache@")) ?? "";
  const keyInputs = (jobId: string) => {
    const block = jobs.get(jobId) ?? "";
    NodeAssert.ok(block, "ci.yml has job " + jobId);
    const steps = parseStepBlocks(block);
    const before = steps.slice(0, steps.findIndex((step) => step.includes("uses: Swatinem/rust-cache@")));
    return {
      runsOn: /\n    runs-on: (.+)\n/.exec(block)?.[1],
      env: /\n    env:\n((?:      .+\n)+)/.exec(block)?.[1],
      toolchain: before.map((step) => /\n          toolchain: (.+)/.exec(step)?.[1]).filter(Boolean),
      removesOthers: before.some((step) => step.includes("rustup toolchain uninstall")),
      setsEnv: before.some((step) => step.includes("GITHUB_ENV")),
      action: /uses: (Swatinem\/rust-cache@[0-9a-f]{40})/.exec(cacheStep(jobId))?.[1],
      sharedKey: /\n          shared-key: (.+)/.exec(cacheStep(jobId))?.[1],
      otherKeys: /\n          (?:key|prefix-key|env-vars|workspaces|cache-directories): /.test(cacheStep(jobId)),
    };
  };
  for (const [warmer, sharedKey, platform, checks] of [
    ["warm-hosted-rust-cache", "fast-check", "linux", ["fast-rust", "fast-rust-more", "fast-rust-golden"]],
    ["warm-hosted-windows-cache", "fast-check-windows", "windows", ["fast-windows", "fast-windows-more"]],
  ] as const) {
    const written = keyInputs(warmer);
    NodeAssert.equal(written.sharedKey, sharedKey);
    NodeAssert.equal(written.runsOn, "ubuntu-latest");
    NodeAssert.ok((jobs.get(warmer) ?? "").includes("\n        run: scripts/ci-warm-dependencies.sh " + platform + "\n"), warmer + " builds the dependencies of every part");
    NodeAssert.match(cacheStep(warmer) + "\n", /\n          cache-on-failure: false\n/, "a failed or cancelled run may lack dependencies, and an entry is never replaced");
    for (const check of checks) {
      NodeAssert.deepEqual(keyInputs(check), written, check + " restores what " + warmer + " saves");
      NodeAssert.match(cacheStep(check) + "\n", /\n          save-if: false\n/, check + " only restores");
    }
  }
});

NodeTest.test("ci.yml: every part of the Fast Rust checks runs, and PR Fast Gate waits for all of them", () => {
  const ciYml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "ci.yml"), "utf8");
  const jobs = parseWorkflowJobs(ciYml);
  const planned = NodeChild.spawnSync("python3", ["scripts/ci-select-rust-crates.py", "--check-parts", "--force-workspace", "--changed-stdin"], { cwd: REPO_ROOT, input: "", encoding: "utf8" });
  const allParts = planned.stdout.trim();
  NodeAssert.deepEqual(JSON.parse(allParts), ["other", "host-1", "host-2", "contracts"], planned.stderr);
  // A dispatched run has no "changes" job, so it starts every part.
  const matrixParts = "\n        part: $"+"{{ fromJSON(needs.changes.outputs.rust_parts || '" + allParts + "') }}\n";
  NodeAssert.ok((jobs.get("changes") ?? "").includes("\n      rust_parts: $"+"{{ steps.rust_parts.outputs.parts }}\n"));
  // cargo fmt runs in fast-rust when fast-rust-more is skipped (Stage 1 lib-bins), and in host-2 when fast-rust-more runs.
  const fastRust = jobs.get("fast-rust") ?? "";
  NodeAssert.ok(fastRust.includes("\n          components: rustfmt\n"), "fast-rust installs rustfmt for Stage 1 single-runner format checks");
  NodeAssert.ok(fastRust.includes("\n          CHECK_FORMAT: $"+"{{ github.event_name != 'workflow_dispatch' && needs.changes.outputs.rust_more != 'true' }}\n"));
  const more = jobs.get("fast-rust-more") ?? "";
  NodeAssert.ok(more.includes("\n          CHECK_FORMAT: $"+"{{ matrix.part == 'host-2' }}\n") && more.includes("\n          components: rustfmt\n"));
  NodeAssert.match(more, /\n      - name: Check Rust test shard coverage and crate selection\n        if: \$\{\{ matrix\.part == 'host-1' \}\}\n/);
  const leaf = NodeChild.spawnSync("python3", ["scripts/ci-select-rust-crates.py", "--check-parts", "--changed-file", "crates/goat2-pen-cli/src/main.rs"], { cwd: REPO_ROOT, encoding: "utf8" });
  for (const part of ["host-1", "host-2"]) NodeAssert.ok(JSON.parse(leaf.stdout).includes(part), leaf.stderr);
  const gate = jobs.get("ci-pr-gate") ?? "";
  const needs = /\n    needs: \[(.+)\]\n/.exec(gate)?.[1]?.split(", ") ?? [];
  for (const [single, matrix, platform, singleFlag, moreFlag] of [
    ["fast-rust", "fast-rust-more", "linux", "rust", "rust_more"],
    ["fast-windows", "fast-windows-more", "windows", "windows_rust", "windows_rust_more"],
  ] as const) {
    const crates = jobs.get(single) ?? "";
    const host = jobs.get(matrix) ?? "";
    NodeAssert.ok(crates.includes("run: scripts/ci-fast-check.sh select crates | tee"), single);
    NodeAssert.ok(crates.includes("\n          TARGET_SCOPE: $"+"{{ github.event_name == 'workflow_dispatch' && 'all-targets' || needs.changes.outputs.rust_target_scope || 'all-targets' }}\n"), single + " passes TARGET_SCOPE");
    NodeAssert.ok(host.includes("run: scripts/ci-fast-check.sh select $"+"{{ matrix.part }} | tee"), matrix);
    NodeAssert.ok(host.includes(matrixParts), matrix + " runs the planned parts");
    for (const block of [crates, host]) {
      NodeAssert.ok(block.includes("run: scripts/ci-fast-check.sh " + platform + "\n"), platform);
      // Without it "select | tee" would hide a failed selection, and an empty one passes.
      const select = parseStepBlocks(block).find((step) => step.includes("ci-fast-check.sh select")) ?? "";
      NodeAssert.match(select, /\n        shell: bash\n/, "shell: bash sets pipefail");
    }
    const singleIf = /\n    if: (.+)\n/.exec(crates)?.[1] ?? "";
    const hostIf = /\n    if: (.+)\n/.exec(host)?.[1] ?? "";
    NodeAssert.ok(singleIf.includes(`needs.changes.outputs.${singleFlag} == 'true'`), single + " gates on " + singleFlag);
    NodeAssert.ok(
      hostIf.includes(`needs.changes.outputs.${singleFlag} == 'true' && needs.changes.outputs.${moreFlag} == 'true'`),
      matrix + " gates on " + singleFlag + " && " + moreFlag,
    );
  }
  for (const [id, variable] of [
    ["fast-rust", "FAST_RUST"], ["fast-rust-more", "FAST_RUST_MORE"], ["fast-rust-golden", "FAST_RUST_GOLDEN"],
    ["fast-windows", "FAST_WINDOWS"], ["fast-windows-more", "FAST_WINDOWS_MORE"],
  ] as const) {
    NodeAssert.ok(needs.includes(id), "PR Fast Gate needs " + id);
    NodeAssert.ok(gate.includes("\n          R_" + variable + ": $"+"{{ needs." + id + ".result }}\n"), id);
    NodeAssert.match(gate, new RegExp('\\n          for res in .*"\\$R_' + variable + '"'), "a failed " + id + " fails the gate");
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

/** The runner a trusted run, or an untrusted pull request, gets from a runs-on expression. */
function chosenRunner(runsOn: string, run: { on: boolean; event: string; fork?: boolean; author?: string }): string {
  const expression = /^\$\{\{ (.+) \}\}$/.exec(runsOn)?.[1];
  if (expression === undefined) return runsOn;
  const values: Record<string, unknown> = {
    "vars.LIDGE_RUNNERS": run.on ? "on" : "", "vars.MAC_STUDIO_RUNNERS": run.on ? "on" : "",
    "github.event_name": run.event, "github.repository": "goat-si/goat",
    "github.event.pull_request.head.repo.full_name": run.event !== "pull_request" ? "" : run.fork ? "someone/goat" : "goat-si/goat",
    "github.event.pull_request.user.login": run.author ?? "someone",
  };
  const script = expression.replace(/'[^']*'|\b(?:vars|github)\.[a-zA-Z_.]+/g, (token) => {
    if (token.startsWith("'")) return JSON.stringify(token.slice(1, -1));
    NodeAssert.ok(token in values, "unknown value in runs-on: " + token);
    return JSON.stringify(values[token]);
  });
  return String(new Function("fromJSON", "return " + script)(JSON.parse));
}

NodeTest.test("native app builds run on lidge and mac-studio, and never for a fork or Dependabot pull request", () => {
  for (const [file, jobId, own, hosted] of [
    ["native-android.yml", "android-fast-compile", "self-hosted,linux,x64,lidge", "ubuntu-latest"],
    ["native-android.yml", "android", "self-hosted,linux,x64,lidge", "ubuntu-latest"],
    ["native-ios.yml", "ios", "self-hosted,macOS,ARM64,goat,mac-studio", "xcode-27"],
  ] as const) {
    const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, file), "utf8");
    NodeAssert.doesNotMatch(yml, /\n  pull_request_target:/, file);
    const job = parseWorkflowJobs(yml).get(jobId) ?? "";
    const runsOn = /\n    runs-on: (.+)\n/.exec(job)?.[1] ?? "";
    const label = file + ":" + jobId;
    NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request" }), own, label);
    NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "workflow_dispatch" }), own, label);
    NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request", fork: true }), hosted, label + " fork");
    NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request", author: "dependabot[bot]" }), hosted, label + " Dependabot");
    NodeAssert.equal(chosenRunner(runsOn, { on: false, event: "pull_request" }), hosted, label + " switch off");

    const steps = parseStepBlocks(job);
    NodeAssert.match(steps[0] ?? "", /\n        if: \$\{\{ runner\.environment == 'self-hosted' \}\}\n/, label);
    NodeAssert.match(steps[0] ?? "", /find "\$GITHUB_WORKSPACE" -mindepth 1 -maxdepth 1 -exec rm -rf/, label + " starts from an empty workspace");
    NodeAssert.match(steps[1] ?? "", /uses: actions\/checkout@/, label);
  }
});

// Android's Gradle entry once grew to 5.33 GB of the repository's 10 GB and evicted the Rust caches.
NodeTest.test("native-android.yml never uses the Actions cache, and lidge prepares its SDK before Gradle runs", () => {
  const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "native-android.yml"), "utf8");
  NodeAssert.doesNotMatch(yml, /uses: (?:actions\/cache|gradle\/)|\n          cache: /);
  NodeAssert.doesNotMatch(yml, /\n  push:/, "the push run only saved the cache");
  for (const [jobId, job] of parseWorkflowJobs(yml)) {
    const steps = parseStepBlocks(job);
    const java = steps.findIndex((step) => step.includes("uses: actions/setup-java@"));
    const prepare = steps.findIndex((step) => step.includes("run: bash scripts/ci-lidge-android.sh"));
    const gradle = steps.findIndex((step) => step.includes("./gradlew "));
    NodeAssert.ok(java > 0 && java < prepare && prepare < gradle, jobId);
    NodeAssert.match(steps[prepare] ?? "", /\n        if: \$\{\{ runner\.environment == 'self-hosted' \}\}\n/, jobId);
  }
});

const ANDROID_SCRIPT = NodePath.join(REPO_ROOT, "scripts", "ci-lidge-android.sh");

/** Runs ci-lidge-android.sh in a scratch HOME, with a curl that always fails: no test installs an SDK. */
function runAndroidScript(prepare: (home: string) => Record<string, string>) {
  const home = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-lidge-android-"));
  try {
    NodeFS.mkdirSync(NodePath.join(home, "bin"));
    NodeFS.writeFileSync(NodePath.join(home, "bin", "curl"), "#!/bin/sh\necho curl-called >&2\nexit 22\n", { mode: 0o755 });
    const envFile = NodePath.join(home, "github-env");
    NodeFS.writeFileSync(envFile, "");
    const res = NodeChild.spawnSync("bash", [ANDROID_SCRIPT], {
      env: { PATH: NodePath.join(home, "bin") + ":" + (process.env["PATH"] ?? ""), HOME: home, GITHUB_ENV: envFile, GOAT_LIDGE_FREE_GB_OVERRIDE: "100", ...prepare(home) },
      encoding: "utf8",
    });
    const caches = NodePath.join(home, ".cache/goat-ci/gradle/caches");
    return {
      status: res.status, output: res.stdout + res.stderr, env: NodeFS.readFileSync(envFile, "utf8").replaceAll(home, "~"),
      caches: NodeFS.existsSync(caches) ? NodeFS.readdirSync(caches).sort() : null,
    };
  } finally {
    NodeFS.rmSync(home, { recursive: true, force: true });
  }
}

/** An SDK folder with a package.xml for each package the script asks for, less the ones in without. */
function fakeSdk(folder: string, without: readonly string[] = []) {
  const list = /\nPACKAGES=\((.+)\)\n/.exec(NodeFS.readFileSync(ANDROID_SCRIPT, "utf8"))?.[1] ?? "";
  for (const name of [...list.matchAll(/"([^"]+)"/g)].map((match) => match[1] ?? "")) {
    if (without.includes(name)) continue;
    const dir = NodePath.join(folder, ...name.split(";"));
    NodeFS.mkdirSync(dir, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(dir, "package.xml"), "");
  }
}

function fakeGradle(home: string) {
  for (const [name, megabytes] of [["build-cache-1", 3], ["modules-2", 2]] as const) {
    const dir = NodePath.join(home, ".cache/goat-ci/gradle/caches", name);
    NodeFS.mkdirSync(dir, { recursive: true });
    NodeFS.writeFileSync(NodePath.join(dir, "x"), NodeCrypto.randomBytes(megabytes * 1024 * 1024));
  }
}

NodeTest.test("ci-lidge-android.sh uses the SDK and Gradle home on the slot's disk", () => {
  const slot = (home: string) => NodePath.join(home, ".cache/goat-ci/android-sdk");
  const kept = runAndroidScript((home) => { fakeSdk(slot(home)); fakeGradle(home); return { CARGO_BUILD_JOBS: "4" }; });
  NodeAssert.equal(kept.status, 0, kept.output);
  NodeAssert.equal(kept.env, "ANDROID_HOME=~/.cache/goat-ci/android-sdk\nANDROID_SDK_ROOT=~/.cache/goat-ci/android-sdk\nGRADLE_USER_HOME=~/.cache/goat-ci/gradle\n");
  NodeAssert.deepEqual(kept.caches, ["build-cache-1", "modules-2"]);

  const runner = runAndroidScript((home) => { fakeSdk(NodePath.join(home, "sdk")); return { ANDROID_HOME: NodePath.join(home, "sdk") }; });
  NodeAssert.match(runner.env, /^ANDROID_HOME=~\/sdk\n/, "a complete SDK on the runner is used");

  // An incomplete SDK is installed again; here the download fails, so the job stops.
  const partial = runAndroidScript((home) => { fakeSdk(slot(home), ["ndk;27.1.12297006"]); return {}; });
  NodeAssert.notEqual(partial.status, 0);
  NodeAssert.match(partial.output, /curl-called/);
  NodeAssert.equal(partial.env, "");
});

NodeTest.test("ci-lidge-android.sh keeps the Gradle home small and refuses an install on a full disk", () => {
  const sdk = (home: string) => fakeSdk(NodePath.join(home, ".cache/goat-ci/android-sdk"));
  const over = runAndroidScript((home) => { sdk(home); fakeGradle(home); return { GOAT_LIDGE_GRADLE_MAX_MB: "4" }; });
  NodeAssert.deepEqual(over.caches, ["modules-2"], "the build cache goes first");
  const far = runAndroidScript((home) => { sdk(home); fakeGradle(home); return { GOAT_LIDGE_GRADLE_MAX_MB: "1" }; });
  NodeAssert.equal(far.caches, null);
  const low = runAndroidScript((home) => { sdk(home); fakeGradle(home); return { GOAT_LIDGE_FREE_GB_OVERRIDE: "39" }; });
  NodeAssert.equal(low.status, 0, low.output);
  NodeAssert.equal(low.caches, null);
  const stop = runAndroidScript((home) => { sdk(home); fakeGradle(home); return { GOAT_LIDGE_FREE_GB_OVERRIDE: "9" }; });
  NodeAssert.equal(stop.status, 1);
  NodeAssert.match(stop.output, /less than 10 GB free/);
  NodeAssert.equal(stop.caches, null, "the caches go before the job stops");
  NodeAssert.equal(stop.env, "");
  const full = runAndroidScript(() => ({ GOAT_LIDGE_FREE_GB_OVERRIDE: "39" }));
  NodeAssert.equal(full.status, 1);
  NodeAssert.match(full.output, /less than 40 GB free/);
  NodeAssert.doesNotMatch(full.output, /curl-called/);
});

NodeTest.test("ci-lidge-android.sh installs the SDK and NDK versions of the Android project", () => {
  const script = NodeFS.readFileSync(ANDROID_SCRIPT, "utf8");
  const gradle = NodeFS.readFileSync(NodePath.join(REPO_ROOT, "apps/mobile-android/build.gradle.kts"), "utf8");
  const sdk = /goatCompileSdk = (\d+)/.exec(gradle)?.[1];
  const ndk = /goatNdkVersion = "([^"]+)"/.exec(gradle)?.[1];
  NodeAssert.ok(sdk && ndk);
  NodeAssert.ok(script.includes('"platforms;android-' + sdk + '"'));
  NodeAssert.ok(script.includes('"ndk;' + ndk + '"'));
});

NodeTest.test("jobs that can run self-hosted use the pnpm, Go and generic GitHub caches on hosted runners only", () => {
  const audited: string[] = [];
  for (const file of NodeFS.readdirSync(WORKFLOWS_DIR).filter((f) => /\.ya?ml$/.test(f)).sort()) {
    const yml = NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, file), "utf8");
    for (const [jobId, jobBlock] of parseWorkflowJobs(yml)) {
      const runsOn = /\n    runs-on: (.+)\n/.exec(jobBlock)?.[1] ?? "";
      if (!/self-hosted|lidge|mac-studio/.test(runsOn)) continue;
      for (const step of parseStepBlocks(jobBlock)) {
        const action = /uses: (actions\/(?:setup-node|cache(?:\/\w+)?))@/.exec(step)?.[1];
        if (!action) continue;
        const label = file + ":" + jobId + " " + action;
        audited.push(label);
        if (action.startsWith("actions/cache")) {
          NodeAssert.match(step, /\n        if: .*runner\.environment == 'github-hosted'/, label);
          continue;
        }
        const cache = /\n          cache: (.+)/.exec(step)?.[1]?.trim();
        // setup-node caches nothing unless asked.
        if (cache === undefined) continue;
        NodeAssert.ok(cache === "false" || /^\$\{\{ runner\.environment == 'github-hosted'(?: && [^|]+)?(?: && 'pnpm' \|\| '')? \}\}$/.test(cache), label + " cache: " + cache);
      }
    }
  }
  const label = "goat2-release.yml:desktop_other actions/setup-node";
  NodeAssert.ok(audited.includes(label), label + " was not audited");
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
  for (const label of ["ci.yml:rust-tests", "ci.yml:pr-web", "native-android.yml:android", "goat2-release.yml:host_xbuild", "goat2-release.yml:desktop_other"]) {
    NodeAssert.ok(audited.includes(label), label + " was not audited: " + audited.join(", "));
  }

  const good = parseWorkflowJobs(NodeFS.readFileSync(NodePath.join(WORKFLOWS_DIR, "ci.yml"), "utf8")).get("pr-web") ?? "";
  NodeAssert.match(runnerEnvProblem(good.replace("uses: " + RUNNER_ENV_ACTION, "uses: ./.github/actions/other")) ?? "", /right after checkout/);
  NodeAssert.match(runnerEnvProblem(good.replace("          slots: ${{ vars.LIDGE_RUNNER_SLOTS }}\n", "")) ?? "", /does not pass slots/);
  const action = NodeFS.readFileSync(NodePath.join(REPO_ROOT, ".github", "actions", "prepare-runner-env", "action.yml"), "utf8");
  for (const [input, name] of RUNNER_ENV_INPUTS) NodeAssert.ok(action.includes("        " + name + ": ${{ inputs." + input + " }}\n"), "action.yml must map " + input);
});
