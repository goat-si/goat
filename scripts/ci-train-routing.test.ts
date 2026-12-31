// Contract tests for Stage 2 `ci:train` changed-area routing, `pr-web-browser` runner/cache safety,
// and `PR Fast Gate` activation enforcement in `.github/workflows/ci.yml`.
import "../packages/shared/src/testing/gitEnv.setup.ts";
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

const REPO_ROOT = NodePath.join(import.meta.dirname, "..");
const CI_YML_PATH = NodePath.join(REPO_ROOT, ".github", "workflows", "ci.yml");
const ciYml = NodeFS.readFileSync(CI_YML_PATH, "utf8");

function job(yml: string, id: string): string {
  const block = yml.split(/\n(?=  [a-z0-9-]+:\n)/).find((candidate) => candidate.startsWith("  " + id + ":\n"));
  NodeAssert.ok(block, "no job " + id);
  return block;
}

function script(jobBlock: string, name: string): string {
  const step = jobBlock.split(/\n(?=      - )/).find((candidate) => candidate.startsWith("      - name: " + name + "\n"));
  const run = /\n        run: \|\n((?:          .*(?:\n|$)|\n)+)/.exec(step ?? "")?.[1];
  NodeAssert.ok(run, "no script in step " + name);
  return run.replace(/^ {10}/gm, "");
}

const git = (cwd: string, ...args: string[]) =>
  NodeChild.execFileSync(
    "git",
    ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", ...args],
    { cwd, encoding: "utf8" },
  );

const LABELS_OFF = {
  IS_DRAFT: "false",
  HAS_CI_RUN: "false",
  HAS_CI_TRAIN: "false",
  HAS_CI_RUST_FULL: "false",
  HAS_CI_RUST_TEST: "false",
  HAS_CI_MACOS: "false",
  HAS_CI_WEB: "false",
  HAS_CI_FULL: "false",
};

function detect(paths: string[], env: Record<string, string> = {}): Map<string, string> {
  return detectWithContents(Object.fromEntries(paths.map((path) => [path, "x\n"])), env);
}

function runGate(overrides: Record<string, string> = {}): number | null {
  const gateBlock = job(ciYml, "ci-pr-gate");
  const rNames = [...gateBlock.matchAll(/\n          (R_[A-Z_]+): /g)].map((m) => m[1] as string);
  const env: Record<string, string> = {
    PATH: process.env["PATH"] ?? "",
    PR_MODE: "fast",
    ...Object.fromEntries(rNames.map((n) => [n, "success"])),
    ...overrides,
  };
  return NodeChild.spawnSync("bash", ["-c", script(gateBlock, "Verify PR checks")], { env }).status;
}

function chosenRunner(runsOn: string, run: { on: boolean; event: string; fork?: boolean; author?: string }): string {
  const expression = /^\$\{\{ (.+) \}\}$/.exec(runsOn)?.[1];
  if (expression === undefined) return runsOn;
  const values: Record<string, unknown> = {
    "vars.LIDGE_RUNNERS": run.on ? "on" : "",
    "vars.MAC_STUDIO_RUNNERS": run.on ? "on" : "",
    "github.event_name": run.event,
    "github.repository": "goat-si/goat",
    "github.event.pull_request.head.repo.full_name":
      run.event !== "pull_request" ? "" : run.fork ? "someone/goat" : "goat-si/goat",
    "github.event.pull_request.user.login": run.author ?? "someone",
  };
  const compiled = expression.replace(/'[^']*'|\b(?:vars|github)\.[a-zA-Z_.]+/g, (token) => {
    if (token.startsWith("'")) return JSON.stringify(token.slice(1, -1));
    NodeAssert.ok(token in values, "unknown value in runs-on: " + token);
    return JSON.stringify(values[token]);
  });
  return String(new Function("fromJSON", "return " + compiled)(JSON.parse));
}

const POSIX = { skip: process.platform === "win32" ? "bash and git on POSIX" : false };

NodeTest.test("Stage 1 individual PR without ci:train stays fast-only", POSIX, () => {
  const res = detect(["crates/goat2-mesh/src/lib.rs", "apps/web/src/composer/editor.ts"]);
  NodeAssert.equal(res.get("train"), "false");
  NodeAssert.equal(res.get("train_escalated"), "false");
  NodeAssert.equal(res.get("ts"), "true");
  NodeAssert.equal(res.get("rust"), "true");
  NodeAssert.equal(res.get("pr_rust_test"), "false");
  NodeAssert.equal(res.get("pr_rust_clippy"), "false");
  NodeAssert.equal(res.get("pr_macos"), "false");
  NodeAssert.equal(res.get("pr_web"), "false");
});

NodeTest.test("ci:train routes Rust-only diff to changed-crate pr-rust-test only", POSIX, () => {
  const res = detect(["crates/goat2-mesh/src/lib.rs"], { HAS_CI_TRAIN: "true" });
  NodeAssert.equal(res.get("train"), "true");
  NodeAssert.equal(res.get("train_escalated"), "false");
  NodeAssert.equal(res.get("pr_rust_test"), "true");
  NodeAssert.equal(res.get("pr_rust_clippy"), "false");
  NodeAssert.equal(res.get("pr_macos"), "false");
  NodeAssert.equal(res.get("pr_web"), "false");
});

NodeTest.test("ci:train routes Web/UI-only diff to scoped pr-web (not full) and skips Rust/macOS", POSIX, () => {
  const res = detect(["apps/web/src/composer/editor.ts"], { HAS_CI_TRAIN: "true" });
  NodeAssert.equal(res.get("train"), "true");
  NodeAssert.equal(res.get("train_escalated"), "false");
  NodeAssert.equal(res.get("pr_rust_test"), "false");
  NodeAssert.equal(res.get("pr_rust_clippy"), "false");
  NodeAssert.equal(res.get("pr_macos"), "false");
  NodeAssert.equal(res.get("pr_web"), "true");
  NodeAssert.equal(res.get("pr_web_full"), "false");
});

NodeTest.test("ci:train routes macOS / Swift / install-script diffs to pr-macos", POSIX, () => {
  for (const path of [
    "apps/desktop/native/computer-use-helper/WindowSettle.swift",
    "scripts/install-goat2-server.sh",
    "pen/install/install.sh",
    "crates/goat2-host-cua/src/lib.rs",
    "crates/goat2-host-service/src/update.rs",
  ]) {
    const res = detect([path], { HAS_CI_TRAIN: "true" });
    NodeAssert.equal(res.get("pr_macos"), "true", path);
    NodeAssert.equal(res.get("train_escalated"), "false", path);
  }
  // Swift helper change alone must not activate Web/UI slice.
  const swiftOnly = detect(["apps/desktop/native/computer-use-helper/WindowSettle.swift"], { HAS_CI_TRAIN: "true" });
  NodeAssert.equal(swiftOnly.get("pr_web"), "false");
  // Native iOS app changes are owned by native-ios.yml, not ci.yml pr-macos.
  const iosOnly = detect(["apps/mobile-ios/Sources/App/Main.swift"], { HAS_CI_TRAIN: "true" });
  NodeAssert.equal(iosOnly.get("pr_macos"), "false");
});

NodeTest.test("ci:train escalates shared core changes to full PR test matrix", POSIX, () => {
  for (const path of [
    "crates/goat2-contracts/src/lib.rs",
    "Cargo.lock",
    "Cargo.toml",
    ".github/workflows/ci.yml",
    "packages/contracts/src/index.ts",
    "packages/contracts-rs/schema.json",
    "scripts/ci-select-web-tests.py",
  ]) {
    const res = detect([path], { HAS_CI_TRAIN: "true" });
    NodeAssert.equal(res.get("train_escalated"), "true", path);
    NodeAssert.equal(res.get("rust_full"), "true", path);
    NodeAssert.equal(res.get("pr_rust_test"), "true", path);
    NodeAssert.equal(res.get("pr_rust_clippy"), "true", path);
    NodeAssert.equal(res.get("pr_macos"), "true", path);
    NodeAssert.equal(res.get("pr_web"), "true", path);
    NodeAssert.equal(res.get("pr_web_full"), "true", path);
  }
});

NodeTest.test("ci:train exempts Draft PR from draft-skip and stays no-op on docs-only diff", POSIX, () => {
  const draftWeb = detect(["apps/web/src/composer/editor.ts"], { IS_DRAFT: "true", HAS_CI_TRAIN: "true" });
  NodeAssert.equal(draftWeb.get("mode"), "fast");
  NodeAssert.equal(draftWeb.get("pr_web"), "true");

  const docs = detect(["docs/RELEASE.md"], { HAS_CI_TRAIN: "true" });
  NodeAssert.equal(docs.get("ts"), "false");
  NodeAssert.equal(docs.get("rust"), "false");
  NodeAssert.equal(docs.get("pr_rust_test"), "false");
  NodeAssert.equal(docs.get("pr_web"), "false");
  NodeAssert.equal(docs.get("pr_macos"), "false");
});

NodeTest.test("pr-web-browser enforces fork/Dependabot runner safety and distinct job name", () => {
  const block = job(ciYml, "pr-web-browser");
  const name = /\n    name: (.+)\n/.exec(block)?.[1]?.trim();
  NodeAssert.equal(name, "PR Web browser (opt-in)");
  NodeAssert.notEqual(name, "Web browser", "must stay distinct from REQUIRED_CI_JOBS");

  const runsOn = /\n    runs-on: (.+)\n/.exec(block)?.[1] ?? "";
  NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request" }), "self-hosted,linux,x64,lidge");
  NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request", fork: true }), "ubuntu-latest");
  NodeAssert.equal(chosenRunner(runsOn, { on: true, event: "pull_request", author: "dependabot[bot]" }), "ubuntu-latest");
  NodeAssert.equal(chosenRunner(runsOn, { on: false, event: "pull_request" }), "ubuntu-latest");

  NodeAssert.doesNotMatch(block, /test:browser-perf/, "browser-perf must stay excluded from PR train runs");
});

NodeTest.test("Plan PR Web test slices handles ci:train scoped, ci:web, ci:full, and escalation cleanly", POSIX, () => {
  const planWeb = (env: Record<string, string>, mockSelectorOut?: string): Map<string, string> => {
    const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-plan-web-"));
    try {
      if (mockSelectorOut !== undefined) {
        NodeFS.writeFileSync(
          NodePath.join(dir, "python3"),
          `#!/bin/sh\ncat <<'EOF'\n${mockSelectorOut}\nEOF\n`,
          { mode: 0o755 },
        );
      }
      const output = NodePath.join(dir, "output");
      NodeFS.writeFileSync(output, "");
      const res = NodeChild.spawnSync(
        "bash",
        ["-c", script(job(ciYml, "changes"), "Plan PR Web test slices")],
        {
          cwd: dir,
          encoding: "utf8",
          env: {
            PATH: (mockSelectorOut !== undefined ? dir + ":" : "") + (process.env["PATH"] ?? ""),
            GITHUB_OUTPUT: output,
            PR_WEB: "false",
            PR_WEB_FULL: "false",
            HAS_CI_TRAIN: "false",
            HAS_CI_FULL: "false",
            TRAIN_ESCALATED: "false",
            ...env,
          },
        },
      );
      NodeAssert.equal(res.status, 0, res.stderr);
      return new Map(
        NodeFS.readFileSync(output, "utf8")
          .trim()
          .split("\n")
          .map((line) => line.split("=", 2) as [string, string]),
      );
    } finally {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  };

  // No web slice -> dummy shard + browser off.
  const inactive = planWeb({});
  NodeAssert.equal(inactive.get("shards"), '["build-desktop"]');
  NodeAssert.equal(inactive.get("pr_web_browser"), "false");

  // Explicit ci:web (without ci:train or ci:full) -> 4 full unit shards, browser off (existing behavior).
  const ciWeb = planWeb({ PR_WEB: "true", PR_WEB_FULL: "true" });
  NodeAssert.equal(ciWeb.get("shards"), '["build-desktop","unit-1-of-3","unit-2-of-3","unit-3-of-3"]');
  NodeAssert.equal(ciWeb.get("pr_web_browser"), "false");

  // ci:full or train escalation -> 4 full unit shards + full browser.
  for (const key of ["HAS_CI_FULL", "TRAIN_ESCALATED"]) {
    const full = planWeb({ [key]: "true" });
    NodeAssert.equal(full.get("shards"), '["build-desktop","unit-1-of-3","unit-2-of-3","unit-3-of-3"]');
    NodeAssert.equal(full.get("pr_web_browser"), "true");
    NodeAssert.equal(full.get("pr_web_browser_mode"), "full");
  }

  // ci:train scoped Web/UI -> delegates to ci-select-web-tests.py.
  const scoped = planWeb(
    { PR_WEB: "true", HAS_CI_TRAIN: "true" },
    'shards=["build-desktop","unit-changed"]\npr_web_browser=true\npr_web_browser_mode=changed',
  );
  NodeAssert.equal(scoped.get("shards"), '["build-desktop","unit-changed"]');
  NodeAssert.equal(scoped.get("pr_web_browser"), "true");
  NodeAssert.equal(scoped.get("pr_web_browser_mode"), "changed");

  // Both ci:web + ci:train -> keeps full unit shards AND train-selected browser slice.
  const combined = planWeb(
    { PR_WEB: "true", PR_WEB_FULL: "true", HAS_CI_TRAIN: "true" },
    'shards=["build-desktop","unit-changed"]\npr_web_browser=true\npr_web_browser_mode=changed',
  );
  NodeAssert.equal(combined.get("shards"), '["build-desktop","unit-1-of-3","unit-2-of-3","unit-3-of-3"]');
  NodeAssert.equal(combined.get("pr_web_browser"), "true");
  NodeAssert.equal(combined.get("pr_web_browser_mode"), "changed");
});

NodeTest.test("PR Fast Gate fails whenever an activated train/opt-in slice is skipped or fails", POSIX, () => {
  NodeAssert.equal(runGate(), 0);
  for (const [neededKey, resultKey] of [
    ["TS_NEEDED", "R_FAST_TS"],
    ["RUST_NEEDED", "R_FAST_RUST"],
    ["RUST_MORE_NEEDED", "R_FAST_RUST_MORE"],
    ["WINDOWS_RUST_NEEDED", "R_FAST_WINDOWS"],
    ["WINDOWS_RUST_MORE_NEEDED", "R_FAST_WINDOWS_MORE"],
    ["PR_RUST_TEST_NEEDED", "R_PR_RUST_TEST"],
    ["PR_RUST_CLIPPY_NEEDED", "R_PR_RUST_CLIPPY"],
    ["PR_MACOS_NEEDED", "R_PR_MACOS"],
    ["PR_WEB_NEEDED", "R_PR_WEB"],
    ["PR_WEB_BROWSER_NEEDED", "R_PR_WEB_BROWSER"],
  ] as const) {
    NodeAssert.equal(runGate({ [neededKey]: "true", [resultKey]: "success" }), 0, `${neededKey} success`);
    NodeAssert.equal(runGate({ [neededKey]: "false", [resultKey]: "skipped" }), 0, `${neededKey} skipped`);
    NodeAssert.equal(runGate({ [neededKey]: "true", [resultKey]: "skipped" }), 1, `${neededKey} activated-skipped`);
    NodeAssert.equal(runGate({ [neededKey]: "true", [resultKey]: "failure" }), 1, `${neededKey} failure`);
  }
  // All opt-in slices validly reused (0 runners spawned -> skipped, *_NEEDED=false) passes cleanly.
  NodeAssert.equal(
    runGate({
      PR_RUST_TEST_NEEDED: "false",
      R_PR_RUST_TEST: "skipped",
      PR_WEB_NEEDED: "false",
      R_PR_WEB: "skipped",
      PR_WEB_BROWSER_NEEDED: "false",
      R_PR_WEB_BROWSER: "skipped",
      REUSED_SUMMARY: "pr-rust-test:core@abcdef012345,pr-web:unit-changed@fedcba543210",
    }),
    0,
  );
});

NodeTest.test("incremental slice reuse enforces permissions, fork/Dependabot/ci:no-reuse guards, proof steps, and Stage 3 isolation", () => {
  // Workflow-level permissions stay contents: read; only changes gets actions: read.
  const workflowTop = ciYml.split("\njobs:\n", 1)[0] ?? "";
  NodeAssert.match(workflowTop, /\npermissions:\n  contents: read\n/);
  NodeAssert.doesNotMatch(workflowTop, /actions:\s*(?:read|write)/);

  const changesBlock = job(ciYml, "changes");
  NodeAssert.match(changesBlock, /\n    permissions:\n      contents: read\n      actions: read\n/);
  const reuseStep = changesBlock
    .split(/\n(?=      - )/)
    .find((s) => s.startsWith("      - name: Resolve incremental slice reuse proofs\n"));
  NodeAssert.ok(reuseStep, "changes must have Resolve incremental slice reuse proofs step");
  NodeAssert.match(reuseStep, /GH_TOKEN:.*head\.repo\.full_name == github\.repository.*dependabot\[bot\].*ci:no-reuse/);
  NodeAssert.match(reuseStep, /REUSE_DISABLED_REASON:.*'fork'.*'dependabot'.*'ci:no-reuse'/);
  NodeAssert.match(reuseStep, /run: python3 -I scripts\/ci-slice-reuse\.py/);
  // Isolated mode (-I) on every Python script in `changes` prevents stdlib shadowing from `scripts/*.py` (C-Gate P0-2).
  NodeAssert.doesNotMatch(changesBlock, /\bpython3 (?!-I\b)scripts\//);

  // Every opt-in PR slice job emits a success()-gated Slice proof step only when reuse_enabled == 'true'.
  for (const jobId of ["pr-rust-test", "pr-rust-clippy", "pr-macos", "pr-web", "pr-web-browser"]) {
    const block = job(ciYml, jobId);
    const proofStep = block
      .split(/\n(?=      - )/)
      .find((s) => s.startsWith("      - name: Slice proof [v1 "));
    NodeAssert.ok(proofStep, `${jobId} must emit a Slice proof step`);
    NodeAssert.match(proofStep, /if: \$\{\{ success\(\) && needs\.changes\.outputs\.reuse_enabled == 'true' && /);
  }

  // Stage 3 workflow_dispatch full-suite jobs MUST NEVER reference reuse outputs or emit slice proofs.
  for (const fullJobId of ["rust-lint", "rust-tests", "macos", "web-desktop", "web-browser"]) {
    const block = job(ciYml, fullJobId);
    NodeAssert.doesNotMatch(block, /reuse_enabled|slice_fingerprints|Slice proof/);
  }
});

function detectWithContents(
  files: Record<string, string>,
  env: Record<string, string> = {},
  classifier = script(job(ciYml, "changes"), "Classify changed paths and PR opt-in labels"),
): Map<string, string> {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-ci-stage1-"));
  try {
    git(dir, "init", "-q");
    git(dir, "commit", "-q", "--allow-empty", "-m", "base");
    for (const [rel, body] of Object.entries(files)) {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(dir, rel)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(dir, rel), body);
    }
    git(dir, "add", "-A");
    git(dir, "commit", "-q", "--allow-empty", "-m", "head");
    const output = NodePath.join(dir, "output");
    NodeFS.writeFileSync(output, "");
    const run = NodeChild.spawnSync(
      "bash",
      ["-c", classifier],
      {
        cwd: dir,
        encoding: "utf8",
        env: {
          PATH: process.env["PATH"] ?? "",
          HOME: dir,
          GITHUB_OUTPUT: output,
          EVENT_NAME: "pull_request",
          BEFORE_SHA: "",
          ...LABELS_OFF,
          ...env,
        },
      },
    );
    NodeAssert.equal(run.status, 0, run.stderr);
    return new Map(
      NodeFS.readFileSync(output, "utf8")
        .trim()
        .split("\n")
        .map((line) => line.split("=", 2) as [string, string]),
    );
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

function hygieneScope(paths: string[], env: Record<string, string> = {}): Map<string, string> {
  return detectWithContents(
    Object.fromEntries(paths.map((path) => [path, "x\n"])),
    env,
    script(job(ciYml, "hygiene"), "Classify Repo Hygiene self-test scope"),
  );
}

NodeTest.test("Stage 1 fast optimization scopes runners: pure Rust vs Windows-touching vs ci:train", POSIX, () => {
  // Pure cross-platform Rust PR: 1 Linux Rust runner (lib-bins), 0 Windows runners, static checks on the TS runner.
  const pureRust = detectWithContents({ "crates/goat2-mesh/src/lib.rs": "pub fn ok() -> usize { 1 }\n" });
  NodeAssert.equal(pureRust.get("ts"), "true");
  NodeAssert.equal(pureRust.get("ts_code"), "false");
  NodeAssert.equal(pureRust.get("ts_web"), "false");
  NodeAssert.equal(pureRust.get("rust"), "true");
  NodeAssert.equal(pureRust.get("rust_target_scope"), "lib-bins");
  NodeAssert.equal(pureRust.get("rust_more"), "false");
  NodeAssert.equal(pureRust.get("windows_rust"), "false");
  NodeAssert.equal(pureRust.get("windows_rust_more"), "false");

  // Platform cfg / cfg! / all|any cfg / Unix OS API / Windows path / Cargo.toml / >64 KiB diff triggers 1 Windows runner (lib-bins) on Stage 1.
  const largeWinDiff = "#[cfg(windows)]\npub fn w() {}\n" + "pub fn filler() -> usize { 42 }\n".repeat(4000);
  for (const [label, files] of [
    ["cfg(windows)", { "crates/goat2-mesh/src/lib.rs": "#[cfg(windows)]\npub fn w() {}\n" }],
    ["cfg!(windows)", { "crates/goat2-mesh/src/lib.rs": "pub fn w() -> bool { cfg!(windows) }\n" }],
    ["cfg(all(unix))", { "crates/goat2-mesh/src/lib.rs": "#[cfg(all(unix, not(test)))]\npub fn u() {}\n" }],
    ["multiline target_os", { "crates/goat2-mesh/src/lib.rs": "#[cfg(any(\n  target_os = \"macos\",\n))]\npub fn m() {}\n" }],
    ["large >64KiB diff (no SIGPIPE)", { "crates/goat2-mesh/src/lib.rs": largeWinDiff }],
    ["std::os::unix", { "crates/goat2-mesh/src/lib.rs": "use std::os::unix::fs::PermissionsExt;\n" }],
    ["windows path", { "crates/goat2-host-service/src/windows_acl.rs": "pub fn acl() {}\n" }],
    ["Cargo.toml", { "crates/goat2-mesh/Cargo.toml": "[package]\nname = \"goat2-mesh\"\n" }],
  ] as const) {
    const res = detectWithContents(files);
    NodeAssert.equal(res.get("windows_rust"), "true", label);
    NodeAssert.equal(res.get("windows_rust_more"), "false", label);
    NodeAssert.equal(res.get("rust_target_scope"), "lib-bins", label);
  }

  // Stage 2 ci:train ALWAYS escalates Rust + Windows to full all-targets multi-part checks.
  const trainRust = detectWithContents(
    { "crates/goat2-mesh/src/lib.rs": "pub fn ok() -> usize { 1 }\n" },
    { HAS_CI_TRAIN: "true" },
  );
  NodeAssert.equal(trainRust.get("rust_target_scope"), "all-targets");
  NodeAssert.equal(trainRust.get("rust_more"), "true");
  NodeAssert.equal(trainRust.get("windows_rust"), "true");
  NodeAssert.equal(trainRust.get("windows_rust_more"), "true");
  NodeAssert.equal(trainRust.get("ts_code"), "true");
  NodeAssert.equal(trainRust.get("ts_web"), "true");

  // Non-web TS package skips @goat2/web typecheck/entry-bundle while checking non-web packages; Web PR and web-imported scripts run all.
  const nonWebTs = detect(["apps/chrome-extension/src/background.ts"]);
  NodeAssert.equal(nonWebTs.get("ts"), "true");
  NodeAssert.equal(nonWebTs.get("ts_code"), "true");
  NodeAssert.equal(nonWebTs.get("ts_web"), "false");
  const webTs = detect(["apps/web/src/App.tsx"]);
  NodeAssert.equal(webTs.get("ts"), "true");
  NodeAssert.equal(webTs.get("ts_code"), "true");
  NodeAssert.equal(webTs.get("ts_web"), "true");
  const webImportedScript = detect(["scripts/lib/ratchet-recessed-precision.ts"]);
  NodeAssert.equal(webImportedScript.get("ts_code"), "true");
  NodeAssert.equal(webImportedScript.get("ts_web"), "true");
});

NodeTest.test("Repo Hygiene path-gates heavy self-tests on Stage 1 PRs and fails open on ci:train/push", POSIX, () => {
  const normal = hygieneScope(["apps/web/src/App.tsx", "crates/goat2-mesh/src/lib.rs"]);
  NodeAssert.equal(normal.get("release_tests"), "false");
  NodeAssert.equal(normal.get("ademark_tests"), "false");
  NodeAssert.equal(normal.get("installer_tests"), "false");

  NodeAssert.equal(hygieneScope(["scripts/install-goat2-server.sh"]).get("installer_tests"), "true");
  NodeAssert.equal(hygieneScope(["apps/desktop/resources/release-public-key.pem"]).get("installer_tests"), "true");
  NodeAssert.equal(hygieneScope(["scripts/release/host-size.ts"]).get("release_tests"), "true");
  NodeAssert.equal(hygieneScope(["apps/desktop/src/runtime/compileCache.ts"]).get("ademark_tests"), "true");
  NodeAssert.equal(hygieneScope(["apps/desktop/src/bench/benchSink.ts"]).get("ademark_tests"), "true");
  NodeAssert.equal(hygieneScope(["apps/desktop/src/test-fixtures/cleanTestEnv.ts"]).get("ademark_tests"), "true");

  // ci:train, ci:full, and push fail open to all three self-test suites.
  for (const key of ["HAS_CI_TRAIN", "HAS_CI_FULL", "EVENT_NAME"]) {
    const open = hygieneScope(["apps/web/src/App.tsx"], { [key]: key === "EVENT_NAME" ? "push" : "true" });
    NodeAssert.equal(open.get("release_tests"), "true");
    NodeAssert.equal(open.get("ademark_tests"), "true");
    NodeAssert.equal(open.get("installer_tests"), "true");
  }
});

NodeTest.test("Every ready PR requires policy even when path, label or bot filters skip other jobs", POSIX, () => {
  for (const result of ["skipped", "failure", "cancelled", ""]) {
    NodeAssert.equal(runGate({ R_POLICY: result }), 1, result);
    NodeAssert.equal(runGate({ R_POLICY: result, BOT_SKIP: "true", R_HYGIENE: "skipped", R_CHANGES: "skipped" }), 1);
  }
  NodeAssert.equal(runGate({ BOT_SKIP: "true", R_HYGIENE: "skipped", R_CHANGES: "skipped" }), 0);
  NodeAssert.equal(runGate({ R_CHANGES: "skipped" }), 1);
  NodeAssert.equal(runGate({ R_POLICY: "skipped", IS_DRAFT: "true" }), 0);
  const policy = job(ciYml, "repo-policy"), gate = job(ciYml, "ci-pr-gate");
  NodeAssert.match(ciYml, /\n  pull_request:\n    types: \[[^\]]*\bedited\b[^\]]*\]\n  workflow_dispatch:/);
  NodeAssert.match(policy, /\n    if: \$\{\{ github.event_name == 'pull_request' && !github.event.pull_request.draft \}\}\n/);
  NodeAssert.match(policy, /\n    runs-on: ubuntu-latest\n/);
  NodeAssert.match(policy, /pnpm\/action-setup@[^\n]+\n        with:\n          version: \$\{\{ steps\.base_pnpm\.outputs\.pnpm_version \}\}/);
  NodeAssert.doesNotMatch(policy, /(?:package_json_file|node-version-file):.*runner\.temp/);
  NodeAssert.doesNotMatch(job(ciYml, "fast-typescript"), /check:ratchets/);
  NodeAssert.doesNotMatch(policy, /\n    needs:|continue-on-error|reuse_enabled/);
  NodeAssert.match(gate, /\n    needs: \[[^\]]*\brepo-policy\b/);
  NodeAssert.match(gate, /\n    if: \$\{\{ always\(\) && github.event_name == 'pull_request' \}\}\n/);
  NodeAssert.match(gate, /R_POLICY: \$\{\{ needs.repo-policy.result \}\}/);
  for (const path of ["apps/mobile-ios/Sources/App.swift", "apps/mobile-android/app/src/Main.kt", "docs/note.md",
    "crates/goat2-mesh/src/lib.rs", "apps/web/src/editor.ts"]) {
    for (const train of ["true", "false"]) {
      const out = detect([path], { HAS_CI_TRAIN: train });
      NodeAssert.equal(out.get("train"), train);
      NodeAssert.equal(out.get("rust"), String(path.startsWith("crates/")), path);
      NodeAssert.equal(out.get("ts"), String(/\.(rs|ts)$/.test(path)), path);
    }
  }
});

NodeTest.test("Train relief requires an exact PR, current head and successful latest CI gate", POSIX, () => {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-train-proof-"));
  try {
    const sha = "a".repeat(40), entries = [{ pr: 42, sha }];
    const base = { ref: "goat2", sha: "b".repeat(40) };
    const source = { number: 42, base, state: "open", draft: false, labels: [], head: { sha, ref: "one", repo: { full_name: "test/repo", fork: false } } };
    const run = { id: 11, event: "pull_request", head_sha: sha, pull_requests: [{ number: 42, base }], conclusion: "success", display_title: "CI fast 42/merge", created_at: "2026-01-02T00:00:00Z" };
    const gate = { name: "PR Fast Gate", head_sha: sha, conclusion: "success" };
    const policyGate = { ...gate, name: "Repo Ratchets & Bloat Gate" };
    const output = NodePath.join(dir, "output"), event = NodePath.join(dir, "event");
    const policy = job(ciYml, "repo-policy");
    NodeAssert.match(policy, /if: .*head\.repo\.full_name == github\.repository && contains\(.*'ci:train'\)/);
    const verify = (pr = source, latest = run, job = gate, manifest = entries, ratchets = policyGate, total = 2, cmp = "diverged") => {
      const body = "\x60\x60\x60train-manifest\r\n" + JSON.stringify(manifest) + "\r\n\x60\x60\x60";
      NodeFS.writeFileSync(event, JSON.stringify({ pull_request: { number: 80, base, body } }));
      NodeFS.writeFileSync(output, "");
      NodeFS.writeFileSync(NodePath.join(dir, "gh"), `#!/bin/sh
case "$2" in
  graphql) echo '${baseChange("")}';;
  repos/test/repo/pulls/42) echo '${JSON.stringify(pr)}';;
  repos/test/repo/compare/*) echo '${JSON.stringify({ status: cmp })}';;
  repos/test/repo/actions/workflows/ci.yml/runs?event=pull_request\\&head_sha=${sha}\\&*) echo '${JSON.stringify({ total_count: 1, workflow_runs: [latest] })}';;
  repos/test/repo/actions/runs/11/jobs?filter=latest*) echo '${JSON.stringify({ total_count: total, jobs: [job, ratchets] })}';;
  *) exit 1;;
esac\n`, { mode: 0o755 });
      const result = NodeChild.spawnSync("python3", ["-I", "-c", script(policy, "Verify train constituents")], {
        env: { PATH: dir + ":" + process.env["PATH"], GITHUB_REPOSITORY: "test/repo",
          GITHUB_EVENT_PATH: event, GITHUB_OUTPUT: output, RUNNER_TEMP: dir },
      });
      if (result.status !== 0) NodeAssert.equal(NodeFS.readFileSync(output, "utf8"), "");
      return result.status;
    };
    NodeAssert.equal(verify(), 0);
    NodeAssert.deepEqual(JSON.parse(NodeFS.readFileSync(NodePath.join(dir, "train-manifest.json"), "utf8")), entries);
    NodeAssert.equal(verify(source, run, gate, entries, policyGate, 101), 1);
    NodeAssert.equal(verify({ ...source, base: { ...base, ref: "other" } }), 1);
    NodeAssert.equal(verify({ ...source, base: { ...base, sha } }), 1);
    NodeAssert.equal(verify({ ...source, base: { ...base, sha } }, run, gate, entries, policyGate, 2, "ahead"), 0);
    NodeAssert.equal(verify(source, run, gate, entries, { ...policyGate, conclusion: "skipped" }), 1);
    NodeAssert.equal(verify({ ...source, head: { sha: "b".repeat(40) } }), 1);
    NodeAssert.equal(verify(source, { ...run, pull_requests: [{ number: 43, base }] }), 1);
    NodeAssert.equal(verify(source, run, { ...gate, head_sha: "b".repeat(40) }), 1);
    NodeAssert.equal(verify(source, run, gate, entries.concat(entries)), 1);
    for (const c of ["skipped", "cancelled", "failure"]) NodeAssert.equal(verify(source, run, { ...gate, conclusion: c }), 1);
  } finally { NodeFS.rmSync(dir, { recursive: true, force: true }); }
});

const baseHistory = (timelineItems: unknown) => JSON.stringify({ data: { repository: { pullRequest: { timelineItems } } } });
const baseChange = (at: string) => baseHistory({ filteredCount: at ? 3 : 0, nodes: at ? [{ createdAt: at }] : [] });

NodeTest.test("A train accepts a stacked member only on the branch of an earlier member", POSIX, () => {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-train-stack-"));
  try {
    type Member = { pr: number; ref: string; base: string; ranOn?: string; sha?: string; pinned?: string; repo?: string; draft?: boolean; state?: string; contains?: string; conclusion?: string; ratchets?: string; retargeted?: string; history?: unknown; label?: string; title?: string; gone?: boolean };
    const root = { ref: "goat2", sha: "f".repeat(40) }, event = NodePath.join(dir, "event"), output = NodePath.join(dir, "output");
    const refusal = (members: Member[]): string => {
      const replies: Record<string, unknown> = {}, shas = new Map(members.map((m) => [m.ref, m.sha ?? String(m.pr).repeat(40)]));
      for (const m of members) {
        const sha = m.sha ?? String(m.pr).repeat(40), full_name = m.repo ?? "test/repo";
        const base = m.base === "goat2" ? root : { ref: m.base, sha: "e".repeat(40) };
        replies[`pulls/${m.pr}`] = { number: m.pr, base, state: m.state ?? "open", draft: m.draft ?? false, labels: m.label ? [{ name: m.label }] : [],
          head: { sha, ref: m.ref, repo: m.gone ? null : { id: 7, full_name, fork: full_name !== "test/repo" } } };
        replies[`compare/${shas.get(m.base)}...${sha}`] = { status: m.contains ?? "ahead" };
        replies[`actions/workflows/ci.yml/runs?event=pull_request&head_sha=${sha}&per_page=100`] = { total_count: 1, workflow_runs: [{ id: m.pr, event: "pull_request", head_sha: sha,
          pull_requests: m.repo || m.gone ? [] : [{ number: m.pr, base: { ref: m.ranOn ?? m.base } }], head_branch: m.ref, head_repository: { id: 7 },
          display_title: m.title ?? `CI fast ${m.pr}/merge`, conclusion: m.conclusion ?? "success", created_at: "2026-01-02T00:00:00Z" }] };
        replies[`actions/runs/${m.pr}/jobs?filter=latest&per_page=100`] = { total_count: 2, jobs: ["PR Fast Gate", "Repo Ratchets & Bloat Gate"]
          .map((name) => ({ name, head_sha: sha, conclusion: name === "PR Fast Gate" ? "success" : m.ratchets ?? "success" })) };
      }
      const cases = Object.entries(replies).map(([path, body]) => `'repos/test/repo/${path}') echo '${JSON.stringify(body)}';;`);
      const changes = members.map((m) => `*BASE_REF_CHANGED*AUTOMATIC_BASE_CHANGE_SUCCEEDED*BASE_REF_FORCE_PUSHED*BASE_REF_DELETED*number=${m.pr}) echo '${m.history === undefined ? baseChange(m.retargeted ?? "") : baseHistory(m.history)}';;`);
      NodeFS.writeFileSync(NodePath.join(dir, "gh"), `#!/bin/sh\ncase "$2" in\ngraphql) case "$*" in\n${changes.join("\n")}\nesac;;\n${cases.join("\n")}\n*) exit 1;;\nesac\n`, { mode: 0o755 });
      const manifest = JSON.stringify(members.map((m) => ({ pr: m.pr, sha: m.pinned ?? m.sha ?? String(m.pr).repeat(40) })));
      NodeFS.writeFileSync(event, JSON.stringify({ pull_request: { number: 80, base: root, body: "\x60\x60\x60train-manifest\n" + manifest + "\n\x60\x60\x60" } }));
      NodeFS.writeFileSync(output, "");
      const result = NodeChild.spawnSync("python3", ["-I", "-c", script(job(ciYml, "repo-policy"), "Verify train constituents")], { encoding: "utf8",
        env: { PATH: dir + ":" + process.env["PATH"], GITHUB_REPOSITORY: "test/repo", GITHUB_EVENT_PATH: event, GITHUB_OUTPUT: output, RUNNER_TEMP: dir } });
      NodeAssert.equal(NodeFS.readFileSync(output, "utf8") !== "", result.status === 0, "only an accepted train gets a manifest");
      return result.status === 0 ? "" : result.stderr.trim();
    };
    const a: Member = { pr: 1, ref: "a", base: "goat2" }, b: Member = { pr: 2, ref: "b", base: "a" }, c: Member = { pr: 3, ref: "c", base: "b" };
    const solo: Member = { pr: 4, ref: "solo", base: "goat2" }, fork: Member = { ...a, repo: "someone/repo" };
    for (const train of [[a, { ...b, retargeted: "2026-01-01T23:59:59Z" }], [a, b, c], [a, solo, b, c], [solo, a, b, { ...c, base: "a" }], [fork, solo], [solo, { ...fork, ref: "solo" }], [{ ...fork, ref: "goat2" }]]) NodeAssert.equal(refusal(train), "");
    const noParent = /earlier same-repository member/, notReady = /not ready at its pinned head/;
    const refused: [RegExp, Member[]][] = [
      [noParent, [b]], [noParent, [solo, b]], [noParent, [b, a]], [noParent, [a, c, b]],
      [noParent, [{ ...a, base: "b" }, b]], [noParent, [{ ...a, base: "a" }]], [noParent, [fork, b]], [noParent, [a, { ...b, repo: "someone/repo" }]],
      [/already used/, [a, { ...solo, ref: "a" }, b]], [/already used/, [a, { ...b, ref: "goat2" }]],
      [/is itself a train/, [{ ...a, label: "ci:train" }, b]], [/is itself a train/, [{ ...a, title: "CI train 1/merge" }, b]],
      [/No successful latest CI run/, [{ ...a, gone: true }]], [/Repo Ratchets & Bloat Gate did not pass/, [a, { ...b, ratchets: "skipped" }]],
      [notReady, [{ ...a, pinned: "9".repeat(40) }, b]], [notReady, [{ ...a, state: "closed" }, b]], [notReady, [a, { ...b, draft: true }]],
      ...["diverged", "behind", "identical"].map((contains): [RegExp, Member[]] => [/does not contain the pinned head/, [a, { ...b, contains }]]),
      [/No successful latest CI run/, [a, { ...b, ranOn: "goat2" }]], [/No successful latest CI run/, [a, { ...b, conclusion: "failure" }]],
      ...["2026-01-02T00:00:00Z", "2026-01-03T00:00:00Z"].map((retargeted): [RegExp, Member[]] => [/predates its last base change/, [a, { ...b, retargeted }]]),
      ...[null, { filteredCount: 0, nodes: null }, { filteredCount: 2, nodes: [] }, { filteredCount: 1, nodes: [{ createdAt: "" }] }, { filteredCount: 1, nodes: [null] }]
        .map((history): [RegExp, Member[]] => [/Unreadable base history/, [a, { ...b, history }]]),
    ];
    for (const [reason, train] of refused) NodeAssert.match(refusal(train), reason, JSON.stringify(train));
  } finally { NodeFS.rmSync(dir, { recursive: true, force: true }); }
});
