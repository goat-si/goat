// Exercise PR Fast Gate and change detection directly from ci.yml with bash and git.
import "../packages/shared/src/testing/gitEnv.setup.ts";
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

function gate(overrides: Record<string, string>): number | null {
  const names = [...job(ciYml, "ci-pr-gate").matchAll(/\n          (R_[A-Z_]+): /g)].map((match) => match[1] as string);
  NodeAssert.ok(names.includes("R_WIRE_BUDGET"), "the gate does not read the wire budget's result");
  const env = Object.fromEntries(names.map((name) => [name, "success"]));
  return NodeChild.spawnSync("bash", ["-c", script(job(ciYml, "ci-pr-gate"), "Verify PR checks")], {
    env: { PATH: process.env["PATH"] ?? "", PR_MODE: "fast", ...env, ...overrides },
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

NodeTest.test("PR Fast Gate accepts a required Fast Rust or wire skip only with its own reuse proof", POSIX, () => {
  const checks = [
    ["RUST_NEEDED", "R_FAST_RUST", "REUSED_FAST_RUST"],
    ["RUST_MORE_NEEDED", "R_FAST_RUST_MORE", "REUSED_FAST_RUST_MORE"],
    ["WINDOWS_RUST_NEEDED", "R_FAST_WINDOWS", "REUSED_FAST_WINDOWS_RUST"],
    ["WINDOWS_RUST_MORE_NEEDED", "R_FAST_WINDOWS_MORE", "REUSED_FAST_WINDOWS_RUST_MORE"],
    ["WIRE_NEEDED", "R_WIRE_BUDGET", "REUSED_WIRE_BUDGET"],
  ] as const;
  const proofs = Object.fromEntries(checks.map(([, , flag]) => [flag, "true"]));
  const skipped = Object.fromEntries([...checks.map(([, r]) => r), "R_FAST_RUST_GOLDEN"].map((name) => [name, "skipped"]));
  const inactive = { ...Object.fromEntries(checks.map(([needed]) => [needed, "false"])), GOLDEN_NEEDED: "false", ...skipped };
  NodeAssert.equal(gate(inactive), 0, "no Rust or wire change");
  NodeAssert.equal(gate({ ...inactive, RUST_NEEDED: "true", R_FAST_RUST: "success" }), 0, "Stage 1 single-runner Rust PR");
  for (const [needed, check, proof] of checks) {
    const output = proof.toLowerCase();
    const id = check.slice(2).toLowerCase().replaceAll("_", "-");
    NodeAssert.ok(job(ciYml, "ci-pr-gate").includes(proof + ": $" + "{{ needs.changes.outputs." + output + " }}"), proof);
    NodeAssert.ok(job(ciYml, id).includes("needs.changes.outputs." + output + " != 'true'"), id);
    const required = { [needed]: "true", [check]: "skipped" };
    NodeAssert.equal(gate({ [needed]: "true" }), 0, check);
    NodeAssert.equal(gate({ [needed]: "false", [check]: "skipped" }), 0, check);
    NodeAssert.equal(gate(required), 1, check);
    NodeAssert.equal(gate({ ...required, [proof]: "true" }), 0, proof);
    NodeAssert.equal(gate({ ...required, ...proofs, [proof]: "false" }), 1, proof);
    NodeAssert.equal(gate({ ...required, [proof]: "TRUE" }), 1, proof);
    for (const result of ["cancelled", "failure", ""]) {
      for (const active of ["true", "false"]) {
        NodeAssert.equal(gate({ [needed]: active, [check]: result }), 1, check + " " + result);
        NodeAssert.equal(gate({ [needed]: active, [check]: result, [proof]: "true" }), 1, proof + " " + result);
      }
    }
  }
  NodeAssert.equal(gate({ ...proofs, RUST_NEEDED: "true", GOLDEN_NEEDED: "true", R_FAST_RUST_GOLDEN: "skipped" }), 1);
  NodeAssert.equal(gate({ ...proofs, R_POLICY: "skipped" }), 1);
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
