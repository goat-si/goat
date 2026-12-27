#!/usr/bin/env node
// The hand-over between the two GOAT 2 release runs while SignPath signs the Windows files
// (docs/operations/windows-signpath.md). SignPath Foundation signs only for a workflow run whose every job ran on a
// GitHub-hosted runner, so goat2-release.yml (job windows_signpath) dispatches .github/workflows/goat2-windows-release.yml
// for the release commit, and each Windows leg there hands its files back with a SHA-256 manifest.
//
// Every refusal prints one "::error::" line and exits 1; count prints its verdict and exits 0 (the workflow fails on
// blocking=true in a step of its own). Values written to GITHUB_OUTPUT pass a strict pattern first, so no input can
// forge an output line. Subcommands (env names in capitals):
//   dispatch-ref   EVENT_NAME, REF_TYPE, REF_NAME, TAG, SHA, GITHUB_SHA, GOAT2_TIP_SHA -> ref=<tag | goat2>. A tag push
//                  dispatches on its tag, and so does a workflow_dispatch run on the release tag at the release commit;
//                  a workflow_dispatch run on goat2 dispatches on goat2 only while goat2 is at the release commit.
//   check-request  EVENT_NAME, INPUT_SHA, INPUT_TAG, INPUT_VERSION, INPUT_CHANNEL, INPUT_DRY_RUN, INPUT_PARENT_RUN_ID,
//                  INPUT_REQUEST_ID, GITHUB_SHA, GITHUB_REF -> sha, short_sha, version, channel, tag, dry_run,
//                  parent_run_id, request_id, parent_run_attempt (the Windows run's prepare job).
//   request        --out <file>; SHA, TAG, VERSION, CHANNEL, DRY_RUN, PARENT_RUN_ID, REQUEST_ID: the request record the
//                  release run uploads (artifact windows-signing-request-<request id>) before it dispatches.
//   check-parent   --run-json <GET actions/runs/<id>>, --jobs-json <GET actions/runs/<id>/jobs>, optional
//                  --request-json <the request record>; SHA, PARENT_RUN_ID, PARENT_RUN_ATTEMPT, GITHUB_REPOSITORY (and
//                  TAG, VERSION, CHANNEL, DRY_RUN, REQUEST_ID with --request-json): the requesting run is an in-progress
//                  goat2-release.yml run of this repository, commit and attempt, its windows_signpath job is still
//                  running, and the record it uploaded asks for exactly this build.
//   find-child     --runs-json <GET .../goat2-windows-release.yml/runs>; REQUEST_ID, SHA -> run_id=<id> (the one run
//                  whose run-name ends with " [<request id>]").
//   check-child    --run-json <GET actions/runs/<id>>; SHA, REQUEST_ID, DISPATCH_REF, WINDOWS_RUN_ID, GITHUB_REPOSITORY:
//                  the finished run is the dispatched goat2-windows-release.yml run -> conclusion=<its conclusion> (a
//                  failed run is not refused here, so its evidence can still be counted; the workflow fails on it).
//   write          --assets-dir, --reports-dir, --out; MATRIX_KEY, SHA, TAG, VERSION, CHANNEL, DRY_RUN, PARENT_RUN_ID,
//                  REQUEST_ID, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, SIGNPATH_MODE, SIGNPATH_POLICY, SIGNPATH_TRUST and the
//                  env of windows-signing.ts result: the leg's handoff manifest.
//   verify         --handoff, --assets-dir, --reports-dir, --key; SHA, TAG, VERSION, CHANNEL, DRY_RUN, PARENT_RUN_ID,
//                  REQUEST_ID, WINDOWS_RUN_ID: the downloaded files are exactly the manifest's, byte for byte.
//   count          --handoff <manifest> per leg, --missing <key> per leg that handed over nothing (a failed Windows run
//                  only); GOAT2_SIGNPATH_ENABLED, GOAT2_SIGNPATH_REQUIRED, DRY_RUN -> signpath_signed_count=N/6,
//                  signed_count, signed_total, blocking. A missing leg counts 0/3.
import { createHash } from "node:crypto";
import { createReadStream } from "node:fs";
import { appendFile, lstat, readdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import * as rt from "./release-types.ts";
import { isSigningEnforced, signingResult } from "./windows-signing.ts";

export const HANDOFF_SCHEMA = "goat2-windows-handoff-v1";
export const REQUEST_SCHEMA = "goat2-windows-request-v1";
/** goat2-release.yml's job that dispatches and waits for the Windows run; the Windows run signs only while it runs. */
export const WINDOWS_SIGNPATH_JOB_NAME = "Windows (GitHub-hosted SignPath run)";
export const WINDOWS_WORKFLOW_PATH = ".github/workflows/goat2-windows-release.yml";
export const RELEASE_WORKFLOW_PATH = ".github/workflows/goat2-release.yml";
export const WINDOWS_KEYS = ["win-x64", "win-arm64"] as const;
export const SIGNED_PARTS_PER_LEG = 3;
/** A manifest is a few KB; anything this large is not one. */
export const MAX_HANDOFF_BYTES = 1024 * 1024;

export type WindowsKey = (typeof WINDOWS_KEYS)[number];
export type Channel = "nightly" | "stable";

const SHA40 = /^[0-9a-f]{40}$/u;
const SHA256 = /^[0-9a-f]{64}$/u;
const RUN_ID = /^[1-9][0-9]{0,19}$/u;
const ATTEMPT = /^[1-9][0-9]{0,3}$/u;
const REQUEST_ID = /^([1-9][0-9]{0,19})-([1-9][0-9]{0,3})$/u;
const STABLE_VERSION = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/u;
const NIGHTLY_VERSION = /^((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*))-nightly\.([0-9]{8}\.)?(0|[1-9][0-9]*)$/u;
const NIGHTLY_TAG = /^goat2-v(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)-nightly\.(?:[0-9]{8}\.)?(?:0|[1-9][0-9]*)$/u;
const RELEASE_TAG = /^goat2-(dryrun-)?v(.+)$/u;
const FILE_NAME = /^[A-Za-z0-9][A-Za-z0-9._()+ -]*$/u;
const SLUG_OR_EMPTY = /^[a-z0-9-]*$/u;
const OUTPUT_VALUE = /^[A-Za-z0-9._/-]+$/u;

/** The release a Windows build belongs to; every field is validated before it reaches an output or a manifest. */
export interface ReleaseBinding {
  readonly sha: string;
  readonly tag: string;
  readonly version: string;
  readonly channel: Channel;
  readonly dryRun: boolean;
  readonly parentRunId: string;
  readonly requestId: string;
  readonly promotedNightlyTag?: string;
}

export interface RawBinding {
  readonly sha: string;
  readonly tag: string;
  readonly version: string;
  readonly channel: string;
  readonly dryRun: string;
  readonly parentRunId: string;
  readonly requestId: string;
  readonly promotedNightlyTag?: string;
}

export interface HandoffFile {
  readonly name: string;
  readonly sha256: string;
  readonly size: number;
}

export interface SigningSummary {
  readonly mode: string;
  readonly policy: string;
  readonly trust: string;
  readonly binaries: boolean;
  readonly desktopExe: boolean;
  readonly installer: boolean;
  readonly signedCount: number;
  readonly total: number;
}

export interface HandoffManifest extends ReleaseBinding {
  readonly schema: string;
  readonly key: WindowsKey;
  readonly windowsRunId: string;
  readonly windowsRunAttempt: string;
  readonly signing: SigningSummary;
  readonly files: readonly HandoffFile[];
  readonly reports: readonly HandoffFile[];
}

/** The fields of a GitHub workflow run (GET /repos/{owner}/{repo}/actions/runs/{id}) these checks read. */
export interface RunJson {
  readonly id?: unknown;
  readonly path?: unknown;
  readonly event?: unknown;
  readonly status?: unknown;
  readonly conclusion?: unknown;
  readonly head_sha?: unknown;
  readonly head_branch?: unknown;
  readonly display_title?: unknown;
  readonly run_attempt?: unknown;
  readonly repository?: { readonly full_name?: unknown } | null;
  readonly head_repository?: { readonly full_name?: unknown } | null;
}

export class HandoffError extends Error {}

/** A value for a message: itself when it has the expected form, "<invalid>" otherwise (never raw input). */
function shown(value: unknown, pattern: RegExp): string {
  return typeof value === "string" && pattern.test(value) ? value : "<invalid>";
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function isWindowsKey(value: unknown): value is WindowsKey {
  return typeof value === "string" && (WINDOWS_KEYS as readonly string[]).includes(value);
}

function archOf(key: WindowsKey): "x64" | "arm64" {
  return key === "win-x64" ? "x64" : "arm64";
}

function versionMatchesChannel(version: string, channel: string): boolean {
  if (channel === "stable") return STABLE_VERSION.test(version);
  if (channel === "nightly") return NIGHTLY_VERSION.test(version);
  return false;
}

/** Validates the release binding; the tag's dryrun- prefix must match dry_run and the request id must carry the parent. */
export function parseBinding(raw: RawBinding): { binding?: ReleaseBinding & { readonly parentRunAttempt: string }; problems: string[] } {
  const problems: string[] = [];
  if (!SHA40.test(raw.sha)) problems.push("sha is not a 40-character lowercase hex commit: " + shown(raw.sha, SHA40));
  if (raw.channel !== "nightly" && raw.channel !== "stable") problems.push("channel is not nightly or stable: " + shown(raw.channel, /^[a-z]{1,16}$/u));
  else if (!versionMatchesChannel(raw.version, raw.channel)) problems.push("version is not a " + raw.channel + " version: " + shown(raw.version, /^[0-9a-z.-]{1,64}$/u));
  if (raw.dryRun !== "true" && raw.dryRun !== "false") problems.push("dry_run is not true or false: " + shown(raw.dryRun, /^[a-z]{1,8}$/u));
  if (raw.promotedNightlyTag !== undefined && raw.promotedNightlyTag !== "") {
    if (raw.channel !== "stable" || !NIGHTLY_TAG.test(raw.promotedNightlyTag)) {
      problems.push("promoted Nightly tag is invalid for this request: " + shown(raw.promotedNightlyTag, NIGHTLY_TAG));
    }
  }
  const expectedTag = (raw.dryRun === "true" ? "goat2-dryrun-v" : "goat2-v") + raw.version;
  if (raw.tag !== expectedTag) problems.push("tag " + shown(raw.tag, /^goat2-[0-9a-z.-]{1,80}$/u) + " is not " + shown(expectedTag, /^goat2-[0-9a-z.-]{1,80}$/u) + " (the dryrun- prefix must match dry_run)");
  if (!RUN_ID.test(raw.parentRunId)) problems.push("parent run id is not a run id: " + shown(raw.parentRunId, RUN_ID));
  const request = REQUEST_ID.exec(raw.requestId);
  if (!request) problems.push("request id is not <run id>-<attempt>: " + shown(raw.requestId, REQUEST_ID));
  else if (request[1] !== raw.parentRunId) problems.push("request id " + raw.requestId + " does not belong to parent run " + shown(raw.parentRunId, RUN_ID));
  if (problems.length > 0 || !request) return { problems };
  return {
    binding: {
      sha: raw.sha,
      tag: raw.tag,
      version: raw.version,
      channel: raw.channel as Channel,
      dryRun: raw.dryRun === "true",
      parentRunId: raw.parentRunId,
      requestId: raw.requestId,
      ...(raw.promotedNightlyTag ? { promotedNightlyTag: raw.promotedNightlyTag } : {}),
      parentRunAttempt: request[2] as string,
    },
    problems,
  };
}

export interface DispatchRefInput {
  readonly eventName: string;
  readonly refType: string;
  readonly refName: string;
  readonly tag: string;
  readonly sha: string;
  /** The commit the release run itself started on (the runner's GITHUB_SHA); on a tag, the commit the tag names. */
  readonly githubSha: string;
  readonly goat2TipSha: string;
}

/**
 * The ref the Windows run starts on. It must be the release commit itself, so SignPath's origin data (the run's ref and
 * commit) names the commit the run builds: the release tag this run was pushed or dispatched on, or goat2 while goat2 is
 * at that commit.
 */
export function chooseDispatchRef(input: DispatchRefInput): { ref?: string; problem?: string } {
  const tag = RELEASE_TAG.exec(input.tag);
  if (!tag || !(STABLE_VERSION.test(tag[2] ?? "") || NIGHTLY_VERSION.test(tag[2] ?? ""))) {
    return { problem: "release tag is not goat2-(dryrun-)v<version>: " + shown(input.tag, /^goat2-[0-9a-z.-]{1,80}$/u) };
  }
  if (input.eventName === "push") {
    if (input.refType !== "tag" || input.refName !== input.tag) {
      return { problem: "a release push must be the push of tag " + input.tag + " (got " + shown(input.refType, /^[a-z]{1,8}$/u) + " " + shown(input.refName, /^[A-Za-z0-9._/-]{1,100}$/u) + ")" };
    }
    return { ref: input.tag };
  }
  if (input.eventName === "workflow_dispatch") {
    if (input.refType === "tag") {
      if (input.refName !== input.tag) {
        return { problem: "a release dispatched on a tag must run on tag " + input.tag + " (got " + shown(input.refName, /^[A-Za-z0-9._/-]{1,100}$/u) + ")" };
      }
      if (!SHA40.test(input.sha) || input.githubSha !== input.sha) {
        return { problem: "tag " + input.tag + " is at " + shown(input.githubSha, SHA40) + ", which is not the release commit " + shown(input.sha, SHA40) };
      }
      return { ref: input.tag };
    }
    if (!SHA40.test(input.sha) || !SHA40.test(input.goat2TipSha)) return { problem: "release sha or goat2 tip is not a 40-character commit" };
    if (input.goat2TipSha !== input.sha) {
      return {
        problem:
          "a SignPath-signed Windows build runs on the release commit itself; goat2 is at " + input.goat2TipSha.slice(0, 12) +
          ", not " + input.sha.slice(0, 12) + ": push the tag goat2-dryrun-v<version> (or goat2-v<version>) at " +
          input.sha.slice(0, 12) + ", or turn GOAT2_SIGNPATH_ENABLED off",
      };
    }
    return { ref: "goat2" };
  }
  return { problem: "unsupported release event: " + shown(input.eventName, /^[a-z_]{1,32}$/u) };
}

export interface RequestInput {
  readonly eventName: string;
  readonly githubSha: string;
  readonly githubRef: string;
  readonly raw: RawBinding;
}

/** The Windows run's own check of its dispatch inputs, before anything is built. */
export function checkRequest(input: RequestInput): { request?: ReleaseBinding & { readonly parentRunAttempt: string }; problems: string[] } {
  const parsed = parseBinding(input.raw);
  const problems = [...parsed.problems];
  if (input.eventName !== "workflow_dispatch") problems.push("event is not workflow_dispatch: " + shown(input.eventName, /^[a-z_]{1,32}$/u));
  if (input.githubSha !== input.raw.sha) problems.push("this run's commit " + shown(input.githubSha, SHA40) + " is not the release commit " + shown(input.raw.sha, SHA40));
  const allowedRefs = ["refs/tags/" + input.raw.tag, "refs/heads/goat2"];
  if (!allowedRefs.includes(input.githubRef)) {
    problems.push("this run's ref " + shown(input.githubRef, /^refs\/[A-Za-z0-9._/-]{1,100}$/u) + " is neither the release tag nor refs/heads/goat2");
  }
  return problems.length > 0 ? { problems } : { request: parsed.binding, problems };
}

function nameOf(repo: RunJson["repository"]): unknown {
  return isRecord(repo) ? repo["full_name"] : undefined;
}

function mismatch(field: string, actual: unknown, expected: string, pattern: RegExp): string {
  return field + " is " + shown(actual, pattern) + ", expected " + expected;
}

export interface ParentExpectation {
  readonly sha: string;
  readonly parentRunId: string;
  readonly parentRunAttempt: string;
  readonly repository: string;
}

/** Only an in-progress goat2-release.yml run of this repository, commit and attempt may request a signed build. */
export function checkParentRun(run: unknown, expected: ParentExpectation): string[] {
  if (!isRecord(run)) return ["the requesting run is not a JSON object"];
  const r = run as RunJson;
  const problems: string[] = [];
  if (String(r.id) !== expected.parentRunId) problems.push(mismatch("run id", String(r.id), expected.parentRunId, RUN_ID));
  if (r.path !== RELEASE_WORKFLOW_PATH) problems.push(mismatch("workflow", r.path, RELEASE_WORKFLOW_PATH, /^\.github\/workflows\/[a-z0-9._-]{1,64}$/u));
  if (nameOf(r.repository) !== expected.repository) problems.push(mismatch("repository", nameOf(r.repository), expected.repository, /^[A-Za-z0-9._-]{1,100}\/[A-Za-z0-9._-]{1,100}$/u));
  if (r.head_sha !== expected.sha) problems.push(mismatch("commit", r.head_sha, expected.sha, SHA40));
  if (typeof r.status !== "string" || r.status === "completed") problems.push("the requesting run is " + shown(r.status, /^[a-z_]{1,20}$/u) + ", expected still running");
  if (String(r.run_attempt) !== expected.parentRunAttempt) problems.push(mismatch("run attempt", String(r.run_attempt), expected.parentRunAttempt, ATTEMPT));
  return problems;
}

export interface SigningRequest extends ReleaseBinding {
  readonly schema: string;
}

/** The record goat2-release.yml uploads before it dispatches: what it asks the Windows run to build and sign. */
export function buildRequest(raw: RawBinding): { request?: SigningRequest; problems: string[] } {
  const parsed = parseBinding(raw);
  if (!parsed.binding) return { problems: parsed.problems };
  const { parentRunAttempt: _attempt, ...binding } = parsed.binding;
  return { request: { schema: REQUEST_SCHEMA, ...binding }, problems: [] };
}

/**
 * The request record in the parent run asks for exactly this build. Only a job of the parent run can upload it, so a
 * hand-made dispatch (another tag, dry_run or request id against a running release) has no matching record.
 */
export function checkRequestRecord(record: unknown, expected: RawBinding): string[] {
  if (!isRecord(record)) return ["the request record is not a JSON object"];
  const parsed = parseBinding(expected);
  if (!parsed.binding) return parsed.problems.map((problem) => "this run's " + problem);
  const problems: string[] = [];
  if (record["schema"] !== REQUEST_SCHEMA) problems.push("request record schema is " + shown(record["schema"], /^[a-z0-9-]{1,40}$/u) + ", expected " + REQUEST_SCHEMA);
  const want: Record<string, string | boolean> = {
    sha: parsed.binding.sha,
    tag: parsed.binding.tag,
    version: parsed.binding.version,
    channel: parsed.binding.channel,
    dryRun: parsed.binding.dryRun,
    parentRunId: parsed.binding.parentRunId,
    requestId: parsed.binding.requestId,
  };
  if ((parsed.binding.promotedNightlyTag ?? "") !== (record["promotedNightlyTag"] ?? "")) {
    problems.push("the release run's promoted Nightly tag does not match this Windows request");
  }
  for (const [field, value] of Object.entries(want)) {
    if (record[field] !== value) problems.push("the release run asked for " + field + " " + shown(String(record[field]), /^[0-9A-Za-z.-]{1,80}$/u) + ", this run has " + String(value));
  }
  return problems;
}

/** The parent's windows_signpath job is still running: it dispatched this run and still waits for it. */
export function checkParentJobs(jobs: unknown): string[] {
  const list = isRecord(jobs) ? jobs["jobs"] : undefined;
  if (!Array.isArray(list)) return ["the requesting run's job list has no jobs array"];
  const matches = list.filter((job) => isRecord(job) && job["name"] === WINDOWS_SIGNPATH_JOB_NAME);
  if (matches.length !== 1) return ["expected one job \"" + WINDOWS_SIGNPATH_JOB_NAME + "\" in the requesting run, found " + matches.length];
  const status = (matches[0] as Record<string, unknown>)["status"];
  if (status !== "in_progress") return ["the requesting run's job \"" + WINDOWS_SIGNPATH_JOB_NAME + "\" is " + shown(status, /^[a-z_]{1,20}$/u) + ", expected in_progress"];
  return [];
}

export interface ChildExpectation {
  readonly sha: string;
  readonly requestId: string;
  readonly dispatchRef: string;
  readonly windowsRunId: string;
  readonly repository: string;
}

/** The finished run is the goat2-windows-release.yml run this release dispatched, from this repository. */
export function checkChildRun(run: unknown, expected: ChildExpectation): string[] {
  if (!isRecord(run)) return ["the Windows run is not a JSON object"];
  const r = run as RunJson;
  const repo = /^[A-Za-z0-9._-]{1,100}\/[A-Za-z0-9._-]{1,100}$/u;
  const problems: string[] = [];
  if (String(r.id) !== expected.windowsRunId) problems.push(mismatch("run id", String(r.id), expected.windowsRunId, RUN_ID));
  if (r.path !== WINDOWS_WORKFLOW_PATH) problems.push(mismatch("workflow", r.path, WINDOWS_WORKFLOW_PATH, /^\.github\/workflows\/[a-z0-9._-]{1,64}$/u));
  if (r.event !== "workflow_dispatch") problems.push(mismatch("event", r.event, "workflow_dispatch", /^[a-z_]{1,32}$/u));
  if (nameOf(r.repository) !== expected.repository) problems.push(mismatch("repository", nameOf(r.repository), expected.repository, repo));
  if (nameOf(r.head_repository) !== expected.repository) problems.push(mismatch("head repository", nameOf(r.head_repository), expected.repository, repo));
  if (r.head_sha !== expected.sha) problems.push(mismatch("commit", r.head_sha, expected.sha, SHA40));
  if (r.head_branch !== expected.dispatchRef) problems.push(mismatch("ref", r.head_branch, expected.dispatchRef, /^[A-Za-z0-9._/-]{1,100}$/u));
  if (typeof r.display_title !== "string" || !r.display_title.endsWith(" [" + expected.requestId + "]")) {
    problems.push("run-name does not end with [" + expected.requestId + "]");
  }
  if (r.status !== "completed") problems.push(mismatch("status", r.status, "completed", /^[a-z_]{1,20}$/u));
  if (typeof r.conclusion !== "string" || !/^[a-z_]{1,20}$/u.test(r.conclusion)) problems.push("the Windows run has no conclusion");
  return problems;
}

/** The child's conclusion as an output value ("success", "failure", "cancelled", ...), validated. */
export function childConclusion(run: unknown): string {
  const conclusion = isRecord(run) ? run["conclusion"] : undefined;
  return typeof conclusion === "string" && /^[a-z_]{1,20}$/u.test(conclusion) ? conclusion : "unknown";
}

/** The single dispatched run among a workflow's runs: run-name ending " [<request id>]" on the release commit. */
export function findChildRun(list: unknown, input: { readonly requestId: string; readonly sha: string }): { runId?: string; problem?: string } {
  if (!REQUEST_ID.test(input.requestId) || !SHA40.test(input.sha)) return { problem: "request id or sha is malformed" };
  const runs = isRecord(list) ? list["workflow_runs"] : undefined;
  if (!Array.isArray(runs)) return { problem: "the run list has no workflow_runs array" };
  const matches = runs.filter(
    (run): run is RunJson =>
      isRecord(run) && typeof run["display_title"] === "string" && run["display_title"].endsWith(" [" + input.requestId + "]") && run["head_sha"] === input.sha,
  );
  if (matches.length !== 1) return { problem: "expected exactly one run for request " + input.requestId + ", found " + matches.length };
  const runId = String(matches[0]?.id);
  if (!RUN_ID.test(runId)) return { problem: "the matching run has no valid id" };
  return { runId };
}

async function sha256File(path: string): Promise<string> {
  const hash = createHash("sha256");
  for await (const chunk of createReadStream(path)) hash.update(chunk as Buffer);
  return hash.digest("hex");
}

/** Every top-level entry of dir, sorted by name; refuses an empty dir, a subdirectory, a link and an unsafe name. */
export async function listHandoffFiles(dir: string): Promise<HandoffFile[]> {
  const names = (await readdir(dir)).sort();
  if (names.length === 0) throw new HandoffError(dir + " is empty");
  const files: HandoffFile[] = [];
  for (const name of names) {
    if (!FILE_NAME.test(name)) throw new HandoffError("unsafe file name in " + dir + ": <invalid>");
    const path = join(dir, name);
    const info = await lstat(path);
    if (info.isSymbolicLink()) throw new HandoffError(name + " is a link, expected a regular file");
    if (!info.isFile()) throw new HandoffError(name + " is not a regular file");
    files.push({ name, sha256: await sha256File(path), size: info.size });
  }
  return files;
}

export interface BuildHandoffInput {
  readonly key: string;
  readonly binding: RawBinding;
  readonly windowsRunId: string;
  readonly windowsRunAttempt: string;
  readonly signing: SigningSummary;
  readonly files: readonly HandoffFile[];
  readonly reports: readonly HandoffFile[];
}

export function buildHandoff(input: BuildHandoffInput): { manifest?: HandoffManifest; problems: string[] } {
  const parsed = parseBinding(input.binding);
  const problems = [...parsed.problems];
  if (!isWindowsKey(input.key)) problems.push("key is not win-x64 or win-arm64: " + shown(input.key, /^[a-z0-9-]{1,16}$/u));
  if (!RUN_ID.test(input.windowsRunId)) problems.push("Windows run id is not a run id: " + shown(input.windowsRunId, RUN_ID));
  if (!ATTEMPT.test(input.windowsRunAttempt)) problems.push("Windows run attempt is not an attempt: " + shown(input.windowsRunAttempt, ATTEMPT));
  problems.push(...signingProblems(input.signing));
  if (problems.length > 0 || !parsed.binding || !isWindowsKey(input.key)) return { problems };
  const { parentRunAttempt: _attempt, ...binding } = parsed.binding;
  const manifest: HandoffManifest = {
    schema: HANDOFF_SCHEMA,
    key: input.key,
    ...binding,
    windowsRunId: input.windowsRunId,
    windowsRunAttempt: input.windowsRunAttempt,
    signing: input.signing,
    files: input.files,
    reports: input.reports,
  };
  problems.push(...manifestProblems(manifest));
  return problems.length > 0 ? { problems } : { manifest, problems };
}

function signingProblems(signing: unknown): string[] {
  if (!isRecord(signing)) return ["signing is not an object"];
  const problems: string[] = [];
  if (!["sign", "skip", ""].includes(String(signing["mode"]))) problems.push("signing mode is not sign or skip");
  if (typeof signing["policy"] !== "string" || !SLUG_OR_EMPTY.test(signing["policy"])) problems.push("signing policy is not a slug");
  if (!["release", "test", ""].includes(String(signing["trust"]))) problems.push("signing trust is not release or test");
  const parts = [signing["binaries"], signing["desktopExe"], signing["installer"]];
  if (!parts.every((part) => typeof part === "boolean")) return [...problems, "signing parts are not booleans"];
  if (signing["total"] !== SIGNED_PARTS_PER_LEG) problems.push("signing total is not " + SIGNED_PARTS_PER_LEG);
  if (signing["signedCount"] !== parts.filter(Boolean).length) problems.push("signing signedCount does not match its parts");
  return problems;
}

function entryProblems(field: string, entries: unknown): string[] {
  if (!Array.isArray(entries)) return [field + " is not a list"];
  const problems: string[] = [];
  const seen = new Set<string>();
  for (const entry of entries) {
    if (!isRecord(entry) || typeof entry["name"] !== "string" || !FILE_NAME.test(entry["name"])) {
      problems.push(field + " has an entry without a safe name");
      continue;
    }
    if (seen.has(entry["name"])) problems.push(field + " lists " + entry["name"] + " twice");
    seen.add(entry["name"]);
    if (typeof entry["sha256"] !== "string" || !SHA256.test(entry["sha256"])) problems.push(field + " entry " + entry["name"] + " has no SHA-256");
    if (typeof entry["size"] !== "number" || !Number.isSafeInteger(entry["size"]) || entry["size"] < 0) problems.push(field + " entry " + entry["name"] + " has no size");
  }
  if (entries.length === 0) problems.push(field + " is empty");
  return problems;
}

/** Shape and internal consistency of a manifest (bindings validated, parts count, entries well formed). */
export function manifestProblems(raw: unknown): string[] {
  if (!isRecord(raw)) return ["the handoff manifest is not a JSON object"];
  const problems: string[] = [];
  if (raw["schema"] !== HANDOFF_SCHEMA) problems.push("schema is " + shown(raw["schema"], /^[a-z0-9-]{1,40}$/u) + ", expected " + HANDOFF_SCHEMA);
  if (!isWindowsKey(raw["key"])) problems.push("key is not win-x64 or win-arm64");
  if (typeof raw["dryRun"] !== "boolean") problems.push("dryRun is not a boolean");
  const binding = parseBinding({
    sha: String(raw["sha"] ?? ""),
    tag: String(raw["tag"] ?? ""),
    version: String(raw["version"] ?? ""),
    channel: String(raw["channel"] ?? ""),
    dryRun: String(raw["dryRun"] ?? ""),
    parentRunId: String(raw["parentRunId"] ?? ""),
    requestId: String(raw["requestId"] ?? ""),
  });
  problems.push(...binding.problems);
  if (typeof raw["windowsRunId"] !== "string" || !RUN_ID.test(raw["windowsRunId"])) problems.push("windowsRunId is not a run id");
  if (typeof raw["windowsRunAttempt"] !== "string" || !ATTEMPT.test(raw["windowsRunAttempt"])) problems.push("windowsRunAttempt is not an attempt");
  problems.push(...signingProblems(raw["signing"]));
  problems.push(...entryProblems("files", raw["files"]));
  problems.push(...entryProblems("reports", raw["reports"]));
  return problems;
}

function compareEntries(field: string, listed: readonly HandoffFile[], actual: readonly HandoffFile[]): string[] {
  const problems: string[] = [];
  const onDisk = new Map(actual.map((file) => [file.name, file]));
  const inManifest = new Map(listed.map((file) => [file.name, file]));
  for (const file of listed) {
    const found = onDisk.get(file.name);
    if (!found) {
      problems.push(field + ": " + file.name + " is in the manifest but was not downloaded");
      continue;
    }
    if (found.size !== file.size) problems.push(field + ": " + file.name + " is " + found.size + " bytes, the manifest says " + file.size);
    if (found.sha256 !== file.sha256) problems.push(field + ": " + file.name + " has SHA-256 " + found.sha256 + ", the manifest says " + file.sha256);
  }
  for (const file of actual) {
    if (!inManifest.has(file.name)) problems.push(field + ": " + file.name + " was downloaded but is not in the manifest");
  }
  return problems;
}

export interface VerifyExpectation {
  readonly key: string;
  readonly binding: RawBinding;
  readonly windowsRunId: string;
}

/** The downloaded files are exactly the manifest's, and the manifest belongs to this release, request and Windows run. */
export function verifyHandoff(
  raw: unknown,
  actual: { readonly files: readonly HandoffFile[]; readonly reports: readonly HandoffFile[] },
  expected: VerifyExpectation,
): string[] {
  const shape = manifestProblems(raw);
  if (shape.length > 0) return shape;
  const manifest = raw as HandoffManifest;
  const parsed = parseBinding(expected.binding);
  if (!parsed.binding) return parsed.problems.map((problem) => "expected " + problem);
  if (!isWindowsKey(expected.key)) return ["expected key is not win-x64 or win-arm64"];
  if (!RUN_ID.test(expected.windowsRunId)) return ["expected Windows run id is not a run id"];
  const problems: string[] = [];
  const want: Record<string, string | boolean> = {
    key: expected.key,
    sha: parsed.binding.sha,
    tag: parsed.binding.tag,
    version: parsed.binding.version,
    channel: parsed.binding.channel,
    dryRun: parsed.binding.dryRun,
    parentRunId: parsed.binding.parentRunId,
    requestId: parsed.binding.requestId,
    windowsRunId: expected.windowsRunId,
  };
  for (const [field, value] of Object.entries(want)) {
    const got = (manifest as unknown as Record<string, unknown>)[field];
    if (got !== value) problems.push("manifest " + field + " is " + String(got) + ", expected " + String(value));
  }
  problems.push(...compareEntries("files", manifest.files, actual.files));
  problems.push(...compareEntries("reports", manifest.reports, actual.reports));
  const arch = archOf(expected.key);
  const required = [
    "GOAT-2-" + parsed.binding.channel + "-" + parsed.binding.version + "-" + parsed.binding.sha.slice(0, 12) + "-win-" + arch + "-setup.exe",
    "goat2-host-windows-" + arch + ".zip",
  ];
  for (const name of required) {
    if (!manifest.files.some((file) => file.name === name)) problems.push("files: " + name + " is missing");
  }
  return problems;
}

export interface CountPolicy {
  readonly enabled: string;
  readonly required: string;
  readonly dryRun: string;
}

export interface SignatureCount {
  readonly signedCount: number;
  readonly total: number;
  readonly enforced: boolean;
  readonly blocking: boolean;
  readonly lines: readonly string[];
}

/** signpath_signed_count over both legs; blocking when enforced (dry run, or GOAT2_SIGNPATH_REQUIRED on) and short. */
export function countSignatures(
  manifests: readonly unknown[],
  policy: CountPolicy,
  /** Legs of a failed Windows run that handed over nothing; each counts 0/3. */
  missing: readonly string[] = [],
): { count?: SignatureCount; problems: string[] } {
  const problems: string[] = [];
  for (const manifest of manifests) problems.push(...manifestProblems(manifest));
  for (const key of missing) if (!isWindowsKey(key)) problems.push("missing leg is not win-x64 or win-arm64");
  if (problems.length > 0) return { problems };
  const legs = manifests as readonly HandoffManifest[];
  const keys = [...legs.map((leg) => leg.key), ...missing].sort();
  if (keys.join(",") !== [...WINDOWS_KEYS].sort().join(",")) {
    return { problems: ["expected each of " + WINDOWS_KEYS.join(" and ") + " once (handed over or missing), got " + (keys.join(", ") || "none")] };
  }
  const signedCount = legs.reduce((sum, leg) => sum + leg.signing.signedCount, 0);
  const total = legs.reduce((sum, leg) => sum + leg.signing.total, 0) + missing.length * SIGNED_PARTS_PER_LEG;
  const enforced = isSigningEnforced(policy);
  const lines = [
    "signpath_signed_count=" + signedCount + "/" + total,
    ...legs.map((leg) => {
      const unsigned = (["binaries", "desktopExe", "installer"] as const).filter((part) => !leg.signing[part]);
      return leg.key + ": " + leg.signing.signedCount + "/" + leg.signing.total + " signed" + (unsigned.length > 0 ? "; unsigned: " + unsigned.join(", ") : "");
    }),
    ...missing.map((key) => key + ": 0/" + SIGNED_PARTS_PER_LEG + " signed; no handoff (the leg failed before writing one)"),
  ];
  return { count: { signedCount, total, enforced, blocking: enforced && signedCount < total, lines }, problems };
}

type Env = Readonly<Record<string, string | undefined>>;

export interface HandoffCliIo {
  readonly env: Env;
  readonly write: (text: string) => void;
}

function envOf(env: Env, name: string): string {
  return env[name] ?? "";
}

function bindingFromEnv(env: Env, prefix = ""): RawBinding {
  return {
    sha: envOf(env, prefix + "SHA"),
    tag: envOf(env, prefix + "TAG"),
    version: envOf(env, prefix + "VERSION"),
    channel: envOf(env, prefix + "CHANNEL"),
    dryRun: envOf(env, prefix + "DRY_RUN"),
    parentRunId: envOf(env, prefix + "PARENT_RUN_ID"),
    requestId: envOf(env, prefix + "REQUEST_ID"),
    ...(envOf(env, prefix + "PROMOTED_NIGHTLY_TAG") ? { promotedNightlyTag: envOf(env, prefix + "PROMOTED_NIGHTLY_TAG") } : {}),
  };
}

function parseFlags(argv: readonly string[], single: readonly string[], repeated: readonly string[] = []): Map<string, string[]> {
  const flags = new Map<string, string[]>();
  for (let i = 0; i < argv.length; i += 2) {
    const flag = argv[i] ?? "";
    const value = argv[i + 1];
    if (!single.includes(flag) && !repeated.includes(flag)) throw new HandoffError("unknown option " + shown(flag, /^--[a-z-]{1,24}$/u));
    if (value === undefined || value.startsWith("--")) throw new HandoffError(flag + " needs a value");
    flags.set(flag, [...(flags.get(flag) ?? []), value]);
  }
  for (const flag of single) {
    if ((flags.get(flag) ?? []).length !== 1) throw new HandoffError("expected " + flag + " once");
  }
  return flags;
}

function flag(flags: Map<string, string[]>, name: string): string {
  return flags.get(name)?.[0] ?? "";
}

async function readRunJson(path: string): Promise<unknown> {
  return JSON.parse(await readFile(path, "utf8"));
}

async function readManifest(path: string): Promise<unknown> {
  const info = await lstat(path);
  if (!info.isFile()) throw new HandoffError(path + " is not a regular file");
  if (info.size > MAX_HANDOFF_BYTES) throw new HandoffError("handoff manifest " + path + " is larger than " + MAX_HANDOFF_BYTES + " bytes");
  return JSON.parse(await readFile(path, "utf8"));
}

async function writeOutputs(io: HandoffCliIo, outputs: Readonly<Record<string, string>>): Promise<void> {
  let text = "";
  for (const [name, value] of Object.entries(outputs)) {
    if (!OUTPUT_VALUE.test(value)) throw new HandoffError("refusing to write output " + name + ": unexpected characters");
    text += name + "=" + value + "\n";
  }
  const out = io.env["GITHUB_OUTPUT"];
  if (out) await appendFile(out, text);
}

async function writeSummary(io: HandoffCliIo, lines: readonly string[]): Promise<void> {
  const summary = io.env["GITHUB_STEP_SUMMARY"];
  if (summary) await appendFile(summary, lines.map((line) => "- " + line + "\n").join(""));
}

function refuse(problems: readonly string[]): never {
  throw new HandoffError(problems.join("; "));
}

export async function runCli(argv: readonly string[], io: HandoffCliIo): Promise<number> {
  const [command, ...rest] = argv;
  const env = io.env;
  try {
    if (command === "dispatch-ref") {
      parseFlags(rest, []);
      const choice = chooseDispatchRef({
        eventName: envOf(env, "EVENT_NAME"),
        refType: envOf(env, "REF_TYPE"),
        refName: envOf(env, "REF_NAME"),
        tag: envOf(env, "TAG"),
        sha: envOf(env, "SHA"),
        githubSha: envOf(env, "GITHUB_SHA"),
        goat2TipSha: envOf(env, "GOAT2_TIP_SHA"),
      });
      if (!choice.ref) refuse([choice.problem ?? "no dispatch ref"]);
      await writeOutputs(io, { ref: choice.ref });
      io.write("Windows run ref: " + choice.ref + "\n");
      return 0;
    }
    if (command === "check-request") {
      parseFlags(rest, []);
      const result = checkRequest({
        eventName: envOf(env, "EVENT_NAME"),
        githubSha: envOf(env, "GITHUB_SHA"),
        githubRef: envOf(env, "GITHUB_REF"),
        raw: bindingFromEnv(env, "INPUT_"),
      });
      if (!result.request) refuse(result.problems);
      const r = result.request;
      await writeOutputs(io, {
        sha: r.sha,
        short_sha: r.sha.slice(0, 12),
        version: r.version,
        channel: r.channel,
        tag: r.tag,
        dry_run: String(r.dryRun),
        parent_run_id: r.parentRunId,
        request_id: r.requestId,
        ...(r.promotedNightlyTag ? { promoted_nightly_tag: r.promotedNightlyTag } : {}),
        parent_run_attempt: r.parentRunAttempt,
      });
      io.write("Windows release request " + r.requestId + ": " + r.tag + " at " + r.sha + "\n");
      return 0;
    }
    if (command === "request") {
      const flags = parseFlags(rest, ["--out"]);
      const built = buildRequest(bindingFromEnv(env));
      if (!built.request) refuse(built.problems);
      await writeFile(flag(flags, "--out"), JSON.stringify(built.request, null, 2) + "\n");
      io.write("Windows signing request " + built.request.requestId + ": " + built.request.tag + " at " + built.request.sha + "\n");
      return 0;
    }
    if (command === "check-parent") {
      const flags = parseFlags(rest, ["--run-json", "--jobs-json"], ["--request-json"]);
      const problems = checkParentRun(await readRunJson(flag(flags, "--run-json")), {
        sha: envOf(env, "SHA"),
        parentRunId: envOf(env, "PARENT_RUN_ID"),
        parentRunAttempt: envOf(env, "PARENT_RUN_ATTEMPT"),
        repository: envOf(env, "GITHUB_REPOSITORY"),
      });
      problems.push(...checkParentJobs(await readRunJson(flag(flags, "--jobs-json"))));
      const requestPaths = flags.get("--request-json") ?? [];
      if (requestPaths.length > 1) refuse(["expected --request-json at most once"]);
      if (requestPaths[0] !== undefined) problems.push(...checkRequestRecord(await readManifest(requestPaths[0]), bindingFromEnv(env)));
      if (problems.length > 0) refuse(problems);
      io.write("requesting run " + envOf(env, "PARENT_RUN_ID") + " checked\n");
      return 0;
    }
    if (command === "find-child") {
      const flags = parseFlags(rest, ["--runs-json"]);
      const found = findChildRun(await readRunJson(flag(flags, "--runs-json")), { requestId: envOf(env, "REQUEST_ID"), sha: envOf(env, "SHA") });
      if (!found.runId) refuse([found.problem ?? "no run"]);
      await writeOutputs(io, { run_id: found.runId });
      return 0;
    }
    if (command === "check-child") {
      const flags = parseFlags(rest, ["--run-json"]);
      const run = await readRunJson(flag(flags, "--run-json"));
      const problems = checkChildRun(run, {
        sha: envOf(env, "SHA"),
        requestId: envOf(env, "REQUEST_ID"),
        dispatchRef: envOf(env, "DISPATCH_REF"),
        windowsRunId: envOf(env, "WINDOWS_RUN_ID"),
        repository: envOf(env, "GITHUB_REPOSITORY"),
      });
      if (problems.length > 0) refuse(problems);
      const conclusion = childConclusion(run);
      await writeOutputs(io, { conclusion });
      if (conclusion === "success") io.write("Windows run " + envOf(env, "WINDOWS_RUN_ID") + " checked: success\n");
      else io.write("::warning::the Windows run " + envOf(env, "WINDOWS_RUN_ID") + " ended as " + conclusion + "; counting what it handed over before this job fails\n");
      return 0;
    }
    if (command === "write") {
      const flags = parseFlags(rest, ["--assets-dir", "--reports-dir", "--out"]);
      const result = signingResult(env);
      const built = buildHandoff({
        key: envOf(env, "MATRIX_KEY"),
        binding: bindingFromEnv(env),
        windowsRunId: envOf(env, "GITHUB_RUN_ID"),
        windowsRunAttempt: envOf(env, "GITHUB_RUN_ATTEMPT"),
        signing: {
          mode: envOf(env, "SIGNPATH_MODE"),
          policy: envOf(env, "SIGNPATH_POLICY"),
          trust: envOf(env, "SIGNPATH_TRUST"),
          binaries: result.binaries,
          desktopExe: result.desktopExe,
          installer: result.installer,
          signedCount: result.signedCount,
          total: result.total,
        },
        files: await listHandoffFiles(flag(flags, "--assets-dir")),
        reports: await listHandoffFiles(flag(flags, "--reports-dir")),
      });
      if (!built.manifest) refuse(built.problems);
      await writeFile(flag(flags, "--out"), JSON.stringify(built.manifest, null, 2) + "\n");
      io.write("handoff manifest for " + built.manifest.key + ": " + built.manifest.files.length + " files, " + built.manifest.reports.length + " reports\n");
      return 0;
    }
    if (command === "verify") {
      const flags = parseFlags(rest, ["--handoff", "--assets-dir", "--reports-dir", "--key"]);
      const problems = verifyHandoff(
        await readManifest(flag(flags, "--handoff")),
        { files: await listHandoffFiles(flag(flags, "--assets-dir")), reports: await listHandoffFiles(flag(flags, "--reports-dir")) },
        { key: flag(flags, "--key"), binding: bindingFromEnv(env), windowsRunId: envOf(env, "WINDOWS_RUN_ID") },
      );
      if (problems.length > 0) refuse(problems);
      io.write("handoff " + flag(flags, "--key") + " verified\n");
      return 0;
    }
    if (command === "count") {
      const flags = parseFlags(rest, [], ["--handoff", "--missing"]);
      const manifests = await Promise.all((flags.get("--handoff") ?? []).map((path) => readManifest(path)));
      const result = countSignatures(
        manifests,
        { enabled: envOf(env, "GOAT2_SIGNPATH_ENABLED"), required: envOf(env, "GOAT2_SIGNPATH_REQUIRED"), dryRun: envOf(env, "DRY_RUN") },
        flags.get("--missing") ?? [],
      );
      if (!result.count) refuse(result.problems);
      const c = result.count;
      await writeOutputs(io, {
        signpath_signed_count: c.signedCount + "/" + c.total,
        signed_count: String(c.signedCount),
        signed_total: String(c.total),
        blocking: String(c.blocking),
      });
      await writeSummary(io, c.lines);
      const headline = c.lines[0] ?? "";
      if (c.blocking) io.write("::error::" + headline + " (enforced: a dry run, or GOAT2_SIGNPATH_REQUIRED on)\n");
      else if (c.signedCount < c.total) io.write("::warning::" + headline + " (not enforced for this release)\n");
      else io.write(headline + "\n");
      for (const line of c.lines.slice(1)) io.write(line + "\n");
      return 0;
    }
    throw new HandoffError("expected subcommand dispatch-ref, check-request, request, check-parent, find-child, check-child, write, verify or count");
  } catch (error) {
    const message = error instanceof HandoffError ? error.message : error instanceof Error ? error.message : String(error);
    io.write("::error::windows-handoff " + shown(command, /^[a-z-]{1,20}$/u) + ": " + message.replace(/[\r\n]+/gu, " ") + "\n");
    return 1;
  }
}

if (rt.isMainModule(import.meta.url)) {
  process.exitCode = await runCli(process.argv.slice(2), { env: process.env, write: (text) => process.stdout.write(text) });
}
