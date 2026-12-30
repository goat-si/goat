#!/usr/bin/env node
/**
 * Promotes one already uploaded native iOS build to one TestFlight group (.github/workflows/native-ios-promote.yml,
 * docs/operations/native-ios-promotion.md). It never builds, uploads or submits anything for review.
 *
 *   verify-source   The dispatched tag names the version and build of apps/mobile-ios/project.yml, its commit is on goat2,
 *                   the full native iOS job passed on it, and the environment and its tags are protected.
 *   testflight      Finds the build and the group in App Store Connect and prints the plan; --execute adds the build.
 */
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import NodeProcess from "node:process";
import * as NodeURL from "node:url";
import { getMobileReleaseConfig, type MobileReleaseChannel } from "./mobile-release-config.ts";

export const PROMOTE_ENVIRONMENT = "goat2-ios-promote";
export const PROMOTE_TAG_PATTERN = "goat2-ios-v*";
export const NATIVE_IOS_CHECK = "Native iOS build and tests (opt-in)";
const PROJECT_FILE = "apps/mobile-ios/project.yml";
const BUNDLE_FILE = "apps/mobile-ios/Configs/Preview.xcconfig";
const STORE_ORIGIN = "https://api.appstoreconnect.apple.com";
const GITHUB_ORIGIN = "https://api.github.com";
const RAW_GITHUB_ORIGIN = "https://raw.githubusercontent.com";
const REQUEST_TIMEOUT_MS = 30_000;

/** A guard said no. Its message is safe to print. */
export class PromotionRefused extends Error {
  override readonly name = "PromotionRefused";
}

function refuse(message: string): never {
  throw new PromotionRefused(message);
}

export interface IosRelease {
  readonly version: string;
  readonly build: string;
}

export function iosPromotionConfig(channel: MobileReleaseChannel) {
  return getMobileReleaseConfig(channel).ios;
}

export function parseIosReleaseTag(tag: string): IosRelease {
  const match = /^goat2-ios-v(\d+\.\d+\.\d+)-b([1-9]\d{0,8})$/u.exec(tag);
  if (!match?.[1] || !match[2]) refuse("Run this workflow on a tag named goat2-ios-v<version>-b<build>, for example goat2-ios-v1.0.0-b31.");
  return { version: match[1], build: match[2] };
}

function onlyMatch(text: string, pattern: RegExp, what: string): string {
  const found = [...text.matchAll(pattern)].map((match) => match[1] ?? "");
  if (found.length !== 1 || !found[0]) refuse(`Expected exactly one ${what}, found ${found.length}.`);
  return found[0];
}

/** The version, build and bundle id the sources of this commit declare. */
export function readDeclaredRelease(projectYml: string, previewXcconfig: string, channel: MobileReleaseChannel = "nightly"): IosRelease & { readonly bundleId: string } {
  const declared = {
    version: onlyMatch(projectYml, /^\s+MARKETING_VERSION: "([^"]+)"\s*$/gmu, `MARKETING_VERSION in ${PROJECT_FILE}`),
    build: onlyMatch(projectYml, /^\s+CURRENT_PROJECT_VERSION: "([^"]+)"\s*$/gmu, `CURRENT_PROJECT_VERSION in ${PROJECT_FILE}`),
    bundleId: onlyMatch(previewXcconfig, /^PRODUCT_BUNDLE_IDENTIFIER = (\S+)\s*$/gmu, `PRODUCT_BUNDLE_IDENTIFIER in ${BUNDLE_FILE}`),
  };
  const expected = iosPromotionConfig(channel).bundleId;
  if (declared.bundleId !== expected) refuse(`The iOS config declares ${declared.bundleId}, expected ${expected} for the ${channel} channel.`);
  return declared;
}

export function verifyDeclaredRelease(tag: string, declared: IosRelease): IosRelease {
  const named = parseIosReleaseTag(tag);
  if (named.version !== declared.version || named.build !== declared.build) {
    refuse(`Tag ${tag} does not match ${PROJECT_FILE}, which declares ${declared.version} build ${declared.build}.`);
  }
  return named;
}

type Json = null | boolean | number | string | readonly Json[] | { readonly [key: string]: Json };

export function field(value: Json | undefined, key: string): Json | undefined {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as { readonly [key: string]: Json })[key] : undefined;
}
export function list(value: Json | undefined): readonly Json[] {
  return Array.isArray(value) ? value : [];
}
export function text(value: Json | undefined): string {
  return typeof value === "string" ? value : "";
}

/** Whether an active ruleset keeps everyone it does not name from creating, moving and deleting the release tags. */
function protectsReleaseTags(ruleset: Json): boolean {
  const names = field(field(ruleset, "conditions"), "ref_name");
  const covered = list(field(names, "include")).some((name) => name === "~ALL" || name === "refs/tags/" + PROMOTE_TAG_PATTERN);
  const rules = new Set(list(field(ruleset, "rules")).map((rule) => text(field(rule, "type"))));
  return text(field(ruleset, "target")) === "tag" && text(field(ruleset, "enforcement")) === "active" &&
    covered && list(field(names, "exclude")).length === 0 &&
    ["creation", "update", "deletion"].every((type) => rules.has(type));
}

/**
 * Why GitHub does not protect the secrets, or null when it does. A workflow file is under the control of whoever can push
 * a ref, so only these rules, which GitHub enforces, keep the secrets away from an edited copy of it: the environment
 * admits only release tags, only maintainers make those, and someone else approves each run.
 */
export function environmentProblem(environment: Json, policies: Json, tagRulesets: readonly Json[]): string | null {
  const policy = field(environment, "deployment_branch_policy");
  if (field(policy, "custom_branch_policies") !== true) return "it does not limit which refs may deploy";
  const allowed = list(field(policies, "branch_policies"));
  if (allowed.length !== 1 || text(field(allowed[0], "type")) !== "tag" || text(field(allowed[0], "name")) !== PROMOTE_TAG_PATTERN) {
    return `its only deployment rule must be the tag pattern ${PROMOTE_TAG_PATTERN}`;
  }
  const review = list(field(environment, "protection_rules")).find(
    (rule) => text(field(rule, "type")) === "required_reviewers" && list(field(rule, "reviewers")).length > 0,
  );
  if (review === undefined) return "it has no required reviewer";
  if (field(review, "prevent_self_review") !== true) return "whoever starts a run may approve it";
  return tagRulesets.some(protectsReleaseTags) ? null : "no active ruleset restricts who creates, moves and deletes " + PROMOTE_TAG_PATTERN + " tags";
}

/** GET a GitHub API path; null when it does not exist. */
export type GitHubRead = (path: string) => Promise<Json>;

export interface SourceInput {
  readonly tag: string;
  readonly sha: string;
  readonly repository: string;
  readonly declared: IosRelease;
  readonly execute: boolean;
  /** Repository variable GOAT2_IOS_PROMOTE. */
  readonly promotionSwitch: string;
  readonly channel?: MobileReleaseChannel;
  readonly declaredBundleId?: string;
  readonly ascAppId?: string;
}

export interface SourceResult extends IosRelease {
  /** Whether the TestFlight job may run: the environment exists and protects its secrets. */
  readonly environmentReady: boolean;
  readonly environmentProblem: string | null;
}

export interface DispatchedCheck {
  readonly workflow: string;
  readonly jobs: readonly string[];
  /** The run title before the name of the ref, for a workflow whose lanes differ only there. */
  readonly title?: string;
}

/**
 * Whether one dispatched run of a workflow passed all of these jobs on this commit. A check run is no proof: any workflow
 * with checks: write can post one under the same name. A dispatched run uses the workflow file of its own commit.
 */
export async function dispatchedRunPassed(repo: string, sha: string, check: DispatchedCheck, github: GitHubRead): Promise<boolean> {
  const query = "event=workflow_dispatch&status=success&per_page=100&head_sha=" + sha;
  const runs = list(field(await github(`${repo}/actions/workflows/${check.workflow}/runs?${query}`), "workflow_runs"));
  for (const run of runs) {
    const id = field(run, "id");
    if (typeof id !== "number" || text(field(run, "head_sha")) !== sha || text(field(run, "event")) !== "workflow_dispatch") continue;
    if (text(field(run, "path")).split("@")[0] !== ".github/workflows/" + check.workflow) continue;
    if (check.title !== undefined && text(field(run, "display_title")) !== `${check.title} ${text(field(run, "head_branch"))}`) continue;
    const passed = new Set<string>();
    for (let page = 1, full = true; full; page += 1) {
      const jobs = list(field(await github(`${repo}/actions/runs/${id}/jobs?filter=latest&per_page=100&page=${page}`), "jobs"));
      for (const job of jobs) if (text(field(job, "conclusion")) === "success") passed.add(text(field(job, "name")));
      full = jobs.length === 100;
    }
    if (check.jobs.every((name) => passed.has(name))) return true;
  }
  return false;
}

async function protectionProblem(repo: string, github: GitHubRead): Promise<string | null> {
  const environment = await github(`${repo}/environments/${PROMOTE_ENVIRONMENT}`);
  if (environment === null) return "it does not exist";
  const policies = await github(`${repo}/environments/${PROMOTE_ENVIRONMENT}/deployment-branch-policies?per_page=100`);
  const rulesets: Json[] = [];
  // The list leaves the rules and conditions out.
  for (const ruleset of list(await github(`${repo}/rulesets?targets=tag&includes_parents=true&per_page=100`))) {
    const id = field(ruleset, "id");
    if (typeof id === "number") rulesets.push(await github(`${repo}/rulesets/${id}?includes_parents=true`));
  }
  return environmentProblem(environment, policies, rulesets);
}

export async function verifySource(input: SourceInput, github: GitHubRead): Promise<SourceResult> {
  const channel = input.channel ?? "nightly";
  const ios = iosPromotionConfig(channel);
  if (input.declaredBundleId !== undefined && input.declaredBundleId !== ios.bundleId) {
    refuse(`The declared bundle ID ${input.declaredBundleId} does not belong to the ${channel} channel.`);
  }
  if (input.ascAppId !== undefined && input.ascAppId !== ios.ascAppId) {
    refuse(`The App Store Connect App ID ${input.ascAppId} does not belong to the ${channel} channel.`);
  }
  const release = verifyDeclaredRelease(input.tag, input.declared);
  if (!/^[0-9a-f]{40}$/u.test(input.sha)) refuse("The dispatched commit is not a full commit id.");
  const repo = `/repos/${input.repository}`;
  const status = text(field(await github(`${repo}/compare/goat2...${input.sha}`), "status"));
  if (status !== "identical" && status !== "behind") refuse(`Commit ${input.sha} is not on goat2.`);
  if (!(await dispatchedRunPassed(repo, input.sha, { workflow: "native-ios.yml", jobs: [NATIVE_IOS_CHECK] }, github))) refuse(`"${NATIVE_IOS_CHECK}" has not passed on ${input.sha}. Run native-ios.yml on this tag first.`);
  const problem = await protectionProblem(repo, github);
  if (input.execute) {
    if (input.promotionSwitch !== "true") refuse("Promotion is off. An owner turns it on with the repository variable GOAT2_IOS_PROMOTE = true.");
    if (problem !== null) refuse(`Environment ${PROMOTE_ENVIRONMENT} is not ready: ${problem}.`);
  }
  return { ...release, environmentReady: problem === null, environmentProblem: problem };
}

export interface StoreKey {
  readonly keyId: string;
  readonly issuerId: string;
  readonly privateKeyPem: string;
}

/** A 10 minute App Store Connect token (ES256; Apple accepts at most 20 minutes). */
export function storeToken(key: StoreKey, nowMs: number): string {
  const part = (value: object): string => Buffer.from(JSON.stringify(value)).toString("base64url");
  const issued = Math.floor(nowMs / 1000);
  const body = part({ alg: "ES256", kid: key.keyId, typ: "JWT" }) + "." +
    part({ iss: key.issuerId, iat: issued, exp: issued + 600, aud: "appstoreconnect-v1" });
  const signature = NodeCrypto.sign("sha256", Buffer.from(body), { key: key.privateKeyPem, dsaEncoding: "ieee-p1363" });
  return body + "." + signature.toString("base64url");
}

/** One App Store Connect request; null for an answer without a body. */
export type StoreRequest = (method: "GET" | "POST", path: string, body?: Json) => Promise<Json>;

export interface TestFlightInput extends IosRelease {
  readonly bundleId: string;
  readonly group: string;
  readonly execute: boolean;
  readonly ascAppId?: string;
  readonly channel?: MobileReleaseChannel;
}

export interface TestFlightPlan {
  readonly buildId: string;
  readonly uploadedAt: string;
  readonly group: string;
  readonly audience: "internal" | "external";
  readonly testersNotified: boolean;
  readonly outcome: "already_promoted" | "would_promote" | "promoted";
}

const INTERNAL_STATES = new Set(["READY_FOR_BETA_TESTING", "IN_BETA_TESTING"]);
const EXTERNAL_STATES = new Set(["READY_FOR_BETA_TESTING", "IN_BETA_TESTING", "BETA_APPROVED"]);

function query(path: string, params: Readonly<Record<string, string>>): string {
  return path + "?" + new URLSearchParams(params).toString();
}

function onlyResource(answer: Json, what: string, matches: (attributes: Json | undefined) => boolean): Json {
  const found = list(field(answer, "data")).filter((resource) => matches(field(resource, "attributes")));
  if (found.length !== 1 || found[0] === undefined || text(field(found[0], "id")) === "") {
    refuse(`Expected exactly one ${what} in App Store Connect, found ${found.length}.`);
  }
  return found[0];
}

export async function promoteToTestFlight(input: TestFlightInput, store: StoreRequest): Promise<TestFlightPlan> {
  const app = onlyResource(
    await store("GET", query("/v1/apps", { "filter[bundleId]": input.bundleId, limit: "200" })),
    `app ${input.bundleId}`,
    (attributes) => text(field(attributes, "bundleId")) === input.bundleId,
  );
  const appId = text(field(app, "id"));
  if (input.ascAppId !== undefined && appId !== input.ascAppId) {
    refuse(`App Store Connect returned app ${appId}, expected ${input.ascAppId} for the ${input.channel ?? "nightly"} channel.`);
  }
  const builds = await store("GET", query("/v1/builds", {
    "filter[app]": appId,
    "filter[version]": input.build,
    "filter[preReleaseVersion.version]": input.version,
    "filter[preReleaseVersion.platform]": "IOS",
    include: "buildBetaDetail",
    limit: "200",
  }));
  const label = `build ${input.version} (${input.build})`;
  const build = onlyResource(builds, label, (attributes) => text(field(attributes, "version")) === input.build);
  const buildId = text(field(build, "id"));
  const attributes = field(build, "attributes");
  const processing = text(field(attributes, "processingState"));
  if (processing !== "VALID") refuse(`The ${label} is ${processing || "in an unknown state"} in App Store Connect, not VALID.`);
  if (field(attributes, "expired") !== false) refuse(`The ${label} has expired.`);

  const group = onlyResource(
    await store("GET", query("/v1/betaGroups", { "filter[app]": appId, "filter[name]": input.group, limit: "200" })),
    `TestFlight group "${input.group}"`,
    (groupAttributes) => text(field(groupAttributes, "name")) === input.group,
  );
  const groupId = text(field(group, "id"));
  const internal = field(field(group, "attributes"), "isInternalGroup") === true;
  const detail = field(
    list(field(builds, "included")).find(
      (resource) => text(field(resource, "type")) === "buildBetaDetails" &&
        text(field(resource, "id")) === text(field(field(field(field(build, "relationships"), "buildBetaDetail"), "data"), "id")),
    ),
    "attributes",
  );
  const state = text(field(detail, internal ? "internalBuildState" : "externalBuildState"));
  if (!(internal ? INTERNAL_STATES : EXTERNAL_STATES).has(state)) {
    refuse(`The ${label} is not ready for ${internal ? "internal" : "external"} testers: ${state || "no testing state"}. This workflow never submits a build for review.`);
  }

  const inGroup = async (): Promise<boolean> =>
    list(field(await store("GET", query("/v1/builds", { "filter[id]": buildId, "filter[betaGroups]": groupId, limit: "1" })), "data"))
      .some((resource) => text(field(resource, "id")) === buildId);
  const plan = {
    buildId,
    uploadedAt: text(field(attributes, "uploadedDate")),
    group: input.group,
    audience: internal ? "internal" as const : "external" as const,
    testersNotified: field(detail, "autoNotifyEnabled") === true,
  };
  // An internal group with access to every build already has this one.
  if (field(field(group, "attributes"), "hasAccessToAllBuilds") === true || await inGroup()) return { ...plan, outcome: "already_promoted" };
  if (!input.execute) return { ...plan, outcome: "would_promote" };
  await store("POST", `/v1/betaGroups/${encodeURIComponent(groupId)}/relationships/builds`, { data: [{ type: "builds", id: buildId }] });
  if (!(await inGroup())) refuse(`App Store Connect accepted the request but does not list the ${label} in "${input.group}". Check it there before running again.`);
  return { ...plan, outcome: "promoted" };
}

export function describePlan(input: IosRelease & { readonly tag: string; readonly sha: string }, plan: TestFlightPlan): string {
  const outcome = { already_promoted: "Already in the group. Nothing to do.", would_promote: "Dry run. Nothing was changed.", promoted: "Added to the group." }[plan.outcome];
  return [
    "### Native iOS promotion",
    "",
    "| | |",
    "|---|---|",
    `| Build | ${input.version} (${input.build}) |`,
    `| App Store Connect build id | ${plan.buildId} |`,
    `| Uploaded | ${plan.uploadedAt || "unknown"} |`,
    `| Tag and commit | ${input.tag}, ${input.sha} |`,
    `| Audience | ${plan.audience} testers |`,
    `| Testers are notified | ${plan.testersNotified ? "yes" : "no"} |`,
    `| Result | ${outcome} |`,
    "",
    "App Store Connect does not say which commit a build was archived from. The tag proves only the version and build number.",
    "",
  ].join("\n");
}

async function readJson(response: Response, what: string): Promise<Json> {
  const body = await response.text();
  if (body === "") return null;
  try {
    return JSON.parse(body) as Json;
  } catch {
    refuse(`${what} answered ${response.status} with something that is not JSON.`);
  }
}

export function githubReader(token: string): GitHubRead {
  return async (path) => {
    const headers: Record<string, string> = { accept: "application/vnd.github+json", "x-github-api-version": "2022-11-28" };
    if (token !== "") headers.authorization = "Bearer " + token;
    const response = await fetch(GITHUB_ORIGIN + path, {
      headers,
      redirect: "error",
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
    if (response.status === 404) return null;
    if (!response.ok) refuse(`GitHub answered ${response.status} for ${path}.`);
    return readJson(response, "GitHub");
  };
}

async function projectAtCommit(repository: string, sha: string, token: string): Promise<string> {
  if (token === "") {
    const response = await fetch(`${RAW_GITHUB_ORIGIN}/${repository}/${sha}/${PROJECT_FILE}`, { redirect: "error", signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS) });
    if (!response.ok) refuse(`GitHub answered ${response.status} while reading ${PROJECT_FILE}.`);
    return response.text();
  }
  const answer = await githubReader(token)(`/repos/${repository}/contents/${PROJECT_FILE}?ref=${encodeURIComponent(sha)}`);
  const encoded = text(field(answer, "content"));
  if (text(field(answer, "encoding")) !== "base64") refuse(`GitHub did not return ${PROJECT_FILE} as base64.`);
  return Buffer.from(encoded.replace(/\s+/gu, ""), "base64").toString("utf8");
}

function storeClient(key: StoreKey): StoreRequest {
  return async (method, path, body) => {
    const response = await fetch(STORE_ORIGIN + path, {
      method,
      headers: { authorization: "Bearer " + storeToken(key, Date.now()), ...(body === undefined ? {} : { "content-type": "application/json" }) },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
      redirect: "error",
      signal: AbortSignal.timeout(REQUEST_TIMEOUT_MS),
    });
    const answer = await readJson(response, "App Store Connect");
    if (!response.ok) {
      const reasons = list(field(answer, "errors")).map((error) => text(field(error, "code")) || text(field(error, "title"))).filter(Boolean);
      refuse(`App Store Connect answered ${response.status}${reasons.length > 0 ? ": " + reasons.join(", ") : ""}.`);
    }
    return answer;
  };
}

function required(name: string): string {
  const value = NodeProcess.env[name]?.trim() ?? "";
  if (value === "") refuse(`${name} is not set.`);
  return value;
}

function publish(output: Readonly<Record<string, string>>, summary: string): void {
  NodeProcess.stdout.write(summary);
  const outputFile = NodeProcess.env["GITHUB_OUTPUT"];
  if (outputFile) NodeFS.appendFileSync(outputFile, Object.entries(output).map(([name, value]) => `${name}=${value}\n`).join(""));
  const summaryFile = NodeProcess.env["GITHUB_STEP_SUMMARY"];
  if (summaryFile) NodeFS.appendFileSync(summaryFile, summary);
}

async function main(argv: readonly string[]): Promise<void> {
  const [command, ...flags] = argv;
  const unknown = flags.filter((flag) => flag !== "--execute" && flag !== "--wait-for-processing");
  if (unknown.length > 0) refuse(`Unknown argument ${unknown[0]}.`);
  const execute = flags.includes("--execute");
  const waitForProcessing = flags.includes("--wait-for-processing");
  const root = NodePath.resolve(NodePath.dirname(NodeURL.fileURLToPath(import.meta.url)), "../..");
  const channel = (NodeProcess.env["MOBILE_RELEASE_CHANNEL"]?.trim() || "nightly") as MobileReleaseChannel;
  const ios = iosPromotionConfig(channel);
  const configFile = NodePath.join(root, "apps/mobile-ios/Configs", ios.xcconfig);
  const projectPath = NodePath.join(root, PROJECT_FILE);
  let declared = NodeFS.existsSync(projectPath)
    ? readDeclaredRelease(NodeFS.readFileSync(projectPath, "utf8"), NodeFS.readFileSync(configFile, "utf8"), channel)
    : { version: "", build: "", bundleId: getMobileReleaseConfig(channel).ios.bundleId };
  if (command === "verify-source") {
    const tag = required("RELEASE_TAG");
    const sha = required("RELEASE_SHA");
    if (declared.version === "") {
      declared = readDeclaredRelease(await projectAtCommit(required("GITHUB_REPOSITORY"), sha, NodeProcess.env["GH_TOKEN"]?.trim() ?? ""), NodeFS.readFileSync(configFile, "utf8"), channel);
    }
    const result = await verifySource(
      { tag, sha, repository: required("GITHUB_REPOSITORY"), declared, execute, promotionSwitch: NodeProcess.env["GOAT2_IOS_PROMOTE"] ?? "", channel, declaredBundleId: declared.bundleId, ascAppId: ios.ascAppId },
      githubReader(required("GH_TOKEN")),
    );
    const store = result.environmentReady
      ? "App Store Connect is checked next, after a reviewer approves."
      : `App Store Connect was not checked: environment ${PROMOTE_ENVIRONMENT} is not ready (${result.environmentProblem}).`;
    publish({ environment_ready: String(result.environmentReady) }, `${tag} matches ${result.version} build ${result.build} at ${sha}. ${store}\n`);
    return;
  }
  if (command === "testflight") {
    const tag = required("RELEASE_TAG");
    const sha = required("RELEASE_SHA");
    if (declared.version === "") {
      declared = readDeclaredRelease(await projectAtCommit(required("GITHUB_REPOSITORY"), sha, NodeProcess.env["GH_TOKEN"]?.trim() ?? ""), NodeFS.readFileSync(configFile, "utf8"), channel);
    }
    const release = verifyDeclaredRelease(tag, declared);
    const plan = await promoteToTestFlight(
      { ...release, bundleId: declared.bundleId, group: required("BETA_GROUP"), execute, ascAppId: ios.ascAppId, channel },
      storeClient({ keyId: required("ASC_KEY_ID"), issuerId: required("ASC_ISSUER_ID"), privateKeyPem: required("ASC_PRIVATE_KEY") }),
    );
    publish({ outcome: plan.outcome }, describePlan({ ...release, tag, sha }, plan));
    return;
  }
  if (command === "testflight-build") {
    const release = { version: required("MOBILE_VERSION"), build: required("MOBILE_BUILD_NUMBER") };
    const input = {
      ...release,
      bundleId: ios.bundleId,
      ascAppId: ios.ascAppId,
      channel,
      group: NodeProcess.env["BETA_GROUP"]?.trim() || ios.defaultTestFlightGroup,
      execute,
    } satisfies TestFlightInput;
    const store = storeClient({ keyId: required("ASC_KEY_ID"), issuerId: required("ASC_ISSUER_ID"), privateKeyPem: required("ASC_PRIVATE_KEY") });
    let plan: TestFlightPlan | undefined;
    let lastProcessingError: PromotionRefused | undefined;
    const attempts = waitForProcessing ? 45 : 1;
    for (let attempt = 0; attempt < attempts; attempt += 1) {
      try {
        plan = await promoteToTestFlight(input, store);
        break;
      } catch (error: unknown) {
        if (!(error instanceof PromotionRefused) || !/(?:not VALID|found 0)/u.test(error.message) || attempt + 1 >= attempts) throw error;
        lastProcessingError = error;
        await new Promise<void>((resolve) => setTimeout(resolve, 20_000));
      }
    }
    if (plan === undefined) throw lastProcessingError ?? new PromotionRefused("App Store Connect processing did not finish.");
    publish({ outcome: plan.outcome }, describePlan({ ...release, tag: `${channel}-manual`, sha: NodeProcess.env["MOBILE_SOURCE_SHA"] ?? "manual" }, plan));
    return;
  }
  refuse("Use verify-source, testflight or testflight-build.");
}

if (NodeProcess.argv[1] && import.meta.url === NodeURL.pathToFileURL(NodeProcess.argv[1]).href) {
  main(NodeProcess.argv.slice(2)).catch((error: unknown) => {
    // Only a refusal's own words are printed: any other error could quote a request or a key.
    NodeProcess.stderr.write(`::error::${error instanceof PromotionRefused ? error.message : `Promotion stopped: ${error instanceof Error ? error.name : "unknown error"}.`}\n`);
    NodeProcess.exitCode = 1;
  });
}
