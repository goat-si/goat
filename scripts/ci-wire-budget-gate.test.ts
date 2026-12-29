// PR Fast Gate and the wire budget: ci.yml decides which pull requests run wire-budget.yml, and the gate passes only when
// a wire budget that was asked for succeeded. Runs the "changes" and gate scripts taken out of ci.yml with bash and git.
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

const WORKFLOWS = NodePath.join(import.meta.dirname, "..", ".github", "workflows");
const ciYml = NodeFS.readFileSync(NodePath.join(WORKFLOWS, "ci.yml"), "utf8");
const wireYml = NodeFS.readFileSync(NodePath.join(WORKFLOWS, "wire-budget.yml"), "utf8");
const withoutComments = (yml: string) => yml.replace(/^\s*#.*\n/gm, "");

function job(yml: string, id: string): string {
  const block = yml.split(/\n(?=  [a-z0-9-]+:\n)/).find((candidate) => candidate.startsWith("  " + id + ":\n"));
  NodeAssert.ok(block, "no job " + id);
  return block;
}

/** The `run: |` script of the step called `name`, unindented. */
function script(jobBlock: string, name: string): string {
  const step = jobBlock.split(/\n(?=      - )/).find((candidate) => candidate.startsWith("      - name: " + name + "\n"));
  const run = /\n        run: \|\n((?:          .*(?:\n|$)|\n)+)/.exec(step ?? "")?.[1];
  NodeAssert.ok(run, "no script in step " + name);
  return run.replace(/^ {10}/gm, "");
}

const git = (cwd: string, ...args: string[]) =>
  NodeChild.execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false", ...args], { cwd, encoding: "utf8" });

const LABELS_OFF = {
  IS_DRAFT: "false", HAS_CI_RUN: "false", HAS_CI_TRAIN: "false", HAS_CI_RUST_FULL: "false", HAS_CI_RUST_TEST: "false", HAS_CI_MACOS: "false",
  HAS_CI_WEB: "false", HAS_CI_PEN: "false", HAS_CI_FULL: "false",
};

/** The outputs of ci.yml's change detection for a pull request that adds `paths`. */
function detect(paths: string[], env: Record<string, string> = {}): Map<string, string> {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-wire-gate-"));
  try {
    git(dir, "init", "-q");
    git(dir, "commit", "-q", "--allow-empty", "-m", "base");
    for (const path of paths) {
      NodeFS.mkdirSync(NodePath.dirname(NodePath.join(dir, path)), { recursive: true });
      NodeFS.writeFileSync(NodePath.join(dir, path), "x\n");
    }
    git(dir, "add", "-A");
    git(dir, "commit", "-q", "--allow-empty", "-m", "head");
    const output = NodePath.join(dir, "output");
    NodeFS.writeFileSync(output, "");
    const run = NodeChild.spawnSync("bash", ["-c", script(job(ciYml, "changes"), "Classify changed paths and PR opt-in labels")], {
      cwd: dir,
      encoding: "utf8",
      env: { PATH: process.env["PATH"] ?? "", HOME: dir, GITHUB_OUTPUT: output, EVENT_NAME: "pull_request", BEFORE_SHA: "", ...LABELS_OFF, ...env },
    });
    NodeAssert.equal(run.status, 0, run.stderr);
    return new Map(NodeFS.readFileSync(output, "utf8").trim().split("\n").map((line) => line.split("=", 2) as [string, string]));
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

/** The gate script's exit code with every other job green and the wire budget as given. */
function gate(wireNeeded: string, wireResult: string): number | null {
  const names = [...job(ciYml, "ci-pr-gate").matchAll(/\n          (R_[A-Z_]+): /g)].map((match) => match[1] as string);
  NodeAssert.ok(names.includes("R_WIRE_BUDGET"), "the gate does not read the wire budget's result");
  const env = Object.fromEntries(names.map((name) => [name, "success"]));
  return NodeChild.spawnSync("bash", ["-c", script(job(ciYml, "ci-pr-gate"), "Verify PR checks")], {
    env: { PATH: process.env["PATH"] ?? "", PR_MODE: "fast", ...env, WIRE_NEEDED: wireNeeded, R_WIRE_BUDGET: wireResult },
  }).status;
}

const POSIX = { skip: process.platform === "win32" ? "bash and git on POSIX" : false };

NodeTest.test("a pull request that touches a wire path asks for the wire budget, and others do not", POSIX, () => {
  for (const path of [
    "crates/goat2-host/src/lib.rs", "crates/goat2-host-ws/src/lib.rs", "crates/goat2-contracts/src/lib.rs",
    "crates/goat2-thread-store/src/lib.rs", "scripts/metrics/wire/budgets.json", ".github/workflows/wire-budget.yml",
    "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", "package.json",
  ]) {
    NodeAssert.equal(detect([path]).get("wire"), "true", path);
  }
  for (const path of ["docs/a.md", "apps/web/src/a.ts", "crates/goat2-mesh/src/lib.rs", "apps/web/package.json"]) {
    NodeAssert.equal(detect([path]).get("wire"), "false", path);
  }
  NodeAssert.equal(detect(["docs/a.md", "crates/goat2-host-kit/src/lib.rs"]).get("wire"), "true", "one wire path among others");
  NodeAssert.equal(detect([]).get("wire"), "true", "an empty diff fails open");
});

NodeTest.test("a draft asks for the wire budget only with a label that runs the fast subset", POSIX, () => {
  const paths = ["crates/goat2-host-ws/src/lib.rs"];
  NodeAssert.equal(detect(paths, { IS_DRAFT: "true" }).get("wire"), "false");
  for (const label of ["HAS_CI_RUN", "HAS_CI_FULL", "HAS_CI_RUST_FULL"]) {
    NodeAssert.equal(detect(paths, { IS_DRAFT: "true", [label]: "true" }).get("wire"), "true", label);
  }
});

NodeTest.test("PR Fast Gate fails unless a wire budget that was asked for succeeded", POSIX, () => {
  NodeAssert.equal(gate("true", "success"), 0);
  NodeAssert.equal(gate("false", "skipped"), 0);
  for (const result of ["failure", "cancelled", "skipped", ""]) NodeAssert.equal(gate("true", result), 1, "needed, " + result);
  NodeAssert.equal(gate("false", "failure"), 1);
});

NodeTest.test("PR Fast Gate fails unless every Fast Rust check that was asked for succeeded", POSIX, () => {
  const run = (env: Record<string, string>) => {
    const names = [...job(ciYml, "ci-pr-gate").matchAll(/\n          (R_[A-Z_]+): /g)].map((match) => match[1] as string);
    return NodeChild.spawnSync("bash", ["-c", script(job(ciYml, "ci-pr-gate"), "Verify PR checks")], {
      env: { PATH: process.env["PATH"] ?? "", PR_MODE: "fast", ...Object.fromEntries(names.map((name) => [name, "success"])), ...env },
    }).status;
  };
  const checks = [
    ["RUST_NEEDED", "R_FAST_RUST"],
    ["RUST_MORE_NEEDED", "R_FAST_RUST_MORE"],
    ["WINDOWS_RUST_NEEDED", "R_FAST_WINDOWS"],
    ["WINDOWS_RUST_MORE_NEEDED", "R_FAST_WINDOWS_MORE"],
  ] as const;
  const skipped = Object.fromEntries([...checks.map(([, r]) => r), "R_FAST_RUST_GOLDEN"].map((name) => [name, "skipped"]));
  NodeAssert.equal(run({ RUST_NEEDED: "false", RUST_MORE_NEEDED: "false", WINDOWS_RUST_NEEDED: "false", WINDOWS_RUST_MORE_NEEDED: "false", GOLDEN_NEEDED: "false", ...skipped }), 0, "no Rust change");
  // Stage 1 single-runner PR: fast-rust runs, fast-rust-more and fast-windows* cleanly skip.
  NodeAssert.equal(
    run({
      RUST_NEEDED: "true", RUST_MORE_NEEDED: "false", WINDOWS_RUST_NEEDED: "false", WINDOWS_RUST_MORE_NEEDED: "false", GOLDEN_NEEDED: "false",
      R_FAST_RUST: "success", R_FAST_RUST_MORE: "skipped", R_FAST_WINDOWS: "skipped", R_FAST_WINDOWS_MORE: "skipped", R_FAST_RUST_GOLDEN: "skipped",
    }),
    0,
    "Stage 1 single-runner Rust PR",
  );
  // Every activated Rust / Windows job must succeed (skipped/cancelled/failure fails the gate).
  for (const [needed, check] of checks) {
    for (const result of ["skipped", "cancelled", "failure"]) {
      NodeAssert.equal(run({ [needed]: "true", [check]: result }), 1, needed + " " + check + " " + result);
    }
    // Even when not needed, a failure or cancellation still fails the gate.
    for (const result of ["cancelled", "failure"]) {
      NodeAssert.equal(run({ [needed]: "false", [check]: result }), 1, needed + "=false " + check + " " + result);
    }
  }
  NodeAssert.equal(run({ RUST_NEEDED: "true", GOLDEN_NEEDED: "true", R_FAST_RUST_GOLDEN: "skipped" }), 1);
});

NodeTest.test("the golden vectors run when goat2-contracts, the workspace or the vectors are affected", POSIX, () => {
  const plan = (vectors: string, parts: string) => {
    const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-parts-"));
    try {
      NodeFS.writeFileSync(NodePath.join(dir, "python3"), "#!/bin/sh\necho '" + parts + "'\n", { mode: 0o755 });
      const output = NodePath.join(dir, "output");
      const res = NodeChild.spawnSync("bash", ["-c", script(job(ciYml, "changes"), "Plan the parts of the Fast Rust checks")], {
        env: { PATH: dir + ":" + (process.env["PATH"] ?? ""), EVENT_NAME: "pull_request", BEFORE_SHA: "", RUST_FULL: "false", VECTORS: vectors, GITHUB_OUTPUT: output }, encoding: "utf8",
      });
      NodeAssert.equal(res.status, 0, res.stderr);
      return NodeFS.readFileSync(output, "utf8");
    } finally {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  };
  NodeAssert.match(plan("false", '["other","contracts"]'), /\ngolden=true\n/);
  NodeAssert.match(plan("true", '["other"]'), /\ngolden=true\n/);
  NodeAssert.equal(plan("false", '["other"]'), 'parts=["other"]\ngolden=false\n');
  // The planning step runs for Rust changes only, so a change of the vectors alone has to count as one.
  const detected = detect(["packages/goat2-client/fixtures/golden/a.json"]);
  NodeAssert.deepEqual([detected.get("rust"), detected.get("vectors")], ["true", "true"]);
  NodeAssert.ok(job(ciYml, "changes").includes("\n      golden: $" + "{{ steps.rust_parts.outputs.golden }}\n"));
});

NodeTest.test("ci.yml calls wire-budget.yml for pull requests, and the workflow leaves them to ci.yml", () => {
  const caller = withoutComments(job(ciYml, "wire-budget"));
  NodeAssert.match(caller, /\n    needs: \[changes\]\n/);
  NodeAssert.match(caller, /\n    if: .*github\.event_name == 'pull_request' && needs\.changes\.outputs\.wire == 'true'/);
  NodeAssert.match(caller, /\n    uses: \.\/\.github\/workflows\/wire-budget\.yml(?:\n|$)/);
  NodeAssert.match(job(ciYml, "ci-pr-gate"), /\n    needs: \[[^\]]*\bwire-budget\b/);
  NodeAssert.match(job(ciYml, "changes"), /\n      wire: \$\{\{ steps\.detect\.outputs\.wire \}\}\n/);

  const workflow = withoutComments(wireYml);
  NodeAssert.match(workflow, /\n  workflow_call:\n/);
  NodeAssert.doesNotMatch(workflow, /\n  pull_request:/, "a pull request would run it twice");
  // In a called workflow github.workflow is the caller's name: the caller's own group would cancel the caller.
  const group = /\nconcurrency:\n  group: (.+)\n/.exec(workflow)?.[1] ?? "";
  NodeAssert.match(group, /^wire-budget-/);
  NodeAssert.doesNotMatch(group, /github\.workflow\b/);
  // ci.yml alone picks the pull requests. A second condition here could skip one the gate waits for.
  const condition = /\n    if: (.+)\n/.exec(job(workflow, "wire-budget"))?.[1] ?? "";
  NodeAssert.doesNotMatch(condition, /pull_request\b|labels|draft/);
});

NodeTest.test("ci.yml and wire-budget.yml name the same paths", () => {
  const filters = [...(/\n    paths:\n((?:      - .+\n)+)/.exec(wireYml)?.[1] ?? "").matchAll(/- "(.+)"/g)].map((match) => match[1] as string);
  NodeAssert.ok(filters.length > 5);
  const pattern = new RegExp(/\n          wire_re='(.+)'\n/.exec(ciYml)?.[1] ?? "(?!)");
  for (const filter of filters) {
    const sample = filter.replace("goat2-host*", "goat2-host-x").replace("**", "a/b.rs");
    NodeAssert.match(sample, pattern, filter);
  }
  NodeAssert.equal(pattern.source.split("|").length, filters.length, "one alternative per path filter");
});
