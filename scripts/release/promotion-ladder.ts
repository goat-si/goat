#!/usr/bin/env node
/**
 * GOAT 2 No-Rebuild Promotion Ladder planner, executor & CLI (Nightly -> RC -> Canary -> Stable).
 *
 * Pure verification primitives live in `promotion-verify.ts` and are re-exported here so callers and tests
 * have a single entry point while keeping every module well under the 1000-line code budget.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeProcess from "node:process";
import {
  canonicalDesktopFeedPayload,
  desktopFeedExpiresAt,
  MAX_DESKTOP_FEED_LIFETIME_MS,
  parseFeedSerialFromJson,
  desktopFeedRollout,
  signDesktopFeed,
  validateDesktopFeedRollout,
  type SignableDesktopFeedManifest,
  type SignedDesktopFeedChannel,
} from "./desktop-feed.ts";
import { assertLiveHoldsClear, HOLD_NAMES, holdVariable, repositoryHold } from "./stable-hold.ts";
import { checkMldsa65PublishContinuity, SHA256SUMS_MLDSA65_SIG_FILE } from "./mldsa65.ts";
import {
  computeMonotonicFeedSerial,
  DEFAULT_RELEASES_REPO,
  DEFAULT_SOURCE_REPO,
  downloadReleaseFiles,
  PromotionGateError,
  REQUIRED_CI_JOBS,
  validateStageTransition,
  verifyNoRebuildArtifacts,
  verifySoakAge,
  type MonotonicSerialPlan,
  type PromotionStage,
  type RemoteReleaseAssetInfo,
  type RemoteReleaseRecord,
  type SoakVerificationResult,
} from "./promotion-verify.ts";
import { compareSemverVersions, createGitHubReleasesClient } from "./publish-release.ts";
import { normalizeEd25519PublicKeyPem, verifyEd25519Base64, type ReleaseChannel, type ReleaseManifest } from "./release-types.ts";

export { isStableHoldActive } from "./stable-hold.ts";
export {
  computeMonotonicFeedSerial,
  DEFAULT_RELEASES_REPO,
  DEFAULT_SOURCE_REPO,
  HOTFIX_REASON_MIN_LENGTH,
  parseElectronBuilderYamlFeed,
  PromotionGateError,
  REQUIRED_CI_JOBS,
  SOAK_MIN_HOURS,
  SOAK_MIN_MS,
  validateHotfixOverrideReason,
  validateStageTransition,
  verifyElectronBuilderYamlFeed,
  verifyNoRebuildArtifacts,
  verifySoakAge,
  type ElectronBuilderYamlFileEntry,
  type MonotonicSerialPlan,
  type ParsedElectronBuilderYaml,
  type PromotionStage,
  type RemoteReleaseAssetInfo,
  type RemoteReleaseRecord,
  type SoakVerificationResult,
  type VerifiedArtifactsSummary,
} from "./promotion-verify.ts";

export interface PromotionCiRun {
  readonly id: number;
  readonly headSha: string;
  readonly status: string;
  readonly conclusion: string | null;
}

export interface PromotionCiJob {
  readonly name: string;
  readonly status: string;
  readonly conclusion: string | null;
}

export interface PromotionCompareResult {
  readonly status: string;
  readonly aheadBy: number;
  readonly behindBy: number;
}

export interface PromotionGatePorts {
  getReleaseByTag(tag: string): Promise<RemoteReleaseRecord | null>;
  downloadReleaseAsset(releaseId: number, assetName: string): Promise<Uint8Array>;
  listPublishedReleases(): Promise<readonly RemoteReleaseRecord[]>;
  compareWithGoat2(sha: string): Promise<PromotionCompareResult>;
  listCiRunsForSha(sha: string): Promise<readonly PromotionCiRun[]>;
  listJobsForRun(runId: number): Promise<readonly PromotionCiJob[]>;
  getRepoVariable(name: string): Promise<string | null>;
  countOpenReleaseBlockers(): Promise<number>;
  getLiveFeedJson(repoPath: string): Promise<string | null>;
  patchRelease(input: {
    readonly tag: string;
    readonly prerelease: boolean;
    readonly makeLatest: "true" | "false";
    readonly body?: string;
  }): Promise<void>;
  syncRepoFile(repoPath: string, bytes: Uint8Array, tag: string): Promise<void>;
  nowUtc?(): Date;
}

export interface PromotionInput {
  readonly fromStage: PromotionStage;
  readonly toStage: PromotionStage;
  readonly sourceTag: string;
  readonly repo: string;
  readonly releasesRepo: string;
  readonly trustedPublicKeyPem: string;
  readonly trustedMldsa65PublicKeyPem?: string;
  readonly signingPrivateKeyPem?: string;
  readonly preSignedFeedJson?: string;
  /** GOAT2_DESKTOP_ROLLOUT_HOURS: how long a promotion to stable takes to reach every machine, from the promotion on. */
  readonly rolloutHours?: string;
  readonly hotfixOverride?: string;
  readonly requestedSerial?: number;
  readonly execute: boolean;
}

export interface PromotionPlan {
  readonly fromStage: PromotionStage;
  readonly toStage: PromotionStage;
  readonly sourceTag: string;
  readonly targetTag: string;
  readonly version: string;
  readonly commit: string;
  readonly shortSha: string;
  readonly ciRunId: number;
  readonly rebuiltBinaries: false;
  readonly soak: SoakVerificationResult;
  readonly stableHoldChecked: boolean;
  readonly openReleaseBlockers: number;
  readonly verifiedAssetCount: number;
  readonly verifiedYamlFeeds: readonly string[];
  readonly optionalLinuxPackages: readonly string[];
  readonly updaterSerial: MonotonicSerialPlan;
  readonly targetFeedRepoPath: string;
  readonly targetHostFeedRepoPath: string;
  readonly signedDesktopFeedJson: string | null;
  readonly hostFeedBytes: Uint8Array;
  readonly installerShBytes: Uint8Array;
  readonly installerPs1Bytes: Uint8Array;
  readonly steps: readonly string[];
}

export interface PromotionExecutionResult {
  readonly plan: PromotionPlan;
  readonly executed: boolean;
}

const REPO_RE = /^[\w.-]+\/[\w.-]+$/;
const SHA40_RE = /^[0-9a-f]{40}$/;
const STABLE_TAG_RE = /^goat2-v((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))$/;
const NIGHTLY_TAG_RE = /^goat2-v((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)-nightly\.(?:\d{8}\.)?(?:0|[1-9]\d*))$/;
const TITLE_SHORT_SHA_RE = /\(([0-9a-f]{12})\)\s*$/;
const VALID_STAGES: ReadonlySet<string> = new Set(["nightly", "rc", "canary", "stable"]);

export function targetFeedPathsForStage(stage: Exclude<PromotionStage, "nightly">): {
  readonly desktopFeedPath: string;
  readonly hostFeedPath: string;
  readonly feedChannel: Exclude<SignedDesktopFeedChannel, "nightly">;
} {
  if (stage === "rc") return { desktopFeedPath: "feeds/rc.json", hostFeedPath: "feeds/stage-rc.json", feedChannel: "rc" };
  if (stage === "canary") return { desktopFeedPath: "feeds/canary.json", hostFeedPath: "feeds/stage-canary.json", feedChannel: "canary" };
  return { desktopFeedPath: "feeds/latest.json", hostFeedPath: "feeds/host-latest.json", feedChannel: "latest" };
}

function parseSourceTagForStage(stage: PromotionStage, tag: string): {
  readonly channel: ReleaseChannel;
  readonly version: string;
} {
  if (stage === "nightly") {
    const match = NIGHTLY_TAG_RE.exec(tag);
    if (!match?.[1]) {
      throw new PromotionGateError(`Invalid nightly source tag "${tag}" (expected goat2-v<X.Y.Z>-nightly.<...>).`);
    }
    return { channel: "nightly", version: match[1] };
  }
  const match = STABLE_TAG_RE.exec(tag);
  if (!match?.[1]) {
    throw new PromotionGateError(`Invalid ${stage} source tag "${tag}" (expected immutable release-family tag goat2-v<X.Y.Z>).`);
  }
  return { channel: "stable", version: match[1] };
}

export async function planPromotion(input: PromotionInput, ports: PromotionGatePorts): Promise<PromotionPlan> {
  if (!REPO_RE.test(input.repo)) throw new PromotionGateError("--repo must be owner/repository.");
  if (!REPO_RE.test(input.releasesRepo)) throw new PromotionGateError("--releases-repo must be owner/repository.");
  validateStageTransition(input.fromStage, input.toStage, input.hotfixOverride);
  const parsedSource = parseSourceTagForStage(input.fromStage, input.sourceTag);
  const now = ports.nowUtc ? ports.nowUtc() : new Date();
  const nowIso = now.toISOString();

  // Fail-closed Stable governance gates FIRST (never bypassed by --hotfix-override).
  let stableHoldChecked = false;
  let openReleaseBlockers = 0;
  if (input.toStage === "stable") {
    const hold = await repositoryHold(ports);
    stableHoldChecked = true;
    if (hold) {
      throw new PromotionGateError(`Stable promotion blocked: repository variable ${hold.name} is active.`);
    }
    openReleaseBlockers = await ports.countOpenReleaseBlockers();
    if (openReleaseBlockers > 0) {
      throw new PromotionGateError(`Stable promotion blocked: ${openReleaseBlockers} open release-blocker issue(s) on ${input.repo}.`);
    }
  }

  const sourceRelease = await ports.getReleaseByTag(input.sourceTag);
  if (!sourceRelease) throw new PromotionGateError(`Source release "${input.sourceTag}" was not found.`);
  if (sourceRelease.draft) throw new PromotionGateError(`Source release "${input.sourceTag}" is a draft.`);
  if (!sourceRelease.prerelease) {
    throw new PromotionGateError(`Source release "${input.sourceTag}" is already marked non-prerelease (expected staged ${input.fromStage} prerelease).`);
  }
  if ((sourceRelease.body ?? "").includes("EMERGENCY ROLLBACK NOTICE")) {
    throw new PromotionGateError(`Source release "${input.sourceTag}" was demoted by an emergency rollback and cannot be promoted.`);
  }

  const shortShaFromTitle = TITLE_SHORT_SHA_RE.exec(sourceRelease.name)?.[1];
  if (!shortShaFromTitle) {
    throw new PromotionGateError(`Could not extract 12-char commit SHA from release title "${sourceRelease.name}".`);
  }

  const soak = verifySoakAge({ publishedAt: sourceRelease.publishedAt, nowMs: now.getTime(), hotfixOverride: input.hotfixOverride });

  const { files, patchDigests } = await downloadReleaseFiles(
    sourceRelease.assets.map((asset) => asset.name),
    (name) => ports.downloadReleaseAsset(sourceRelease.id, name),
  );

  const manifestName = `goat2-release-manifest-${parsedSource.channel}-${parsedSource.version}-${shortShaFromTitle}.json`;
  const manifestRaw = files.get(manifestName);
  if (!manifestRaw) throw new PromotionGateError(`Source release is missing manifest asset "${manifestName}".`);
  const parsedManifest = JSON.parse(Buffer.from(manifestRaw).toString("utf8")) as ReleaseManifest;
  const commit = parsedManifest.commit;
  if (!SHA40_RE.test(commit) || commit.slice(0, 12) !== shortShaFromTitle) {
    throw new PromotionGateError(`Manifest commit "${commit}" does not match release title short SHA "${shortShaFromTitle}".`);
  }

  const compare = await ports.compareWithGoat2(commit);
  if ((compare.status !== "identical" && compare.status !== "behind") || compare.aheadBy !== 0) {
    throw new PromotionGateError(`Commit ${shortShaFromTitle} is not on goat2 (status=${compare.status}, ahead_by=${compare.aheadBy}).`);
  }

  const ciRuns = await ports.listCiRunsForSha(commit);
  const greenRuns = ciRuns.filter(
    (run) => run.headSha.toLowerCase() === commit && run.status === "completed" && run.conclusion === "success",
  );
  if (greenRuns.length === 0) throw new PromotionGateError(`No completed successful ci.yml run found for exact commit ${commit}.`);
  let verifiedCiRunId: number | null = null;
  let lastMissing: string[] = [...REQUIRED_CI_JOBS];
  for (const run of greenRuns) {
    const jobs = await ports.listJobsForRun(run.id);
    const missing = REQUIRED_CI_JOBS.filter(
      (req) => !jobs.some((job) => job.name === req && job.status === "completed" && job.conclusion === "success"),
    );
    if (missing.length === 0) { verifiedCiRunId = run.id; break; }
    lastMissing = missing;
  }
  if (verifiedCiRunId === null) {
    throw new PromotionGateError(`CI run for ${shortShaFromTitle} is missing passing required job(s): ${lastMissing.join(", ")}.`);
  }

  const verified = verifyNoRebuildArtifacts({
    sourceTag: input.sourceTag,
    expectedSha: commit,
    expectedChannel: parsedSource.channel,
    expectedVersion: parsedSource.version,
    files,
    patchDigests,
    trustedPublicKeyPem: input.trustedPublicKeyPem,
    trustedMldsa65PublicKeyPem: input.trustedMldsa65PublicKeyPem,
    requireMldsa65: input.toStage === "stable",
    nowMs: now.getTime(),
  });

  const targetTag = input.fromStage === "nightly" ? `goat2-v${parsedSource.version.split("-nightly.")[0]}` : input.sourceTag;
  const targetVersion = targetTag.slice("goat2-v".length);
  if (input.toStage === "stable") {
    let previousStable: { readonly release: RemoteReleaseRecord; readonly version: string } | null = null;
    for (const rel of await ports.listPublishedReleases()) {
      if (rel.draft || rel.prerelease) continue;
      const m = STABLE_TAG_RE.exec(rel.tagName);
      if (!m?.[1]) continue;
      if (compareSemverVersions(m[1], targetVersion) >= 0 && rel.tagName !== targetTag) {
        throw new PromotionGateError(
          `Refusing to promote ${targetTag} to stable: ${rel.tagName} is already published as a same-or-newer stable release.`,
        );
      }
      if (rel.tagName !== targetTag && (previousStable === null || compareSemverVersions(m[1], previousStable.version) > 0)) {
        previousStable = { release: rel, version: m[1] };
      }
    }
    let previousContinuity: { readonly tag: string; readonly sums: Uint8Array; readonly signature: string | undefined } | undefined;
    if (previousStable !== null) {
      const prevAssets = previousStable.release.assets;
      const hasPrevMldsa = prevAssets.some((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE);
      if (hasPrevMldsa) {
        const prevSums = await ports.downloadReleaseAsset(previousStable.release.id, "SHA256SUMS");
        const prevSig = Buffer.from(
          await ports.downloadReleaseAsset(previousStable.release.id, SHA256SUMS_MLDSA65_SIG_FILE),
        ).toString("utf8");
        previousContinuity = { tag: previousStable.release.tagName, sums: prevSums, signature: prevSig };
      }
    }
    checkMldsa65PublishContinuity({
      trustedPublicKeyPem: input.trustedMldsa65PublicKeyPem,
      candidate: { sums: verified.sha256SumsBytes, signature: verified.mldsa65SignatureText },
      previous: previousContinuity,
    });
  }

  const targetPaths = targetFeedPathsForStage(input.toStage as Exclude<PromotionStage, "nightly">);
  const currentTargetSerial = parseFeedSerialFromJson(await ports.getLiveFeedJson(targetPaths.desktopFeedPath));
  const updaterSerial = computeMonotonicFeedSerial({
    currentTargetSerial,
    sourceFeedSerial: verified.desktopFeed.serial ?? null,
    nowIso,
    requestedSerial: input.requestedSerial,
  });

  let signedDesktopFeedJson: string | null = null;
  if (input.fromStage !== "nightly") {
    const promotedUnsigned: SignableDesktopFeedManifest = {
      version: verified.desktopFeed.version,
      releaseDate: verified.desktopFeed.releaseDate,
      releaseName: verified.desktopFeed.releaseName,
      releaseNotes: verified.desktopFeed.releaseNotes,
      platforms: verified.desktopFeed.platforms,
      channel: targetPaths.feedChannel,
      serial: updaterSerial.nextSerial,
      expiresAt: desktopFeedExpiresAt(nowIso),
      ...(input.toStage === "stable" ? desktopFeedRollout(nowIso, input.rolloutHours) : {}),
      ...(verified.desktopFeed.minOs !== undefined ? { minOs: verified.desktopFeed.minOs } : {}),
      ...(verified.desktopFeed.minimumSystemVersion !== undefined ? { minimumSystemVersion: verified.desktopFeed.minimumSystemVersion } : {}),
    };
    if (input.signingPrivateKeyPem) {
      const signed = signDesktopFeed(promotedUnsigned, input.signingPrivateKeyPem, [input.trustedPublicKeyPem]);
      signedDesktopFeedJson = `${JSON.stringify(signed, null, 2)}\n`;
    } else if (input.preSignedFeedJson !== undefined) {
      const candidate = JSON.parse(input.preSignedFeedJson) as SignableDesktopFeedManifest;
      const trustedPub = normalizeEd25519PublicKeyPem(input.trustedPublicKeyPem);
      if (
        !candidate.manifestSignature ||
        !verifyEd25519Base64(canonicalDesktopFeedPayload(candidate as unknown as Record<string, unknown>), candidate.manifestSignature, trustedPub)
      ) {
        throw new PromotionGateError("Pre-signed desktop feed failed Ed25519 signature verification against trusted public key.");
      }
      if (candidate.version !== promotedUnsigned.version || candidate.channel !== targetPaths.feedChannel) {
        throw new PromotionGateError("Pre-signed desktop feed version/channel mismatch.");
      }
      const candExpires = candidate.expiresAt ? Date.parse(candidate.expiresAt) : Number.NaN;
      if (!Number.isFinite(candExpires) || candExpires <= now.getTime() || candExpires > now.getTime() + MAX_DESKTOP_FEED_LIFETIME_MS) {
        throw new PromotionGateError("Pre-signed desktop feed has missing, expired, or excessive expiresAt.");
      }
      if (
        typeof candidate.serial !== "number" ||
        !Number.isSafeInteger(candidate.serial) ||
        candidate.serial <= 0 ||
        (currentTargetSerial !== null && candidate.serial <= currentTargetSerial) ||
        (verified.desktopFeed.serial !== undefined && candidate.serial < verified.desktopFeed.serial)
      ) {
        throw new PromotionGateError("Pre-signed desktop feed carries a non-monotonic serial.");
      }
      if (candidate.rollout !== undefined) {
        if (input.toStage !== "stable") throw new PromotionGateError("Pre-signed desktop feed carries a rollout window outside stable.");
        try {
          validateDesktopFeedRollout(candidate.rollout, candidate.expiresAt);
        } catch (error) {
          throw new PromotionGateError(`Pre-signed desktop feed: ${error instanceof Error ? error.message : String(error)}`);
        }
      }
      if (JSON.stringify(candidate.platforms) !== JSON.stringify(promotedUnsigned.platforms)) {
        throw new PromotionGateError("Pre-signed desktop feed platforms do not match verified immutable release artifacts.");
      }
      signedDesktopFeedJson = input.preSignedFeedJson;
    }
  }

  const stageHostPayload =
    input.toStage === "stable"
      ? verified.hostFeedBytes
      : Buffer.from(
          `${JSON.stringify({ schemaVersion: 1, stage: input.toStage, tag: targetTag, version: targetVersion, commit, hostFeedUrl: `https://github.com/${input.releasesRepo}/releases/download/${encodeURIComponent(targetTag)}/host-latest.json`, sha256sumsUrl: verified.hostFeed.sha256sumsUrl }, null, 2)}\n`,
          "utf8",
        );

  const installerShBytes = files.get("install-goat2-server.sh");
  const installerPs1Bytes = files.get("install-goat2-server.ps1");
  if (!installerShBytes || !installerPs1Bytes) throw new PromotionGateError("Source release is missing install-goat2-server.{sh,ps1}.");

  const steps =
    input.fromStage === "nightly"
      ? [
          `Verified soaked Nightly ${input.sourceTag}; cut single immutable RC build ${targetTag} via goat2-release.yml (stage=rc, prerelease=true, make_latest=false).`,
          `Sync ${targetPaths.desktopFeedPath} (serial=${updaterSerial.nextSerial}) and ${targetPaths.hostFeedPath} on ${input.releasesRepo}.`,
        ]
      : input.toStage === "canary"
        ? [
            `Sync signed ${targetPaths.desktopFeedPath} (serial=${updaterSerial.nextSerial}) pointing to immutable ${targetTag} assets (0 binary rebuilds).`,
            `Sync verbatim ${targetPaths.hostFeedPath} from signed ${targetTag} release.`,
          ]
        : [
            `Re-verify GOAT2_STABLE_HOLD and GOAT_STABLE_HOLD are inactive and open release-blocker issues == 0.`,
            `PATCH GitHub Release ${targetTag} on ${input.releasesRepo}: prerelease=false, make_latest="true" (immutable assets, 0 binary rebuilds).`,
            `Sync signed ${targetPaths.desktopFeedPath} (serial=${updaterSerial.nextSerial}) to ${input.releasesRepo} main.`,
            `Sync verbatim ${targetPaths.hostFeedPath}, latest (${targetTag}), install-goat2-server.sh, and install-goat2-server.ps1 to ${input.releasesRepo} main.`,
          ];

  return {
    fromStage: input.fromStage,
    toStage: input.toStage,
    sourceTag: input.sourceTag,
    targetTag,
    version: targetVersion,
    commit,
    shortSha: shortShaFromTitle,
    ciRunId: verifiedCiRunId,
    rebuiltBinaries: false,
    soak,
    stableHoldChecked,
    openReleaseBlockers,
    verifiedAssetCount: verified.verifiedCount,
    verifiedYamlFeeds: verified.verifiedYamlFeeds,
    optionalLinuxPackages: verified.optionalLinuxPackages,
    updaterSerial,
    targetFeedRepoPath: targetPaths.desktopFeedPath,
    targetHostFeedRepoPath: targetPaths.hostFeedPath,
    signedDesktopFeedJson,
    hostFeedBytes: stageHostPayload,
    installerShBytes,
    installerPs1Bytes,
    steps,
  };
}

export async function executePromotion(input: PromotionInput, ports: PromotionGatePorts): Promise<PromotionExecutionResult> {
  const plan = await planPromotion(input, ports);
  if (!input.execute) return { plan, executed: false };
  if (input.fromStage === "nightly") {
    throw new PromotionGateError(
      "nightly -> rc requires cutting the single immutable RC build via goat2-release.yml (stage=rc); --execute only runs pure no-rebuild promotions.",
    );
  }
  if (plan.signedDesktopFeedJson === null) {
    throw new PromotionGateError("Ed25519 signing private key is required to sign the monotonic target desktop feed during --execute.");
  }
  if (input.toStage === "stable") {
    const hold = await repositoryHold(ports);
    if (hold) {
      throw new PromotionGateError(`Stable promotion blocked at execute time: ${hold.name} is active.`);
    }
    const blockers = await ports.countOpenReleaseBlockers();
    if (blockers > 0) throw new PromotionGateError(`Stable promotion blocked at execute time: ${blockers} open release-blocker issue(s).`);
    await ports.patchRelease({ tag: plan.targetTag, prerelease: false, makeLatest: "true" });
  }

  await ports.syncRepoFile(plan.targetFeedRepoPath, Buffer.from(plan.signedDesktopFeedJson, "utf8"), plan.targetTag);
  await ports.syncRepoFile(plan.targetHostFeedRepoPath, plan.hostFeedBytes, plan.targetTag);
  if (input.toStage === "stable") {
    await ports.syncRepoFile("install-goat2-server.sh", plan.installerShBytes, plan.targetTag);
    await ports.syncRepoFile("install-goat2-server.ps1", plan.installerPs1Bytes, plan.targetTag);
    await ports.syncRepoFile("latest", Buffer.from(`${plan.targetTag}\n`, "utf8"), plan.targetTag);
  }
  return { plan, executed: true };
}

export interface ParsedPromotionCliArgs {
  readonly fromStage: PromotionStage;
  readonly toStage: PromotionStage;
  readonly sourceTag: string;
  readonly repo: string;
  readonly releasesRepo: string;
  readonly trustedPublicKeyFile: string;
  readonly trustedMldsa65PublicKeyFile?: string;
  readonly signingKeyEnv: string;
  readonly outFeedFile?: string;
  readonly signedFeedFile?: string;
  readonly hotfixOverride?: string;
  readonly execute: boolean;
  readonly json: boolean;
}

export function parsePromotionCliArgs(argv: readonly string[]): ParsedPromotionCliArgs {
  let fromStage = "";
  let toStage = "";
  let sourceTag = "";
  let repo = DEFAULT_SOURCE_REPO;
  let releasesRepo = DEFAULT_RELEASES_REPO;
  let trustedPublicKeyFile = "";
  let trustedMldsa65PublicKeyFile: string | undefined;
  let signingKeyEnv = "GOAT2_RELEASE_ED25519_PRIVATE_KEY";
  let outFeedFile: string | undefined;
  let signedFeedFile: string | undefined;
  let hotfixOverride: string | undefined;
  let execute = false;
  let json = false;

  const take = (flag: string, idx: number): string => {
    const val = argv[idx + 1];
    if (val === undefined || val.startsWith("--")) throw new PromotionGateError(`${flag} requires a value.`);
    return val;
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--from") { fromStage = take(arg, i); i += 1; }
    else if (arg === "--to") { toStage = take(arg, i); i += 1; }
    else if (arg === "--source-tag") { sourceTag = take(arg, i); i += 1; }
    else if (arg === "--repo") { repo = take(arg, i); i += 1; }
    else if (arg === "--releases-repo") { releasesRepo = take(arg, i); i += 1; }
    else if (arg === "--trusted-public-key-file") { trustedPublicKeyFile = take(arg, i); i += 1; }
    else if (arg === "--trusted-mldsa65-public-key-file") { trustedMldsa65PublicKeyFile = take(arg, i); i += 1; }
    else if (arg === "--signing-key-env") { signingKeyEnv = take(arg, i); i += 1; }
    else if (arg === "--out-feed") { outFeedFile = take(arg, i); i += 1; }
    else if (arg === "--signed-feed-file") { signedFeedFile = take(arg, i); i += 1; }
    else if (arg === "--hotfix-override") { hotfixOverride = take(arg, i); i += 1; }
    else if (arg === "--execute") { execute = true; }
    else if (arg === "--dry-run") { execute = false; }
    else if (arg === "--json") { json = true; }
    else throw new PromotionGateError(`Unknown argument: ${String(arg)}`);
  }
  if (!VALID_STAGES.has(fromStage)) throw new PromotionGateError(`Invalid --from stage: "${fromStage}".`);
  if (!VALID_STAGES.has(toStage)) throw new PromotionGateError(`Invalid --to stage: "${toStage}".`);
  if (!sourceTag) throw new PromotionGateError("--source-tag is required.");
  if (!trustedPublicKeyFile) throw new PromotionGateError("--trusted-public-key-file is required.");
  return {
    fromStage: fromStage as PromotionStage,
    toStage: toStage as PromotionStage,
    sourceTag,
    repo,
    releasesRepo,
    trustedPublicKeyFile,
    ...(trustedMldsa65PublicKeyFile !== undefined ? { trustedMldsa65PublicKeyFile } : {}),
    signingKeyEnv,
    ...(outFeedFile !== undefined ? { outFeedFile } : {}),
    ...(signedFeedFile !== undefined ? { signedFeedFile } : {}),
    ...(hotfixOverride !== undefined ? { hotfixOverride } : {}),
    execute,
    json,
  };
}

function ghJson(endpoint: string, options: { allowNotFound?: boolean; paginate?: boolean } = {}): unknown {
  const args = options.paginate ? ["api", "--paginate", "--slurp", endpoint] : ["api", endpoint];
  const res = NodeChildProcess.spawnSync("gh", args, { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  if (res.error) throw new PromotionGateError(`Failed to run gh api: ${res.error.message}`);
  if (res.status !== 0) {
    const stderr = (res.stderr ?? "").trim();
    if (options.allowNotFound && /\b404\b|Not Found/i.test(stderr)) return null;
    throw new PromotionGateError(`gh api ${endpoint} failed (exit ${res.status}): ${stderr}`);
  }
  return JSON.parse(res.stdout || "null") as unknown;
}

function isObj(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

function mapRelease(raw: unknown): RemoteReleaseRecord {
  if (!isObj(raw) || typeof raw.id !== "number" || typeof raw.tag_name !== "string") {
    throw new PromotionGateError("Malformed GitHub release payload.");
  }
  const assets: RemoteReleaseAssetInfo[] = [];
  if (Array.isArray(raw.assets)) {
    for (const a of raw.assets) {
      if (isObj(a) && typeof a.id === "number" && typeof a.name === "string" && typeof a.size === "number") {
        assets.push({ id: a.id, name: a.name, size: a.size });
      }
    }
  }
  return {
    id: raw.id,
    tagName: raw.tag_name,
    name: typeof raw.name === "string" ? raw.name : "",
    body: typeof raw.body === "string" ? raw.body : undefined,
    draft: Boolean(raw.draft),
    prerelease: Boolean(raw.prerelease),
    publishedAt: typeof raw.published_at === "string" ? raw.published_at : null,
    assets,
  };
}

export function createLivePromotionPorts(input: {
  readonly repo: string;
  readonly releasesRepo: string;
  readonly releasesToken?: string;
}): PromotionGatePorts {
  const releasesClient = input.releasesToken ? createGitHubReleasesClient(input.releasesRepo, { token: input.releasesToken }) : null;
  const assetCache = new Map<number, readonly RemoteReleaseAssetInfo[]>();
  const getCachedAssets = (releaseId: number): readonly RemoteReleaseAssetInfo[] => {
    const cached = assetCache.get(releaseId);
    if (cached) return cached;
    const rel = mapRelease(ghJson(`repos/${input.releasesRepo}/releases/${releaseId}`));
    assetCache.set(releaseId, rel.assets);
    return rel.assets;
  };
  return {
    getReleaseByTag: async (tag) => {
      const raw = ghJson(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`, { allowNotFound: true });
      if (raw === null) return null;
      const mapped = mapRelease(raw);
      assetCache.set(mapped.id, mapped.assets);
      return mapped;
    },
    downloadReleaseAsset: async (releaseId, assetName) => {
      const asset = getCachedAssets(releaseId).find((a) => a.name === assetName);
      if (!asset) throw new PromotionGateError(`Asset "${assetName}" not found on release ${releaseId}.`);
      if (releasesClient) return releasesClient.downloadAsset(asset.id);
      const token = NodeProcess.env.GH_TOKEN?.trim() || NodeProcess.env.GITHUB_TOKEN?.trim() || "";
      const headers: Record<string, string> = { Accept: "application/octet-stream", "User-Agent": "goat2-promotion-ladder" };
      if (token.length > 0) headers.Authorization = `Bearer ${token}`;
      const res = await fetch(`https://api.github.com/repos/${input.releasesRepo}/releases/assets/${asset.id}`, { headers });
      if (!res.ok) throw new PromotionGateError(`Failed to download release asset "${assetName}" (HTTP ${res.status}).`);
      return new Uint8Array(await res.arrayBuffer());
    },
    listPublishedReleases: async () => {
      const pages = ghJson(`repos/${input.releasesRepo}/releases?per_page=100`, { paginate: true });
      return Array.isArray(pages) ? pages.flatMap((p) => (Array.isArray(p) ? p : [p])).map(mapRelease) : [];
    },
    compareWithGoat2: async (sha) => {
      const raw = ghJson(`repos/${input.repo}/compare/goat2...${sha}`);
      if (!isObj(raw) || typeof raw.status !== "string" || typeof raw.ahead_by !== "number" || typeof raw.behind_by !== "number") {
        throw new PromotionGateError(`Unexpected compare payload for ${sha}.`);
      }
      return { status: raw.status, aheadBy: raw.ahead_by, behindBy: raw.behind_by };
    },
    listCiRunsForSha: async (sha) => {
      const raw = ghJson(`repos/${input.repo}/actions/workflows/ci.yml/runs?head_sha=${sha}&per_page=100`);
      if (!isObj(raw) || !Array.isArray(raw.workflow_runs)) return [];
      return raw.workflow_runs
        .filter((e): e is Record<string, unknown> => isObj(e) && typeof e.id === "number" && typeof e.head_sha === "string")
        .map((e) => ({
          id: Number(e.id),
          headSha: String(e.head_sha),
          status: String(e.status ?? ""),
          conclusion: typeof e.conclusion === "string" ? e.conclusion : null,
        }));
    },
    listJobsForRun: async (runId) => {
      const pages = ghJson(`repos/${input.repo}/actions/runs/${runId}/jobs?per_page=100`, { paginate: true });
      if (!Array.isArray(pages)) return [];
      const jobs: PromotionCiJob[] = [];
      for (const page of pages) {
        if (!isObj(page) || !Array.isArray(page.jobs)) continue;
        for (const j of page.jobs) {
          if (isObj(j) && typeof j.name === "string" && typeof j.status === "string") {
            jobs.push({ name: j.name, status: j.status, conclusion: typeof j.conclusion === "string" ? j.conclusion : null });
          }
        }
      }
      return jobs;
    },
    getRepoVariable: async (name) => {
      if (NodeProcess.env.GITHUB_ACTIONS === "true" && HOLD_NAMES.includes(name)) {
        return holdVariable(NodeProcess.env, name);
      }
      const raw = ghJson(`repos/${input.repo}/actions/variables/${encodeURIComponent(name)}`, { allowNotFound: true });
      if (raw === null) return null;
      if (!isObj(raw) || typeof raw.value !== "string") throw new PromotionGateError(`Unexpected repo variable payload for ${name}.`);
      return raw.value;
    },
    countOpenReleaseBlockers: async () => {
      const pages = ghJson(`repos/${input.repo}/issues?labels=release-blocker&state=open&per_page=100`, { paginate: true });
      if (!Array.isArray(pages)) return 0;
      return pages.flatMap((p) => (Array.isArray(p) ? p : [p])).filter((e) => isObj(e) && e.pull_request === undefined).length;
    },
    getLiveFeedJson: async (repoPath) => {
      const raw = ghJson(
        `repos/${input.releasesRepo}/contents/${repoPath.split("/").map(encodeURIComponent).join("/")}?ref=main`,
        { allowNotFound: true },
      );
      if (raw === null) return null;
      if (!isObj(raw) || typeof raw.content !== "string") {
        throw new PromotionGateError(`Malformed GitHub contents payload while reading ${repoPath}.`);
      }
      return Buffer.from(raw.content.replace(/\s+/g, ""), "base64").toString("utf8");
    },
    patchRelease: async ({ tag, prerelease, makeLatest, body }) => {
      if (makeLatest === "false" && !prerelease) throw new PromotionGateError("Non-prerelease promotion must set make_latest=true.");
      if (!prerelease && NodeProcess.env.GITHUB_ACTIONS === "true") await assertLiveHoldsClear(input.repo);
      if (!releasesClient) throw new PromotionGateError("GOAT_RELEASES_TOKEN is required to mutate GitHub releases.");
      const rel = mapRelease(ghJson(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`));
      await releasesClient.publishDraft({ id: rel.id, tag: rel.tagName, prerelease, makeLatest, name: rel.name, body: body ?? rel.body ?? "" });
    },
    syncRepoFile: async (repoPath, bytes, tag) => {
      if (!releasesClient) throw new PromotionGateError("GOAT_RELEASES_TOKEN is required to sync feeds.");
      const existing = await releasesClient.getContents(repoPath);
      await releasesClient.putContents(repoPath, bytes, tag, existing?.sha);
    },
  };
}

export function formatPromotionSummary(result: PromotionExecutionResult): string {
  const { plan } = result;
  return `${[
    `Promotion Plan (${result.executed ? "EXECUTED" : "DRY-RUN"})`,
    `  transition:       ${plan.fromStage} -> ${plan.toStage}`,
    `  source_tag:       ${plan.sourceTag}`,
    `  target_tag:       ${plan.targetTag}`,
    `  commit:           ${plan.commit} (${plan.shortSha})`,
    `  ci_full_run_id:   ${plan.ciRunId}`,
    `  rebuilt_binaries: ${String(plan.rebuiltBinaries)}`,
    `  soak:             ${plan.soak.elapsedHours}h / ${plan.soak.minSoakHours}h (waived=${String(plan.soak.waivedByHotfix)})`,
    `  stable_hold:      checked=${String(plan.stableHoldChecked)}, open_blockers=${plan.openReleaseBlockers}`,
    `  verified_assets:  ${plan.verifiedAssetCount} (yaml_feeds=${plan.verifiedYamlFeeds.join(",") || "none"})`,
    `  updater_serial:   live=${String(plan.updaterSerial.previousTargetSerial ?? "none")} -> next=${plan.updaterSerial.nextSerial}`,
    `  steps:`,
    ...plan.steps.map((s, idx) => `    ${idx + 1}. ${s}`),
  ].join("\n")}\n`;
}

async function runCli(): Promise<void> {
  const cli = parsePromotionCliArgs(NodeProcess.argv.slice(2));
  const trustedPublicKeyPem = NodeFS.readFileSync(cli.trustedPublicKeyFile, "utf8");
  const trustedMldsa65PublicKeyPem = cli.trustedMldsa65PublicKeyFile
    ? NodeFS.readFileSync(cli.trustedMldsa65PublicKeyFile, "utf8")
    : undefined;
  const signingPrivateKeyPem = NodeProcess.env[cli.signingKeyEnv]?.trim() || undefined;
  const preSignedFeedJson = cli.signedFeedFile ? NodeFS.readFileSync(cli.signedFeedFile, "utf8") : undefined;
  const ports = createLivePromotionPorts({
    repo: cli.repo,
    releasesRepo: cli.releasesRepo,
    releasesToken: NodeProcess.env.GOAT_RELEASES_TOKEN?.trim() || undefined,
  });
  const result = await executePromotion(
    {
      fromStage: cli.fromStage,
      toStage: cli.toStage,
      sourceTag: cli.sourceTag,
      repo: cli.repo,
      releasesRepo: cli.releasesRepo,
      trustedPublicKeyPem,
      trustedMldsa65PublicKeyPem,
      signingPrivateKeyPem,
      preSignedFeedJson,
      rolloutHours: NodeProcess.env.GOAT2_DESKTOP_ROLLOUT_HOURS,
      hotfixOverride: cli.hotfixOverride,
      execute: cli.execute,
    },
    ports,
  );
  if (cli.outFeedFile) {
    if (result.plan.signedDesktopFeedJson === null) {
      throw new PromotionGateError("--out-feed requires a signed desktop feed (set signing key env).");
    }
    NodeFS.writeFileSync(cli.outFeedFile, result.plan.signedDesktopFeedJson, "utf8");
  }
  if (cli.json) {
    NodeProcess.stdout.write(`${JSON.stringify({ executed: result.executed, ...result.plan, hostFeedBytes: undefined, installerShBytes: undefined, installerPs1Bytes: undefined }, null, 2)}\n`);
  } else {
    NodeProcess.stdout.write(formatPromotionSummary(result));
  }
}

if (import.meta.main) {
  runCli().catch((error: unknown) => {
    NodeProcess.stderr.write(`promotion-ladder: ${error instanceof Error ? error.message : String(error)}\n`);
    NodeProcess.exit(1);
  });
}
