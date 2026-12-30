#!/usr/bin/env node
/**
 * The checks a mobile release passes on a hosted runner before lidge or mac-studio gets a job, and again before anything is
 * published (mobile-android-release.yml, mobile-ios-release.yml, docs/operations/mobile-release-pipeline.md). It reads only.
 */
import NodeProcess from "node:process";
import { REQUIRED_CI_JOBS } from "../goat2-release.ts";
import { validatePlayTrackTransition, type PlayTrack } from "./mobile-android-publish.ts";
import { validateMobileReleaseIdentity, type MobileReleaseChannel } from "./mobile-release-config.ts";
import { dispatchedRunPassed, field, githubReader, list, NATIVE_IOS_CHECK, text, type DispatchedCheck, type GitHubRead } from "./native-ios-promote.ts";
import { environmentHold } from "./stable-hold.ts";

export type MobilePlatform = "android" | "ios";

export const FULL_CI: DispatchedCheck = { workflow: "ci.yml", jobs: REQUIRED_CI_JOBS, title: "CI lane=full" };
const PLATFORMS: Readonly<Record<MobilePlatform, { readonly workflow: string; readonly check: DispatchedCheck; readonly environments: readonly string[] }>> = {
  android: {
    workflow: ".github/workflows/mobile-android-release.yml",
    check: { workflow: "native-android.yml", jobs: ["Native Android build and tests (opt-in)"] },
    environments: ["goat2-android-release", "goat2-android-publish"],
  },
  ios: {
    workflow: ".github/workflows/mobile-ios-release.yml",
    check: { workflow: "native-ios.yml", jobs: [NATIVE_IOS_CHECK] },
    environments: ["goat2-ios-release"],
  },
};

export interface MobileGateInput {
  readonly platform: MobilePlatform;
  readonly channel: MobileReleaseChannel;
  readonly repository: string;
  readonly sha: string;
  readonly ffiRunId?: string;
  readonly publish: boolean;
  /** Repository variable GOAT2_RELEASES_PUBLISH. */
  readonly releasesPublish: string;
  /** The active Stable hold variable, if any. */
  readonly stableHold?: string;
}

async function onGoat2(repo: string, sha: string, github: GitHubRead): Promise<boolean> {
  return ["identical", "behind"].includes(text(field(await github(`${repo}/compare/goat2...${sha}`), "status")));
}

/** GitHub creates a missing environment without rules when a job names it, so this runs before any job does. */
async function environmentProblem(repo: string, name: string, github: GitHubRead): Promise<string | null> {
  const environment = await github(`${repo}/environments/${name}`);
  if (environment === null) return `Environment ${name} does not exist.`;
  const policies = list(field(await github(`${repo}/environments/${name}/deployment-branch-policies?per_page=100`), "branch_policies"));
  const limited = field(field(environment, "deployment_branch_policy"), "custom_branch_policies") === true && policies.length === 1 &&
    text(field(policies[0], "type")) === "branch" && text(field(policies[0], "name")) === "goat2";
  if (!limited) return `Environment ${name} is not protected: its only deployment rule must be the branch goat2.`;
  const review = list(field(environment, "protection_rules")).find((rule) => text(field(rule, "type")) === "required_reviewers");
  return list(field(review, "reviewers")).length > 0 && field(review, "prevent_self_review") === true ? null
    : `Environment ${name} is not protected: it needs a required reviewer other than whoever starts the run.`;
}

/** The FFI bytes are checked against their manifest by the builder. This checks who made them. */
async function ffiRunProblem(repo: string, input: MobileGateInput, runId: string, github: GitHubRead): Promise<string | null> {
  const run = await github(`${repo}/actions/runs/${runId}`);
  const { workflow } = PLATFORMS[input.platform];
  if (text(field(run, "path")).split("@")[0] !== workflow || text(field(run, "event")) !== "workflow_dispatch" ||
    text(field(run, "conclusion")) !== "success" || text(field(run, "head_branch")) !== "goat2" ||
    !(await onGoat2(repo, text(field(run, "head_sha")), github))) return `Run ${runId} is not a successful ${workflow} run dispatched on goat2.`;
  const name = `mobile-ffi-${input.platform}-${input.sha}`;
  const artifacts = list(field(await github(`${repo}/actions/runs/${runId}/artifacts?per_page=100&name=${name}`), "artifacts"));
  const usable = artifacts.filter((artifact) => text(field(artifact, "name")) === name && field(artifact, "expired") === false);
  return usable.length === 1 ? null : `Run ${runId} has no usable artifact ${name}.`;
}

export async function mobileReleaseProblems(input: MobileGateInput, github: GitHubRead): Promise<string[]> {
  const repo = `/repos/${input.repository}`;
  const { check, environments } = PLATFORMS[input.platform];
  const problems: (string | null)[] = [];
  if (!(await onGoat2(repo, input.sha, github))) problems.push(`Commit ${input.sha} is not on goat2.`);
  if (!(await dispatchedRunPassed(repo, input.sha, FULL_CI, github))) {
    problems.push(`No green CI lane=full run on ${input.sha}. Run scripts/ci-full.sh ${input.sha} first.`);
  }
  if (!(await dispatchedRunPassed(repo, input.sha, check, github))) {
    problems.push(`"${check.jobs.join(", ")}" has not passed on ${input.sha}. Dispatch ${check.workflow} on ci/full-${input.sha.slice(0, 12)} first.`);
  }
  for (const name of environments) problems.push(await environmentProblem(repo, name, github));
  if (input.ffiRunId) problems.push(await ffiRunProblem(repo, input, input.ffiRunId, github));
  if (input.publish && input.platform === "android" && input.releasesPublish !== "true") problems.push("Publishing is off: repository variable GOAT2_RELEASES_PUBLISH is not true.");
  if (input.publish && input.channel === "stable") {
    if (input.stableHold) problems.push(`Stable releases are on hold (repository variable ${input.stableHold}).`);
    const blockers = list(await github(`${repo}/issues?labels=release-blocker&state=open&per_page=100`)).filter((issue) => field(issue, "pull_request") === undefined);
    if (blockers.length > 0) problems.push(`${blockers.length} open release-blocker issue(s).`);
  }
  return problems.filter((problem) => problem !== null);
}

/** Refuses malformed dispatch inputs, before any of them reaches an API path or a job output. */
export function gateInput(env: NodeJS.ProcessEnv): MobileGateInput {
  const value = (name: string): string => env[name] ?? "";
  const platform = value("MOBILE_PLATFORM");
  if (platform !== "android" && platform !== "ios") throw new Error("MOBILE_PLATFORM must be android or ios.");
  const android = platform === "android";
  const { channel } = validateMobileReleaseIdentity({
    channel: value("MOBILE_RELEASE_CHANNEL"), sourceSha: value("MOBILE_SOURCE_SHA"),
    sourceNightlyTag: value("MOBILE_SOURCE_NIGHTLY_TAG"), ffiRunId: value("MOBILE_FFI_RUN_ID"),
    ...(android ? { tag: value("MOBILE_RELEASE_TAG"), versionCode: value("MOBILE_VERSION_CODE") } : {}),
  });
  if (!android && !/^[1-9]\d{0,8}$/u.test(value("MOBILE_BUILD_NUMBER"))) throw new Error("build_number must be a whole number of 1 to 9 digits.");
  if (!/^[^\p{Cc}]{0,100}$/u.test(value("BETA_GROUP"))) throw new Error("beta_group must be one line of at most 100 characters.");
  const from = value("MOBILE_FROM_TRACK") || "none", to = value("MOBILE_TO_TRACK") || "none";
  if (from !== "none" || to !== "none") {
    if (channel !== "stable") throw new Error("Google Play track promotion is only available for stable.");
    validatePlayTrackTransition(from as PlayTrack, to as PlayTrack);
  }
  return {
    platform, channel, repository: value("GITHUB_REPOSITORY"), sha: value("MOBILE_SOURCE_SHA"), ffiRunId: value("MOBILE_FFI_RUN_ID"),
    publish: value("MOBILE_PUBLISH") === "true", releasesPublish: value("GOAT2_RELEASES_PUBLISH"), stableHold: environmentHold(env),
  };
}

if (import.meta.main) {
  try {
    const input = gateInput(NodeProcess.env);
    const problems = await mobileReleaseProblems(input, githubReader(NodeProcess.env["GH_TOKEN"] ?? ""));
    for (const problem of problems) NodeProcess.stderr.write(`::error::${problem}\n`);
    if (problems.length > 0) NodeProcess.exitCode = 1;
    else NodeProcess.stdout.write(`Mobile release gate passed: ${input.platform} ${input.channel} at ${input.sha}\n`);
  } catch (error: unknown) {
    NodeProcess.stderr.write(`::error::${error instanceof Error ? error.message : "The mobile release gate stopped."}\n`);
    NodeProcess.exitCode = 1;
  }
}
