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
import {
  verifyNoRebuildArtifacts,
  type VerifiedArtifactsSummary,
} from "./promotion-verify.ts";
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
  readonly assets: readonly PromotedNightlyReleaseAsset[];
}

export interface PromotedNightlyVerificationInput {
  readonly release: PromotedNightlyRelease;
  readonly trustedPublicKeyPem: string;
  readonly downloadAsset: (asset: PromotedNightlyReleaseAsset) => Promise<Uint8Array>;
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
  readonly verified: VerifiedArtifactsSummary;
  readonly files: ReadonlyMap<string, Uint8Array>;
  readonly webDistAssetName?: string;
}

export interface NightlyMetadataFiles {
  readonly manifest: Uint8Array;
  readonly sums: Uint8Array;
  readonly signature: Uint8Array;
  readonly releasePublicKey: Uint8Array;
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

function validateAssetUrl(asset: PromotedNightlyReleaseAsset): void {
  if (!asset.browserDownloadUrl.startsWith("https://")) {
    fail(`asset ${JSON.stringify(asset.name)} does not use an HTTPS download URL`);
  }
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
  const releaseKey = normalizeEd25519PublicKeyPem(Buffer.from(metadata.releasePublicKey).toString("utf8"));
  if (releaseKey !== normalizeEd25519PublicKeyPem(trustedPublicKeyPem)) {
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
): ResolvedPromotedNightly {
  return validateResolvedMetadata(release, trustedPublicKeyPem, metadata);
}

/** Verifies every published Nightly asset that is covered by the signed release checksums. */
export async function verifyPromotedNightly(
  input: PromotedNightlyVerificationInput,
): Promise<VerifiedPromotedNightly> {
  const { baseVersion, version } = parseNightlyTag(input.release.tagName);
  const shortShaFromTitle = parseReleaseShortSha(input.release.name);
  const manifestName = `goat2-release-manifest-nightly-${version}-${shortShaFromTitle}.json`;
  const assetNames = [...new Set(input.release.assets.map((asset) => asset.name))];
  if (assetNames.length !== input.release.assets.length) fail("release contains duplicate asset names");
  const files = new Map<string, Uint8Array>();
  const patchDigests = new Map<string, string>();
  for (const asset of input.release.assets) {
    validateAssetUrl(asset);
    if (asset.name === "SHA256SUMS.mldsa65.sig") continue;
    const bytes = await input.downloadAsset(asset);
    if (asset.size !== undefined && bytes.byteLength !== asset.size) {
      fail(`downloaded asset ${asset.name} has size ${bytes.byteLength}, expected ${asset.size}`);
    }
    if (asset.name.endsWith(".g2dt")) {
      patchDigests.set(asset.name, sha256Hex(bytes));
    } else {
      files.set(asset.name, bytes);
    }
  }
  const metadata = {
    manifest: files.get(manifestName),
    sums: files.get("SHA256SUMS"),
    signature: files.get("SHA256SUMS.sig"),
    releasePublicKey: files.get("release-public-key.pem"),
  };
  if (!metadata.manifest || !metadata.sums || !metadata.signature || !metadata.releasePublicKey) {
    fail("release is missing manifest, SHA256SUMS, SHA256SUMS.sig, or release-public-key.pem");
  }
  const resolved = validateResolvedMetadata(input.release, input.trustedPublicKeyPem, metadata as NightlyMetadataFiles);
  const verified = verifyNoRebuildArtifacts({
    sourceTag: input.release.tagName,
    expectedSha: resolved.commit,
    expectedChannel: "nightly",
    expectedVersion: version,
    files,
    patchDigests,
    trustedPublicKeyPem: input.trustedPublicKeyPem,
    requireMldsa65: false,
    nowMs: input.nowMs ?? Date.now(),
  });
  const webDistAssetName = `${CHANNEL_SAFE_WEB_DIST_ASSET_PREFIX}${resolved.shortSha}${CHANNEL_SAFE_WEB_DIST_ASSET_SUFFIX}`;
  if (files.has(webDistAssetName) && !verified.verifiedAssetDigests.has(webDistAssetName)) {
    fail(`channel-safe web asset ${webDistAssetName} was not covered by SHA256SUMS`);
  }
  return {
    ...resolved,
    release: input.release,
    verified,
    files,
    ...(files.has(webDistAssetName) ? { webDistAssetName } : {}),
  };
}

export async function writeReusableNightlyArtifacts(
  verification: VerifiedPromotedNightly,
  outDir: string,
): Promise<{ readonly webDistAssetName?: string }> {
  await NodeFS.rm(outDir, { recursive: true, force: true });
  await NodeFS.mkdir(outDir, { recursive: true });
  if (verification.webDistAssetName === undefined) return {};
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

export function mapGitHubPromotedNightlyRelease(raw: unknown): PromotedNightlyRelease {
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
    assets,
  };
}

