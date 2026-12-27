import assert from "node:assert/strict";
import { mkdir, mkdtemp, readFile, rm, symlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, it } from "node:test";
import {
  HANDOFF_SCHEMA,
  MAX_HANDOFF_BYTES,
  RELEASE_WORKFLOW_PATH,
  REQUEST_SCHEMA,
  WINDOWS_SIGNPATH_JOB_NAME,
  WINDOWS_WORKFLOW_PATH,
  buildRequest,
  checkChildRun,
  checkParentJobs,
  checkParentRun,
  checkRequestRecord,
  childConclusion,
  checkRequest,
  chooseDispatchRef,
  countSignatures,
  findChildRun,
  listHandoffFiles,
  runCli,
  type HandoffFile,
  type RawBinding,
} from "./windows-handoff.ts";

const SHA = "0123456789abcdef0123456789abcdef01234567";
const OTHER_SHA = "fedcba9876543210fedcba9876543210fedcba98";
const SHORT = SHA.slice(0, 12);
const REPO = "goat-si/goat";
const NIGHTLY: RawBinding = {
  sha: SHA, tag: "goat2-dryrun-v0.1.0-nightly.20261211.4", version: "0.1.0-nightly.20261211.4", channel: "nightly",
  dryRun: "true", parentRunId: "4242", requestId: "4242-2",
};
const STABLE: RawBinding = { ...NIGHTLY, tag: "goat2-v0.2.0", version: "0.2.0", channel: "stable", dryRun: "false" };
const STABLE_PROMOTED: RawBinding = { ...STABLE, promotedNightlyTag: "goat2-v0.1.0-nightly.20261211.4" };

function io(env: Record<string, string>): { env: Record<string, string>; write: (text: string) => void; lines: string[] } {
  const lines: string[] = [];
  return { env, write: (text) => lines.push(text), lines };
}

async function withDir<T>(body: (dir: string) => Promise<T>): Promise<T> {
  const dir = await mkdtemp(join(tmpdir(), "goat2-handoff-test-"));
  try {
    return await body(dir);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
}

async function readOutputs(path: string): Promise<Record<string, string>> {
  const outputs: Record<string, string> = {};
  for (const line of (await readFile(path, "utf8")).split("\n").filter(Boolean)) {
    const eq = line.indexOf("=");
    outputs[line.slice(0, eq)] = line.slice(eq + 1);
  }
  return outputs;
}

describe("chooseDispatchRef", () => {
  const push = { eventName: "push", refType: "tag", refName: NIGHTLY.tag, tag: NIGHTLY.tag, sha: SHA, githubSha: SHA, goat2TipSha: "" };
  const branchDispatch = { ...push, eventName: "workflow_dispatch", refType: "branch", refName: "goat2", goat2TipSha: SHA };
  const tagDispatch = { ...push, eventName: "workflow_dispatch", refName: "goat2-v0.1.0", tag: "goat2-v0.1.0", goat2TipSha: OTHER_SHA };
  it("dispatches a tag push on its tag and a workflow_dispatch on goat2 while goat2 is at the release commit", () => {
    assert.deepEqual(chooseDispatchRef(push), { ref: NIGHTLY.tag });
    assert.deepEqual(chooseDispatchRef(branchDispatch), { ref: "goat2" });
    assert.deepEqual(chooseDispatchRef({ ...branchDispatch, githubSha: OTHER_SHA }), { ref: "goat2" }, "goat2 may reach the release commit after the run started");
  });
  it("dispatches a workflow_dispatch on the release tag on that tag, wherever goat2 is", () => {
    assert.deepEqual(chooseDispatchRef(tagDispatch), { ref: "goat2-v0.1.0" });
    assert.deepEqual(chooseDispatchRef({ ...tagDispatch, goat2TipSha: SHA }), { ref: "goat2-v0.1.0" });
  });
  it("refuses a workflow_dispatch on the release tag unless the run's commit is the release commit", () => {
    for (const bad of [
      { githubSha: OTHER_SHA },
      { githubSha: OTHER_SHA, goat2TipSha: SHA },
      { githubSha: "" },
      { githubSha: SHORT },
      { sha: "", githubSha: "" },
      { sha: SHORT, githubSha: SHORT },
    ]) {
      const choice = chooseDispatchRef({ ...tagDispatch, ...bad });
      assert.equal(choice.ref, undefined, JSON.stringify(bad));
      assert.match(choice.problem ?? "", /is not the release commit/u, JSON.stringify(bad));
    }
  });
  it("refuses a workflow_dispatch on any other tag, even while goat2 is at the release commit", () => {
    for (const refName of ["goat2-v0.1.0-nightly.20261226.4", "goat2-dryrun-v0.1.0", "goat2-v0.1.1", "goat2", ""]) {
      const choice = chooseDispatchRef({ ...tagDispatch, refName, goat2TipSha: SHA });
      assert.equal(choice.ref, undefined, refName);
      assert.match(choice.problem ?? "", /must run on tag goat2-v0\.1\.0/u, refName);
    }
  });
  it("refuses a branch push, a tag that is not the release tag, a malformed tag and other events", () => {
    for (const bad of [
      { refType: "branch" },
      { refName: "goat2-v9.9.9" },
      { tag: "goat2-v01.0.0", refName: "goat2-v01.0.0" },
      { tag: "goat2-v0.1.0;whoami", refName: "goat2-v0.1.0;whoami" },
      { eventName: "schedule" },
    ]) {
      const choice = chooseDispatchRef({ ...push, ...bad });
      assert.equal(choice.ref, undefined, JSON.stringify(bad));
      assert.ok(choice.problem);
      assert.doesNotMatch(choice.problem, /whoami/u, "raw input is never echoed");
    }
  });
  it("refuses a workflow_dispatch whose commit is not goat2's tip, and says how to sign that commit", () => {
    const choice = chooseDispatchRef({ ...branchDispatch, goat2TipSha: OTHER_SHA });
    assert.equal(choice.ref, undefined);
    assert.match(choice.problem ?? "", new RegExp("goat2 is at " + OTHER_SHA.slice(0, 12) + ", not " + SHORT + ": push the tag goat2-dryrun-v<version>"));
  });
});

describe("a Stable promotion dispatched on its release tag while goat2 is ahead", () => {
  const stable: RawBinding = {
    ...STABLE_PROMOTED, tag: "goat2-v0.1.0", version: "0.1.0",
  };
  const parentEnv = {
    EVENT_NAME: "workflow_dispatch", REF_TYPE: "tag", REF_NAME: stable.tag, TAG: stable.tag, SHA, GITHUB_SHA: SHA, GOAT2_TIP_SHA: OTHER_SHA,
  };
  it("passes the ref choice, the Windows run's request and parent checks, and the finished run's check", async () => {
    await withDir(async (dir) => {
      const out = join(dir, "out");
      await writeFile(out, "");
      const chosen = io({ ...parentEnv, GITHUB_OUTPUT: out });
      assert.equal(await runCli(["dispatch-ref"], chosen), 0, chosen.lines.join(""));
      const { ref } = await readOutputs(out);
      assert.equal(ref, stable.tag);

      const childRequest = { eventName: "workflow_dispatch", githubSha: SHA, githubRef: "refs/tags/" + ref, raw: stable };
      const request = checkRequest(childRequest);
      assert.deepEqual(request.problems, []);
      const moved = checkRequest({ ...childRequest, githubSha: OTHER_SHA });
      assert.equal(moved.request, undefined, "the tag moved before the Windows run started");
      assert.match(moved.problems.join("; "), /is not the release commit/u);
      const sameNameBranch = checkRequest({ ...childRequest, githubRef: "refs/heads/" + ref });
      assert.equal(sameNameBranch.request, undefined, "the ref name resolved to a branch");
      assert.match(sameNameBranch.problems.join("; "), /is neither the release tag nor refs\/heads\/goat2/u);
      const parent = {
        id: 4242, path: RELEASE_WORKFLOW_PATH, event: "workflow_dispatch", repository: { full_name: REPO }, head_sha: SHA, head_branch: ref,
        status: "in_progress", run_attempt: 2,
      };
      assert.deepEqual(checkParentRun(parent, { sha: SHA, parentRunId: "4242", parentRunAttempt: request.request?.parentRunAttempt ?? "", repository: REPO }), []);
      const child = {
        id: 777, path: WINDOWS_WORKFLOW_PATH, event: "workflow_dispatch", repository: { full_name: REPO }, head_repository: { full_name: REPO },
        head_sha: SHA, head_branch: ref, display_title: "GOAT 2 Windows " + stable.tag + " [4242-2]", status: "completed", conclusion: "success",
      };
      const expected = { sha: SHA, requestId: "4242-2", dispatchRef: ref, windowsRunId: "777", repository: REPO };
      assert.deepEqual(checkChildRun(child, expected), []);
      assert.ok(checkChildRun({ ...child, head_sha: OTHER_SHA }, expected).length > 0, "the tag moved before the Windows run started");
      assert.ok(checkChildRun({ ...child, head_branch: "goat2" }, expected).length > 0, "the Windows run started on goat2");
    });
  });
  it("dispatch-ref writes no ref when GITHUB_SHA is another commit or missing", async () => {
    await withDir(async (dir) => {
      const out = join(dir, "out");
      await writeFile(out, "");
      const { GITHUB_SHA: _sha, ...withoutSha } = parentEnv;
      for (const env of [{ ...parentEnv, GITHUB_SHA: OTHER_SHA }, withoutSha]) {
        const refused = io({ ...env, GITHUB_OUTPUT: out });
        assert.equal(await runCli(["dispatch-ref"], refused), 1);
        assert.match(refused.lines.join(""), /^::error::windows-handoff dispatch-ref: /u);
      }
      assert.equal(await readFile(out, "utf8"), "");
    });
  });
});

describe("checkRequest", () => {
  const ok = { eventName: "workflow_dispatch", githubSha: SHA, githubRef: "refs/heads/goat2", raw: NIGHTLY };
  it("accepts a request on goat2 or on the release tag and returns the parent attempt", () => {
    assert.deepEqual(checkRequest(ok).problems, []);
    assert.equal(checkRequest(ok).request?.parentRunAttempt, "2");
    assert.deepEqual(checkRequest({ ...ok, githubRef: "refs/tags/" + NIGHTLY.tag }).problems, []);
    assert.deepEqual(checkRequest({ ...ok, raw: STABLE, githubRef: "refs/tags/goat2-v0.2.0" }).problems, []);
    assert.deepEqual(checkRequest({ ...ok, raw: STABLE_PROMOTED, githubRef: "refs/tags/goat2-v0.2.0" }).problems, []);
  });
  it("refuses another commit, event or ref, and inconsistent release inputs", () => {
    const cases: Array<[string, Partial<typeof ok> & { raw?: RawBinding }]> = [
      ["commit", { githubSha: OTHER_SHA }],
      ["event", { eventName: "push" }],
      ["ref main", { githubRef: "refs/heads/main" }],
      ["ref other tag", { githubRef: "refs/tags/goat2-v0.2.0" }],
      ["dryrun prefix without dry run", { raw: { ...NIGHTLY, dryRun: "false" } }],
      ["dry run without dryrun prefix", { raw: { ...STABLE, dryRun: "true" } }],
      ["nightly version on stable", { raw: { ...NIGHTLY, channel: "stable" } }],
      ["unknown channel", { raw: { ...NIGHTLY, channel: "beta" } }],
      ["request of another run", { raw: { ...NIGHTLY, requestId: "4243-1" } }],
      ["attempt 0", { raw: { ...NIGHTLY, requestId: "4242-0" } }],
      ["sha not hex", { raw: { ...NIGHTLY, sha: "Z".repeat(40) }, githubSha: "Z".repeat(40) }],
      ["dry run word", { raw: { ...NIGHTLY, dryRun: "yes" } }],
    ];
    for (const [label, override] of cases) {
      const result = checkRequest({ ...ok, ...override });
      assert.equal(result.request, undefined, label);
      assert.ok(result.problems.length > 0, label);
    }
  });
  it("writes the outputs through the CLI and refuses with exit 1", async () => {
    await withDir(async (dir) => {
      const out = join(dir, "out");
      await writeFile(out, "");
      const env = {
        EVENT_NAME: "workflow_dispatch", GITHUB_SHA: SHA, GITHUB_REF: "refs/heads/goat2", GITHUB_OUTPUT: out,
        INPUT_SHA: SHA, INPUT_TAG: NIGHTLY.tag, INPUT_VERSION: NIGHTLY.version, INPUT_CHANNEL: "nightly", INPUT_DRY_RUN: "true",
        INPUT_PARENT_RUN_ID: "4242", INPUT_REQUEST_ID: "4242-2",
      };
      assert.equal(await runCli(["check-request"], io(env)), 0);
      assert.deepEqual(await readOutputs(out), {
        sha: SHA, short_sha: SHORT, version: NIGHTLY.version, channel: "nightly", tag: NIGHTLY.tag, dry_run: "true",
        parent_run_id: "4242", request_id: "4242-2", parent_run_attempt: "2",
      });
      const refused = io({ ...env, INPUT_TAG: "goat2-v0.1.0\nmode=sign" });
      assert.equal(await runCli(["check-request"], refused), 1);
      assert.match(refused.lines.join(""), /^::error::/u);
      assert.doesNotMatch(refused.lines.join(""), /mode=sign/u);
    });
  });
});

describe("checkParentRun", () => {
  const run = { id: 4242, path: RELEASE_WORKFLOW_PATH, repository: { full_name: REPO }, head_sha: SHA, status: "in_progress", run_attempt: 2 };
  const expected = { sha: SHA, parentRunId: "4242", parentRunAttempt: "2", repository: REPO };
  it("accepts the in-progress release run of this commit and attempt", () => {
    assert.deepEqual(checkParentRun(run, expected), []);
  });
  it("refuses a finished run, another workflow, repository, commit, attempt or id", () => {
    for (const bad of [
      { status: "completed" },
      { path: WINDOWS_WORKFLOW_PATH },
      { repository: { full_name: "someone/fork" } },
      { head_sha: OTHER_SHA },
      { run_attempt: 3 },
      { id: 4243 },
    ]) {
      assert.ok(checkParentRun({ ...run, ...bad }, expected).length > 0, JSON.stringify(bad));
    }
    assert.ok(checkParentRun(null, expected).length > 0);
  });
});

describe("request record and the parent's windows_signpath job", () => {
  const signpathJob = { name: WINDOWS_SIGNPATH_JOB_NAME, status: "in_progress" };
  it("accepts the record the release run uploaded for exactly this build", () => {
    const record = buildRequest(NIGHTLY).request;
    assert.equal(record?.schema, REQUEST_SCHEMA);
    assert.deepEqual(checkRequestRecord(record, NIGHTLY), []);
    const promotedRecord = buildRequest(STABLE_PROMOTED).request;
    assert.equal(promotedRecord?.promotedNightlyTag, STABLE_PROMOTED.promotedNightlyTag);
    assert.deepEqual(checkRequestRecord(promotedRecord, STABLE_PROMOTED), []);
    assert.ok(checkRequestRecord(promotedRecord, { ...STABLE_PROMOTED, promotedNightlyTag: "goat2-v0.1.0-nightly.20261211.5" }).length > 0);
  });
  it("refuses a hand-made dispatch whose tag, dry run, version, channel, commit or request differ from the record", () => {
    const record = buildRequest(NIGHTLY).request;
    const cases: Array<[string, RawBinding]> = [
      ["published instead of the dry run", { ...NIGHTLY, tag: "goat2-v0.1.0-nightly.20261211.4", dryRun: "false" }],
      ["another version", { ...NIGHTLY, tag: "goat2-dryrun-v0.1.0-nightly.20261211.5", version: "0.1.0-nightly.20261211.5" }],
      ["stable", STABLE],
      ["another commit", { ...NIGHTLY, sha: OTHER_SHA }],
      ["another attempt", { ...NIGHTLY, requestId: "4242-3" }],
    ];
    for (const [label, binding] of cases) assert.ok(checkRequestRecord(record, binding).length > 0, label);
    assert.ok(checkRequestRecord({ ...record, schema: "goat2-windows-request-v0" }, NIGHTLY).length > 0);
    assert.ok(checkRequestRecord(null, NIGHTLY).length > 0);
  });
  it("requires the parent's windows_signpath job to be running", () => {
    assert.deepEqual(checkParentJobs({ jobs: [{ name: "Desktop macOS arm64", status: "in_progress" }, signpathJob] }), []);
    assert.ok(checkParentJobs({ jobs: [{ ...signpathJob, status: "completed" }] }).length > 0);
    assert.ok(checkParentJobs({ jobs: [] }).length > 0);
    assert.ok(checkParentJobs({ jobs: [signpathJob, signpathJob] }).length > 0);
    assert.ok(checkParentJobs({}).length > 0);
  });
  it("check-parent refuses through the CLI when the record does not match", async () => {
    await withDir(async (dir) => {
      const runJson = join(dir, "run.json");
      const jobsJson = join(dir, "jobs.json");
      const requestJson = join(dir, "request.json");
      await writeFile(runJson, JSON.stringify({ id: 4242, path: RELEASE_WORKFLOW_PATH, repository: { full_name: REPO }, head_sha: SHA, status: "in_progress", run_attempt: 2 }));
      await writeFile(jobsJson, JSON.stringify({ jobs: [signpathJob] }));
      const env = {
        SHA, TAG: NIGHTLY.tag, VERSION: NIGHTLY.version, CHANNEL: "nightly", DRY_RUN: "true", PARENT_RUN_ID: "4242", REQUEST_ID: "4242-2",
        PARENT_RUN_ATTEMPT: "2", GITHUB_REPOSITORY: REPO,
      };
      assert.equal(await runCli(["request", "--out", requestJson], io(env)), 0);
      const args = ["check-parent", "--run-json", runJson, "--jobs-json", jobsJson, "--request-json", requestJson];
      assert.equal(await runCli(args, io(env)), 0);
      assert.equal(await runCli(["check-parent", "--run-json", runJson, "--jobs-json", jobsJson], io(env)), 0, "the request record is optional for the re-check before signing");
      const forged = io({ ...env, TAG: "goat2-v0.1.0-nightly.20261211.4", DRY_RUN: "false" });
      assert.equal(await runCli(args, forged), 1);
      assert.match(forged.lines.join(""), /the release run asked for tag goat2-dryrun-v0\.1\.0-nightly\.20261211\.4/u);
      assert.equal(await runCli(["check-parent", "--run-json", runJson], io(env)), 1, "the job list is required");
    });
  });
});

describe("checkChildRun and findChildRun", () => {
  const run = {
    id: 777, path: WINDOWS_WORKFLOW_PATH, event: "workflow_dispatch", repository: { full_name: REPO }, head_repository: { full_name: REPO },
    head_sha: SHA, head_branch: "goat2", display_title: "GOAT 2 Windows " + NIGHTLY.tag + " [4242-2]", status: "completed", conclusion: "success",
  };
  const expected = { sha: SHA, requestId: "4242-2", dispatchRef: "goat2", windowsRunId: "777", repository: REPO };
  it("accepts the dispatched run that succeeded", () => {
    assert.deepEqual(checkChildRun(run, expected), []);
  });
  it("reports a failed run's conclusion without refusing it, so its evidence can still be counted", async () => {
    assert.deepEqual(checkChildRun({ ...run, conclusion: "failure" }, expected), []);
    assert.equal(childConclusion({ ...run, conclusion: "failure" }), "failure");
    assert.equal(childConclusion({ ...run, conclusion: "x\nmode=sign" }), "unknown");
    await withDir(async (dir) => {
      const runJson = join(dir, "run.json");
      const out = join(dir, "out");
      await writeFile(runJson, JSON.stringify({ ...run, conclusion: "failure" }));
      await writeFile(out, "");
      const env = { SHA, REQUEST_ID: "4242-2", DISPATCH_REF: "goat2", WINDOWS_RUN_ID: "777", GITHUB_REPOSITORY: REPO, GITHUB_OUTPUT: out };
      const handle = io(env);
      assert.equal(await runCli(["check-child", "--run-json", runJson], handle), 0);
      assert.deepEqual(await readOutputs(out), { conclusion: "failure" });
      assert.match(handle.lines.join(""), /^::warning::the Windows run 777 ended as failure/u);
      await writeFile(runJson, JSON.stringify({ ...run, head_sha: OTHER_SHA }));
      assert.equal(await runCli(["check-child", "--run-json", runJson], io(env)), 1);
    });
  });

  it("refuses an unfinished run and any run that is not the one dispatched", () => {
    const cases: Array<[string, Record<string, unknown>]> = [
      ["in progress", { status: "in_progress", conclusion: null }],
      ["workflow", { path: RELEASE_WORKFLOW_PATH }],
      ["event", { event: "push" }],
      ["ref", { head_branch: NIGHTLY.tag }],
      ["no request id", { display_title: "GOAT 2 Windows " + NIGHTLY.tag }],
      ["other request id", { display_title: "GOAT 2 Windows " + NIGHTLY.tag + " [4242-1]" }],
      ["fork", { head_repository: { full_name: "someone/goat" } }],
      ["commit", { head_sha: OTHER_SHA }],
      ["id", { id: 778 }],
    ];
    for (const [label, bad] of cases) assert.ok(checkChildRun({ ...run, ...bad }, expected).length > 0, label);
  });
  it("finds exactly one run for a request on the release commit", () => {
    const other = { ...run, id: 778, display_title: "GOAT 2 Windows x [4242-1]" };
    assert.deepEqual(findChildRun({ workflow_runs: [other, run] }, { requestId: "4242-2", sha: SHA }), { runId: "777" });
    assert.ok(findChildRun({ workflow_runs: [other] }, { requestId: "4242-2", sha: SHA }).problem);
    assert.ok(findChildRun({ workflow_runs: [run, { ...run, id: 779 }] }, { requestId: "4242-2", sha: SHA }).problem);
    assert.ok(findChildRun({ workflow_runs: [{ ...run, head_sha: OTHER_SHA }] }, { requestId: "4242-2", sha: SHA }).problem);
    assert.ok(findChildRun({}, { requestId: "4242-2", sha: SHA }).problem);
  });
});

/** A leg's release-platform/ and reports/ folders as the Windows run leaves them. */
async function legFolders(dir: string, binding: RawBinding = NIGHTLY, arch = "x64"): Promise<{ assets: string; reports: string }> {
  const assets = join(dir, "assets");
  const reports = join(dir, "reports");
  await mkdir(assets);
  await mkdir(reports);
  await writeFile(join(assets, "GOAT-2-" + binding.channel + "-" + binding.version + "-" + binding.sha.slice(0, 12) + "-win-" + arch + "-setup.exe"), "setup bytes");
  await writeFile(join(assets, "goat2-host-windows-" + arch + ".zip"), "server zip bytes");
  await writeFile(join(assets, "GOAT 2 (Nightly) license.txt"), "names with spaces and parentheses are allowed");
  await writeFile(join(reports, "verify-win-" + arch + ".json"), "{}");
  return { assets, reports };
}

function writeEnv(binding: RawBinding, signed: Partial<Record<"SIGNED_BIN" | "SIGNED_EXE" | "REBUILT_INSTALLER" | "SIGNED_SETUP", string>> = {}) {
  return {
    SHA: binding.sha, TAG: binding.tag, VERSION: binding.version, CHANNEL: binding.channel, DRY_RUN: binding.dryRun,
    PARENT_RUN_ID: binding.parentRunId, REQUEST_ID: binding.requestId, MATRIX_KEY: "win-x64", GITHUB_RUN_ID: "777", GITHUB_RUN_ATTEMPT: "1",
    GOAT2_SIGNPATH_ENABLED: "on", SIGNPATH_MODE: "sign", SIGNPATH_POLICY: "test-signing", SIGNPATH_TRUST: "test",
    SIGNED_BIN: "true", SIGNED_EXE: "true", REBUILT_INSTALLER: "true", SIGNED_SETUP: "true", WINDOWS_RUN_ID: "777",
    ...signed,
  };
}

describe("handoff write and verify", () => {
  async function setup(dir: string) {
    const folders = await legFolders(dir);
    const manifest = join(dir, "win-x64-handoff.json");
    const env = writeEnv(NIGHTLY);
    assert.equal(await runCli(["write", "--assets-dir", folders.assets, "--reports-dir", folders.reports, "--out", manifest], io(env)), 0);
    const verify = async (overrides: Record<string, string> = {}, key = "win-x64") => {
      const handle = io({ ...env, ...overrides });
      const code = await runCli(["verify", "--handoff", manifest, "--assets-dir", folders.assets, "--reports-dir", folders.reports, "--key", key], handle);
      return { code, text: handle.lines.join("") };
    };
    return { ...folders, manifest, verify };
  }

  it("round-trips: the manifest binds the release, the runs and every file", async () => {
    await withDir(async (dir) => {
      const leg = await setup(dir);
      const data = JSON.parse(await readFile(leg.manifest, "utf8"));
      assert.equal(data.schema, HANDOFF_SCHEMA);
      assert.deepEqual(
        [data.key, data.sha, data.tag, data.version, data.channel, data.dryRun, data.parentRunId, data.requestId, data.windowsRunId, data.windowsRunAttempt],
        ["win-x64", SHA, NIGHTLY.tag, NIGHTLY.version, "nightly", true, "4242", "4242-2", "777", "1"],
      );
      assert.deepEqual(data.signing, { mode: "sign", policy: "test-signing", trust: "test", binaries: true, desktopExe: true, installer: true, signedCount: 3, total: 3 });
      assert.deepEqual(data.files.map((file: HandoffFile) => file.name), [...data.files.map((file: HandoffFile) => file.name)].sort());
      assert.equal(data.files.length, 3);
      assert.equal((await leg.verify()).code, 0);
    });
  });

  it("refuses tampered, resized, extra and missing files and reports", async () => {
    await withDir(async (dir) => {
      const leg = await setup(dir);
      const setupExe = join(leg.assets, "GOAT-2-nightly-" + NIGHTLY.version + "-" + SHORT + "-win-x64-setup.exe");
      await writeFile(setupExe, "setup bytez");
      assert.match((await leg.verify()).text, /has SHA-256 [0-9a-f]{64}, the manifest says/u);
      await writeFile(setupExe, "setup bytes plus more");
      assert.match((await leg.verify()).text, /is 21 bytes, the manifest says 11/u);
      await writeFile(setupExe, "setup bytes");
      assert.equal((await leg.verify()).code, 0);
      await writeFile(join(leg.assets, "extra.exe"), "x");
      assert.match((await leg.verify()).text, /extra\.exe was downloaded but is not in the manifest/u);
      await rm(join(leg.assets, "extra.exe"));
      await rm(join(leg.assets, "goat2-host-windows-x64.zip"));
      assert.match((await leg.verify()).text, /goat2-host-windows-x64\.zip is in the manifest but was not downloaded/u);
      await writeFile(join(leg.assets, "goat2-host-windows-x64.zip"), "server zip bytes");
      await writeFile(join(leg.reports, "extra.json"), "{}");
      assert.match((await leg.verify()).text, /reports: extra\.json was downloaded/u);
    });
  });

  it("refuses a subdirectory, a link and an unsafe name in a handed-over folder", async () => {
    await withDir(async (dir) => {
      const leg = await setup(dir);
      await mkdir(join(leg.assets, "nested"));
      assert.match((await leg.verify()).text, /nested is not a regular file/u);
      await rm(join(leg.assets, "nested"), { recursive: true });
      await symlink(join(leg.assets, "goat2-host-windows-x64.zip"), join(leg.assets, "link.zip"));
      assert.match((await leg.verify()).text, /link\.zip is a link/u);
      await rm(join(leg.assets, "link.zip"));
      await writeFile(join(leg.assets, ".hidden"), "x");
      assert.match((await leg.verify()).text, /unsafe file name/u);
      await rm(join(leg.assets, ".hidden"));
      await assert.rejects(listHandoffFiles(join(dir, "empty-does-not-exist")));
      await mkdir(join(dir, "empty"));
      await assert.rejects(listHandoffFiles(join(dir, "empty")), /is empty/u);
    });
  });

  it("refuses a manifest of another release, request, run or leg", async () => {
    await withDir(async (dir) => {
      const leg = await setup(dir);
      const cases: Array<[string, Record<string, string>, string?]> = [
        ["sha", { SHA: OTHER_SHA }],
        ["tag and version", { TAG: "goat2-dryrun-v0.1.0-nightly.20261211.5", VERSION: "0.1.0-nightly.20261211.5" }],
        ["dry run", { TAG: "goat2-v0.1.0-nightly.20261211.4", DRY_RUN: "false" }],
        ["parent run", { PARENT_RUN_ID: "4243", REQUEST_ID: "4243-2" }],
        ["request", { REQUEST_ID: "4242-1" }],
        ["Windows run", { WINDOWS_RUN_ID: "778" }],
        ["key", {}, "win-arm64"],
      ];
      for (const [label, overrides, key] of cases) {
        const result = await leg.verify(overrides, key);
        assert.equal(result.code, 1, label);
        assert.match(result.text, /^::error::windows-handoff verify: /u, label);
      }
      assert.match((await leg.verify({ WINDOWS_RUN_ID: "778" })).text, /manifest windowsRunId is 777, expected 778/u);
    });
  });

  it("refuses a manifest without the setup exe or the server zip, with a bad schema, count or duplicate names, and an oversized one", async () => {
    await withDir(async (dir) => {
      const leg = await setup(dir);
      const original = JSON.parse(await readFile(leg.manifest, "utf8"));
      const rewrite = async (change: (data: Record<string, any>) => void) => {
        const data = structuredClone(original);
        change(data);
        await writeFile(leg.manifest, JSON.stringify(data));
        return leg.verify();
      };
      assert.match((await rewrite((d) => { d.schema = "goat2-windows-handoff-v0"; })).text, /schema is goat2-windows-handoff-v0, expected/u);
      assert.match((await rewrite((d) => { d.signing.signedCount = 2; })).text, /signedCount does not match its parts/u);
      assert.match((await rewrite((d) => { d.signing.total = 6; })).text, /signing total is not 3/u);
      assert.match((await rewrite((d) => { d.files.push(d.files[0]); })).text, /lists .* twice/u);
      assert.match((await rewrite((d) => { d.files[0].sha256 = "nope"; })).text, /has no SHA-256/u);
      assert.match((await rewrite((d) => { d.dryRun = "true"; })).text, /dryRun is not a boolean/u);
      const withoutSetup = await rewrite((d) => { d.files = d.files.filter((f: HandoffFile) => !f.name.endsWith("-setup.exe")); });
      assert.match(withoutSetup.text, /-setup\.exe is missing/u);
      await rm(join(leg.assets, "goat2-host-windows-x64.zip"));
      const withoutZip = await rewrite((d) => { d.files = d.files.filter((f: HandoffFile) => f.name !== "goat2-host-windows-x64.zip"); });
      assert.match(withoutZip.text, /goat2-host-windows-x64\.zip is missing/u);
      await writeFile(join(leg.assets, "goat2-host-windows-x64.zip"), "server zip bytes");
      const reversed = await rewrite((d) => { d.files.reverse(); });
      assert.equal(reversed.code, 0, "entries are compared by name, not by position");
      await writeFile(leg.manifest, " ".repeat(MAX_HANDOFF_BYTES + 1));
      assert.match((await leg.verify()).text, /larger than 1048576 bytes/u);
    });
  });

  it("records the desktop exe as signed only when the installer was rebuilt around it", async () => {
    await withDir(async (dir) => {
      const folders = await legFolders(dir);
      const manifest = join(dir, "m.json");
      const env = writeEnv(NIGHTLY, { REBUILT_INSTALLER: "false", SIGNED_SETUP: "" });
      assert.equal(await runCli(["write", "--assets-dir", folders.assets, "--reports-dir", folders.reports, "--out", manifest], io(env)), 0);
      const data = JSON.parse(await readFile(manifest, "utf8"));
      assert.deepEqual([data.signing.binaries, data.signing.desktopExe, data.signing.installer, data.signing.signedCount], [true, false, false, 1]);
    });
  });
});

describe("countSignatures", () => {
  function leg(key: "win-x64" | "win-arm64", parts: [boolean, boolean, boolean], binding: RawBinding = NIGHTLY) {
    const file = { name: "a.exe", sha256: "a".repeat(64), size: 1 };
    return {
      schema: HANDOFF_SCHEMA, key, sha: binding.sha, tag: binding.tag, version: binding.version, channel: binding.channel,
      dryRun: binding.dryRun === "true", parentRunId: binding.parentRunId, requestId: binding.requestId, windowsRunId: "777", windowsRunAttempt: "1",
      signing: { mode: "sign", policy: "test-signing", trust: "test", binaries: parts[0], desktopExe: parts[1], installer: parts[2], signedCount: parts.filter(Boolean).length, total: 3 },
      files: [file], reports: [file],
    };
  }
  const all: [boolean, boolean, boolean] = [true, true, true];
  const short: [boolean, boolean, boolean] = [true, false, true];

  it("counts N/6 and blocks exactly when enforced and short", () => {
    const cases: Array<[string, [boolean, boolean, boolean], { enabled: string; required: string; dryRun: string }, number, boolean]> = [
      ["6/6 dry run", all, { enabled: "on", required: "", dryRun: "true" }, 6, false],
      ["5/6 dry run", short, { enabled: "on", required: "", dryRun: "true" }, 5, true],
      ["5/6 published", short, { enabled: "on", required: "", dryRun: "false" }, 5, false],
      ["5/6 published, required", short, { enabled: "on", required: "on", dryRun: "false" }, 5, true],
      ["5/6 signing off", short, { enabled: "off", required: "on", dryRun: "true" }, 5, false],
      ["6/6 published, required", all, { enabled: " on ", required: "on", dryRun: "false" }, 6, false],
    ];
    for (const [label, parts, policy, signed, blocking] of cases) {
      const result = countSignatures([leg("win-x64", all), leg("win-arm64", parts)], policy);
      assert.deepEqual(result.problems, [], label);
      assert.equal(result.count?.signedCount, signed, label);
      assert.equal(result.count?.total, 6, label);
      assert.equal(result.count?.blocking, blocking, label);
    }
  });

  it("counts a leg that handed over nothing as 0/3", () => {
    const result = countSignatures([leg("win-x64", all)], { enabled: "on", required: "", dryRun: "true" }, ["win-arm64"]);
    assert.deepEqual(result.problems, []);
    assert.equal(result.count?.signedCount, 3);
    assert.equal(result.count?.total, 6);
    assert.equal(result.count?.blocking, true);
    assert.match(result.count?.lines.join("\n") ?? "", /win-arm64: 0\/3 signed; no handoff/u);
    assert.ok(countSignatures([leg("win-x64", all)], { enabled: "on", required: "", dryRun: "true" }, ["win-x64"]).problems.length > 0, "a leg is either handed over or missing");
    assert.ok(countSignatures([], { enabled: "on", required: "", dryRun: "true" }, ["win-x64", "linux-x64"]).problems.length > 0);
    assert.equal(countSignatures([], { enabled: "on", required: "", dryRun: "true" }, ["win-x64", "win-arm64"]).count?.signedCount, 0);
  });

  it("needs one manifest per Windows leg", () => {
    assert.ok(countSignatures([leg("win-x64", all)], { enabled: "on", required: "", dryRun: "true" }).problems.length > 0);
    assert.ok(countSignatures([leg("win-x64", all), leg("win-x64", all)], { enabled: "on", required: "", dryRun: "true" }).problems.length > 0);
    const bad = { ...leg("win-arm64", all), signing: { ...leg("win-arm64", all).signing, signedCount: 1 } };
    assert.ok(countSignatures([leg("win-x64", all), bad], { enabled: "on", required: "", dryRun: "true" }).problems.length > 0);
  });

  it("writes signpath_signed_count, the per-leg summary and an error line through the CLI", async () => {
    await withDir(async (dir) => {
      const a = join(dir, "a.json");
      const b = join(dir, "b.json");
      const out = join(dir, "out");
      const summary = join(dir, "summary");
      await writeFile(a, JSON.stringify(leg("win-x64", all)));
      await writeFile(b, JSON.stringify(leg("win-arm64", short)));
      await writeFile(out, "");
      await writeFile(summary, "");
      const handle = io({ GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "true", GITHUB_OUTPUT: out, GITHUB_STEP_SUMMARY: summary });
      assert.equal(await runCli(["count", "--handoff", a, "--handoff", b], handle), 0);
      assert.deepEqual(await readOutputs(out), { signpath_signed_count: "5/6", signed_count: "5", signed_total: "6", blocking: "true" });
      assert.equal(await readFile(summary, "utf8"), "- signpath_signed_count=5/6\n- win-x64: 3/3 signed\n- win-arm64: 2/3 signed; unsigned: desktopExe\n");
      assert.match(handle.lines[0] ?? "", /^::error::signpath_signed_count=5\/6/u);
      const published = io({ GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "false", GITHUB_OUTPUT: join(dir, "out2") });
      await writeFile(join(dir, "out2"), "");
      assert.equal(await runCli(["count", "--handoff", a, "--handoff", b], published), 0);
      assert.match(published.lines[0] ?? "", /^::warning::signpath_signed_count=5\/6/u);
      assert.equal((await readOutputs(join(dir, "out2")))["blocking"], "false");
      assert.equal(await runCli(["count", "--handoff", a], io({ GOAT2_SIGNPATH_ENABLED: "on", DRY_RUN: "true" })), 1);
    });
  });
});

describe("windows-handoff CLI", () => {
  it("refuses unknown subcommands and options", async () => {
    assert.equal(await runCli(["nope"], io({})), 1);
    assert.equal(await runCli(["check-child", "--bogus", "x"], io({})), 1);
    assert.equal(await runCli(["check-child"], io({})), 1);
  });
});
