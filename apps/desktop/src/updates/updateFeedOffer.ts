// Pure parsing of an update feed manifest into the offer the adapter downloads (split out of
// ElectronUpdaterAdapter.ts, which keeps the network, cache and install steps).
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { resolveOfferMinOs } from "./minOs.ts";
import { parseSemver } from "@goat2/client/semver";
import { parseFeedRollout, type FeedRollout } from "./updateRollout.ts";
import {
  assertManifestArtifactVersionConsistency, assertManifestChannelConsistency, parseSha512Hex, parseSignatureBytes,
  resolveArtifactFileName, validateFeedUrl, type ValidateFeedUrlOptions,
} from "./updateIntegrity.ts";
import type { UpdateInfo } from "./UpdaterPort.ts";
import { parseDeltaFromManifest, type DeltaOffer } from "./legacyDeltaG2d1.ts";

export interface PendingOffer {
  readonly version: string;
  readonly channel: string;
  readonly downgradeAuthorized: boolean;
  readonly urlPolicy: ValidateFeedUrlOptions;
  readonly artifactUrl: string;
  readonly sha256: string | null;
  readonly sha512Hex: string | null;
  readonly signature: Buffer | null;
  readonly signatureAlgorithm: string | null;
  readonly expectedSize: number;
  readonly targetFileName: string;
  readonly minOs: string | null;
  /** The window in which machines take this version one after another; null offers it to all at once. */
  readonly rollout: FeedRollout | null;
  readonly info: UpdateInfo;
  readonly delta?: DeltaOffer;
}

const SAFE_CHANNEL_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/iu;
const SHA256_HEX_RE = /^[0-9a-f]{64}$/iu;

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function resolvePlatformArtifact(
  manifest: Record<string, unknown>,
  platform: NodeJS.Platform,
  arch: string,
): Record<string, unknown> {
  const platforms = manifest["platforms"];
  if (platforms !== undefined) {
    if (!isRecord(platforms)) {
      throw new UpdateDiagnostic("updateDiagnostic07");
    }
    const exact = platforms[`${platform}-${arch}`];
    if (isRecord(exact)) return exact;
    const byPlatform = platforms[platform];
    if (isRecord(byPlatform)) return byPlatform;
    if (manifest["url"] === undefined) {
      throw new UpdateDiagnostic("updateDiagnostic08", { v1: String(platform), v2: String(arch) });
    }
  }
  return manifest;
}

export function parseOfferFromManifest(
  rawManifest: unknown,
  manifestUrl: URL,
  platform: NodeJS.Platform,
  arch: string,
  urlPolicy: ValidateFeedUrlOptions,
  activeChannel: string,
  allowPrerelease: boolean,
): PendingOffer {
  if (!isRecord(rawManifest)) {
    throw new UpdateDiagnostic("updateDiagnostic09");
  }
  const version = rawManifest["version"];
  if (
    typeof version !== "string" ||
    version.trim().length === 0 ||
    version.includes("/") ||
    version.includes("\\") ||
    version.includes("..") ||
    version.includes("\0") ||
    parseSemver(version) === null
  ) {
    throw new UpdateDiagnostic("updateDiagnostic10");
  }

  const artifact = resolvePlatformArtifact(rawManifest, platform, arch);
  const rawArtifactUrl = artifact["url"];
  if (typeof rawArtifactUrl !== "string" || rawArtifactUrl.trim().length === 0) {
    throw new UpdateDiagnostic("updateDiagnostic11");
  }
  let resolvedArtifactUrl: URL;
  try {
    resolvedArtifactUrl = validateFeedUrl(new URL(rawArtifactUrl, manifestUrl).toString(), urlPolicy);
  } catch (error) {
    if (error instanceof Error) throw error;
    throw new UpdateDiagnostic("updateArtifactUrlInvalid");
  }

  const rawSha256 = artifact["sha256"];
  let sha256: string | null = null;
  if (rawSha256 !== undefined) {
    if (typeof rawSha256 !== "string" || !SHA256_HEX_RE.test(rawSha256)) {
      throw new UpdateDiagnostic("updateDiagnostic12");
    }
    sha256 = rawSha256.toLowerCase();
  }
  const sha512Hex = parseSha512Hex(artifact["sha512"]);
  if (sha256 === null && sha512Hex === null) {
    throw new UpdateDiagnostic("updateDiagnostic13");
  }

  const signature = parseSignatureBytes(artifact["signature"] ?? rawManifest["signature"]);
  const rawSigAlg = artifact["signatureAlgorithm"] ?? rawManifest["signatureAlgorithm"];
  const signatureAlgorithm = typeof rawSigAlg === "string" && rawSigAlg.trim().length > 0 ? rawSigAlg.trim() : null;

  const rawSize = artifact["size"];
  if (typeof rawSize !== "number" || !Number.isSafeInteger(rawSize) || rawSize <= 0) {
    throw new UpdateDiagnostic("updateDiagnostic14");
  }
  const expectedSize = rawSize;

  const targetFileName = resolveArtifactFileName(artifact["fileName"], resolvedArtifactUrl, version);
  assertManifestChannelConsistency({
    activeChannel,
    offerVersion: version,
    allowPrerelease,
    manifestChannel: rawManifest["channel"],
    artifactChannel: artifact !== rawManifest ? artifact["channel"] : undefined,
    targetFileName,
    artifactUrl: resolvedArtifactUrl,
  });
  assertManifestArtifactVersionConsistency(version, targetFileName, resolvedArtifactUrl);

  const minOs = resolveOfferMinOs(rawManifest, artifact);
  const rollout = parseFeedRollout(rawManifest["rollout"]);
  const info: UpdateInfo = {
    version,
    ...(rawManifest["releaseNotes"] !== undefined ? { releaseNotes: rawManifest["releaseNotes"] } : {}),
    ...(typeof rawManifest["releaseName"] === "string" || rawManifest["releaseName"] === null
      ? { releaseName: rawManifest["releaseName"] }
      : {}),
    ...(typeof rawManifest["releaseDate"] === "string" ? { releaseDate: rawManifest["releaseDate"] } : {}),
  };

  const delta = parseDeltaFromManifest(rawManifest, artifact, manifestUrl, urlPolicy);
  return {
    version,
    channel: activeChannel,
    downgradeAuthorized: false,
    urlPolicy,
    artifactUrl: resolvedArtifactUrl.toString(),
    sha256,
    sha512Hex,
    signature,
    signatureAlgorithm,
    expectedSize,
    targetFileName,
    minOs,
    rollout,
    info,
    ...(delta !== undefined ? { delta } : {}),
  };
}

export function buildManifestUrl(feedBaseUrl: string, channel: string, urlOptions: ValidateFeedUrlOptions): URL {
  if (!SAFE_CHANNEL_RE.test(channel) || channel.includes("..")) {
    throw new UpdateDiagnostic("updateDiagnostic15");
  }
  const base = validateFeedUrl(feedBaseUrl, urlOptions);
  if (base.pathname.endsWith(".json")) {
    return base;
  }
  const normalizedBase = base.toString().endsWith("/") ? base.toString() : `${base.toString()}/`;
  return validateFeedUrl(new URL(`${encodeURIComponent(channel)}.json`, normalizedBase).toString(), urlOptions);
}
