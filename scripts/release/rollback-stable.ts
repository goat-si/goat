#!/usr/bin/env node
/**
 * GOAT 2 T+75m Emergency Stable Rollback Tool (fail-closed, dry-run-first).
 *
 * Safely rolls Stable back from a broken `goat2-v<X.Y.Z>` release to a verified Prior-Known-Good (PKG)
 * release (or freezes Stable on first-ever `v1.0.0` via `--mode freeze-only`) WITHOUT breaking updater feeds:
 * - Engages `GOAT2_STABLE_HOLD=true` first.
 * - Re-verifies PKG `SHA256SUMS`, `SHA256SUMS.sig`, ML-DSA-65 continuity (`SHA256SUMS.mldsa65.sig`), and every
 *   5-platform asset against trusted keys (never trusting mutable release keys).
 * - Computes a strictly monotonic `rollbackSerial > brokenLiveSerial` so Desktop clients running
 *   `desktop-update-feed-serial.sqlite` never reject the rolled-back feed.
 * - Demotes the broken GitHub Release (`prerelease: true, make_latest: "false"`) and promotes PKG
 *   (`make_latest: "true"`) so `/releases/latest/download/` serves PKG immediately and old publish retries
 *   cannot undo the rollback.
 * - Syncs `feeds/host-latest.json` byte-for-byte verbatim from the verified PKG release so Rust hosts pass
 *   `verify_signed_sums_once`.
 */
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeProcess from "node:process";
import {
  canonicalDesktopFeedPayload,
  desktopFeedExpiresAt,
  desktopFeedSerial,
  MAX_DESKTOP_FEED_LIFETIME_MS,
  parseFeedSerialFromJson,
  signDesktopFeed,
} from "./desktop-feed.ts";
import { SHA256SUMS_MLDSA65_SIG_FILE } from "./mldsa65.ts";
import {
  DEFAULT_RELEASES_REPO,
  DEFAULT_SOURCE_REPO,
  isStableHoldActive,
  verifyNoRebuildArtifacts,
  type RemoteReleaseAssetInfo,
  type RemoteReleaseRecord,
} from "./promotion-ladder.ts";
import { downloadReleaseFiles } from "./promotion-verify.ts";
import { compareSemverVersions, createGitHubReleasesClient } from "./publish-release.ts";
import { normalizeEd25519PublicKeyPem, verifyEd25519Base64, type ReleaseManifest, type UpdateFeedManifest } from "./release-types.ts";

export type RollbackMode = "rollback" | "freeze-only";

export class RollbackError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "RollbackError";
  }
}

export interface RollbackStep {
  readonly phase: string;
  readonly action: string;
  readonly command?: string;
}

export interface RollbackPorts {
  getReleaseByTag(tag: string): Promise<RemoteReleaseRecord | null>;
  downloadReleaseAsset(releaseId: number, assetName: string): Promise<Uint8Array>;
  getLiveFeedJson(repoPath: string): Promise<string | null>;
  setStableHoldTrue(): Promise<void>;
  patchRelease(input: {
    readonly tag: string;
    readonly prerelease: boolean;
    readonly makeLatest: "true" | "false";
    readonly body: string;
  }): Promise<void>;
  syncRepoFile(repoPath: string, bytes: Uint8Array, tag: string): Promise<void>;
  deleteRepoFile?(repoPath: string, tag: string): Promise<void>;
  nowUtc?(): Date;
}

export interface RollbackInput {
  readonly mode: RollbackMode;
  readonly incident: string;
  readonly brokenTag: string;
  readonly targetTag?: string;
  readonly repo: string;
  readonly releasesRepo: string;
  readonly trustedPublicKeyPem: string;
  readonly trustedMldsa65PublicKeyPem?: string;
  readonly signingPrivateKeyPem?: string;
  readonly preSignedFeedJson?: string;
  readonly confirmRollback?: string;
  readonly execute: boolean;
}

export interface RollbackSerialPlan {
  readonly brokenLive: number;
  readonly pkgOriginal: number | null;
  readonly rollbackNext: number;
}

export interface RollbackPlan {
  readonly mode: RollbackMode;
  readonly incident: string;
  readonly brokenTag: string;
  readonly brokenVersion: string;
  readonly targetTag: string | null;
  readonly targetVersion: string | null;
  readonly stableHoldCommand: string;
  readonly expectedConfirmation: string;
  readonly updaterSerial: RollbackSerialPlan;
  readonly pkgVerifiedAssetCount: number;
  readonly mldsa65ContinuityVerified: boolean;
  readonly signedDesktopFeedJson: string | null;
  readonly hostFeedBytes: Uint8Array | null;
  readonly installerShBytes: Uint8Array | null;
  readonly installerPs1Bytes: Uint8Array | null;
  readonly brokenReleaseWarningBody: string;
  readonly pkgReleaseBody: string | null;
  readonly downgradeNote: string;
  readonly steps: readonly RollbackStep[];
}

export interface RollbackExecutionResult {
  readonly plan: RollbackPlan;
  readonly executed: boolean;
}

const REPO_RE = /^[\w.-]+\/[\w.-]+$/;
const STABLE_TAG_RE = /^goat2-v((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))$/;
const TITLE_SHORT_SHA_RE = /\(([0-9a-f]{12})\)\s*$/;

function verifyPreSignedRollbackFeed(input: {
  readonly rawJson: string;
  readonly expectedUnsigned: UpdateFeedManifest;
  readonly brokenLiveSerial: number;
  readonly nowMs: number;
  readonly trustedPublicKeyPem: string;
}): string {
  const candidate = JSON.parse(input.rawJson) as UpdateFeedManifest;
  const trustedPub = normalizeEd25519PublicKeyPem(input.trustedPublicKeyPem);
  if (
    !candidate.manifestSignature ||
    !verifyEd25519Base64(canonicalDesktopFeedPayload(candidate as unknown as Record<string, unknown>), candidate.manifestSignature, trustedPub)
  ) {
    throw new RollbackError("Pre-signed rollback desktop feed failed Ed25519 verification against trusted public key.");
  }
  if (candidate.version !== input.expectedUnsigned.version || candidate.channel !== "latest") {
    throw new RollbackError("Pre-signed rollback desktop feed version/channel mismatch.");
  }
  if ("rollout" in candidate) throw new RollbackError("Pre-signed rollback desktop feed carries a rollout window: a rollback reaches every machine at once.");
  const candExpires = candidate.expiresAt ? Date.parse(candidate.expiresAt) : Number.NaN;
  if (!Number.isFinite(candExpires) || candExpires <= input.nowMs || candExpires > input.nowMs + MAX_DESKTOP_FEED_LIFETIME_MS) {
    throw new RollbackError("Pre-signed rollback desktop feed has missing, expired, or excessive expiresAt.");
  }
  if (
    typeof candidate.serial !== "number" ||
    !Number.isSafeInteger(candidate.serial) ||
    candidate.serial <= 0 ||
    candidate.serial <= input.brokenLiveSerial
  ) {
    throw new RollbackError("Pre-signed rollback desktop feed carries a non-monotonic serial.");
  }
  if (JSON.stringify(candidate.platforms) !== JSON.stringify(input.expectedUnsigned.platforms)) {
    throw new RollbackError("Pre-signed rollback desktop feed platforms do not match expected rollback target.");
  }
  return input.rawJson;
}

const DOWNGRADE_CAVEAT =
  "Note: Desktop (allowDowngrade=false) and Rust Host (refuse_rollback) prevent silent automatic downgrades. " +
  "This rollback immediately protects all not-yet-upgraded users and fresh installs without breaking updater feed serials; " +
  "clients already on the broken version should either reinstall PKG (or run `goat2-host update --version <pkg> --allow-downgrade`) " +
  "or move forward to a patched hotfix release promoted with --hotfix-override.";

function parseStableTag(tag: string, label: string): string {
  const match = STABLE_TAG_RE.exec(tag);
  if (!match?.[1]) {
    throw new RollbackError(`Invalid ${label} "${tag}" (expected stable tag goat2-v<X.Y.Z>).`);
  }
  return match[1];
}

export function expectedConfirmationToken(
  mode: RollbackMode,
  brokenTag: string,
  targetTag?: string,
): string {
  return mode === "freeze-only" ? `${brokenTag}-freeze-only` : `${brokenTag}-to-${targetTag ?? ""}`;
}

function buildWarningBanner(input: {
  readonly incident: string;
  readonly brokenTag: string;
  readonly targetTag: string | null;
  readonly existingBody: string;
}): string {
  const targetLine = input.targetTag
    ? `Stable feeds and latest pointer have been rolled back to \`${input.targetTag}\`.`
    : "Stable feeds have been frozen with an empty-platforms hold manifest while a hotfix is prepared.";
  const banner = [
    `> **EMERGENCY ROLLBACK NOTICE (${input.incident})**`,
    `> \`${input.brokenTag}\` has been demoted from Stable. ${targetLine}`,
    `> \`GOAT2_STABLE_HOLD=true\` is active.`,
    "",
  ].join("\n");
  if (input.existingBody.startsWith(`> **EMERGENCY ROLLBACK NOTICE (${input.incident})**`)) {
    return input.existingBody;
  }
  return `${banner}${input.existingBody}`;
}

export async function planStableRollback(
  input: RollbackInput,
  ports: RollbackPorts,
): Promise<RollbackPlan> {
  if (!REPO_RE.test(input.repo)) throw new RollbackError("--repo must be owner/repository.");
  if (!REPO_RE.test(input.releasesRepo)) throw new RollbackError("--releases-repo must be owner/repository.");
  const incident = input.incident.trim();
  if (incident.length === 0) throw new RollbackError("--incident is required for auditability.");

  const brokenVersion = parseStableTag(input.brokenTag, "--broken-tag");
  let targetVersion: string | null = null;
  if (input.mode === "rollback") {
    if (!input.targetTag) throw new RollbackError("--target-tag is required when --mode is rollback.");
    targetVersion = parseStableTag(input.targetTag, "--target-tag");
    if (compareSemverVersions(targetVersion, brokenVersion) >= 0) {
      throw new RollbackError(
        `Target prior-known-good version (${targetVersion}) must be strictly older than broken version (${brokenVersion}).`,
      );
    }
  } else if (input.targetTag !== undefined) {
    throw new RollbackError("--target-tag must not be passed when --mode is freeze-only.");
  }

  const now = ports.nowUtc ? ports.nowUtc() : new Date();
  const nowIso = now.toISOString();

  const brokenRelease = await ports.getReleaseByTag(input.brokenTag);
  if (!brokenRelease) throw new RollbackError(`Broken release "${input.brokenTag}" was not found.`);
  if (brokenRelease.draft) throw new RollbackError(`Broken release "${input.brokenTag}" is still a draft.`);

  const brokenHasMldsa65 = brokenRelease.assets.some((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE);
  const liveLatestJson = await ports.getLiveFeedJson("feeds/latest.json");
  const liveSerial = parseFeedSerialFromJson(liveLatestJson);
  let brokenAssetSerial: number | null = null;
  if (brokenRelease.assets.some((a) => a.name === "latest.json")) {
    const brokenFeedBytes = await ports.downloadReleaseAsset(brokenRelease.id, "latest.json");
    brokenAssetSerial = parseFeedSerialFromJson(Buffer.from(brokenFeedBytes).toString("utf8"));
  }
  const brokenLiveSerial = Math.max(
    liveSerial ?? 0,
    brokenAssetSerial ?? 0,
    desktopFeedSerial(brokenRelease.publishedAt ?? nowIso),
  );

  const stableHoldCommand = `gh variable set GOAT2_STABLE_HOLD --repo ${input.repo} --body true`;
  const expectedConfirmation = expectedConfirmationToken(input.mode, input.brokenTag, input.targetTag);
  const brokenReleaseWarningBody = buildWarningBanner({
    incident,
    brokenTag: input.brokenTag,
    targetTag: input.mode === "rollback" ? (input.targetTag ?? null) : null,
    existingBody: brokenRelease.body ?? "",
  });

  if (input.mode === "freeze-only") {
    const rollbackNext = Math.max(brokenLiveSerial + 1, desktopFeedSerial(nowIso));
    const unsignedHoldFeed: UpdateFeedManifest = {
      version: brokenVersion,
      releaseDate: nowIso,
      releaseName: `GOAT 2 Stable Hold (${incident})`,
      releaseNotes: `Stable channel frozen due to ${incident}; awaiting forward hotfix.`,
      platforms: {},
      channel: "latest",
      serial: rollbackNext,
      expiresAt: desktopFeedExpiresAt(nowIso),
    };
    const signedDesktopFeedJson = input.signingPrivateKeyPem
      ? `${JSON.stringify(signDesktopFeed(unsignedHoldFeed, input.signingPrivateKeyPem, [input.trustedPublicKeyPem]), null, 2)}\n`
      : input.preSignedFeedJson !== undefined
        ? verifyPreSignedRollbackFeed({
            rawJson: input.preSignedFeedJson,
            expectedUnsigned: unsignedHoldFeed,
            brokenLiveSerial,
            nowMs: now.getTime(),
            trustedPublicKeyPem: input.trustedPublicKeyPem,
          })
        : null;

    return {
      mode: "freeze-only",
      incident,
      brokenTag: input.brokenTag,
      brokenVersion,
      targetTag: null,
      targetVersion: null,
      stableHoldCommand,
      expectedConfirmation,
      updaterSerial: { brokenLive: brokenLiveSerial, pkgOriginal: null, rollbackNext },
      pkgVerifiedAssetCount: 0,
      mldsa65ContinuityVerified: true,
      signedDesktopFeedJson,
      hostFeedBytes: null,
      installerShBytes: null,
      installerPs1Bytes: null,
      brokenReleaseWarningBody,
      pkgReleaseBody: null,
      downgradeNote: DOWNGRADE_CAVEAT,
      steps: buildT75mSteps({
        mode: "freeze-only",
        incident,
        brokenTag: input.brokenTag,
        targetTag: null,
        stableHoldCommand,
        rollbackSerial: rollbackNext,
        releasesRepo: input.releasesRepo,
      }),
    };
  }

  // Full rollback mode: inspect & cryptographically re-verify PKG release.
  const targetTag = input.targetTag as string;
  const pkgVersion = targetVersion as string;
  const pkgRelease = await ports.getReleaseByTag(targetTag);
  if (!pkgRelease) throw new RollbackError(`Prior-known-good release "${targetTag}" was not found.`);
  if (pkgRelease.draft) throw new RollbackError(`Prior-known-good release "${targetTag}" is a draft.`);
  if (pkgRelease.prerelease) {
    throw new RollbackError(`Prior-known-good release "${targetTag}" is a prerelease; Stable rollback requires a published Stable PKG.`);
  }

  const { files: pkgFiles, patchDigests } = await downloadReleaseFiles(
    pkgRelease.assets.map((asset) => asset.name),
    (name) => ports.downloadReleaseAsset(pkgRelease.id, name),
  );

  const pkgHasMldsa65 = pkgFiles.has(SHA256SUMS_MLDSA65_SIG_FILE);
  if (brokenHasMldsa65 && !pkgHasMldsa65) {
    throw new RollbackError(
      `Refusing rollback to ${targetTag}: broken release ${input.brokenTag} shipped ${SHA256SUMS_MLDSA65_SIG_FILE}, so rolling back to an Ed25519-only PKG would strand Stable hosts enforcing ML-DSA-65.`,
    );
  }

  const pkgShortSha = TITLE_SHORT_SHA_RE.exec(pkgRelease.name)?.[1];
  if (!pkgShortSha) {
    throw new RollbackError(`Could not extract 12-char commit SHA from PKG release title "${pkgRelease.name}".`);
  }
  const pkgManifestBytes = pkgFiles.get(`goat2-release-manifest-stable-${pkgVersion}-${pkgShortSha}.json`);
  if (!pkgManifestBytes) {
    throw new RollbackError(`PKG release "${targetTag}" is missing its release manifest JSON.`);
  }
  const pkgManifest = JSON.parse(Buffer.from(pkgManifestBytes).toString("utf8")) as ReleaseManifest;

  const verifiedPkg = verifyNoRebuildArtifacts({
    sourceTag: targetTag,
    expectedSha: pkgManifest.commit,
    expectedChannel: "stable",
    expectedVersion: pkgVersion,
    files: pkgFiles,
    patchDigests,
    trustedPublicKeyPem: input.trustedPublicKeyPem,
    trustedMldsa65PublicKeyPem: input.trustedMldsa65PublicKeyPem,
    requireMldsa65: brokenHasMldsa65,
    nowMs: now.getTime(),
  });

  const pkgOriginalSerial = verifiedPkg.desktopFeed.serial ?? null;
  const rollbackNext = Math.max(
    brokenLiveSerial + 1,
    (pkgOriginalSerial ?? 0) + 1,
    desktopFeedSerial(nowIso),
  );
  if (rollbackNext <= brokenLiveSerial) {
    throw new RollbackError(
      `Computed rollback serial ${rollbackNext} is not strictly greater than broken live serial ${brokenLiveSerial}.`,
    );
  }

  // Construct fresh rollback Desktop feed pointing at immutable PKG artifacts with strictly monotonic serial.
  const unsignedRollbackFeed: UpdateFeedManifest = {
    version: verifiedPkg.desktopFeed.version,
    releaseDate: verifiedPkg.desktopFeed.releaseDate,
    releaseName: verifiedPkg.desktopFeed.releaseName,
    releaseNotes: `${verifiedPkg.desktopFeed.releaseNotes} [Rollback ${incident} from ${input.brokenTag}]`,
    platforms: verifiedPkg.desktopFeed.platforms,
    channel: "latest",
    serial: rollbackNext,
    expiresAt: desktopFeedExpiresAt(nowIso),
    ...(verifiedPkg.desktopFeed.minOs !== undefined ? { minOs: verifiedPkg.desktopFeed.minOs } : {}),
    ...(verifiedPkg.desktopFeed.minimumSystemVersion !== undefined
      ? { minimumSystemVersion: verifiedPkg.desktopFeed.minimumSystemVersion }
      : {}),
  };
  const signedDesktopFeedJson = input.signingPrivateKeyPem
    ? `${JSON.stringify(signDesktopFeed(unsignedRollbackFeed, input.signingPrivateKeyPem, [input.trustedPublicKeyPem]), null, 2)}\n`
    : input.preSignedFeedJson !== undefined
      ? verifyPreSignedRollbackFeed({
          rawJson: input.preSignedFeedJson,
          expectedUnsigned: unsignedRollbackFeed,
          brokenLiveSerial,
          nowMs: now.getTime(),
          trustedPublicKeyPem: input.trustedPublicKeyPem,
        })
      : null;

  const installerShBytes = pkgFiles.get("install-goat2-server.sh");
  const installerPs1Bytes = pkgFiles.get("install-goat2-server.ps1");
  if (!installerShBytes || !installerPs1Bytes) {
    throw new RollbackError(`PKG release "${targetTag}" is missing install-goat2-server.{sh,ps1}.`);
  }

  return {
    mode: "rollback",
    incident,
    brokenTag: input.brokenTag,
    brokenVersion,
    targetTag,
    targetVersion: pkgVersion,
    stableHoldCommand,
    expectedConfirmation,
    updaterSerial: {
      brokenLive: brokenLiveSerial,
      pkgOriginal: pkgOriginalSerial,
      rollbackNext,
    },
    pkgVerifiedAssetCount: verifiedPkg.verifiedCount,
    mldsa65ContinuityVerified: !brokenHasMldsa65 || verifiedPkg.hasMldsa65Signature,
    signedDesktopFeedJson,
    hostFeedBytes: verifiedPkg.hostFeedBytes,
    installerShBytes,
    installerPs1Bytes,
    brokenReleaseWarningBody,
    pkgReleaseBody: pkgRelease.body ?? "",
    downgradeNote: DOWNGRADE_CAVEAT,
    steps: buildT75mSteps({
      mode: "rollback",
      incident,
      brokenTag: input.brokenTag,
      targetTag,
      stableHoldCommand,
      rollbackSerial: rollbackNext,
      releasesRepo: input.releasesRepo,
    }),
  };
}

function buildT75mSteps(input: {
  readonly mode: RollbackMode;
  readonly incident: string;
  readonly brokenTag: string;
  readonly targetTag: string | null;
  readonly stableHoldCommand: string;
  readonly rollbackSerial: number;
  readonly releasesRepo: string;
}): readonly RollbackStep[] {
  return [
    {
      phase: "T+0..T+5m",
      action: "Engage GOAT2_STABLE_HOLD=true immediately to freeze all forward Stable promotions.",
      command: input.stableHoldCommand,
    },
    {
      phase: "T+5..T+15m",
      action:
        input.mode === "rollback"
          ? `Re-verify PKG ${input.targetTag} SHA256SUMS, Ed25519 + ML-DSA-65 signatures, and all 5-platform binary digests.`
          : `Confirm freeze-only hold scope for first-ever Stable ${input.brokenTag} and prepare empty-platforms monotonic hold feed.`,
    },
    {
      phase: "T+15..T+30m",
      action:
        input.mode === "rollback"
          ? `Demote ${input.brokenTag} (prerelease=true, make_latest=false) and promote PKG ${input.targetTag} (make_latest=true) on ${input.releasesRepo}.`
          : `Demote ${input.brokenTag} (prerelease=true, make_latest=false) with ${input.incident} warning banner on ${input.releasesRepo}.`,
    },
    {
      phase: "T+30..T+45m",
      action:
        input.mode === "rollback"
          ? `Sync freshly Ed25519-signed feeds/latest.json (monotonic serial=${input.rollbackSerial}), verbatim PKG feeds/host-latest.json, latest, and install-goat2-server.{sh,ps1} to ${input.releasesRepo} main.`
          : `Sync freshly Ed25519-signed empty-platforms hold feeds/latest.json (monotonic serial=${input.rollbackSerial}) to ${input.releasesRepo} main.`,
    },
    {
      phase: "T+45..T+60m",
      action:
        `Open release-blocker issue for ${input.incident}, verify live feeds/latest.json signature & serial=${input.rollbackSerial}, and verify /releases/latest download endpoint.`,
    },
    {
      phase: "T+60..T+75m",
      action:
        "Publish incident update for already-upgraded users (manual PKG reinstall / --allow-downgrade) and start forward hotfix patch promoted with --hotfix-override.",
    },
  ];
}

export async function executeStableRollback(
  input: RollbackInput,
  ports: RollbackPorts,
): Promise<RollbackExecutionResult> {
  const plan = await planStableRollback(input, ports);
  if (!input.execute) return { plan, executed: false };
  if (input.confirmRollback !== plan.expectedConfirmation) {
    throw new RollbackError(
      `--execute requires exact --confirm-rollback "${plan.expectedConfirmation}" (got "${input.confirmRollback ?? ""}").`,
    );
  }
  if (plan.signedDesktopFeedJson === null) {
    throw new RollbackError(
      "Ed25519 signing private key is required to sign the monotonic rollback desktop feed during --execute.",
    );
  }

  // 1. Freeze forward Stable promotions FIRST (fail-closed if hold cannot be engaged).
  await ports.setStableHoldTrue();

  // 2. Demote broken release (never delete tag/assets for forensic integrity).
  await ports.patchRelease({
    tag: plan.brokenTag,
    prerelease: true,
    makeLatest: "false",
    body: plan.brokenReleaseWarningBody,
  });

  if (plan.mode === "freeze-only") {
    await ports.syncRepoFile(
      "feeds/latest.json",
      Buffer.from(plan.signedDesktopFeedJson, "utf8"),
      plan.brokenTag,
    );
    if (!ports.deleteRepoFile) {
      throw new RollbackError("deleteRepoFile port is required in freeze-only mode to neutralize feeds/host-latest.json and latest.");
    }
    await ports.deleteRepoFile("feeds/host-latest.json", plan.brokenTag);
    await ports.deleteRepoFile("latest", plan.brokenTag);
    return { plan, executed: true };
  }

  // 3. Re-point GitHub Releases /releases/latest to PKG so host updater & download site serve PKG immediately.
  const targetTag = plan.targetTag as string;
  await ports.patchRelease({
    tag: targetTag,
    prerelease: false,
    makeLatest: "true",
    body: plan.pkgReleaseBody ?? "",
  });

  // 4. Sync freshly signed monotonic desktop feed + verbatim PKG host feed/installers/pointer to main.
  await ports.syncRepoFile("feeds/latest.json", Buffer.from(plan.signedDesktopFeedJson, "utf8"), targetTag);
  if (plan.hostFeedBytes) await ports.syncRepoFile("feeds/host-latest.json", plan.hostFeedBytes, targetTag);
  if (plan.installerShBytes) await ports.syncRepoFile("install-goat2-server.sh", plan.installerShBytes, targetTag);
  if (plan.installerPs1Bytes) await ports.syncRepoFile("install-goat2-server.ps1", plan.installerPs1Bytes, targetTag);
  await ports.syncRepoFile("latest", Buffer.from(`${targetTag}\n`, "utf8"), targetTag);

  return { plan, executed: true };
}

export interface ParsedRollbackCliArgs {
  readonly mode: RollbackMode;
  readonly incident: string;
  readonly brokenTag: string;
  readonly targetTag?: string;
  readonly repo: string;
  readonly releasesRepo: string;
  readonly trustedPublicKeyFile: string;
  readonly trustedMldsa65PublicKeyFile?: string;
  readonly signingKeyEnv: string;
  readonly outFeedFile?: string;
  readonly signedFeedFile?: string;
  readonly confirmRollback?: string;
  readonly execute: boolean;
  readonly json: boolean;
}

export function parseRollbackCliArgs(argv: readonly string[]): ParsedRollbackCliArgs {
  let mode: RollbackMode = "rollback";
  let incident = "";
  let brokenTag = "";
  let targetTag: string | undefined;
  let repo = DEFAULT_SOURCE_REPO;
  let releasesRepo = DEFAULT_RELEASES_REPO;
  let trustedPublicKeyFile = "";
  let trustedMldsa65PublicKeyFile: string | undefined;
  let signingKeyEnv = "GOAT2_RELEASE_ED25519_PRIVATE_KEY";
  let outFeedFile: string | undefined;
  let signedFeedFile: string | undefined;
  let confirmRollback: string | undefined;
  let execute = false;
  let json = false;

  const take = (flag: string, idx: number): string => {
    const val = argv[idx + 1];
    if (val === undefined || val.startsWith("--")) throw new RollbackError(`${flag} requires a value.`);
    return val;
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--mode") {
      const val = take(arg, i);
      if (val !== "rollback" && val !== "freeze-only") throw new RollbackError(`Invalid --mode: "${val}".`);
      mode = val;
      i += 1;
    } else if (arg === "--incident") { incident = take(arg, i); i += 1; }
    else if (arg === "--broken-tag") { brokenTag = take(arg, i); i += 1; }
    else if (arg === "--target-tag") { targetTag = take(arg, i); i += 1; }
    else if (arg === "--repo") { repo = take(arg, i); i += 1; }
    else if (arg === "--releases-repo") { releasesRepo = take(arg, i); i += 1; }
    else if (arg === "--trusted-public-key-file") { trustedPublicKeyFile = take(arg, i); i += 1; }
    else if (arg === "--trusted-mldsa65-public-key-file") { trustedMldsa65PublicKeyFile = take(arg, i); i += 1; }
    else if (arg === "--signing-key-env") { signingKeyEnv = take(arg, i); i += 1; }
    else if (arg === "--out-feed") { outFeedFile = take(arg, i); i += 1; }
    else if (arg === "--signed-feed-file") { signedFeedFile = take(arg, i); i += 1; }
    else if (arg === "--confirm-rollback") { confirmRollback = take(arg, i); i += 1; }
    else if (arg === "--execute") { execute = true; }
    else if (arg === "--dry-run") { execute = false; }
    else if (arg === "--json") { json = true; }
    else throw new RollbackError(`Unknown argument: ${String(arg)}`);
  }

  if (!incident.trim()) throw new RollbackError("--incident is required.");
  if (!brokenTag) throw new RollbackError("--broken-tag is required.");
  if (mode === "rollback" && !targetTag) throw new RollbackError("--target-tag is required in rollback mode.");
  if (mode === "freeze-only" && targetTag !== undefined) {
    throw new RollbackError("--target-tag cannot be combined with --mode freeze-only.");
  }
  if (!trustedPublicKeyFile) throw new RollbackError("--trusted-public-key-file is required.");

  return {
    mode,
    incident,
    brokenTag,
    ...(targetTag !== undefined ? { targetTag } : {}),
    repo,
    releasesRepo,
    trustedPublicKeyFile,
    ...(trustedMldsa65PublicKeyFile !== undefined ? { trustedMldsa65PublicKeyFile } : {}),
    signingKeyEnv,
    ...(outFeedFile !== undefined ? { outFeedFile } : {}),
    ...(signedFeedFile !== undefined ? { signedFeedFile } : {}),
    ...(confirmRollback !== undefined ? { confirmRollback } : {}),
    execute,
    json,
  };
}

function ghApi(endpoint: string, allowNotFound = false): unknown {
  const res = NodeChildProcess.spawnSync("gh", ["api", endpoint], { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
  if (res.error) throw new RollbackError(`Failed to run gh api: ${res.error.message}`);
  if (res.status !== 0) {
    const stderr = (res.stderr ?? "").trim();
    if (allowNotFound && /\b404\b|Not Found/i.test(stderr)) return null;
    throw new RollbackError(`gh api ${endpoint} failed (exit ${res.status}): ${stderr}`);
  }
  return JSON.parse(res.stdout || "null") as unknown;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function toReleaseRecord(raw: unknown): RemoteReleaseRecord {
  if (!isRecord(raw) || typeof raw.id !== "number" || typeof raw.tag_name !== "string") {
    throw new RollbackError("Malformed GitHub release payload.");
  }
  const assets: RemoteReleaseAssetInfo[] = [];
  if (Array.isArray(raw.assets)) {
    for (const a of raw.assets) {
      if (isRecord(a) && typeof a.id === "number" && typeof a.name === "string" && typeof a.size === "number") {
        assets.push({ id: a.id, name: a.name, size: a.size });
      }
    }
  }
  return {
    id: raw.id,
    tagName: raw.tag_name,
    name: typeof raw.name === "string" ? raw.name : "",
    body: typeof raw.body === "string" ? raw.body : "",
    draft: Boolean(raw.draft),
    prerelease: Boolean(raw.prerelease),
    publishedAt: typeof raw.published_at === "string" ? raw.published_at : null,
    assets,
  };
}

export function createLiveRollbackPorts(input: {
  readonly repo: string;
  readonly releasesRepo: string;
  readonly releasesToken?: string;
}): RollbackPorts {
  const releasesClient = input.releasesToken
    ? createGitHubReleasesClient(input.releasesRepo, { token: input.releasesToken })
    : null;
  const assetCache = new Map<number, readonly RemoteReleaseAssetInfo[]>();
  const getCachedAssets = (releaseId: number): readonly RemoteReleaseAssetInfo[] => {
    const cached = assetCache.get(releaseId);
    if (cached) return cached;
    const rel = toReleaseRecord(ghApi(`repos/${input.releasesRepo}/releases/${releaseId}`));
    assetCache.set(releaseId, rel.assets);
    return rel.assets;
  };
  return {
    getReleaseByTag: async (tag) => {
      const raw = ghApi(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`, true);
      if (raw === null) return null;
      const mapped = toReleaseRecord(raw);
      assetCache.set(mapped.id, mapped.assets);
      return mapped;
    },
    downloadReleaseAsset: async (releaseId, assetName) => {
      const asset = getCachedAssets(releaseId).find((a) => a.name === assetName);
      if (!asset) throw new RollbackError(`Asset "${assetName}" not found on release ${releaseId}.`);
      if (releasesClient) return releasesClient.downloadAsset(asset.id);
      const token = NodeProcess.env.GH_TOKEN?.trim() || NodeProcess.env.GITHUB_TOKEN?.trim() || "";
      const headers: Record<string, string> = { Accept: "application/octet-stream", "User-Agent": "goat2-rollback-stable" };
      if (token.length > 0) headers.Authorization = `Bearer ${token}`;
      const res = await fetch(`https://api.github.com/repos/${input.releasesRepo}/releases/assets/${asset.id}`, { headers });
      if (!res.ok) throw new RollbackError(`Failed to download "${assetName}" (HTTP ${res.status}).`);
      return new Uint8Array(await res.arrayBuffer());
    },
    getLiveFeedJson: async (repoPath) => {
      const raw = ghApi(
        `repos/${input.releasesRepo}/contents/${repoPath.split("/").map(encodeURIComponent).join("/")}?ref=main`,
        true,
      );
      if (raw === null) return null;
      if (!isRecord(raw) || typeof raw.content !== "string") {
        throw new RollbackError(`Malformed GitHub contents payload while reading ${repoPath}.`);
      }
      return Buffer.from(raw.content.replace(/\s+/g, ""), "base64").toString("utf8");
    },
    setStableHoldTrue: async () => {
      if (NodeProcess.env.GITHUB_ACTIONS === "true") {
        if (!isStableHoldActive(NodeProcess.env.GOAT2_STABLE_HOLD)) {
          throw new RollbackError(
            "In GitHub Actions, set repository variable GOAT2_STABLE_HOLD=true on goat-si/goat (T+0..T+5m) before running execute_rollback.",
          );
        }
        return;
      }
      const res = NodeChildProcess.spawnSync(
        "gh",
        ["variable", "set", "GOAT2_STABLE_HOLD", "--repo", input.repo, "--body", "true"],
        { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
      );
      if (res.status !== 0) {
        throw new RollbackError(`Failed to set GOAT2_STABLE_HOLD=true: ${(res.stderr ?? "").trim()}`);
      }
    },
    patchRelease: async ({ tag, prerelease, makeLatest, body }) => {
      if (makeLatest === "false" && !prerelease) {
        throw new RollbackError("Cannot clear make_latest on a non-prerelease release without demoting it.");
      }
      if (!releasesClient) throw new RollbackError("GOAT_RELEASES_TOKEN is required to patch GitHub releases.");
      const rel = toReleaseRecord(ghApi(`repos/${input.releasesRepo}/releases/tags/${encodeURIComponent(tag)}`));
      await releasesClient.publishDraft({ id: rel.id, tag: rel.tagName, prerelease, makeLatest, name: rel.name, body });
    },
    syncRepoFile: async (repoPath, bytes, tag) => {
      if (!releasesClient) throw new RollbackError("GOAT_RELEASES_TOKEN is required to sync channel feeds.");
      const existing = await releasesClient.getContents(repoPath);
      await releasesClient.putContents(repoPath, bytes, tag, existing?.sha);
    },
    deleteRepoFile: async (repoPath, tag) => {
      if (!releasesClient || !releasesClient.deleteContents) {
        throw new RollbackError("GOAT_RELEASES_TOKEN is required to neutralize live host feeds.");
      }
      const existing = await releasesClient.getContents(repoPath);
      if (existing) await releasesClient.deleteContents(repoPath, tag, existing.sha);
    },
  };
}

export function formatRollbackSummary(result: RollbackExecutionResult): string {
  const { plan } = result;
  const lines = [
    `T+75m Emergency Rollback Plan (${result.executed ? "EXECUTED" : "DRY-RUN"})`,
    `  mode:              ${plan.mode}`,
    `  incident:          ${plan.incident}`,
    `  broken_tag:        ${plan.brokenTag}`,
    `  target_pkg_tag:    ${plan.targetTag ?? "none (freeze-only)"}`,
    `  stable_hold_cmd:   ${plan.stableHoldCommand}`,
    `  updater_serial:    broken=${plan.updaterSerial.brokenLive} -> rollback=${plan.updaterSerial.rollbackNext}`,
    `  pkg_assets_ok:     ${plan.pkgVerifiedAssetCount} (mldsa65_continuity=${String(plan.mldsa65ContinuityVerified)})`,
    `  downgrade_caveat:  ${plan.downgradeNote}`,
    `  confirm_token:     ${plan.expectedConfirmation}`,
    `  steps:`,
    ...plan.steps.map((s) => `    [${s.phase}] ${s.action}${s.command ? ` (${s.command})` : ""}`),
  ];
  return `${lines.join("\n")}\n`;
}

async function runCli(): Promise<void> {
  const cli = parseRollbackCliArgs(NodeProcess.argv.slice(2));
  const trustedPublicKeyPem = NodeFS.readFileSync(cli.trustedPublicKeyFile, "utf8");
  const trustedMldsa65PublicKeyPem = cli.trustedMldsa65PublicKeyFile
    ? NodeFS.readFileSync(cli.trustedMldsa65PublicKeyFile, "utf8")
    : undefined;
  const signingPrivateKeyPem = NodeProcess.env[cli.signingKeyEnv]?.trim() || undefined;
  const preSignedFeedJson = cli.signedFeedFile ? NodeFS.readFileSync(cli.signedFeedFile, "utf8") : undefined;
  const ports = createLiveRollbackPorts({
    repo: cli.repo,
    releasesRepo: cli.releasesRepo,
    releasesToken: NodeProcess.env.GOAT_RELEASES_TOKEN?.trim() || undefined,
  });
  const result = await executeStableRollback(
    {
      mode: cli.mode,
      incident: cli.incident,
      brokenTag: cli.brokenTag,
      targetTag: cli.targetTag,
      repo: cli.repo,
      releasesRepo: cli.releasesRepo,
      trustedPublicKeyPem,
      trustedMldsa65PublicKeyPem,
      signingPrivateKeyPem,
      preSignedFeedJson,
      confirmRollback: cli.confirmRollback,
      execute: cli.execute,
    },
    ports,
  );
  if (cli.outFeedFile) {
    if (result.plan.signedDesktopFeedJson === null) {
      throw new RollbackError("--out-feed requires a signed rollback feed (set signing key env).");
    }
    NodeFS.writeFileSync(cli.outFeedFile, result.plan.signedDesktopFeedJson, "utf8");
  }
  if (cli.json) {
    NodeProcess.stdout.write(
      `${JSON.stringify(
        {
          executed: result.executed,
          mode: result.plan.mode,
          incident: result.plan.incident,
          brokenTag: result.plan.brokenTag,
          targetTag: result.plan.targetTag,
          updaterSerial: result.plan.updaterSerial,
          pkgVerifiedAssetCount: result.plan.pkgVerifiedAssetCount,
          mldsa65ContinuityVerified: result.plan.mldsa65ContinuityVerified,
          expectedConfirmation: result.plan.expectedConfirmation,
          steps: result.plan.steps,
        },
        null,
        2,
      )}\n`,
    );
  } else {
    NodeProcess.stdout.write(formatRollbackSummary(result));
  }
}

if (import.meta.main) {
  runCli().catch((error: unknown) => {
    const message = error instanceof Error ? error.message : String(error);
    NodeProcess.stderr.write(`rollback-stable: ${message}\n`);
    NodeProcess.exit(1);
  });
}
