import * as NodeAssert from "node:assert/strict";
import * as NodeChild from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import { describe, it } from "node:test";
import { REQUIRED_CI_JOBS } from "../goat2-release.ts";
import { gateInput, mobileReleaseProblems, type MobileGateInput } from "./mobile-release-gate.ts";
import { NATIVE_IOS_CHECK, type GitHubRead } from "./native-ios-promote.ts";
import { evalWorkflowExpression, jobField, jobSteps, stepScript, workflowJobs } from "./release-workflow-yaml.ts";

const SHA = "a".repeat(40);
const workflow = (platform: string) => NodeFS.readFileSync(new URL(`../../.github/workflows/mobile-${platform}-release.yml`, import.meta.url), "utf8");
const run = (file: string, more: object = {}) => ({ id: 1, head_sha: SHA, head_branch: "goat2", event: "workflow_dispatch", conclusion: "success", path: ".github/workflows/" + file, ...more });
const POLICY = { branch_policies: [{ type: "branch", name: "goat2" }] };
const ENVIRONMENT = { deployment_branch_policy: { custom_branch_policies: true }, protection_rules: [{ type: "required_reviewers", prevent_self_review: true, reviewers: [{}] }] };
const ANDROID: MobileGateInput = { platform: "android", channel: "stable", repository: "goat-si/goat", sha: SHA, publish: true, releasesPublish: "true" };

type Answer = Awaited<ReturnType<GitHubRead>>;
/** A GitHub on which every check passes, except for the paths named in changes. */
function github(changes: Record<string, Answer> = {}): GitHubRead {
  const answers: Record<string, Answer> = {
    "/compare/": { status: "behind" },
    "/workflows/ci.yml/runs": { workflow_runs: [run("ci.yml", { id: 10, display_title: "CI lane=full goat2" })] },
    "/runs/10/jobs": { jobs: REQUIRED_CI_JOBS.map((name) => ({ name, conclusion: "success" })) },
    "/workflows/native-android.yml/runs": { workflow_runs: [run("native-android.yml", { id: 11 })] },
    "/runs/11/jobs": { jobs: [{ name: "Native Android build and tests (opt-in)", conclusion: "success" }] },
    "/workflows/native-ios.yml/runs": { workflow_runs: [run("native-ios.yml", { id: 12 })] },
    "/runs/12/jobs": { jobs: [{ name: NATIVE_IOS_CHECK, conclusion: "success" }] },
    "/deployment-branch-policies": POLICY,
    "/environments/": ENVIRONMENT,
    "/runs/42/artifacts": { artifacts: [{ name: "mobile-ffi-android-" + SHA, expired: false }] },
    "/runs/42": run("mobile-android-release.yml", { head_sha: "b".repeat(40) }),
    "/issues?": [{ pull_request: {} }],
  };
  return async (path) => {
    const key = Object.keys({ ...changes, ...answers }).find((part) => path.includes(part));
    if (key === undefined) throw new Error("unexpected " + path);
    return key in changes ? changes[key] as Answer : answers[key] as Answer;
  };
}

describe("mobile release gate", () => {
  it("passes a commit whose full CI, native job and environments are ready", async () => {
    NodeAssert.deepEqual(await mobileReleaseProblems({ ...ANDROID, ffiRunId: "42" }, github()), []);
    NodeAssert.deepEqual(await mobileReleaseProblems({ ...ANDROID, platform: "ios", releasesPublish: "" }, github()), []);
  });

  it("refuses every look-alike of a check, an environment or an FFI run", async () => {
    const ci = (more: object): Record<string, Answer> => ({ "/workflows/ci.yml/runs": { workflow_runs: [run("ci.yml", { id: 10, display_title: "CI lane=full goat2", ...more }) as Answer] } });
    const ffi = (more: object): Record<string, Answer> => ({ "/runs/42/artifacts": { artifacts: [{ name: "mobile-ffi-android-" + SHA, expired: false }] }, "/runs/42": run("mobile-android-release.yml", more) as Answer });
    const cases: [Record<string, Answer>, RegExp, Partial<MobileGateInput>?][] = [
      [{ "/compare/": { status: "diverged" } }, /not on goat2/u],
      [ci({ head_sha: "b".repeat(40) }), /No green CI lane=full/u],
      [ci({ display_title: "CI lane=rust-crates crates=lane=full goat2" }), /No green CI lane=full/u],
      [ci({ event: "pull_request" }), /No green CI lane=full/u],
      [{ "/runs/10/jobs": { jobs: REQUIRED_CI_JOBS.slice(1).map((name) => ({ name, conclusion: "success" })) } }, /No green CI lane=full/u],
      [{ "/runs/11/jobs": { jobs: [{ name: "Native Android fast compile", conclusion: "success" }] } }, /has not passed .*Dispatch native-android\.yml/u],
      [{ "/environments/": null, "/deployment-branch-policies": POLICY }, /goat2-android-publish does not exist/u],
      [{ "/deployment-branch-policies": { branch_policies: [{ type: "branch", name: "*" }] } }, /goat2-android-release is not protected/u],
      [{ "/deployment-branch-policies": POLICY, "/environments/": { ...ENVIRONMENT, protection_rules: [] } }, /needs a required reviewer/u],
      [ffi({ head_branch: "someone" }), /Run 42 is not/u, { ffiRunId: "42" }],
      [ffi({ path: ".github/workflows/mobile-ios-release.yml" }), /Run 42 is not/u, { ffiRunId: "42" }],
      [{ "/runs/42/artifacts": { artifacts: [{ name: "mobile-ffi-android-" + SHA, expired: true }] } }, /no usable artifact/u, { ffiRunId: "42" }],
      [{ "/issues?": [{ number: 1 }] }, /1 open release-blocker/u],
      [{}, /on hold.*GOAT_STABLE_HOLD/u, { stableHold: "GOAT_STABLE_HOLD" }],
      [{}, /Publishing is off/u, { releasesPublish: "" }],
    ];
    for (const [changes, expected, input] of cases) {
      NodeAssert.match((await mobileReleaseProblems({ ...ANDROID, ...input }, github(changes))).join("\n"), expected);
    }
  });

  it("refuses malformed dispatch inputs before they reach a path or an output", () => {
    const android = { MOBILE_PLATFORM: "android", MOBILE_RELEASE_CHANNEL: "stable", MOBILE_SOURCE_SHA: SHA, MOBILE_RELEASE_TAG: "goat2-android-v1.2.3", MOBILE_VERSION_CODE: "103" };
    const ios = { MOBILE_PLATFORM: "ios", MOBILE_RELEASE_CHANNEL: "nightly", MOBILE_SOURCE_SHA: SHA, MOBILE_BUILD_NUMBER: "33" };
    NodeAssert.equal(gateInput(android).publish, false);
    NodeAssert.equal(gateInput({ ...ios, MOBILE_PUBLISH: "true" }).publish, true);
    for (const env of [
      { ...android, MOBILE_SOURCE_SHA: "goat2" }, { ...android, MOBILE_RELEASE_TAG: "goat2-android-v1.2.3\nsource_sha=x" }, { ...android, MOBILE_FFI_RUN_ID: "1/../2" },
      { ...android, MOBILE_FROM_TRACK: "internal", MOBILE_TO_TRACK: "none" }, { ...ios, MOBILE_BUILD_NUMBER: "33 X=1" }, { ...ios, BETA_GROUP: "a\nb" },
    ]) NodeAssert.throws(() => gateInput(env), JSON.stringify(env));
  });
});

it("start no other job before the hosted gate, and keep publish tokens off self-hosted runners", () => {
  for (const platform of ["android", "ios"]) {
    const jobs = workflowJobs(workflow(platform));
    for (const [id, block] of jobs) {
      const runsOn = jobField(block, "    ", "runs-on");
      if (id === "resolve_source") {
        NodeAssert.equal(runsOn, "ubuntu-24.04");
        NodeAssert.doesNotMatch(block, /secrets\.|environment:/u);
        NodeAssert.match(block, /mobile-release-gate\.ts\n/u);
        continue;
      }
      NodeAssert.match(jobField(block, "    ", "needs"), /\bresolve_source\b/u, id);
      NodeAssert.doesNotMatch(block, /\n    if: .*always\(\)/u, id);
      if (/self-hosted/u.test(runsOn)) NodeAssert.doesNotMatch(block, /GOAT2_RELEASES_TOKEN|GOOGLE_PLAY_ACCESS_TOKEN|HOLD_READ_TOKEN|goat2-android-publish|actions\/cache|\n          cache:/u, id);
      else NodeAssert.match(block, /Run the release gate again[\s\S]*secrets\./u, id);
    }
  }
  const android = jobField(workflowJobs(workflow("android")).get("build_android") ?? "", "    ", "runs-on");
  const on = (LIDGE_RUNNERS: string) => evalWorkflowExpression(android, { vars: { LIDGE_RUNNERS, GOAT2_SIGNPATH_ENABLED: "" } });
  NodeAssert.deepEqual([on("on"), on("off")], [["self-hosted", "linux", "x64", "lidge"], "ubuntu-24.04"]);
  NodeAssert.equal(jobField(workflowJobs(workflow("ios")).get("build_ios") ?? "", "    ", "runs-on"), "[self-hosted, macOS, ARM64, goat, mac-studio]");
});

it("an older Android run started again publishes nothing", (t) => {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "goat2-mobile-release-"));
  t.after(() => NodeFS.rmSync(dir, { recursive: true, force: true }));
  NodeFS.writeFileSync(NodePath.join(dir, "gh"), '#!/bin/bash\necho "$*" >> "$RUNNER_TEMP/log"\ncase "$*" in "api repos/"*) cat "$RUNNER_TEMP/feed-answer" ;; "release view"*) exit 1 ;; esac\n', { mode: 0o755 });
  const log = () => NodeFS.readFileSync(NodePath.join(dir, "log"), "utf8");
  const script = stepScript(jobSteps(workflowJobs(workflow("android")).get("publish_android") ?? "").get("Publish Android GitHub Release and feed") ?? "")
    .replaceAll("base64 -w0", "base64 -i");
  NodeFS.mkdirSync(NodePath.join(dir, "android-release"));
  const publish = (published: number, ours: number) => {
    NodeFS.writeFileSync(NodePath.join(dir, "log"), "");
    NodeFS.writeFileSync(NodePath.join(dir, "feed-answer"), JSON.stringify({ sha: "blob1", content: Buffer.from(JSON.stringify({ serial: published })).toString("base64") }));
    NodeFS.writeFileSync(NodePath.join(dir, "android-release/android-nightly.json"), JSON.stringify({ serial: ours }));
    return NodeChild.spawnSync("bash", ["-c", script], { encoding: "utf8", env: { PATH: dir + ":" + process.env["PATH"], RUNNER_TEMP: dir, MOBILE_RELEASE_CHANNEL: "nightly", RELEASE_TAG: "tag", SOURCE_SHA: SHA, MOBILE_RELEASE_VERSION: "1.2.3" } });
  };
  NodeAssert.equal(publish(103, 102).status, 1);
  NodeAssert.doesNotMatch(log(), /^release|PUT/mu);
  const next = publish(102, 103);
  NodeAssert.equal(next.status, 0, next.stderr);
  NodeAssert.match(log(), /release create tag .*--latest=false --prerelease\n(?:.*\n)*release upload[^\n]*\napi -X PUT .*-f sha=blob1/u);
});
