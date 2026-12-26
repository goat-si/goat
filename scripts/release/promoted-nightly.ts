/**
 * Verification and reuse primitives for promoting a published Nightly into a Stable release build.
 *
 * The release repository is an untrusted transport. A checkout-owned Ed25519 key verifies the signed
 * SHA256SUMS before any asset is eligible for reuse. The release's copy of release-public-key.pem is
 * checked against that trusted key after the signed sums have been verified.
 */
import * as NodeFS from "node:fs/promises";
import * as NodePath from "node:path";
import * as NodeCrypto from "node:crypto";
import { requiredAssetNames } from "./publish-release.ts";
import { SHA256SUMS_MLDSA65_SIG_FILE, verifyMlDsa65Base64 } from "./mldsa65.ts";
import {
  normalizeEd25519PublicKeyPem,
  parseSha256Sums,
  verifyEd25519Base64,
  type ReleaseManifest,
} from "./release-types.ts";

export const CHANNEL_SAFE_WEB_DIST_ASSET_PREFIX = "goat2-web-dist-";
export const CHANNEL_SAFE_WEB_DIST_ASSET_SUFFIX = ".tar.gz";
const SHA40_RE = /^[0-9a-f]{40}$/u;
const NIGHTLY_TAG_RE = /^goat2-v(\d+\.\d+\.\d+)-nightly\.(?:\d{8}\.)?\d+$/u;
const TITLE_SHORT_SHA_RE = /\(([0-9a-f]{12})\)\s*$/u;

export interface PromotedNightlyReleaseAsset {
  readonly id: number;
  readonly name: string;
  readonly browserDownloadUrl: string;
  readonly size?: number;
}
export interface PromotedNightlyRelease {
  readonly id: number;
  readonly tagName: string;
  readonly name: string;
  readonly draft: boolean;
  readonly prerelease: boolean;
  readonly publishedAt?: string | null;
  readonly releasesRepo?: string;
  readonly assets: readonly PromotedNightlyReleaseAsset[];
}

export interface PromotedNightlyVerificationInput {
  readonly release: PromotedNightlyRelease;
  readonly trustedPublicKeyPem: string;
  readonly downloadAsset: (asset: PromotedNightlyReleaseAsset) => Promise<Uint8Array>;
  readonly downloadAssetToFile?: (
    asset: PromotedNightlyReleaseAsset,
    expectedSha256: string,
    outDir: string,
  ) => Promise<{ readonly path: string; readonly size: number; readonly sha256: string }>;
  readonly reusableOutputDir?: string;
  readonly trustedMldsa65PublicKeyPem?: string;
  readonly requireMldsa65?: boolean;
  readonly nowMs?: number;
}

export interface ResolvedPromotedNightly {
  readonly tagName: string;
  readonly baseVersion: string;
  readonly shortSha: string;
  readonly commit: string;
  readonly manifestName: string;
}

export interface VerifiedPromotedNightly extends ResolvedPromotedNightly {
  readonly release: PromotedNightlyRelease;
  readonly verifiedAssetDigests: ReadonlyMap<string, string>;
  readonly files: ReadonlyMap<string, Uint8Array>;
  readonly webDistAssetName?: string;
  readonly webDistAssetPath?: string;
}

export interface NightlyMetadataFiles {
  readonly manifest: Uint8Array;
  readonly sums: Uint8Array;
  readonly signature: Uint8Array;
  readonly releasePublicKey: Uint8Array;
  readonly mldsa65Signature?: Uint8Array;
}

function fail(message: string): never {
  throw new Error(`Promoted Nightly verification failed: ${message}`);
}

function parseNightlyTag(tagName: string): { readonly baseVersion: string; readonly version: string } {
  const match = NIGHTLY_TAG_RE.exec(tagName);
  if (!match?.[1]) fail(`invalid Nightly tag ${JSON.stringify(tagName)}`);
  return { baseVersion: match[1], version: tagName.slice("goat2-v".length) };
}

function parseReleaseShortSha(name: string): string {
  const shortSha = TITLE_SHORT_SHA_RE.exec(name)?.[1];
  if (!shortSha) fail(`release title does not end with a 12-character commit SHA: ${JSON.stringify(name)}`);
  return shortSha;
}

function validateAssetUrl(asset: PromotedNightlyReleaseAsset, release: PromotedNightlyRelease): void {
  const base = release.releasesRepo === undefined
    ? "https://github.com/"
    : `https://github.com/${release.releasesRepo}/releases/download/${encodeURIComponent(release.tagName)}/`;
  if (!asset.browserDownloadUrl.startsWith(base)) {
    fail(`asset ${JSON.stringify(asset.name)} does not use an allowed GitHub release URL`);
  }
}

export function validatePromotedNightlyAssetUrls(release: PromotedNightlyRelease): void {
  for (const asset of release.assets) validateAssetUrl(asset, release);
}

function parseManifest(bytes: Uint8Array, name: string): ReleaseManifest {
  try {
    const value = JSON.parse(Buffer.from(bytes).toString("utf8")) as unknown;
    if (typeof value !== "object" || value === null || Array.isArray(value)) fail(`${name} is not a JSON object`);
    return value as ReleaseManifest;
  } catch (error) {
    if (error instanceof Error && error.message.startsWith("Promoted Nightly verification failed:")) throw error;
    fail(`${name} is not valid JSON`);
  }
}

function validateResolvedMetadata(
  release: PromotedNightlyRelease,
  trustedPublicKeyPem: string,
  metadata: NightlyMetadataFiles,
  trustedMldsa65PublicKeyPem?: string,
  requireMldsa65 = false,
): ResolvedPromotedNightly {
  if (release.draft || !release.prerelease) {
    fail(`release ${release.tagName} must be published and marked prerelease`);
  }
  const { baseVersion, version } = parseNightlyTag(release.tagName);
  const shortShaFromTitle = parseReleaseShortSha(release.name);
  const manifestName = `goat2-release-manifest-nightly-${version}-${shortShaFromTitle}.json`;
  const manifest = parseManifest(metadata.manifest, manifestName);
  const sumsText = Buffer.from(metadata.sums).toString("utf8");
  let sums;
  try {
    sums = parseSha256Sums(sumsText);
  } catch (error) {
    fail(`SHA256SUMS is invalid: ${error instanceof Error ? error.message : String(error)}`);
  }
  const sumsEntry = sums.find((entry) => entry.name === manifestName);
  if (!sumsEntry) fail(`SHA256SUMS does not list ${manifestName}`);
  const manifestDigest = sha256Hex(metadata.manifest);
  if (manifestDigest !== sumsEntry.sha256) {
    fail(`${manifestName} does not match its SHA256SUMS digest`);
  }
  const signatureText = Buffer.from(metadata.signature).toString("utf8").trim();
  if (!verifyEd25519Base64(metadata.sums, signatureText, normalizeEd25519PublicKeyPem(trustedPublicKeyPem))) {
    fail("SHA256SUMS.sig failed Ed25519 verification against the trusted checkout key");
  }
  const trustedEd25519 = normalizeEd25519PublicKeyPem(trustedPublicKeyPem);
  const releaseKey = normalizeEd25519PublicKeyPem(Buffer.from(metadata.releasePublicKey).toString("utf8"));
  if (releaseKey !== trustedEd25519) {
    fail("release-public-key.pem differs from the trusted checkout key");
  }
  if (
    manifest.channel !== "nightly" ||
    manifest.tag !== release.tagName ||
    manifest.version !== version ||
    typeof manifest.commit !== "string" ||
    !SHA40_RE.test(manifest.commit) ||
    manifest.commit.slice(0, 12) !== shortShaFromTitle
  ) {
    fail(`${manifestName} does not bind to the published Nightly tag and title SHA`);
  }
  const sumsByName = new Map(sums.map((entry) => [entry.name, entry.sha256]));
  for (const required of requiredAssetNames(version, "nightly", manifest.commit)) {
    if (!sumsByName.has(required)) fail(`SHA256SUMS is missing required release asset ${required}`);
  }
  const releaseAssetNames = new Set(release.assets.map((asset) => asset.name));
  for (const required of requiredAssetNames(version, "nightly", manifest.commit)) {
    if (!releaseAssetNames.has(required)) fail(`published Nightly is missing required release asset ${required}`);
  }
  for (const asset of release.assets) {
    if (asset.name === "SHA256SUMS" || asset.name === "SHA256SUMS.sig" || asset.name === SHA256SUMS_MLDSA65_SIG_FILE) continue;
    if (!sumsByName.has(asset.name)) fail(`published asset ${asset.name} is not covered by SHA256SUMS`);
  }
  if (requireMldsa65 && metadata.mldsa65Signature === undefined) {
    fail(`Nightly is missing required ${SHA256SUMS_MLDSA65_SIG_FILE}`);
  }
  if (metadata.mldsa65Signature !== undefined) {
    if (!trustedMldsa65PublicKeyPem) {
      fail("Nightly carries an ML-DSA-65 signature but no trusted ML-DSA-65 key was provided");
    }
    if (!verifyMlDsa65Base64(metadata.sums, Buffer.from(metadata.mldsa65Signature).toString("utf8"), trustedMldsa65PublicKeyPem)) {
      fail("SHA256SUMS.mldsa65.sig failed ML-DSA-65 verification against the trusted key");
    }
  }
  return {
    tagName: release.tagName,
    baseVersion,
    shortSha: shortShaFromTitle,
    commit: manifest.commit,
    manifestName,
  };
}

/**
 * Verifies only the metadata needed to resolve a Nightly tag to an immutable commit.
 * The returned commit is not sufficient for artifact reuse until verifyPromotedNightly runs.
 */
export function resolvePromotedNightlyMetadata(
  release: PromotedNightlyRelease,
  trustedPublicKeyPem: string,
  metadata: NightlyMetadataFiles,
  trustedMldsa65PublicKeyPem?: string,
  requireMldsa65 = false,
): ResolvedPromotedNightly {
  return validateResolvedMetadata(release, trustedPublicKeyPem, metadata, trustedMldsa65PublicKeyPem, requireMldsa65);
}

/** Verifies signed Nightly metadata and the optional channel-safe artifact without buffering the release binaries. */
export async function verifyPromotedNightly(
  input: PromotedNightlyVerificationInput,
): Promise<VerifiedPromotedNightly> {
  const { baseVersion, version } = parseNightlyTag(input.release.tagName);
  const shortShaFromTitle = parseReleaseShortSha(input.release.name);
  const manifestName = `goat2-release-manifest-nightly-${version}-${shortShaFromTitle}.json`;
  const assetNames = [...new Set(input.release.assets.map((asset) => asset.name))];
  if (assetNames.length !== input.release.assets.length) fail("release contains duplicate asset names");
  validatePromotedNightlyAssetUrls(input.release);
  const metadataAssets = new Map(input.release.assets.map((asset) => [asset.name, asset]));
  const metadataNames = [manifestName, "SHA256SUMS", "SHA256SUMS.sig", "release-public-key.pem"];
  if (metadataAssets.has(SHA256SUMS_MLDSA65_SIG_FILE)) metadataNames.push(SHA256SUMS_MLDSA65_SIG_FILE);
  const files = new Map<string, Uint8Array>();
  for (const name of metadataNames) {
    const asset = metadataAssets.get(name);
    if (!asset) fail(`release is missing ${name}`);
    const bytes = await input.downloadAsset(asset);
    if (bytes.byteLength > (name === SHA256SUMS_MLDSA65_SIG_FILE ? 8 * 1024 * 1024 : 16 * 1024 * 1024)) {
      fail(`metadata asset ${name} exceeds its byte cap`);
    }
    if (asset.size !== undefined && bytes.byteLength !== asset.size) fail(`metadata asset ${name} size mismatch`);
    files.set(name, bytes);
  }
  const metadata: NightlyMetadataFiles = {
    manifest: files.get(manifestName) as Uint8Array,
    sums: files.get("SHA256SUMS") as Uint8Array,
    signature: files.get("SHA256SUMS.sig") as Uint8Array,
    releasePublicKey: files.get("release-public-key.pem") as Uint8Array,
    ...(files.has(SHA256SUMS_MLDSA65_SIG_FILE) ? { mldsa65Signature: files.get(SHA256SUMS_MLDSA65_SIG_FILE) as Uint8Array } : {}),
  };
  const resolved = validateResolvedMetadata(
    input.release,
    input.trustedPublicKeyPem,
    metadata,
    input.trustedMldsa65PublicKeyPem,
    input.requireMldsa65 ?? false,
  );
  const sumsByName = new Map(parseSha256Sums(Buffer.from(metadata.sums).toString("utf8")).map((entry) => [entry.name, entry.sha256]));
  const verifiedAssetDigests = new Map<string, string>();
  for (const name of metadataNames) {
    if (name === "SHA256SUMS" || name === "SHA256SUMS.sig" || name === SHA256SUMS_MLDSA65_SIG_FILE) continue;
    const expected = sumsByName.get(name);
    if (!expected) fail(`SHA256SUMS is missing ${name}`);
    verifiedAssetDigests.set(name, expected);
  }
  const webDistAssetName = `${CHANNEL_SAFE_WEB_DIST_ASSET_PREFIX}${resolved.shortSha}${CHANNEL_SAFE_WEB_DIST_ASSET_SUFFIX}`;
  let webDistAssetPath: string | undefined;
  if (metadataAssets.has(webDistAssetName)) {
    const expected = sumsByName.get(webDistAssetName);
    if (!expected) fail(`channel-safe web asset ${webDistAssetName} is not covered by SHA256SUMS`);
    const asset = metadataAssets.get(webDistAssetName) as PromotedNightlyReleaseAsset;
    if (input.downloadAssetToFile && input.reusableOutputDir) {
      const downloaded = await input.downloadAssetToFile(asset, expected, input.reusableOutputDir);
      if (downloaded.sha256 !== expected) fail(`channel-safe web asset ${webDistAssetName} SHA-256 mismatch`);
      webDistAssetPath = downloaded.path;
    } else {
      const bytes = await input.downloadAsset(asset);
      if (asset.size !== undefined && bytes.byteLength !== asset.size) fail(`channel-safe web asset ${webDistAssetName} size mismatch`);
      if (sha256Hex(bytes) !== expected) fail(`channel-safe web asset ${webDistAssetName} SHA-256 mismatch`);
      files.set(webDistAssetName, bytes);
    }
    verifiedAssetDigests.set(webDistAssetName, expected);
  }
  return {
    ...resolved,
    release: input.release,
    verifiedAssetDigests,
    files,
    ...(metadataAssets.has(webDistAssetName) ? { webDistAssetName } : {}),
    ...(webDistAssetPath !== undefined ? { webDistAssetPath } : {}),
  };
}

export async function writeReusableNightlyArtifacts(
  verification: VerifiedPromotedNightly,
  outDir: string,
): Promise<{ readonly webDistAssetName?: string }> {
  if (verification.webDistAssetName === undefined) return {};
  if (verification.webDistAssetPath !== undefined) return { webDistAssetName: verification.webDistAssetName };
  await NodeFS.rm(outDir, { recursive: true, force: true });
  await NodeFS.mkdir(outDir, { recursive: true });
  const bytes = verification.files.get(verification.webDistAssetName);
  if (!bytes) fail(`verified reusable asset ${verification.webDistAssetName} was not downloaded`);
  const destination = NodePath.join(outDir, verification.webDistAssetName);
  await NodeFS.writeFile(destination, bytes);
  return { webDistAssetName: verification.webDistAssetName };
}

function sha256Hex(bytes: Uint8Array): string {
  return NodeCrypto.createHash("sha256").update(bytes).digest("hex");
}

export function isReusableWebDistAsset(name: string): boolean {
  return new RegExp(`^${CHANNEL_SAFE_WEB_DIST_ASSET_PREFIX}[0-9a-f]{12}${CHANNEL_SAFE_WEB_DIST_ASSET_SUFFIX.replace(".", "\\.")}$`, "u").test(name);
}

export function mapGitHubPromotedNightlyRelease(raw: unknown, releasesRepo?: string): PromotedNightlyRelease {
  if (typeof raw !== "object" || raw === null || Array.isArray(raw)) fail("GitHub release response is not an object");
  const record = raw as Record<string, unknown>;
  if (typeof record.id !== "number" || typeof record.tag_name !== "string" || typeof record.name !== "string") {
    fail("GitHub release response is missing id, tag_name, or name");
  }
  const rawAssets = Array.isArray(record.assets) ? record.assets : [];
  const assets: PromotedNightlyReleaseAsset[] = [];
  for (const rawAsset of rawAssets) {
    if (typeof rawAsset !== "object" || rawAsset === null || Array.isArray(rawAsset)) continue;
    const asset = rawAsset as Record<string, unknown>;
    if (typeof asset.id !== "number" || typeof asset.name !== "string" || typeof asset.browser_download_url !== "string") {
      fail("GitHub release contains a malformed asset");
    }
    assets.push({
      id: asset.id,
      name: asset.name,
      browserDownloadUrl: asset.browser_download_url,
      ...(typeof asset.size === "number" ? { size: asset.size } : {}),
    });
  }
  return {
    id: record.id,
    tagName: record.tag_name,
    name: record.name,
    draft: Boolean(record.draft),
    prerelease: Boolean(record.prerelease),
    publishedAt: typeof record.published_at === "string" ? record.published_at : null,
    ...(releasesRepo !== undefined ? { releasesRepo } : {}),
    assets,
  };
}

