// The "Windows unit tests" job of ci.yml (windows-tests): that it tests goat2-host-ports, and that a failure there fails the
// job and the Cross-platform check. The key store's ACL and sharing tests are #[cfg(windows)] and run in no other CI job, and
// a crate that WINDOWS_TEST_CRATES does not name is skipped without a word.
// Runs the workflow's own scripts with bash and a stand-in cargo, so nothing is built.
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

import { CI_YML_URL, jobField, jobSteps, releaseJobBlock, stepScript } from "./release/release-workflow-yaml.ts";

const REPO_ROOT = NodePath.join(import.meta.dirname, "..");
const ciYml = NodeFS.readFileSync(CI_YML_URL, "utf8");
const windowsTests = releaseJobBlock(ciYml, "windows-tests");
const crossPlatform = releaseJobBlock(ciYml, "cross-platform");

function step(block: string, name: string): string {
  const found = jobSteps(block).get(name);
  NodeAssert.ok(found, "no step " + name);
  return found;
}

/** The job's folded (>-) WINDOWS_TEST_CRATES value, as the runner passes it to the script. */
function windowsTestCrates(): string {
  const folded = /\n      WINDOWS_TEST_CRATES: >-\n((?:        \S.*\n)+)/.exec(windowsTests)?.[1];
  NodeAssert.ok(folded, "windows-tests has no WINDOWS_TEST_CRATES list");
  return folded.trim().split(/\s*\n\s*/).join(" ");
}

/** Runs a workflow script the way a "shell: bash" step does. An empty PATH and no startup files, so that only the stand-in
 *  can be cargo: bash reads ~/.bashrc when its stdin is a socket, as here, and that file can put the real one on PATH. */
function runScript(script: string, env: Record<string, string>, prelude = ""): NodeChild.SpawnSyncReturns<string> {
  return NodeChild.spawnSync("/bin/bash", ["--noprofile", "--norc", "-eo", "pipefail", "-c", prelude + script], {
    encoding: "utf8",
    env: { PATH: "/nonexistent", ...env },
  });
}

function runTestStep(cargoExit: number): { status: number | null; stderr: string; calls: string[][] } {
  const cargo = "cargo() { local IFS=$'\\t'; echo \"CARGO$IFS$*\"; return " + cargoExit + "; }\n";
  const run = runScript(stepScript(step(windowsTests, "Run Windows unit tests")), { WINDOWS_TEST_CRATES: windowsTestCrates() }, cargo);
  const calls = run.stdout.split("\n").filter((line) => line.startsWith("CARGO\t")).map((line) => line.split("\t").slice(1));
  return { status: run.status, stderr: run.stderr, calls };
}

NodeTest.test("windows-tests runs every lib test of goat2-host-ports", () => {
  const { status, stderr, calls } = runTestStep(0);
  NodeAssert.equal(status, 0, stderr);
  NodeAssert.equal(calls.length, 1);
  const args = calls[0] ?? [];
  const crates = args.flatMap((arg, index) => (args[index - 1] === "-p" ? [arg] : []));
  NodeAssert.ok(crates.includes("goat2-host-ports"), "WINDOWS_TEST_CRATES must list goat2-host-ports (it has " + crates.join(", ") + ")");
  // Nothing else in the command, so no test filter, --skip or --exclude.
  NodeAssert.deepEqual(args.filter((arg, index) => arg !== "-p" && args[index - 1] !== "-p"), ["test", "--locked", "--no-fail-fast", "--lib"]);
  for (const crate of crates) {
    NodeAssert.ok(NodeFS.existsSync(NodePath.join(REPO_ROOT, "crates", crate, "Cargo.toml")), crate + " is not a crate of this workspace");
  }
});

NodeTest.test("the key store's Windows tests are in the lib target that windows-tests runs, and none is ignored", () => {
  const read = (path: string) => NodeFS.readFileSync(NodePath.join(REPO_ROOT, "crates/goat2-host-ports/src/mcp", path), "utf8");
  NodeAssert.match(read("keys.rs"), /\n#\[cfg\(all\(test, windows\)\)\]\nmod windows_tests;\n/);
  const tests = read("keys/windows_tests.rs");
  for (const name of ["a_changed_folder_acl_fails_closed", "a_file_in_use_is_not_recorded_and_the_store_opens_later"]) {
    NodeAssert.ok(tests.includes("\n#[test]\nfn " + name + "() {\n"), name);
  }
  NodeAssert.doesNotMatch(tests, /#\[[^\]]*\bignore\b/);
});

NodeTest.test("a failed Windows unit test fails windows-tests", () => {
  NodeAssert.equal(runTestStep(101).status, 101);
  NodeAssert.doesNotMatch(windowsTests, /\n +continue-on-error:/);
  // An if: could skip the step, an env: of its own could replace the crate list, and another shell would not run this script.
  NodeAssert.doesNotMatch(step(windowsTests, "Run Windows unit tests"), /\n        (?:env|if|shell):/);
});

NodeTest.test("windows-tests runs on Windows in the full, rust and windows lanes", () => {
  NodeAssert.match(jobField(windowsTests, "    ", "runs-on"), /^windows-/);
  NodeAssert.equal(
    jobField(windowsTests, "    ", "if"),
    "$" + "{{ github.event_name == 'workflow_dispatch' && (inputs.lane == 'full' || inputs.lane == 'rust' || inputs.lane == 'windows') }}",
  );
});

NodeTest.test("Cross-platform, which a release needs, fails unless windows-tests passed", () => {
  NodeAssert.match(jobField(crossPlatform, "    ", "needs"), /[[ ]windows-tests[\],]/);
  // Without always() a failed windows-tests would skip this job instead of failing it.
  NodeAssert.equal(
    jobField(crossPlatform, "    ", "if"),
    "$" + "{{ always() && github.event_name == 'workflow_dispatch' && (inputs.lane == 'full' || inputs.lane == 'rust') }}",
  );
  const gate = step(crossPlatform, "Require Windows lint, Windows unit tests, Windows Pen tests and macOS");
  NodeAssert.ok(gate.includes("\n          WINDOWS_TESTS_RESULT: $" + "{{ needs.windows-tests.result }}\n"));
  NodeAssert.doesNotMatch(crossPlatform, /\n +continue-on-error:|\n        if:/);
  const results = { WINDOWS_LINT_RESULT: "success", WINDOWS_TESTS_RESULT: "success", WINDOWS_PEN_TESTS_RESULT: "success", MACOS_RESULT: "success" };
  NodeAssert.equal(runScript(stepScript(gate), results).status, 0);
  for (const result of ["failure", "cancelled", "skipped"]) {
    NodeAssert.notEqual(runScript(stepScript(gate), { ...results, WINDOWS_TESTS_RESULT: result }).status, 0, result);
  }
});
