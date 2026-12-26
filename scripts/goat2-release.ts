#!/usr/bin/env node
/**
 * GOAT 2 release gate validator, promotion planner, and tag-cutting CLI.
 *
 * Enforces all required CI, local, ancestry, and stable-promotion gates fail-closed
 * before creating or pushing any `goat2-v*` or `goat2-dryrun-v*` release tag.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";
import { isStableHoldActive } from "./release/promotion-ladder.ts";
import { mapGitHubPromotedNightlyRelease, verifyPromotedNightly, type VerifiedPromotedNightly } from "./release/promoted-nightly.ts";

export type ReleaseChannel = "nightly" | "stable";
export type FeedChannel = "nightly" | "latest";

export const DEFAULT_SOURCE_REPO = "goat-si/goat";
export const DEFAULT_RELEASES_REPO = "goat-si/goat2-releases";
export const DEFAULT_BASE_VERSION = "0.1.0";

export const REQUIRED_CI_JOBS = [
  "Rust",
  "Cross-platform",
  "Pen (Go)",
  "Web & Desktop",
  "Web browser",
  "Repo Hygiene",
] as const;

/**
 * Push and pull-request runs of ci.yml carry only the fast checks (Repo Hygiene, "Fast TypeScript checks", "Fast Rust
 * check"); REQUIRED_CI_JOBS exist only in a dispatched lane=full run, so a push run never satisfies gate (b).
 */
export const FULL_CI_HINT =
  "Push runs carry only the fast checks: dispatch the full suite on this exact commit with scripts/ci-full.sh <sha> (ci.yml lane=full; docs/RELEASE.md \"Full CI before a release\") and release once it is green.";

export interface LocalGateSpec {
  readonly id: string;
  readonly command: string;
  readonly args: readonly string[];
}

export const LOCAL_RELEASE_GATES: readonly LocalGateSpec[] = [
  { id: "parity-tests", command: "cargo", args: ["test", "--locked", "-p", "goat2-parity"] },
  { id: "workspace-typecheck", command: "pnpm", args: ["-r", "typecheck"] },
  { id: "static-ratchets", command: "pnpm", args: ["check:ratchets"] },
  { id: "web-flat-check", command: "node", args: ["apps/web/scripts/check-web-flat.mjs"] },
];

export interface ParsedTagSpec {
  readonly tag: string;
  readonly channel: ReleaseChannel;
  readonly feedChannel: FeedChannel;
  readonly version: string;
  readonly baseVersion: string;
  readonly dryRun: boolean;
}

export interface CiWorkflowRun {
  readonly id: number;
  readonly headSha: string;
  readonly status: string;
  readonly conclusion: string | null;
}

export interface CiWorkflowJob {
  readonly name: string;
  readonly status: string;
  readonly conclusion: string | null;
}

export interface PublishedReleaseSummary {
  readonly tagName: string;
  readonly name: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
}

export interface Goat2CompareResult {
  readonly status: string;
  readonly aheadBy: number;
  readonly behindBy: number;
}

export interface LocalCheckoutState {
  readonly headSha: string;
  readonly dirty: boolean;
}

export interface LocalGateResult {
  readonly ok: boolean;
  readonly detail?: string;
}

export interface ReleaseGatePorts {
  resolveCommit(ref: string): Promise<string>;
  compareWithGoat2(sha: string): Promise<Goat2CompareResult>;
  isLocalAncestorOfOriginGoat2?(sha: string): Promise<boolean>;
  listCiRunsForSha(sha: string): Promise<readonly CiWorkflowRun[]>;
  listJobsForRun(runId: number): Promise<readonly CiWorkflowJob[]>;
  getLocalCheckoutState(): Promise<LocalCheckoutState>;
  runLocalGate(gate: LocalGateSpec): Promise<LocalGateResult>;
  listPublishedReleases(): Promise<readonly PublishedReleaseSummary[]>;
  /** Full verification of the published Nightly before its SHA may drive Stable promotion. */
  verifyPromotedNightly?(tag: string): Promise<VerifiedPromotedNightly>;
  listExistingTags(): Promise<readonly string[]>;
  getRepoVariable(name: string): Promise<string | null>;
  countOpenReleaseBlockers(): Promise<number>;
  tagExistsLocally(tag: string): Promise<boolean>;
  tagExistsOnOrigin(tag: string): Promise<boolean>;
  createAnnotatedTag(tag: string, sha: string, message: string): Promise<void>;
  pushTag(tag: string): Promise<void>;
  nowUtc?(): Date;
}

export interface ReleaseCutInput {
  readonly sha?: string;
  readonly channel: ReleaseChannel;
  readonly version?: string;
  readonly dryRun: boolean;
  readonly push: boolean;
  readonly checkOnly: boolean;
  readonly repo: string;
  readonly releasesRepo: string;
  readonly promoteFromNightlyTag?: string;
}

export interface GateValidationResult {
  readonly resolvedSha: string;
  readonly shortSha: string;
  readonly ciRunId: number;
  readonly promotedNightlyTag?: string;
  readonly promotedNightlyBaseVersion?: string;
  readonly publishedReleases: readonly PublishedReleaseSummary[];
}

export interface ReleasePlan {
  readonly repo: string;
  readonly releasesRepo: string;
  readonly sha: string;
  readonly shortSha: string;
  readonly channel: ReleaseChannel;
  readonly feedChannel: FeedChannel;
  readonly version: string;
  readonly tag: string;
  readonly releaseName: string;
  readonly dryRun: boolean;
  readonly ciRunId: number;
  readonly promotedNightlyTag?: string;
  readonly promotedFromNightlyTag?: string;
}

export interface ReleaseCutResult {
  readonly plan: ReleasePlan;
  readonly pushed: boolean;
}

export class ReleaseGateError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "ReleaseGateError";
  }
}

const REPO_PATTERN = /^[\w.-]+\/[\w.-]+$/;
const SHA40_PATTERN = /^[0-9a-f]{40}$/;
const STABLE_VERSION_PATTERN = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/;
const NIGHTLY_VERSION_PATTERN =
  /^((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))-nightly\.(?:\d{8}\.)?(?:0|[1-9]\d*)$/;
const TAG_PATTERN =
  /^goat2-(dryrun-)?v((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-nightly\.(?:\d{8}\.)?(?:0|[1-9]\d*))?)$/;

export function parseTagSpec(tag: string): ParsedTagSpec | null {
  const match = TAG_PATTERN.exec(tag);
  if (!match) return null;
  const dryRun = match[1] === "dryrun-";
  const version = match[2];
  if (version === undefined) return null;
  const nightlyMatch = NIGHTLY_VERSION_PATTERN.exec(version);
  if (nightlyMatch?.[1] !== undefined) {
    return {
      tag,
      channel: "nightly",
      feedChannel: "nightly",
      version,
      baseVersion: nightlyMatch[1],
      dryRun,
    };
  }
  if (STABLE_VERSION_PATTERN.test(version)) {
    return {
      tag,
      channel: "stable",
      feedChannel: "latest",
      version,
      baseVersion: version,
      dryRun,
    };
  }
  return null;
}

export function formatUtcDateCompact(date: Date): string {
  const year = String(date.getUTCFullYear()).padStart(4, "0");
  const month = String(date.getUTCMonth() + 1).padStart(2, "0");
  const day = String(date.getUTCDate()).padStart(2, "0");
  return `${year}${month}${day}`;
}

export function formatReleaseName(channel: ReleaseChannel, version: string, sha: string): string {
  const shortSha = sha.slice(0, 12);
  return channel === "nightly"
    ? `GOAT 2 Nightly ${version} (${shortSha})`
    : `GOAT 2 ${version} (${shortSha})`;
}

function compareNumericSemver(left: string, right: string): number {
  const leftParts = left.split(".").map(Number);
  const rightParts = right.split(".").map(Number);
  for (let i = 0; i < 3; i += 1) {
    const a = leftParts[i] ?? 0;
    const b = rightParts[i] ?? 0;
    if (a !== b) return a - b;
  }
  return 0;
}

function nextPatchVersion(version: string): string {
  const parts = version.split(".").map(Number);
  const major = parts[0] ?? 0;
  const minor = parts[1] ?? 0;
  const patch = parts[2] ?? 0;
  return `${major}.${minor}.${patch + 1}`;
}

export function computeBaseVersionFromReleases(
  releases: readonly PublishedReleaseSummary[],
  floorVersion = DEFAULT_BASE_VERSION,
): string {
  let highestStable: string | null = null;
  for (const release of releases) {
    if (release.draft) continue;
    const parsed = parseTagSpec(release.tagName);
    if (!parsed || parsed.dryRun || parsed.channel !== "stable") continue;
    if (highestStable === null || compareNumericSemver(parsed.version, highestStable) > 0) {
      highestStable = parsed.version;
    }
  }
  if (highestStable === null) return floorVersion;
  const candidate = nextPatchVersion(highestStable);
  return compareNumericSemver(candidate, floorVersion) >= 0 ? candidate : floorVersion;
}

export function computeNextNightlyVersion(input: {
  readonly baseVersion: string;
  readonly dateUtc: string;
  readonly existingTags: readonly string[];
}): string {
  if (!STABLE_VERSION_PATTERN.test(input.baseVersion)) {
    throw new ReleaseGateError(`Invalid base version: "${input.baseVersion}".`);
  }
  if (!/^\d{8}$/.test(input.dateUtc)) {
    throw new ReleaseGateError(`Invalid UTC date stamp: "${input.dateUtc}".`);
  }
  const escapedBase = input.baseVersion.replaceAll(".", "\\.");
  const pattern = new RegExp(
    `^(?:goat2-(?:dryrun-)?v)?${escapedBase}-nightly\\.${input.dateUtc}\\.(\\d+)$`,
  );
  let maxBuild = 0;
  for (const tag of input.existingTags) {
    const match = pattern.exec(tag);
    if (match?.[1] !== undefined) {
      const value = Number(match[1]);
      if (Number.isSafeInteger(value) && value > maxBuild) {
        maxBuild = value;
      }
    }
  }
  return `${input.baseVersion}-nightly.${input.dateUtc}.${maxBuild + 1}`;
}

const TITLE_SHORT_SHA_PATTERN = /\(([0-9a-f]{12})\)\s*$/;

export function validatePromotedNightlyTag(tag: string): ParsedTagSpec {
  const parsed = parseTagSpec(tag);
  if (!parsed || parsed.dryRun || parsed.channel !== "nightly") {
    throw new ReleaseGateError(
      `Promoted nightly tag "${tag}" must be a non-dry-run nightly tag (goat2-v<X.Y.Z>-nightly.<...>).`,
    );
  }
  return parsed;
}

export function extractShortShaFromReleaseTitle(title: string): string {
  const match = TITLE_SHORT_SHA_PATTERN.exec(title);
  const shortSha = match?.[1];
  if (shortSha === undefined) {
    throw new ReleaseGateError(
      `Could not extract 12-character commit SHA from nightly release title "${title}".`,
    );
  }
  return shortSha;
}

function findPublishedNightlyForSha(
  releases: readonly PublishedReleaseSummary[],
  shortSha: string,
): { readonly tagName: string; readonly baseVersion: string } | null {
  const marker = `(${shortSha})`;
  for (const release of releases) {
    if (release.draft || !release.prerelease) continue;
    const parsed = parseTagSpec(release.tagName);
    if (!parsed || parsed.dryRun || parsed.channel !== "nightly") continue;
    if (release.name.includes(marker)) {
      return { tagName: release.tagName, baseVersion: parsed.baseVersion };
    }
  }
  return null;
}

export async function validateReleaseGates(
  input: Pick<ReleaseCutInput, "sha" | "channel" | "dryRun" | "promoteFromNightlyTag">,
  ports: ReleaseGatePorts,
): Promise<GateValidationResult> {
  let publishedReleases: readonly PublishedReleaseSummary[] | null = null;
  let explicitPromoted:
    | { readonly tagName: string; readonly baseVersion: string; readonly shortSha: string }
    | null = null;
  let verifiedExplicitPromoted: VerifiedPromotedNightly | null = null;
  let commitRef: string;

  if (input.promoteFromNightlyTag !== undefined) {
    if (input.channel !== "stable") {
      throw new ReleaseGateError(
        `Only promotion to "stable" is supported (got "${input.channel}").`,
      );
    }
    validatePromotedNightlyTag(input.promoteFromNightlyTag);
    publishedReleases = await ports.listPublishedReleases();
    const matched = publishedReleases.find(
      (release) => release.tagName === input.promoteFromNightlyTag,
    );
    if (!matched) {
      throw new ReleaseGateError(
        `Promoted nightly release "${input.promoteFromNightlyTag}" was not found.`,
      );
    }
    if (matched.draft) {
      throw new ReleaseGateError(
        `Promoted nightly release "${input.promoteFromNightlyTag}" is a draft and cannot be promoted.`,
      );
    }
    if (!matched.prerelease) {
      throw new ReleaseGateError(
        `Promoted nightly release "${input.promoteFromNightlyTag}" is not marked as a prerelease.`,
      );
    }
    if (!ports.verifyPromotedNightly) {
      throw new ReleaseGateError(
        "Stable promotion requires a release verifier that checks the Nightly manifest and signed SHA256SUMS.",
      );
    }
    verifiedExplicitPromoted = await ports.verifyPromotedNightly(input.promoteFromNightlyTag);
    const extractedShortSha = extractShortShaFromReleaseTitle(matched.name);
    if (verifiedExplicitPromoted.tagName !== input.promoteFromNightlyTag) {
      throw new ReleaseGateError(
        `Verified Nightly tag ${verifiedExplicitPromoted.tagName} does not match requested tag ${input.promoteFromNightlyTag}.`,
      );
    }
    if (verifiedExplicitPromoted.shortSha !== extractedShortSha) {
      throw new ReleaseGateError(
        `Verified Nightly SHA ${verifiedExplicitPromoted.shortSha} does not match the published title SHA ${extractedShortSha}.`,
      );
    }
    explicitPromoted = {
      tagName: matched.tagName,
      baseVersion: verifiedExplicitPromoted.baseVersion,
      shortSha: extractedShortSha,
    };
    commitRef = verifiedExplicitPromoted.commit;
  } else {
    if (!input.sha) {
      throw new ReleaseGateError("--sha is required.");
    }
    commitRef = input.sha;
  }

  const resolvedSha = (await ports.resolveCommit(commitRef)).trim().toLowerCase();
  if (!SHA40_PATTERN.test(resolvedSha)) {
    throw new ReleaseGateError(
      `Commit "${commitRef}" did not resolve to a 40-character commit SHA (got "${resolvedSha}").`,
    );
  }
  const shortSha = resolvedSha.slice(0, 12);
  if (explicitPromoted !== null && shortSha !== explicitPromoted.shortSha) {
    throw new ReleaseGateError(
      `Resolved commit ${resolvedSha} does not match nightly short SHA ${explicitPromoted.shortSha}.`,
    );
  }
  if (verifiedExplicitPromoted !== null && resolvedSha !== verifiedExplicitPromoted.commit) {
    throw new ReleaseGateError(
      `Resolved commit ${resolvedSha} does not match the signed Nightly manifest commit ${verifiedExplicitPromoted.commit}.`,
    );
  }

  // Gate (a): commit must be on origin/goat2 (compare/goat2...<sha> => behind or identical).
  const comparison = await ports.compareWithGoat2(resolvedSha);
  const onGoat2 =
    (comparison.status === "identical" || comparison.status === "behind") &&
    comparison.aheadBy === 0;
  if (!onGoat2) {
    throw new ReleaseGateError(
      `Commit ${shortSha} is not on goat2 (compare goat2...${shortSha}: status=${comparison.status}, ahead_by=${comparison.aheadBy}).`,
    );
  }
  if (ports.isLocalAncestorOfOriginGoat2) {
    const localAncestor = await ports.isLocalAncestorOfOriginGoat2(resolvedSha);
    if (!localAncestor) {
      throw new ReleaseGateError(
        `Commit ${shortSha} is not an ancestor of local origin/goat2. Fetch origin/goat2 first.`,
      );
    }
  }

  // Gate (b): green GitHub Actions CI run on <sha> covering all required jobs.
  const ciRuns = await ports.listCiRunsForSha(resolvedSha);
  const successfulRuns = ciRuns.filter(
    (run) =>
      run.headSha.toLowerCase() === resolvedSha &&
      run.status === "completed" &&
      run.conclusion === "success",
  );
  if (successfulRuns.length === 0) {
    throw new ReleaseGateError(
      `No green GitHub Actions CI workflow run found for commit ${shortSha}. ${FULL_CI_HINT}`,
    );
  }

  let verifiedRunId: number | null = null;
  let lastMissingJobs: string[] = [...REQUIRED_CI_JOBS];
  for (const run of successfulRuns) {
    const jobs = await ports.listJobsForRun(run.id);
    const missingOrFailed = REQUIRED_CI_JOBS.filter(
      (requiredName) =>
        !jobs.some(
          (job) =>
            job.name === requiredName &&
            job.status === "completed" &&
            job.conclusion === "success",
        ),
    );
    if (missingOrFailed.length === 0) {
      verifiedRunId = run.id;
      break;
    }
    lastMissingJobs = missingOrFailed;
  }
  if (verifiedRunId === null) {
    throw new ReleaseGateError(
      `CI run for ${shortSha} is missing passing required job(s): ${lastMissingJobs.join(", ")}. ${FULL_CI_HINT}`,
    );
  }

  // Gate (c): clean local checkout at <sha> + all additional local gates passing.
  const checkout = await ports.getLocalCheckoutState();
  if (checkout.headSha.trim().toLowerCase() !== resolvedSha) {
    throw new ReleaseGateError(
      `Local checkout HEAD (${checkout.headSha.slice(0, 12)}) does not match target commit ${shortSha}. Check out ${resolvedSha} before cutting a release.`,
    );
  }
  if (checkout.dirty) {
    throw new ReleaseGateError(
      `Local checkout at ${shortSha} has uncommitted changes. Clean the working tree before running release gates.`,
    );
  }

  for (const gate of LOCAL_RELEASE_GATES) {
    const result = await ports.runLocalGate(gate);
    if (!result.ok) {
      const suffix = result.detail ? `: ${result.detail}` : "";
      throw new ReleaseGateError(
        `Required local gate "${gate.id}" (${gate.command} ${gate.args.join(" ")}) failed${suffix}.`,
      );
    }
  }

  const allPublishedReleases = publishedReleases ?? (await ports.listPublishedReleases());

  // Gate (d): stable promotion checks.
  if (input.channel === "stable") {
    const hold = await ports.getRepoVariable("GOAT2_STABLE_HOLD");
    if (isStableHoldActive(hold)) {
      const normalized = hold?.trim().toLowerCase() ?? "";
      throw new ReleaseGateError(
        normalized === "true"
          ? "Stable release blocked: repository variable GOAT2_STABLE_HOLD is 'true'."
          : `Stable release blocked: repository variable GOAT2_STABLE_HOLD is active (${JSON.stringify(hold)}).`,
      );
    }

    const blockers = await ports.countOpenReleaseBlockers();
    if (blockers > 0) {
      throw new ReleaseGateError(
        `Stable release blocked: ${blockers} open release-blocker issue(s) on source repository.`,
      );
    }

    let promotedNightly =
      explicitPromoted ?? findPublishedNightlyForSha(allPublishedReleases, shortSha);
    if (!promotedNightly) {
      throw new ReleaseGateError(
        `Stable release blocked: no published nightly release found for commit ${shortSha}. Cut and publish a nightly first.`,
      );
    }
    if (verifiedExplicitPromoted === null) {
      if (!ports.verifyPromotedNightly) {
        throw new ReleaseGateError(
          "Stable promotion requires a release verifier that checks the Nightly manifest and signed SHA256SUMS.",
        );
      }
      const verified = await ports.verifyPromotedNightly(promotedNightly.tagName);
      if (verified.commit !== resolvedSha) {
        throw new ReleaseGateError(
          `Verified Nightly ${verified.tagName} binds to ${verified.commit}, expected Stable commit ${resolvedSha}.`,
        );
      }
      promotedNightly = { tagName: verified.tagName, baseVersion: verified.baseVersion };
    }

    return {
      resolvedSha,
      shortSha,
      ciRunId: verifiedRunId,
      promotedNightlyTag: promotedNightly.tagName,
      promotedNightlyBaseVersion: promotedNightly.baseVersion,
      publishedReleases: allPublishedReleases,
    };
  }

  return {
    resolvedSha,
    shortSha,
    ciRunId: verifiedRunId,
    publishedReleases: allPublishedReleases,
  };
}

export async function planReleaseCut(
  input: ReleaseCutInput,
  ports: ReleaseGatePorts,
): Promise<ReleasePlan> {
  if (!REPO_PATTERN.test(input.repo)) {
    throw new ReleaseGateError("--repo must be owner/repository.");
  }
  if (!REPO_PATTERN.test(input.releasesRepo)) {
    throw new ReleaseGateError("--releases-repo must be owner/repository.");
  }
  if (input.channel !== "nightly" && input.channel !== "stable") {
    throw new ReleaseGateError("--channel must be nightly or stable.");
  }

  const gates = await validateReleaseGates(input, ports);

  let version: string;
  if (input.channel === "nightly") {
    if (input.version !== undefined) {
      if (!NIGHTLY_VERSION_PATTERN.test(input.version)) {
        throw new ReleaseGateError(
          `--version "${input.version}" must match <X.Y.Z>-nightly.<YYYYMMDD>.<N> or <X.Y.Z>-nightly.<N>.`,
        );
      }
      version = input.version;
    } else {
      const existingTags = await ports.listExistingTags();
      const publishedTags = gates.publishedReleases.map((release) => release.tagName);
      const baseVersion = computeBaseVersionFromReleases(gates.publishedReleases);
      const now = ports.nowUtc ? ports.nowUtc() : new Date();
      version = computeNextNightlyVersion({
        baseVersion,
        dateUtc: formatUtcDateCompact(now),
        existingTags: [...existingTags, ...publishedTags],
      });
    }
  } else {
    const promotedBase = gates.promotedNightlyBaseVersion;
    if (promotedBase === undefined) {
      throw new ReleaseGateError("Stable promotion requires a published nightly base version.");
    }
    if (input.version !== undefined) {
      if (!STABLE_VERSION_PATTERN.test(input.version)) {
        throw new ReleaseGateError(
          `--version "${input.version}" must be a plain <X.Y.Z> semver for stable releases.`,
        );
      }
      if (input.promoteFromNightlyTag === undefined && input.version !== promotedBase) {
        throw new ReleaseGateError(
          `Stable --version "${input.version}" does not match promoted nightly base version "${promotedBase}".`,
        );
      }
      version = input.version;
    } else {
      version = promotedBase;
    }
  }

  const tag = input.dryRun ? `goat2-dryrun-v${version}` : `goat2-v${version}`;
  const parsed = parseTagSpec(tag);
  if (!parsed) {
    throw new ReleaseGateError(`Generated invalid release tag: "${tag}".`);
  }

  // Gate (e): refuse if target tag already exists locally, on origin, or published.
  if (await ports.tagExistsLocally(tag)) {
    throw new ReleaseGateError(`Tag "${tag}" already exists locally.`);
  }
  if (await ports.tagExistsOnOrigin(tag)) {
    throw new ReleaseGateError(`Tag "${tag}" already exists on origin.`);
  }
  if (
    !input.dryRun &&
    gates.publishedReleases.some((release) => !release.draft && release.tagName === tag)
  ) {
    throw new ReleaseGateError(
      `Tag "${tag}" is already published on ${input.releasesRepo}.`,
    );
  }

  return {
    repo: input.repo,
    releasesRepo: input.releasesRepo,
    sha: gates.resolvedSha,
    shortSha: gates.shortSha,
    channel: input.channel,
    feedChannel: parsed.feedChannel,
    version,
    tag,
    releaseName: formatReleaseName(input.channel, version, gates.resolvedSha),
    dryRun: input.dryRun,
    ciRunId: gates.ciRunId,
    promotedNightlyTag: gates.promotedNightlyTag,
    promotedFromNightlyTag: gates.promotedNightlyTag,
  };
}

export async function runReleaseCut(
  input: ReleaseCutInput,
  ports: ReleaseGatePorts,
): Promise<ReleaseCutResult> {
  const plan = await planReleaseCut(input, ports);
  if (input.checkOnly || !input.push) {
    return { plan, pushed: false };
  }
  const promotedFrom = plan.promotedFromNightlyTag ?? plan.promotedNightlyTag;
  const headerLine =
    plan.channel === "stable" && promotedFrom
      ? `GOAT 2 stable ${plan.version} (${plan.shortSha}), promoted from ${promotedFrom}`
      : plan.releaseName;
  const messageLines = [
    headerLine,
    "",
    `Release: ${plan.releaseName}`,
    `Channel: ${plan.channel}`,
    `Version: ${plan.version}`,
    `Commit: ${plan.sha}`,
    `CI Run: ${plan.ciRunId}`,
    ...(promotedFrom ? [`Promoted-From: ${promotedFrom}`] : []),
    ...(plan.dryRun ? ["Mode: dry-run (will not publish)"] : []),
  ];
  await ports.createAnnotatedTag(plan.tag, plan.sha, messageLines.join("\n"));
  await ports.pushTag(plan.tag);
  return { plan, pushed: true };
}

export function parseReleaseCliArgs(argv: readonly string[]): ReleaseCutInput {
  let sha = "";
  let channel = "";
  let version: string | undefined;
  let dryRun = false;
  let push = false;
  let checkOnly = false;
  let repo = DEFAULT_SOURCE_REPO;
  let releasesRepo = DEFAULT_RELEASES_REPO;

  const takeValue = (flag: string, index: number): string => {
    const value = argv[index + 1];
    if (value === undefined || value.startsWith("--")) {
      throw new ReleaseGateError(`${flag} requires a value.`);
    }
    return value;
  };

  if (argv[0] === "promote") {
    const nightlyTag = argv[1];
    if (nightlyTag === undefined || nightlyTag.startsWith("--")) {
      throw new ReleaseGateError("promote requires a <nightly-tag> argument.");
    }
    validatePromotedNightlyTag(nightlyTag);
    let targetChannel = "stable";
    let sawTarget = false;

    for (let i = 2; i < argv.length; i += 1) {
      const arg = argv[i];
      if (arg === "to" || arg === "--to") {
        if (sawTarget) {
          throw new ReleaseGateError("Target channel specified more than once.");
        }
        targetChannel = takeValue(arg, i);
        sawTarget = true;
        i += 1;
      } else if (arg === "--version") {
        version = takeValue(arg, i);
        i += 1;
      } else if (arg === "--repo") {
        repo = takeValue(arg, i);
        i += 1;
      } else if (arg === "--releases-repo") {
        releasesRepo = takeValue(arg, i);
        i += 1;
      } else if (arg === "--dry-run") {
        dryRun = true;
      } else if (arg === "--push") {
        push = true;
      } else if (arg === "--check-only") {
        checkOnly = true;
      } else if (arg === "--sha" || arg === "--channel") {
        throw new ReleaseGateError(`${arg} cannot be combined with promote.`);
      } else {
        throw new ReleaseGateError(`Unknown argument: ${String(arg)}`);
      }
    }

    if (targetChannel !== "stable") {
      throw new ReleaseGateError(
        `Only promotion to "stable" is supported (got "${targetChannel}").`,
      );
    }
    if (checkOnly && push) {
      throw new ReleaseGateError("--check-only cannot be combined with --push.");
    }

    return {
      channel: "stable",
      promoteFromNightlyTag: nightlyTag,
      version,
      dryRun,
      push,
      checkOnly,
      repo,
      releasesRepo,
    };
  }

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--sha") {
      sha = takeValue(arg, i);
      i += 1;
    } else if (arg === "--channel") {
      channel = takeValue(arg, i);
      i += 1;
    } else if (arg === "--version") {
      version = takeValue(arg, i);
      i += 1;
    } else if (arg === "--repo") {
      repo = takeValue(arg, i);
      i += 1;
    } else if (arg === "--releases-repo") {
      releasesRepo = takeValue(arg, i);
      i += 1;
    } else if (arg === "--dry-run") {
      dryRun = true;
    } else if (arg === "--push") {
      push = true;
    } else if (arg === "--check-only") {
      checkOnly = true;
    } else {
      throw new ReleaseGateError(`Unknown argument: ${String(arg)}`);
    }
  }

  if (!sha) {
    throw new ReleaseGateError("--sha is required.");
  }
  if (channel !== "nightly" && channel !== "stable") {
    throw new ReleaseGateError("--channel must be nightly or stable.");
  }
  if (checkOnly && push) {
    throw new ReleaseGateError("--check-only cannot be combined with --push.");
  }

  return {
    sha,
    channel,
    version,
    dryRun,
    push,
    checkOnly,
    repo,
    releasesRepo,
  };
}

/**
 * Node's spawnSync caps captured stdout/stderr at 1 MiB by default and fails with ENOBUFS past it. The slurped
 * goat2-releases list passed 2.39 MiB on 2026-12-18 and keeps growing, so every spawn here allows 64 MiB.
 */
const SPAWN_MAX_BUFFER_BYTES = 64 * 1024 * 1024;

function capturedSpawnOptions(cwd: string): NodeChildProcess.SpawnSyncOptionsWithStringEncoding {
  return { cwd, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"], maxBuffer: SPAWN_MAX_BUFFER_BYTES };
}

function execChecked(command: string, args: readonly string[], cwd: string): string {
  const result = NodeChildProcess.spawnSync(command, args, capturedSpawnOptions(cwd));
  if (result.error) throw new ReleaseGateError(`Failed to run ${command}: ${result.error.message}`);
  if (result.status !== 0) {
    const stderr = (result.stderr ?? "").trim();
    throw new ReleaseGateError(`${command} ${args.join(" ")} exited with status ${result.status}${stderr ? `: ${stderr}` : ""}`);
  }
  return result.stdout ?? "";
}

function ghApiJson(endpoint: string, cwd: string, options: { allowNotFound?: boolean; paginate?: boolean } = {}): unknown {
  const args = options.paginate ? ["api", "--paginate", "--slurp", endpoint] : ["api", endpoint];
  const result = NodeChildProcess.spawnSync("gh", args, capturedSpawnOptions(cwd));
  if (result.error) throw new ReleaseGateError(`Failed to run gh api: ${result.error.message}`);
  if (result.status !== 0) {
    const stderr = (result.stderr ?? "").trim();
    if (options.allowNotFound && /\b404\b|Not Found/i.test(stderr)) return null;
    throw new ReleaseGateError(`gh api ${endpoint} failed (exit ${result.status})${stderr ? `: ${stderr}` : ""}`);
  }
  try {
    return JSON.parse(result.stdout ?? (options.paginate ? "[]" : "null")) as unknown;
  } catch {
    throw new ReleaseGateError(`Invalid JSON returned by gh api ${endpoint}.`);
  }
}

function ghApiPaginatedArray(endpoint: string, cwd: string): unknown[] {
  const parsed = ghApiJson(endpoint, cwd, { paginate: true });
  if (!Array.isArray(parsed)) throw new ReleaseGateError(`Expected array response from gh api ${endpoint}.`);
  return parsed.flatMap((page) => (Array.isArray(page) ? page : [page]));
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function createLiveReleaseGatePorts(input: {
  readonly repo: string;
  readonly releasesRepo: string;
  readonly cwd?: string;
  readonly trustedPublicKeyFile?: string;
  readonly trustedMldsa65PublicKeyFile?: string;
}): ReleaseGatePorts {
  const cwd = input.cwd ?? NodeProcess.cwd();
  const trustedPublicKeyFile = input.trustedPublicKeyFile ?? NodePath.join(cwd, "apps/desktop/resources/release-public-key.pem");
  let trustedPublicKeyPem: string | undefined = NodeProcess.env.GOAT2_RELEASE_PUBLIC_KEY?.trim() || undefined;
  const loadTrustedPublicKey = (): string => {
    trustedPublicKeyPem ??= NodeFS.readFileSync(trustedPublicKeyFile, "utf8");
    return trustedPublicKeyPem;
  };
  const trustedMldsa65PublicKeyFile = input.trustedMldsa65PublicKeyFile ?? NodePath.join(cwd, "crates/goat2-host-service/src/update/release-mldsa65-public-key.pem");
  let trustedMldsa65PublicKeyPem: string | undefined;
  const loadTrustedMldsa65PublicKey = (): string | undefined => {
    if (trustedMldsa65PublicKeyPem !== undefined) return trustedMldsa65PublicKeyPem;
    if (!NodeFS.existsSync(trustedMldsa65PublicKeyFile)) return undefined;
    trustedMldsa65PublicKeyPem = NodeFS.readFileSync(trustedMldsa65PublicKeyFile, "utf8");
    return trustedMldsa65PublicKeyPem;
  };
  return {
    resolveCommit: async (ref: string) => {
      if (!/^[0-9a-fA-F]{7,40}$/.test(ref) && !/^[A-Za-z0-9._/-]+$/.test(ref)) {
        throw new ReleaseGateError(`Invalid commit reference: "${ref}".`);
      }
      const raw = ghApiJson(`repos/${input.repo}/commits/${encodeURIComponent(ref)}`, cwd);
      if (!isRecord(raw) || typeof raw.sha !== "string") {
        throw new ReleaseGateError(`Could not resolve commit "${ref}" on ${input.repo}.`);
      }
      return raw.sha;
    },
    compareWithGoat2: async (sha: string) => {
      const raw = ghApiJson(`repos/${input.repo}/compare/goat2...${sha}`, cwd);
      if (!isRecord(raw) || typeof raw.status !== "string" || typeof raw.ahead_by !== "number" || typeof raw.behind_by !== "number") {
        throw new ReleaseGateError(`Unexpected GitHub compare response for ${sha}.`);
      }
      return { status: raw.status, aheadBy: raw.ahead_by, behindBy: raw.behind_by };
    },
    isLocalAncestorOfOriginGoat2: async (sha: string) =>
      NodeChildProcess.spawnSync("git", ["merge-base", "--is-ancestor", sha, "origin/goat2"], capturedSpawnOptions(cwd)).status === 0,
    listCiRunsForSha: async (sha: string) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/workflows/ci.yml/runs?head_sha=${sha}&per_page=100`, cwd);
      if (!isRecord(raw) || !Array.isArray(raw.workflow_runs)) {
        throw new ReleaseGateError("Unexpected GitHub Actions workflow runs response.");
      }
      const runs: CiWorkflowRun[] = [];
      for (const e of raw.workflow_runs) {
        if (isRecord(e) && typeof e.id === "number" && typeof e.head_sha === "string" && typeof e.status === "string") {
          runs.push({ id: e.id, headSha: e.head_sha, status: e.status, conclusion: typeof e.conclusion === "string" ? e.conclusion : null });
        }
      }
      return runs;
    },
    listJobsForRun: async (runId: number) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/runs/${runId}/jobs?per_page=100`, cwd);
      if (!isRecord(raw) || !Array.isArray(raw.jobs)) {
        throw new ReleaseGateError("Unexpected GitHub Actions jobs response.");
      }
      const jobs: CiWorkflowJob[] = [];
      for (const e of raw.jobs) {
        if (isRecord(e) && typeof e.name === "string" && typeof e.status === "string") {
          jobs.push({ name: e.name, status: e.status, conclusion: typeof e.conclusion === "string" ? e.conclusion : null });
        }
      }
      return jobs;
    },
    getLocalCheckoutState: async () => ({
      headSha: execChecked("git", ["rev-parse", "HEAD"], cwd).trim(),
      dirty: execChecked("git", ["status", "--porcelain"], cwd).trim().length > 0,
    }),
    runLocalGate: async (gate: LocalGateSpec) => {
      const result = NodeChildProcess.spawnSync(gate.command, gate.args, capturedSpawnOptions(cwd));
      if (result.error) return { ok: false, detail: result.error.message };
      if (result.status !== 0) {
        const stderr = (result.stderr ?? "").trim();
        return { ok: false, detail: stderr ? stderr.split("\n").slice(-5).join(" | ") : `exit ${result.status}` };
      }
      return { ok: true };
    },
    listPublishedReleases: async () => {
      const raw = ghApiPaginatedArray(`repos/${input.releasesRepo}/releases?per_page=100`, cwd);
      const releases: PublishedReleaseSummary[] = [];
      for (const e of raw) {
        if (isRecord(e) && typeof e.tag_name === "string" && typeof e.draft === "boolean" && typeof e.prerelease === "boolean") {
          releases.push({ tagName: e.tag_name, name: typeof e.name === "string" ? e.name : "", draft: e.draft, prerelease: e.prerelease });
        }
      }
      return releases;
    },
    verifyPromotedNightly: async (tag: string) => {
      const raw = ghApiJson(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`, cwd);
      const release = mapGitHubPromotedNightlyRelease(raw, input.releasesRepo);
      return verifyPromotedNightly({
        release,
        trustedPublicKeyPem: loadTrustedPublicKey(),
        trustedMldsa65PublicKeyPem: loadTrustedMldsa65PublicKey(),
        requireMldsa65: loadTrustedMldsa65PublicKey() !== undefined,
        downloadAsset: async (asset) => {
          const response = await fetch(asset.browserDownloadUrl, {
            headers: { Accept: "application/octet-stream", "User-Agent": "goat2-release-nightly-verifier" },
            redirect: "follow",
          });
          if (!response.ok) {
            throw new ReleaseGateError(`Failed to download Nightly asset ${asset.name} (HTTP ${response.status}).`);
          }
          return new Uint8Array(await response.arrayBuffer());
        },
      });
    },
    listExistingTags: async () => {
      const local = execChecked("git", ["tag", "--list", "goat2-*"], cwd).split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
      const remote = execChecked("git", ["ls-remote", "--tags", "origin", "refs/tags/goat2-*"], cwd)
        .split(/\r?\n/)
        .map((line) => /refs\/tags\/(goat2-[^\s^]+)$/.exec(line.trim())?.[1])
        .filter((tag): tag is string => tag !== undefined);
      return [...new Set([...local, ...remote])];
    },
    getRepoVariable: async (name: string) => {
      const raw = ghApiJson(`repos/${input.repo}/actions/variables/${encodeURIComponent(name)}`, cwd, { allowNotFound: true });
      if (raw === null) return null;
      if (!isRecord(raw) || typeof raw.value !== "string") {
        throw new ReleaseGateError(`Unexpected GitHub Actions variable payload for ${name}.`);
      }
      return raw.value;
    },
    countOpenReleaseBlockers: async () =>
      ghApiPaginatedArray(`repos/${input.repo}/issues?labels=release-blocker&state=open&per_page=100`, cwd)
        .filter((e) => isRecord(e) && e.pull_request === undefined).length,
    tagExistsLocally: async (tag: string) =>
      NodeChildProcess.spawnSync("git", ["rev-parse", "-q", "--verify", `refs/tags/${tag}`], capturedSpawnOptions(cwd)).status === 0,
    tagExistsOnOrigin: async (tag: string) =>
      execChecked("git", ["ls-remote", "--tags", "origin", `refs/tags/${tag}`], cwd).trim().length > 0,
    createAnnotatedTag: async (tag: string, sha: string, message: string) => {
      execChecked("git", ["tag", "-a", tag, sha, "-m", message], cwd);
    },
    pushTag: async (tag: string) => {
      execChecked("git", ["push", "origin", `refs/tags/${tag}`], cwd);
    },
  };
}

function formatPlanSummary(result: ReleaseCutResult): string {
  const { plan, pushed } = result;
  const lines = [
    `Release Plan (${pushed ? "PUSHED" : "NOT PUSHED"})`,
    `  channel:      ${plan.channel}`,
    `  version:      ${plan.version}`,
    `  tag:          ${plan.tag}`,
    `  release_name: ${plan.releaseName}`,
    `  sha:          ${plan.sha} (${plan.shortSha})`,
    `  feed:         feeds/${plan.feedChannel}.json`,
    `  dry_run:      ${String(plan.dryRun)}`,
    `  ci_run_id:    ${plan.ciRunId}`,
  ];
  const promotedFrom = plan.promotedFromNightlyTag ?? plan.promotedNightlyTag;
  if (promotedFrom) {
    lines.push(`  promoted_from: ${promotedFrom}`);
  }
  if (!pushed) {
    lines.push(
      `  next_step:    re-run with --push to create and push refs/tags/${plan.tag}`,
    );
  }
  return `${lines.join("\n")}\n`;
}

async function runCli(): Promise<void> {
  const input = parseReleaseCliArgs(NodeProcess.argv.slice(2));
  const ports = createLiveReleaseGatePorts({
    repo: input.repo,
    releasesRepo: input.releasesRepo,
  });
  const result = await runReleaseCut(input, ports);
  NodeProcess.stdout.write(formatPlanSummary(result));
}

if (import.meta.main) {
  runCli().catch((error: unknown) => {
    const message = error instanceof Error ? error.message : String(error);
    NodeProcess.stderr.write(`goat2-release: ${message}\n`);
    NodeProcess.exit(1);
  });
}
