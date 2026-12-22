/**
 * Pure verification primitives shared by GOAT 2 no-rebuild promotion (`promotion-ladder.ts`)
 * and T+75m emergency rollback (`rollback-stable.ts`).
 */
import * as NodeCrypto from "node:crypto";
import {
  canonicalDesktopFeedPayload,
  desktopFeedSerial,
  MAX_DESKTOP_FEED_LIFETIME_MS,
} from "./desktop-feed.ts";
import { SHA256SUMS_MLDSA65_SIG_FILE, verifyMlDsa65Base64 } from "./mldsa65.ts";
import { requiredAssetNames } from "./publish-release.ts";
import { RELEASE_PUBLIC_KEY_ASSET } from "./release-checksums.ts";
import {
  normalizeEd25519PublicKeyPem,
  parseSha256Sums,
  verifyEd25519Base64,
  type HostReleaseFeed,
  type ReleaseChannel,
  type ReleaseManifest,
  type UpdateFeedManifest,
} from "./release-types.ts";

export type PromotionStage = "nightly" | "rc" | "canary" | "stable";

export const SOAK_MIN_HOURS = 24;
export const SOAK_MIN_MS = SOAK_MIN_HOURS * 60 * 60 * 1000;
export const HOTFIX_REASON_MIN_LENGTH = 8;
export const DEFAULT_SOURCE_REPO = "goat-si/goat";
export const DEFAULT_RELEASES_REPO = "goat-si/goat2-releases";

export const REQUIRED_CI_JOBS = [
  "Rust",
  "Cross-platform",
  "Pen (Go)",
  "Web & Desktop",
  "Web browser",
  "Mobile",
  "Repo Hygiene",
] as const;

export class PromotionGateError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PromotionGateError";
  }
}

export interface RemoteReleaseAssetInfo {
  readonly id: number;
  readonly name: string;
  readonly size: number;
}

export interface RemoteReleaseRecord {
  readonly id: number;
  readonly tagName: string;
  readonly name: string;
  readonly body?: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly publishedAt: string | null;
  readonly assets: readonly RemoteReleaseAssetInfo[];
}

export const REQUIRED_DESKTOP_PLATFORMS = [
  "darwin-arm64",
  "linux-x64",
  "linux-arm64",
  "win32-x64",
  "win32-arm64",
] as const;

export const REQUIRED_HOST_ARCHIVES = [
  "darwin-arm64",
  "linux-x64",
  "linux-arm64",
  "windows-x64",
  "windows-arm64",
] as const;

export interface VerifiedArtifactsSummary {
  readonly manifestCommit: string;
  readonly manifestVersion: string;
  readonly manifestTag: string;
  readonly verifiedCount: number;
  readonly verifiedAssetDigests: ReadonlyMap<string, string>;
  readonly sha256SumsBytes: Uint8Array;
  readonly mldsa65SignatureText?: string;
  readonly desktopFeed: UpdateFeedManifest;
  readonly hostFeed: HostReleaseFeed;
  readonly hostFeedBytes: Uint8Array;
  readonly hasMldsa65Signature: boolean;
  readonly verifiedYamlFeeds: readonly string[];
  readonly optionalLinuxPackages: readonly string[];
}

export interface SoakVerificationResult {
  readonly publishedAt: string;
  readonly elapsedHours: number;
  readonly minSoakHours: number;
  readonly satisfied: boolean;
  readonly waivedByHotfix: boolean;
  readonly hotfixOverride?: string;
}

export interface MonotonicSerialPlan {
  readonly previousTargetSerial: number | null;
  readonly sourceFeedSerial: number | null;
  readonly nextSerial: number;
  readonly bumpedAboveSource: boolean;
}

export interface ElectronBuilderYamlFileEntry {
  readonly url: string;
  readonly sha512: string;
  readonly size?: number;
}

export interface ParsedElectronBuilderYaml {
  readonly version: string;
  readonly path?: string;
  readonly sha512?: string;
  readonly files: readonly ElectronBuilderYamlFileEntry[];
}

const INACTIVE_HOLD_VALUES = new Set(["", "false", "0", "off"]);

/**
 * Fail-closed check for `GOAT2_STABLE_HOLD`: only unset/empty/`false`/`0`/`off` allow promotion.
 * Any `"true"`, `"TRUE"`, `"1"`, `"yes"`, or unrecognized non-empty value blocks Stable promotion.
 */
export function isStableHoldActive(raw: string | null | undefined): boolean {
  if (raw === null || raw === undefined) return false;
  return !INACTIVE_HOLD_VALUES.has(raw.trim().toLowerCase());
}

export function validateHotfixOverrideReason(raw: string | undefined): string | undefined {
  if (raw === undefined) return undefined;
  const trimmed = raw.trim();
  if (trimmed.length < HOTFIX_REASON_MIN_LENGTH) {
    throw new PromotionGateError(
      `--hotfix-override requires an auditable incident/reason of at least ${HOTFIX_REASON_MIN_LENGTH} non-whitespace characters.`,
    );
  }
  return trimmed;
}

export function validateStageTransition(
  fromStage: PromotionStage,
  toStage: PromotionStage,
  hotfixOverride?: string,
): void {
  if (fromStage === "nightly" && toStage === "stable") {
    throw new PromotionGateError(
      "Refusing direct nightly -> stable no-rebuild promotion: Nightly binaries carry bundle ID si.goat.goat2.nightly and nightly GOAT2_BUILD_VERSION. Promote nightly -> rc (single immutable stable-family build) first.",
    );
  }
  if (fromStage === "nightly" && toStage === "rc") return;
  if (fromStage === "rc" && toStage === "canary") return;
  if (fromStage === "canary" && toStage === "stable") return;
  if (fromStage === "rc" && toStage === "stable") {
    if (validateHotfixOverrideReason(hotfixOverride) === undefined) {
      throw new PromotionGateError(
        "Refusing rc -> stable promotion without canary soak: promote rc -> canary -> stable, or provide an audited --hotfix-override <incident-and-reason>.",
      );
    }
    return;
  }
  throw new PromotionGateError(`Invalid promotion ladder transition: ${fromStage} -> ${toStage}.`);
}

export function verifySoakAge(input: {
  readonly publishedAt: string | null | undefined;
  readonly nowMs: number;
  readonly minSoakMs?: number;
  readonly hotfixOverride?: string;
}): SoakVerificationResult {
  const minSoakMs = input.minSoakMs ?? SOAK_MIN_MS;
  const minSoakHours = minSoakMs / (60 * 60 * 1000);
  if (typeof input.publishedAt !== "string" || input.publishedAt.trim().length === 0) {
    throw new PromotionGateError("Source release is missing a valid publishedAt timestamp; refusing promotion.");
  }
  const publishedMs = Date.parse(input.publishedAt);
  if (!Number.isFinite(publishedMs)) {
    throw new PromotionGateError(`Source release has unparseable publishedAt timestamp: "${input.publishedAt}".`);
  }
  const elapsedMs = input.nowMs - publishedMs;
  if (elapsedMs < 0) {
    throw new PromotionGateError(
      `Source release publishedAt (${input.publishedAt}) is in the future relative to current clock; refusing promotion.`,
    );
  }
  const elapsedHours = Math.round((elapsedMs / (60 * 60 * 1000)) * 100) / 100;
  const hotfixReason = validateHotfixOverrideReason(input.hotfixOverride);
  if (elapsedMs >= minSoakMs) {
    return {
      publishedAt: input.publishedAt,
      elapsedHours,
      minSoakHours,
      satisfied: true,
      waivedByHotfix: false,
      ...(hotfixReason !== undefined ? { hotfixOverride: hotfixReason } : {}),
    };
  }
  if (hotfixReason !== undefined) {
    return {
      publishedAt: input.publishedAt,
      elapsedHours,
      minSoakHours,
      satisfied: false,
      waivedByHotfix: true,
      hotfixOverride: hotfixReason,
    };
  }
  throw new PromotionGateError(
    `Promotion blocked by ${minSoakHours}h soak gate: source release has soaked only ${elapsedHours.toFixed(2)}h (publishedAt=${input.publishedAt}). Wait for ${minSoakHours}h or pass an audited --hotfix-override.`,
  );
}

export function computeMonotonicFeedSerial(input: {
  readonly currentTargetSerial: number | null;
  readonly sourceFeedSerial: number | null;
  readonly nowIso: string;
  readonly requestedSerial?: number;
}): MonotonicSerialPlan {
  if (
    input.currentTargetSerial !== null &&
    (!Number.isSafeInteger(input.currentTargetSerial) || input.currentTargetSerial <= 0)
  ) {
    throw new PromotionGateError(`Invalid current target feed serial: ${String(input.currentTargetSerial)}.`);
  }
  if (
    input.sourceFeedSerial !== null &&
    (!Number.isSafeInteger(input.sourceFeedSerial) || input.sourceFeedSerial <= 0)
  ) {
    throw new PromotionGateError(`Invalid source feed serial: ${String(input.sourceFeedSerial)}.`);
  }
  const nowSerial = desktopFeedSerial(input.nowIso);
  const floor = Math.max((input.currentTargetSerial ?? 0) + 1, input.sourceFeedSerial ?? 0, nowSerial);
  let nextSerial = floor;
  if (input.requestedSerial !== undefined) {
    if (!Number.isSafeInteger(input.requestedSerial) || input.requestedSerial <= 0) {
      throw new PromotionGateError(`Invalid requested feed serial: ${String(input.requestedSerial)}.`);
    }
    if (input.currentTargetSerial !== null && input.requestedSerial <= input.currentTargetSerial) {
      throw new PromotionGateError(
        `Refusing non-monotonic updater feed serial ${input.requestedSerial} (current target channel serial is ${input.currentTargetSerial}).`,
      );
    }
    if (input.sourceFeedSerial !== null && input.requestedSerial < input.sourceFeedSerial) {
      throw new PromotionGateError(
        `Refusing updater feed serial ${input.requestedSerial} lower than source feed serial ${input.sourceFeedSerial}.`,
      );
    }
    nextSerial = input.requestedSerial;
  }
  return {
    previousTargetSerial: input.currentTargetSerial,
    sourceFeedSerial: input.sourceFeedSerial,
    nextSerial,
    bumpedAboveSource: input.sourceFeedSerial === null || nextSerial > input.sourceFeedSerial,
  };
}

function stripYamlScalarQuotes(value: string): string {
  const trimmed = value.trim();
  if ((trimmed.startsWith("'") && trimmed.endsWith("'")) || (trimmed.startsWith('"') && trimmed.endsWith('"'))) {
    return trimmed.slice(1, -1);
  }
  return trimmed;
}

/** Parses electron-builder `latest*.yml` (`version`, `path`, `sha512`, `files[].{url,sha512,size}`). */
export function parseElectronBuilderYamlFeed(yamlText: string): ParsedElectronBuilderYaml {
  let version = "";
  let topPath: string | undefined;
  let topSha512: string | undefined;
  const files: ElectronBuilderYamlFileEntry[] = [];
  let inFiles = false;
  let current: { url?: string; sha512?: string; size?: number } | null = null;

  const flushCurrent = (): void => {
    if (current === null) return;
    if (!current.url || !current.sha512) {
      throw new PromotionGateError("Malformed electron-builder YAML files entry (missing url or sha512).");
    }
    files.push({
      url: current.url,
      sha512: current.sha512,
      ...(current.size !== undefined ? { size: current.size } : {}),
    });
    current = null;
  };

  for (const rawLine of yamlText.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (trimmed.length === 0 || trimmed.startsWith("#")) continue;
    if (!rawLine.startsWith(" ") && !rawLine.startsWith("\t")) {
      flushCurrent();
      inFiles = false;
      const topMatch = /^([A-Za-z0-9_]+):\s*(.*)$/.exec(rawLine);
      if (!topMatch) continue;
      const key = topMatch[1];
      const val = stripYamlScalarQuotes(topMatch[2] ?? "");
      if (key === "version") version = val;
      else if (key === "path") topPath = val;
      else if (key === "sha512") topSha512 = val;
      else if (key === "files") inFiles = true;
      continue;
    }
    if (!inFiles) continue;
    const itemStart = /^\s+-\s+([A-Za-z0-9_]+):\s*(.*)$/.exec(rawLine);
    if (itemStart) {
      flushCurrent();
      current = {};
      const key = itemStart[1];
      const val = stripYamlScalarQuotes(itemStart[2] ?? "");
      if (key === "url") current.url = val;
      else if (key === "sha512") current.sha512 = val;
      else if (key === "size") current.size = Number(val);
      continue;
    }
    const propMatch = /^\s+([A-Za-z0-9_]+):\s*(.*)$/.exec(rawLine);
    if (propMatch && current !== null) {
      const key = propMatch[1];
      const val = stripYamlScalarQuotes(propMatch[2] ?? "");
      if (key === "url") current.url = val;
      else if (key === "sha512") current.sha512 = val;
      else if (key === "size") current.size = Number(val);
    }
  }
  flushCurrent();
  if (version.length === 0) throw new PromotionGateError("electron-builder YAML feed is missing top-level version.");
  return {
    version,
    ...(topPath !== undefined ? { path: topPath } : {}),
    ...(topSha512 !== undefined ? { sha512: topSha512 } : {}),
    files,
  };
}

function sha256Hex(bytes: Uint8Array): string {
  return NodeCrypto.createHash("sha256").update(bytes).digest("hex");
}

function sha512Hex(bytes: Uint8Array): string {
  return NodeCrypto.createHash("sha512").update(bytes).digest("hex");
}

function sha512Base64(bytes: Uint8Array): string {
  return NodeCrypto.createHash("sha512").update(bytes).digest("base64");
}

export function verifyElectronBuilderYamlFeed(
  fileName: string,
  yamlText: string,
  expectedVersion: string,
  filesByName: ReadonlyMap<string, Uint8Array>,
): void {
  const parsed = parseElectronBuilderYamlFeed(yamlText);
  if (parsed.version !== expectedVersion) {
    throw new PromotionGateError(`${fileName} version "${parsed.version}" does not match expected "${expectedVersion}".`);
  }
  const checkArtifact = (artifactName: string, expectedSha512B64: string, expectedSize?: number): void => {
    const bytes = filesByName.get(artifactName);
    if (bytes === undefined) throw new PromotionGateError(`${fileName} references missing release artifact "${artifactName}".`);
    if (sha512Base64(bytes) !== expectedSha512B64) throw new PromotionGateError(`${fileName} SHA-512 mismatch for "${artifactName}".`);
    if (expectedSize !== undefined && (!Number.isSafeInteger(expectedSize) || bytes.byteLength !== expectedSize)) {
      throw new PromotionGateError(
        `${fileName} size mismatch for "${artifactName}" (expected ${String(expectedSize)}, got ${bytes.byteLength}).`,
      );
    }
  };
  if (parsed.path !== undefined && parsed.sha512 !== undefined) checkArtifact(parsed.path, parsed.sha512);
  if (parsed.files.length === 0 && parsed.path === undefined) throw new PromotionGateError(`${fileName} lists no artifacts.`);
  for (const entry of parsed.files) checkArtifact(entry.url, entry.sha512, entry.size);
}

/**
 * Downloads every asset of a release. Delta patches (several per installer, release-deltas.ts) are hashed one at a time and
 * let go: together they can weigh more than the release itself.
 */
export async function downloadReleaseFiles(
  names: readonly string[],
  download: (name: string) => Promise<Uint8Array>,
): Promise<{ readonly files: Map<string, Uint8Array>; readonly patchDigests: Map<string, string> }> {
  const files = new Map<string, Uint8Array>();
  const patchDigests = new Map<string, string>();
  for (const name of names) {
    if (name.endsWith(".g2dt")) patchDigests.set(name, sha256Hex(await download(name)));
    else files.set(name, await download(name));
  }
  return { files, patchDigests };
}

export function verifyNoRebuildArtifacts(input: {
  readonly sourceTag: string;
  readonly expectedSha: string;
  readonly expectedChannel: ReleaseChannel;
  readonly expectedVersion: string;
  readonly files: ReadonlyMap<string, Uint8Array>;
  /** SHA-256 of the delta patches, which are not in `files` ([downloadReleaseFiles]). */
  readonly patchDigests?: ReadonlyMap<string, string>;
  readonly trustedPublicKeyPem: string;
  readonly trustedMldsa65PublicKeyPem?: string;
  readonly requireMldsa65: boolean;
  readonly nowMs: number;
}): VerifiedArtifactsSummary {
  const trustedEdPub = normalizeEd25519PublicKeyPem(input.trustedPublicKeyPem);
  const sumsBytes = input.files.get("SHA256SUMS");
  const sigBytes = input.files.get("SHA256SUMS.sig");
  if (!sumsBytes) throw new PromotionGateError("Source release is missing SHA256SUMS.");
  if (!sigBytes) throw new PromotionGateError("Source release is missing SHA256SUMS.sig.");
  if (!verifyEd25519Base64(sumsBytes, Buffer.from(sigBytes).toString("utf8").trim(), trustedEdPub)) {
    throw new PromotionGateError("SHA256SUMS.sig failed Ed25519 verification against the trusted release public key.");
  }

  const mldsaSigBytes = input.files.get(SHA256SUMS_MLDSA65_SIG_FILE);
  if (input.requireMldsa65 && !mldsaSigBytes) {
    throw new PromotionGateError(`Source release is missing required ${SHA256SUMS_MLDSA65_SIG_FILE} for Stable promotion.`);
  }
  let mldsa65SignatureText: string | undefined;
  if (mldsaSigBytes) {
    if (!input.trustedMldsa65PublicKeyPem) {
      throw new PromotionGateError(
        `Source release carries ${SHA256SUMS_MLDSA65_SIG_FILE}, but no trusted ML-DSA-65 public key was provided to verify it.`,
      );
    }
    mldsa65SignatureText = Buffer.from(mldsaSigBytes).toString("utf8");
    if (!verifyMlDsa65Base64(sumsBytes, mldsa65SignatureText, input.trustedMldsa65PublicKeyPem)) {
      throw new PromotionGateError(`${SHA256SUMS_MLDSA65_SIG_FILE} failed ML-DSA-65 verification against the trusted public key.`);
    }
  }

  const parsedSums = parseSha256Sums(Buffer.from(sumsBytes).toString("utf8"));
  if (parsedSums.length === 0) throw new PromotionGateError("SHA256SUMS is empty.");
  const sumsMap = new Map(parsedSums.map((entry) => [entry.name, entry.sha256]));
  const required = requiredAssetNames(input.expectedVersion, input.expectedChannel, input.expectedSha);
  const missingRequired = [...required, RELEASE_PUBLIC_KEY_ASSET].filter((name) => !sumsMap.has(name));
  if (missingRequired.length > 0) {
    throw new PromotionGateError(`SHA256SUMS is missing required assets: ${missingRequired.join(", ")}.`);
  }

  for (const name of [...input.files.keys(), ...(input.patchDigests?.keys() ?? [])]) {
    if (name === "SHA256SUMS" || name === "SHA256SUMS.sig" || name === SHA256SUMS_MLDSA65_SIG_FILE) continue;
    if (!sumsMap.has(name)) throw new PromotionGateError(`Release contains unchecksummed asset outside SHA256SUMS: ${name}.`);
  }
  const verifiedDigests = new Map<string, string>();
  for (const [name, expectedDigest] of sumsMap) {
    const bytes = input.files.get(name);
    const actualDigest = bytes ? sha256Hex(bytes) : input.patchDigests?.get(name);
    if (actualDigest === undefined) throw new PromotionGateError(`Asset listed in SHA256SUMS is missing: ${name}.`);
    if (actualDigest !== expectedDigest) {
      throw new PromotionGateError(`SHA-256 mismatch for ${name} (expected ${expectedDigest}, got ${actualDigest}).`);
    }
    verifiedDigests.set(name, actualDigest);
  }

  const releasePubBytes = input.files.get(RELEASE_PUBLIC_KEY_ASSET);
  if (!releasePubBytes) throw new PromotionGateError(`Missing ${RELEASE_PUBLIC_KEY_ASSET} in release.`);
  if (normalizeEd25519PublicKeyPem(Buffer.from(releasePubBytes).toString("utf8")) !== trustedEdPub) {
    throw new PromotionGateError(`Release ${RELEASE_PUBLIC_KEY_ASSET} does not match the trusted release Ed25519 public key.`);
  }

  const shortSha = input.expectedSha.slice(0, 12);
  const manifestName = `goat2-release-manifest-${input.expectedChannel}-${input.expectedVersion}-${shortSha}.json`;
  const manifestBytes = input.files.get(manifestName);
  if (!manifestBytes) throw new PromotionGateError(`Missing release manifest ${manifestName}.`);
  const manifest = JSON.parse(Buffer.from(manifestBytes).toString("utf8")) as ReleaseManifest;
  if (
    manifest.commit !== input.expectedSha ||
    manifest.tag !== input.sourceTag ||
    manifest.version !== input.expectedVersion ||
    manifest.channel !== input.expectedChannel
  ) {
    throw new PromotionGateError(
      `Release manifest ${manifestName} binding mismatch (commit=${manifest.commit}, tag=${manifest.tag}, version=${manifest.version}, channel=${manifest.channel}).`,
    );
  }
  for (const asset of manifest.assets) {
    if (verifiedDigests.get(asset.name) !== asset.sha256) {
      throw new PromotionGateError(`Manifest asset ${asset.name} SHA-256 does not match SHA256SUMS.`);
    }
  }

  const feedChannel = input.expectedChannel === "nightly" ? "nightly" : "latest";
  const desktopFeedBytes = input.files.get(`${feedChannel}.json`);
  if (!desktopFeedBytes) throw new PromotionGateError(`Missing desktop feed ${feedChannel}.json.`);
  const desktopFeed = JSON.parse(Buffer.from(desktopFeedBytes).toString("utf8")) as UpdateFeedManifest;
  if (!desktopFeed.manifestSignature) throw new PromotionGateError(`Desktop feed ${feedChannel}.json is missing manifestSignature.`);
  if (
    !verifyEd25519Base64(
      canonicalDesktopFeedPayload(desktopFeed as unknown as Record<string, unknown>),
      desktopFeed.manifestSignature,
      trustedEdPub,
    )
  ) {
    throw new PromotionGateError(`Desktop feed ${feedChannel}.json failed Ed25519 signature verification.`);
  }
  const expiresMs = desktopFeed.expiresAt ? Date.parse(desktopFeed.expiresAt) : Number.NaN;
  if (!Number.isFinite(expiresMs) || expiresMs <= input.nowMs || expiresMs > input.nowMs + MAX_DESKTOP_FEED_LIFETIME_MS) {
    throw new PromotionGateError(`Desktop feed ${feedChannel}.json has missing, expired, or excessive expiresAt.`);
  }
  for (const requiredPlatform of REQUIRED_DESKTOP_PLATFORMS) {
    if (!Object.prototype.hasOwnProperty.call(desktopFeed.platforms, requiredPlatform)) {
      throw new PromotionGateError(`Desktop feed ${feedChannel}.json is missing required platform "${requiredPlatform}".`);
    }
  }
  for (const [platformKey, artifact] of Object.entries(desktopFeed.platforms)) {
    const bytes = input.files.get(artifact.fileName);
    if (!bytes) throw new PromotionGateError(`Desktop feed platform ${platformKey} references missing file ${artifact.fileName}.`);
    if (sha256Hex(bytes) !== artifact.sha256 || sha512Hex(bytes) !== artifact.sha512 || bytes.byteLength !== artifact.size) {
      throw new PromotionGateError(`Desktop feed digest/size mismatch for platform ${platformKey} (${artifact.fileName}).`);
    }
    if (!artifact.signature || !verifyEd25519Base64(bytes, artifact.signature, trustedEdPub)) {
      throw new PromotionGateError(`Desktop feed platform ${platformKey} (${artifact.fileName}) failed detached Ed25519 artifact signature verification.`);
    }
  }

  const hostFeedBytes = input.files.get(`host-${feedChannel}.json`);
  if (!hostFeedBytes) throw new PromotionGateError(`Missing host feed host-${feedChannel}.json.`);
  const hostFeed = JSON.parse(Buffer.from(hostFeedBytes).toString("utf8")) as HostReleaseFeed;
  if (hostFeed.commit !== input.expectedSha || hostFeed.tag !== input.sourceTag || hostFeed.version !== input.expectedVersion) {
    throw new PromotionGateError(`Host feed host-${feedChannel}.json commit/tag/version mismatch.`);
  }
  for (const requiredHost of REQUIRED_HOST_ARCHIVES) {
    if (!Object.prototype.hasOwnProperty.call(hostFeed.archives, requiredHost)) {
      throw new PromotionGateError(`Host feed host-${feedChannel}.json is missing required archive "${requiredHost}".`);
    }
  }
  for (const [archKey, archive] of Object.entries(hostFeed.archives)) {
    const bytes = input.files.get(archive.fileName);
    if (!bytes || sha256Hex(bytes) !== archive.sha256 || bytes.byteLength !== archive.size) {
      throw new PromotionGateError(`Host feed archive mismatch for ${archKey} (${archive.fileName}).`);
    }
  }

  const verifiedYamlFeeds: string[] = [];
  for (const yamlName of ["latest.yml", "latest-mac.yml", "latest-linux.yml"]) {
    const yamlBytes = input.files.get(yamlName);
    if (yamlBytes !== undefined) {
      verifyElectronBuilderYamlFeed(yamlName, Buffer.from(yamlBytes).toString("utf8"), input.expectedVersion, input.files);
      verifiedYamlFeeds.push(yamlName);
    }
  }

  return {
    manifestCommit: manifest.commit,
    manifestVersion: manifest.version,
    manifestTag: manifest.tag,
    verifiedCount: verifiedDigests.size,
    verifiedAssetDigests: verifiedDigests,
    sha256SumsBytes: sumsBytes,
    ...(mldsa65SignatureText !== undefined ? { mldsa65SignatureText } : {}),
    desktopFeed,
    hostFeed,
    hostFeedBytes,
    hasMldsa65Signature: mldsaSigBytes !== undefined,
    verifiedYamlFeeds,
    optionalLinuxPackages: [...verifiedDigests.keys()].filter((n) => n.endsWith(".AppImage") || n.endsWith(".deb")).sort(),
  };
}
