// The release input preflight (release-input-preflight.sh) with a fake gh: what it refuses, what it lets through, that a
// slow or failing GitHub leaves the decision to prepare, and that it agrees with prepare in goat2-release.yml.
import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeTest from "node:test";

const SCRIPT = NodePath.join(import.meta.dirname, "release-input-preflight.sh");
const RELEASE_YML = NodePath.join(import.meta.dirname, "../../.github/workflows/goat2-release.yml");
const SHA = "f87a5d84591911d48e5276569cc0c3d7883a58a3";
const TAG = { EVENT_NAME: "push", REF_NAME: "goat2-v0.1.0-nightly.20261224.3", EVENT_SHA: SHA, GOAT2_RELEASES_PUBLISH: "true" };
const DISPATCH = { EVENT_NAME: "workflow_dispatch", INPUT_CHANNEL: "nightly", INPUT_STAGE: "stable", INPUT_PUBLISH: "false" };
const STABLE = { ...DISPATCH, INPUT_CHANNEL: "stable", INPUT_PUBLISH: "true", GOAT2_RELEASES_PUBLISH: "true" };

/** Runs the preflight. The fake gh records its arguments and runs `reply`. */
function preflight(env: Record<string, string>, reply = 'echo "behind 0"') {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-preflight-"));
  try {
    const log = NodePath.join(dir, "calls");
    NodeFS.writeFileSync(log, "");
    NodeFS.writeFileSync(NodePath.join(dir, "gh"), '#!/usr/bin/env bash\necho "$2" >> "$STUB_LOG"\n' + reply + "\n", { mode: 0o755 });
    const startedAt = performance.now();
    const run = NodeChild.spawnSync("bash", [SCRIPT], {
      encoding: "utf8",
      env: { PATH: dir + NodePath.delimiter + (process.env["PATH"] ?? ""), STUB_LOG: log, TMPDIR: dir, ...env },
    });
    const calls = NodeFS.readFileSync(log, "utf8").split("\n").filter(Boolean);
    const errors = run.stdout.split("\n").filter((line) => line.startsWith("::error::"));
    return { status: run.status, output: run.stdout + run.stderr, errors, calls, ms: performance.now() - startedAt };
  } finally {
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
}

const POSIX = { skip: process.platform === "win32" ? "bash on POSIX" : false };

NodeTest.test("lets every release path through", POSIX, () => {
  const compare = ["repos/goat-si/goat/compare/goat2..." + SHA];
  for (const [name, env, calls] of [
    ["nightly tag", TAG, compare],
    ["undated nightly tag", { ...TAG, REF_NAME: "goat2-v0.1.0-nightly.7" }, compare],
    ["stable tag", { ...TAG, REF_NAME: "goat2-v1.2.3" }, compare],
    ["dry-run tag without the publish variable", { ...TAG, REF_NAME: "goat2-dryrun-v1.2.3", GOAT2_RELEASES_PUBLISH: "", GOAT2_STABLE_HOLD: "true" }, compare],
    ["dispatch with defaults", DISPATCH, []],
    ["dispatch of a short sha", { ...DISPATCH, INPUT_SHA: SHA.slice(0, 7) }, ["repos/goat-si/goat/compare/goat2..." + SHA.slice(0, 7)]],
    ["stable dispatch", { ...STABLE, INPUT_VERSION: "0.2.0", INPUT_NIGHTLY_TAG: "goat2-v0.2.0-nightly.20261224.3" }, []],
    ["release candidate", { ...STABLE, INPUT_STAGE: "rc" }, []],
    ["hotfix", { ...STABLE, INPUT_HOTFIX_OVERRIDE: "INC-12 crash on start" }, []],
    ["hold switched off", { ...STABLE, GOAT2_STABLE_HOLD: " Off " }, []],
    ["stable dry run under a hold", { ...STABLE, INPUT_PUBLISH: "false", GOAT2_STABLE_HOLD: "true" }, []],
    ["nightly under a stable hold", { ...TAG, GOAT2_STABLE_HOLD: "true" }, compare],
  ] as const) {
    const run = preflight(env);
    NodeAssert.equal(run.status, 0, name + ": " + run.output);
    NodeAssert.deepEqual(run.calls, calls, name);
  }
});

NodeTest.test("refuses each bad input and names it", POSIX, () => {
  for (const [env, says] of [
    [{ ...TAG, EVENT_NAME: "schedule" }, /event 'schedule'/],
    [{ ...TAG, REF_NAME: "v1.2.3" }, /tag 'v1\.2\.3'/],
    [{ ...TAG, REF_NAME: "goat2-v1.2" }, /not a stable version/],
    [{ ...TAG, REF_NAME: "goat2-v1.2.3-beta.1" }, /not a nightly version/],
    [{ ...TAG, REF_NAME: "goat2-v01.2.3" }, /not a stable version/],
    [{ ...TAG, REF_NAME: "goat2-v0.1.0-nightly.20261332.1" }, /a day that does not exist/],
    [{ ...TAG, REF_NAME: "goat2-v0.1.0-nightly.20270229.1" }, /a day that does not exist/],
    [{ ...TAG, EVENT_SHA: "abc" }, /not a full commit SHA/],
    [{ ...TAG, GOAT2_RELEASES_PUBLISH: "" }, /GOAT2_RELEASES_PUBLISH is not 'true'/],
    [{ ...TAG, REF_NAME: "goat2-v1.2.3", GOAT2_STABLE_HOLD: "true" }, /on hold/],
    [{ ...DISPATCH, INPUT_CHANNEL: "beta" }, /channel 'beta'/],
    [{ ...DISPATCH, INPUT_PUBLISH: "yes" }, /publish 'yes'/],
    [{ ...DISPATCH, INPUT_STAGE: "rc" }, /stage 'rc' needs channel stable/],
    [{ ...DISPATCH, INPUT_STAGE: "ga" }, /stage 'ga'/],
    [{ ...DISPATCH, INPUT_VERSION: "1.2.3" }, /not a nightly version/],
    [{ ...DISPATCH, INPUT_NIGHTLY_TAG: "goat2-v0.1.0-nightly.1" }, /nightly_tag needs channel stable/],
    [{ ...DISPATCH, INPUT_HOTFIX_OVERRIDE: "INC-12 crash" }, /hotfix_override needs channel stable/],
    [{ ...DISPATCH, INPUT_SHA: "main" }, /sha 'main'/],
    [{ ...STABLE, INPUT_NIGHTLY_TAG: "goat2-v0.1.0" }, /nightly_tag 'goat2-v0\.1\.0'/],
    [{ ...STABLE, INPUT_VERSION: "1.2.3-nightly.1" }, /not a stable version/],
    [{ ...STABLE, INPUT_HOTFIX_OVERRIDE: "   INC-1   " }, /at least 8 characters/],
    [{ ...STABLE, GOAT2_RELEASES_PUBLISH: "false" }, /publish nothing/],
  ] as const) {
    const run = preflight(env);
    NodeAssert.equal(run.status, 1, run.output);
    NodeAssert.equal(run.errors.length, 1, run.output);
    NodeAssert.match(run.errors[0] ?? "", says);
  }
});

NodeTest.test("says everything that is wrong at once, before any network call", POSIX, () => {
  const run = preflight({ ...DISPATCH, INPUT_STAGE: "rc", INPUT_VERSION: "1", INPUT_SHA: "x", INPUT_PUBLISH: "true" });
  NodeAssert.equal(run.status, 1);
  NodeAssert.equal(run.errors.length, 4, run.output);
  NodeAssert.deepEqual(run.calls, []);
});

NodeTest.test("refuses a commit that is not on goat2", POSIX, () => {
  for (const reply of ['echo "ahead 1"', 'echo "diverged 3"']) {
    const run = preflight(TAG, reply);
    NodeAssert.equal(run.status, 1, run.output);
    NodeAssert.match(run.errors.join(), /f87a5d845919 is not on goat2/);
  }
});

NodeTest.test("a GitHub that fails, answers nonsense or hangs leaves ancestry to prepare, within the time limit", POSIX, () => {
  for (const reply of ["exit 1", 'echo "{}"', "exec sleep 30"]) {
    const run = preflight({ ...TAG, GOAT2_PREFLIGHT_API_SECONDS: "1" }, reply);
    NodeAssert.equal(run.status, 0, run.output);
    NodeAssert.match(run.output, /::notice::.*The next step checks it/);
    NodeAssert.ok(run.ms < 5_000, reply + " took " + run.ms + " ms");
  }
  NodeAssert.ok(preflight(TAG).ms < 5_000);
});

NodeTest.test("an input cannot write a workflow command", POSIX, () => {
  const run = preflight({ ...DISPATCH, INPUT_VERSION: "1\n::add-mask::x\n##[add-path]/tmp " + "y".repeat(500) });
  NodeAssert.equal(run.status, 1);
  NodeAssert.doesNotMatch(run.output, /::add-mask|##\[/);
  NodeAssert.ok(run.output.length < 400, run.output);
});

NodeTest.test("goat2-release.yml runs it first in prepare, with the inputs prepare reads and the same patterns", () => {
  const yml = NodeFS.readFileSync(RELEASE_YML, "utf8");
  const prepare = yml.slice(yml.indexOf("\n  prepare:\n"), yml.indexOf("\n  desktop_mac:\n"));
  const steps = prepare.split(/\n(?=      - )/).slice(1).map((step) => step.replace(/^\s*#.*\n/gm, ""));
  NodeAssert.match(steps[0] ?? "", /uses: actions\/checkout@/);
  NodeAssert.match(steps[0] ?? "", /sparse-checkout:\s*\|\n\s+scripts\/release\n/);
  const step = steps.find((candidate) => candidate.includes("release-input-preflight.sh")) ?? "";
  NodeAssert.match(step, /\n        run: bash scripts\/release\/release-input-preflight\.sh\n/);
  NodeAssert.match(step, /\n        timeout-minutes: 1\n/);
  const validate = steps.find((candidate) => candidate.startsWith("      - name: Validate release trigger and metadata\n")) ?? "";
  NodeAssert.match(validate, /^      - name: Validate release trigger and metadata\n/);
  const envOf = (text: string) => [...text.matchAll(/\n          ([A-Z][A-Z0-9_]+: \$\{\{ .+ \}\})(?=\n)/g)].map((match) => match[1] as string);
  NodeAssert.ok(envOf(validate).length > 8);
  NodeAssert.deepEqual(
    envOf(step).filter((line) => !line.startsWith("GOAT2_RELEASES_PUBLISH: ")),
    envOf(validate).filter((line) => !line.startsWith("EXPLICIT_PROMOTED_SHA: ")),
  );
  NodeAssert.ok(envOf(step).includes("GOAT2_RELEASES_PUBLISH: ${{ vars.GOAT2_RELEASES_PUBLISH }}"));
  const script = NodeFS.readFileSync(SCRIPT, "utf8");
  for (const name of ["nightly_ver_re", "nightly_tag_re", "stable_ver_re"]) {
    const line = (text: string) => new RegExp("^\\s*(" + name + "='.+')$", "m").exec(text)?.[1];
    NodeAssert.ok(line(script), name);
    NodeAssert.equal(line(script), line(validate), name);
  }
});

NodeTest.test("legacy and malformed holds fail closed without overriding the canonical hold", POSIX, () => {
  for (const [canonical, legacy, blockedBy] of [
    ["off", "true", "GOAT_STABLE_HOLD"],
    ["", "unexpected", "GOAT_STABLE_HOLD"],
    ["f alse", "0", "GOAT2_STABLE_HOLD"],
    ["1", "false", "GOAT2_STABLE_HOLD"],
  ] as const) {
    const run = preflight({ ...STABLE, GOAT2_STABLE_HOLD: canonical, GOAT_STABLE_HOLD: legacy });
    NodeAssert.equal(run.status, 1, run.output);
    NodeAssert.ok(run.errors.join().includes(blockedBy), run.output);
  }
  NodeAssert.equal(preflight({ ...STABLE, GOAT_STABLE_HOLD: " FaLse " }).status, 0);
  NodeAssert.equal(preflight({ ...STABLE, INPUT_PUBLISH: "false", GOAT_STABLE_HOLD: "yes" }).status, 0);
  NodeAssert.equal(preflight({ ...TAG, GOAT_STABLE_HOLD: "yes" }).status, 0);
});
