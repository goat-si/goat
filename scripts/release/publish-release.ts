#!/usr/bin/env node
/**
 * Publishes verified GOAT 2 release artifacts to GitHub Releases and syncs
 * feed / installer files to the target repository's main branch.
 *
 * Adapted from v1 scripts/publish-nightly-release.ts & scripts/lib/github-releases.ts
 * into standalone Node 26 native TypeScript with zero external dependencies.
 */
import { environmentHold } from "./stable-hold.ts";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeProcess from "node:process";
import { assertMonotonicFeedSerial, parseFeedSerialFromJson } from "./desktop-feed.ts";
import { RELEASE_PUBLIC_KEY_ASSET, renderChecksumVerification } from "./release-checksums.ts";

export type ReleaseChannel = "nightly" | "stable";
export type FeedChannel = "nightly" | "latest";
export type PublishOutcome = "published" | "already-published" | "dry-run";

// The ML-DSA-65 SHA256SUMS signature (R4-PQ-1), equal to mldsa65.ts's constants.
export const SHA256SUMS_MLDSA65_SIG_FILE = "SHA256SUMS.mldsa65.sig";
export const MAX_MLDSA65_SIG_FILE_BYTES = 8 * 1024;

export interface LocalReleaseAsset { readonly name: string; readonly size: number; readonly sha256: string; }
export interface GitHubReleaseAsset { readonly id: number; readonly name: string; readonly size: number; readonly digest?: string | null; readonly state?: string; }
export interface GitHubRelease {
  readonly id: number; readonly tag_name: string; readonly draft: boolean; readonly prerelease: boolean;
  readonly html_url?: string; readonly name?: string | null; readonly published_at?: string | null;
}
export interface GitHubContentsEntry { readonly sha: string; }

export interface GitHubReleasesClient {
  listReleases(): Promise<readonly GitHubRelease[]>;
  listAssets(releaseId: number): Promise<readonly GitHubReleaseAsset[]>;
  getRelease(releaseId: number): Promise<GitHubRelease>;
  createDraft(input: { readonly tag: string; readonly name: string; readonly body: string; readonly prerelease: boolean; readonly target?: string }): Promise<GitHubRelease>;
  publishDraft(input: { readonly id: number; readonly tag: string; readonly prerelease: boolean; readonly makeLatest: "false" | "true"; readonly name: string; readonly body: string }): Promise<void>;
  deleteAsset(assetId: number): Promise<void>;
  uploadAsset(releaseId: number, name: string, bytes: Uint8Array): Promise<GitHubReleaseAsset>;
  downloadAsset(assetId: number): Promise<Uint8Array>;
  getContents(repoPath: string): Promise<GitHubContentsEntry | null>;
  getLiveFeedJson?(repoPath: string): Promise<string | null>;
  putContents(repoPath: string, bytes: Uint8Array, tag: string, sha?: string): Promise<void>;
  deleteContents?(repoPath: string, tag: string, sha: string): Promise<void>;
}

export interface PublishCliOptions {
  readonly repo: string;
  readonly dir: string;
  readonly version: string;
  readonly tag: string;
  readonly channel: ReleaseChannel;
  readonly stage?: "rc" | "stable";
  readonly name: string;
  readonly sha: string;
  readonly dryRun: boolean;
  readonly highlights?: string;
}

export interface PublishResult {
  readonly outcome: PublishOutcome;
  readonly releaseUrl: string;
  readonly assetCount: number;
  readonly notes: string;
}

export interface GitHubClientOptions {
  readonly token: string;
  readonly fetch?: typeof globalThis.fetch;
  readonly sleep?: (ms: number) => Promise<void>;
  readonly now?: () => number;
  readonly retries?: number;
  readonly maxBackoffMs?: number;
}

export class PublishReleaseError extends Error {
  readonly status?: number;
  constructor(message: string, status?: number) {
    super(message);
    this.name = "PublishReleaseError";
    if (status !== undefined) this.status = status;
  }
}

interface ParsedSemver {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  readonly prerelease: readonly string[];
}

const REPO_PATTERN = /^[\w.-]+\/[\w.-]+$/;
const SHA40_PATTERN = /^[0-9a-f]{40}$/;
const NUMERIC_SEGMENT = /^\d+$/;
const STABLE_VERSION_PATTERN = /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$/;
const NIGHTLY_VERSION_PATTERN =
  /^(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)-nightly\.(?:\d{8}\.)?(?:0|[1-9]\d*)$/;
const SEMVER_PATTERN =
  /^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;
const ALLOWED_GITHUB_HOSTS = new Set(["api.github.com", "uploads.github.com"]);
const GITHUB_API_VERSION = "2022-11-28";

export function feedChannelFor(channel: ReleaseChannel): FeedChannel {
  return channel === "nightly" ? "nightly" : "latest";
}

export function formatReleaseName(channel: ReleaseChannel, version: string, sha: string): string {
  const shortSha = sha.slice(0, 12);
  return channel === "nightly"
    ? `GOAT 2 Nightly ${version} (${shortSha})`
    : `GOAT 2 ${version} (${shortSha})`;
}

export function parseSemver(version: string): ParsedSemver | null {
  const match = SEMVER_PATTERN.exec(version.trim());
  if (!match) return null;
  const [, majorStr, minorStr, patchStr, preStr] = match;
  if (majorStr === undefined || minorStr === undefined || patchStr === undefined) return null;
  if (/^0\d+$/.test(majorStr) || /^0\d+$/.test(minorStr) || /^0\d+$/.test(patchStr)) return null;
  const prerelease = preStr === undefined ? [] : preStr.split(".");
  if (prerelease.some((part) => part.length === 0 || /^0\d+$/.test(part))) return null;
  const major = Number.parseInt(majorStr, 10);
  const minor = Number.parseInt(minorStr, 10);
  const patch = Number.parseInt(patchStr, 10);
  if (![major, minor, patch].every(Number.isSafeInteger)) return null;
  return { major, minor, patch, prerelease };
}

function comparePrereleaseId(left: string, right: string): number {
  const leftNum = NUMERIC_SEGMENT.test(left);
  const rightNum = NUMERIC_SEGMENT.test(right);
  if (leftNum && rightNum) {
    if (left.length !== right.length) return left.length - right.length;
    return left === right ? 0 : left < right ? -1 : 1;
  }
  if (leftNum) return -1;
  if (rightNum) return 1;
  return left === right ? 0 : left < right ? -1 : 1;
}

export function compareSemverVersions(left: string, right: string): number {
  const a = parseSemver(left);
  const b = parseSemver(right);
  if (!a || !b) {
    throw new PublishReleaseError(`Invalid SemVer comparison: "${left}" vs "${right}".`);
  }
  if (a.major !== b.major) return a.major - b.major;
  if (a.minor !== b.minor) return a.minor - b.minor;
  if (a.patch !== b.patch) return a.patch - b.patch;
  if (a.prerelease.length === 0 && b.prerelease.length === 0) return 0;
  if (a.prerelease.length === 0) return 1;
  if (b.prerelease.length === 0) return -1;
  const len = Math.max(a.prerelease.length, b.prerelease.length);
  for (let i = 0; i < len; i += 1) {
    const l = a.prerelease[i];
    const r = b.prerelease[i];
    if (l === undefined) return -1;
    if (r === undefined) return 1;
    const cmp = comparePrereleaseId(l, r);
    if (cmp !== 0) return cmp;
  }
  return 0;
}

export function extractChannelReleaseVersion(
  release: GitHubRelease,
  channel: ReleaseChannel,
): string | null {
  if (release.draft) return null;
  const expectPrerelease = channel === "nightly";
  if (release.prerelease !== expectPrerelease) return null;
  if (!release.tag_name.startsWith("goat2-v")) return null;
  const version = release.tag_name.slice("goat2-v".length);
  const valid =
    channel === "nightly"
      ? NIGHTLY_VERSION_PATTERN.test(version)
      : STABLE_VERSION_PATTERN.test(version);
  return valid ? version : null;
}

export function findNewerPublishedVersion(
  releases: readonly GitHubRelease[],
  channel: ReleaseChannel,
  candidateVersion: string,
): string | null {
  let highestNewer: string | null = null;
  for (const release of releases) {
    const existing = extractChannelReleaseVersion(release, channel);
    if (existing === null) continue;
    if (compareSemverVersions(existing, candidateVersion) > 0) {
      if (highestNewer === null || compareSemverVersions(existing, highestNewer) > 0) {
        highestNewer = existing;
      }
    }
  }
  return highestNewer;
}

export function requiredAssetNames(
  version: string,
  channel: ReleaseChannel,
  sha: string,
): readonly string[] {
  const shortSha = sha.slice(0, 12);
  const feedChannel = feedChannelFor(channel);
  return [
    `GOAT-2-${channel}-${version}-${shortSha}-darwin-arm64.dmg`,
    `GOAT-2-${channel}-${version}-${shortSha}-darwin-arm64.zip`,
    `GOAT-2-${channel}-${version}-${shortSha}-linux-x64.tar.gz`,
    `GOAT-2-${channel}-${version}-${shortSha}-linux-arm64.tar.gz`,
    `GOAT-2-${channel}-${version}-${shortSha}-win-x64-setup.exe`,
    `GOAT-2-${channel}-${version}-${shortSha}-win-arm64-setup.exe`,
    "goat2-host-darwin-arm64.tar.gz",
    "goat2-host-linux-x64.tar.gz",
    "goat2-host-linux-arm64.tar.gz",
    "goat2-host-windows-x64.zip",
    "goat2-host-windows-arm64.zip",
    `goat2-release-manifest-${channel}-${version}-${shortSha}.json`,
    "latest",
    `${feedChannel}.json`,
    `host-${feedChannel}.json`,
    "install-goat2-server.sh",
    "install-goat2-server.ps1",
  ];
}

export function repositorySyncTargets(channel: ReleaseChannel): readonly {
  readonly localName: string;
  readonly repoPath: string;
}[] {
  const feedChannel = feedChannelFor(channel);
  return [
    { localName: `${feedChannel}.json`, repoPath: `feeds/${feedChannel}.json` },
    { localName: `host-${feedChannel}.json`, repoPath: `feeds/host-${feedChannel}.json` },
    { localName: "install-goat2-server.sh", repoPath: "install-goat2-server.sh" },
    { localName: "install-goat2-server.ps1", repoPath: "install-goat2-server.ps1" },
    ...(channel === "stable" ? [{ localName: "latest", repoPath: "latest" }] : []),
  ];
}

export function sha256Hex(bytes: Uint8Array): string {
  return NodeCrypto.createHash("sha256").update(bytes).digest("hex");
}

export function gitBlobSha(bytes: Uint8Array): string {
  const header = Buffer.from(`blob ${bytes.byteLength}\0`, "utf8");
  return NodeCrypto.createHash("sha1").update(header).update(bytes).digest("hex");
}

export function normalizeHighlights(
  raw: string | readonly string[] | undefined,
): readonly string[] {
  if (raw === undefined) return [];
  const items = typeof raw === "string" ? raw.split(/\r?\n/) : raw;
  return items
    .map((line) => line.trim().replace(/^[-*]\s+/, "").trim())
    .filter((line) => line.length > 0);
}

export function validatePublishOptions(options: PublishCliOptions): void {
  if (!REPO_PATTERN.test(options.repo)) throw new PublishReleaseError("--repo must be owner/repository.");
  if (!options.dir || options.dir.trim().length === 0) throw new PublishReleaseError("--dir is required.");
  if (options.channel !== "nightly" && options.channel !== "stable") {
    throw new PublishReleaseError("--channel must be nightly or stable.");
  }
  if (options.stage !== undefined && options.stage !== "stable" && options.stage !== "rc") {
    throw new PublishReleaseError(`--stage must be stable or rc (got "${String(options.stage)}").`);
  }
  if (options.stage === "rc" && options.channel !== "stable") {
    throw new PublishReleaseError("--stage rc is only valid with --channel stable.");
  }
  if (!SHA40_PATTERN.test(options.sha)) {
    throw new PublishReleaseError("--sha must be a 40-character lowercase hex commit SHA.");
  }
  const versionOk =
    options.channel === "nightly"
      ? NIGHTLY_VERSION_PATTERN.test(options.version)
      : STABLE_VERSION_PATTERN.test(options.version);
  if (!versionOk) {
    throw new PublishReleaseError(
      `--version "${options.version}" is not a valid ${options.channel} semver.`,
    );
  }
  const expectedTag = `goat2-v${options.version}`;
  const expectedDryRunTag = `goat2-dryrun-v${options.version}`;
  if (options.dryRun) {
    if (options.tag !== expectedTag && options.tag !== expectedDryRunTag) {
      throw new PublishReleaseError(
        `--tag must be "${expectedTag}" or "${expectedDryRunTag}" for --dry-run.`,
      );
    }
  } else if (options.tag !== expectedTag) {
    throw new PublishReleaseError(`--tag must be "${expectedTag}" (refusing "${options.tag}").`);
  }
  const expectedName = formatReleaseName(options.channel, options.version, options.sha);
  if (options.name !== expectedName) {
    throw new PublishReleaseError(
      `--name must match "${expectedName}" (got "${options.name}").`,
    );
  }
}

export function readAndVerifyLocalReleaseAssets(input: {
  readonly dir: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha: string;
  readonly requireSha256SumsSig?: boolean;
  readonly requireMldsa65Sig?: boolean;
}): readonly LocalReleaseAsset[] {
  const sumsPath = NodePath.join(input.dir, "SHA256SUMS");
  if (!NodeFS.existsSync(sumsPath)) {
    throw new PublishReleaseError(`Missing SHA256SUMS in ${input.dir}.`);
  }
  const sumsBytes = NodeFS.readFileSync(sumsPath);
  const checksums = new Map<string, string>();
  for (const rawLine of sumsBytes.toString("utf8").split(/\r?\n/)) {
    if (rawLine.trim() === "") continue;
    const match = /^([a-f0-9]{64}) [ *](.+)$/i.exec(rawLine);
    const hash = match?.[1];
    const name = match?.[2];
    if (
      hash === undefined ||
      name === undefined ||
      name === "SHA256SUMS" ||
      name === "SHA256SUMS.sig" ||
      name === SHA256SUMS_MLDSA65_SIG_FILE ||
      name === "." ||
      name === ".." ||
      /[/\\\r\n]/.test(name) ||
      checksums.has(name)
    ) {
      throw new PublishReleaseError("Invalid or duplicate SHA256SUMS entry.");
    }
    checksums.set(name, hash.toLowerCase());
  }
  if (checksums.size === 0) throw new PublishReleaseError("SHA256SUMS must not be empty.");

  const required = requiredAssetNames(input.version, input.channel, input.sha);
  const missing = required.filter((name) => !checksums.has(name));
  if (missing.length > 0) {
    throw new PublishReleaseError(
      `SHA256SUMS is missing required release files: ${missing.join(", ")}.`,
    );
  }

  for (const entry of NodeFS.readdirSync(input.dir, { withFileTypes: true })) {
    if (!entry.isFile()) {
      throw new PublishReleaseError(`Release directory contains non-file entry: ${entry.name}.`);
    }
    if (!["SHA256SUMS", "SHA256SUMS.sig", SHA256SUMS_MLDSA65_SIG_FILE].includes(entry.name) && !checksums.has(entry.name)) {
      throw new PublishReleaseError(
        `Release directory contains unexpected file outside SHA256SUMS: ${entry.name}.`,
      );
    }
  }

  const sigPath = NodePath.join(input.dir, "SHA256SUMS.sig");
  const hasSig = NodeFS.existsSync(sigPath);
  if (input.requireSha256SumsSig && !hasSig) {
    throw new PublishReleaseError(`Missing required SHA256SUMS.sig in ${input.dir}.`);
  }
  if (input.requireSha256SumsSig && !checksums.has(RELEASE_PUBLIC_KEY_ASSET)) {
    throw new PublishReleaseError(`SHA256SUMS is missing the ${RELEASE_PUBLIC_KEY_ASSET} required for signature verification.`);
  }
  let sigBytes: Buffer | undefined;
  if (hasSig) {
    const sigStat = NodeFS.lstatSync(sigPath);
    if (!sigStat.isFile() || sigStat.isSymbolicLink() || sigStat.size === 0 || sigStat.size > 4096) {
      throw new PublishReleaseError(
        "Invalid SHA256SUMS.sig (expected non-empty regular file <= 4096 bytes).",
      );
    }
    sigBytes = NodeFS.readFileSync(sigPath);
  }

  // ML-DSA-65 SHA256SUMS signature (R4-PQ-1): published beside SHA256SUMS.sig, never listed in SHA256SUMS.
  const mldsaSigPath = NodePath.join(input.dir, SHA256SUMS_MLDSA65_SIG_FILE);
  const mldsaStat = NodeFS.existsSync(mldsaSigPath) ? NodeFS.lstatSync(mldsaSigPath) : undefined;
  if (input.requireMldsa65Sig && mldsaStat === undefined) {
    throw new PublishReleaseError(`Missing required ${SHA256SUMS_MLDSA65_SIG_FILE} in ${input.dir}.`);
  }
  if (mldsaStat && (!mldsaStat.isFile() || mldsaStat.isSymbolicLink() || mldsaStat.size === 0 || mldsaStat.size > MAX_MLDSA65_SIG_FILE_BYTES)) {
    throw new PublishReleaseError(`Invalid ${SHA256SUMS_MLDSA65_SIG_FILE} (expected non-empty regular file <= ${MAX_MLDSA65_SIG_FILE_BYTES} bytes).`);
  }
  const mldsaSigBytes = mldsaStat ? NodeFS.readFileSync(mldsaSigPath) : undefined;

  const assets: LocalReleaseAsset[] = [];
  for (const [name, expectedSha] of checksums) {
    const filePath = NodePath.join(input.dir, name);
    if (!NodeFS.existsSync(filePath)) {
      throw new PublishReleaseError(`File listed in SHA256SUMS does not exist: ${name}.`);
    }
    const bytes = NodeFS.readFileSync(filePath);
    const actualSha = sha256Hex(bytes);
    if (actualSha !== expectedSha) {
      throw new PublishReleaseError(`Local SHA-256 mismatch for ${name}.`);
    }
    assets.push({ name, size: bytes.byteLength, sha256: actualSha });
  }
  assets.push({ name: "SHA256SUMS", size: sumsBytes.byteLength, sha256: sha256Hex(sumsBytes) });
  if (sigBytes !== undefined) {
    assets.push({ name: "SHA256SUMS.sig", size: sigBytes.byteLength, sha256: sha256Hex(sigBytes) });
  }
  if (mldsaSigBytes !== undefined) {
    assets.push({ name: SHA256SUMS_MLDSA65_SIG_FILE, size: mldsaSigBytes.byteLength, sha256: sha256Hex(mldsaSigBytes) });
  }
  return assets;
}

export function renderReleaseNotes(input: {
  readonly name: string;
  readonly version: string;
  readonly channel: ReleaseChannel;
  readonly sha: string;
  readonly tag: string;
  readonly assets: readonly LocalReleaseAsset[];
  readonly highlights?: string | readonly string[];
}): string {
  const shortSha = input.sha.slice(0, 12);
  const lines: string[] = [
    `# ${input.name}`,
    "",
    `- **Channel**: \`${input.channel}\``,
    `- **Version**: \`${input.version}\``,
    `- **Tag**: \`${input.tag}\``,
    `- **Commit**: \`${input.sha}\` (\`${shortSha}\`)`,
  ];
  const highlights = normalizeHighlights(input.highlights);
  if (highlights.length > 0) {
    lines.push("", "### Highlights", "");
    for (const item of highlights) lines.push(`- ${item}`);
  }
  lines.push("", "## Assets", "");
  for (const asset of input.assets) lines.push(`- \`${asset.name}\` (${asset.size} bytes)`);
  lines.push(...renderChecksumVerification(input.assets));
  return lines.join("\n");
}

function assertAllowedGitHubUrl(rawUrl: string): void {
  let target: URL;
  try {
    target = new URL(rawUrl);
  } catch {
    throw new PublishReleaseError("Invalid GitHub API URL.");
  }
  if (target.protocol !== "https:" || !ALLOWED_GITHUB_HOSTS.has(target.hostname)) {
    throw new PublishReleaseError(`Refusing to send GitHub token to disallowed host: ${target.host}.`);
  }
}

function encodeRepoPath(repoPath: string): string {
  return repoPath.split("/").map((segment) => encodeURIComponent(segment)).join("/");
}

function parseNextLink(linkHeader: string | null): string | undefined {
  if (!linkHeader) return undefined;
  for (const part of linkHeader.split(",")) {
    if (/;\s*rel="next"/.test(part)) {
      const match = /<([^>]+)>/.exec(part);
      if (match?.[1]) return match[1];
    }
  }
  return undefined;
}

function computeRetryDelayMs(
  response: Response,
  attempt: number,
  nowMs: number,
  maxBackoffMs: number,
): number {
  const retryAfter = response.headers.get("retry-after");
  if (retryAfter !== null) {
    if (/^\d+(?:\.\d+)?$/.test(retryAfter)) {
      return Math.min(maxBackoffMs, Math.max(1_000, Number(retryAfter) * 1_000));
    }
    const parsedDate = Date.parse(retryAfter);
    if (!Number.isNaN(parsedDate)) {
      return Math.min(maxBackoffMs, Math.max(1_000, parsedDate - nowMs));
    }
  }
  const reset = response.headers.get("x-ratelimit-reset");
  if (reset !== null && /^\d+$/.test(reset)) {
    return Math.min(maxBackoffMs, Math.max(1_000, Number(reset) * 1_000 - nowMs));
  }
  return Math.min(maxBackoffMs, Math.max(1_000, 1_000 * 2 ** attempt));
}

function isObjectRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function parseGitHubRelease(raw: unknown): GitHubRelease {
  if (!isObjectRecord(raw)) throw new PublishReleaseError("Invalid GitHub release payload.");
  const { id, tag_name, draft, prerelease, html_url, name, published_at } = raw;
  if (typeof id !== "number" || typeof tag_name !== "string" || typeof draft !== "boolean" || typeof prerelease !== "boolean") {
    throw new PublishReleaseError("Malformed GitHub release response.");
  }
  return {
    id, tag_name, draft, prerelease,
    html_url: typeof html_url === "string" ? html_url : undefined,
    name: typeof name === "string" || name === null ? name : undefined,
    published_at: typeof published_at === "string" || published_at === null ? published_at : undefined,
  };
}

function parseGitHubAsset(raw: unknown): GitHubReleaseAsset {
  if (!isObjectRecord(raw)) throw new PublishReleaseError("Invalid GitHub release asset payload.");
  const { id, name, size, digest, state } = raw;
  if (typeof id !== "number" || typeof name !== "string" || typeof size !== "number") {
    throw new PublishReleaseError("Malformed GitHub release asset response.");
  }
  return { id, name, size, digest: typeof digest === "string" || digest === null ? digest : undefined, state: typeof state === "string" ? state : undefined };
}

function parseGitHubContents(raw: unknown): GitHubContentsEntry {
  if (!isObjectRecord(raw) || typeof raw.sha !== "string") {
    throw new PublishReleaseError("Malformed GitHub contents response.");
  }
  return { sha: raw.sha };
}

export function createGitHubReleasesClient(
  repo: string,
  options: GitHubClientOptions,
): GitHubReleasesClient {
  if (!REPO_PATTERN.test(repo)) throw new PublishReleaseError("--repo must be owner/repository.");
  if (!options.token || options.token.trim().length === 0) {
    throw new PublishReleaseError("GOAT_RELEASES_TOKEN is required to publish.");
  }
  const fetchImpl = options.fetch ?? globalThis.fetch;
  const sleepImpl =
    options.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));
  const nowImpl = options.now ?? (() => Date.now());
  const retries = options.retries ?? 4;
  const maxBackoffMs = options.maxBackoffMs ?? 60_000;
  const base = `https://api.github.com/repos/${repo}`;

  async function request(url: string, init: RequestInit = {}, allowNotFound = false): Promise<Response> {
    assertAllowedGitHubUrl(url);
    const headers = new Headers(init.headers);
    headers.set("Authorization", `Bearer ${options.token}`);
    if (!headers.has("Accept")) headers.set("Accept", "application/vnd.github+json");
    headers.set("X-GitHub-Api-Version", GITHUB_API_VERSION);
    headers.set("User-Agent", "goat2-release-publisher");

    for (let attempt = 0; ; attempt++) {
      let response: Response;
      try {
        response = await fetchImpl(url, { ...init, headers });
      } catch {
        if (attempt >= retries) throw new PublishReleaseError("GitHub API network request failed.");
        await sleepImpl(Math.min(maxBackoffMs, 1_000 * 2 ** attempt));
        continue;
      }
      if (response.ok || (allowNotFound && response.status === 404)) return response;

      const bodyText = await response.text().catch(() => "");
      const retryAfter = response.headers.get("retry-after");
      const reset = response.headers.get("x-ratelimit-reset");
      const remaining = response.headers.get("x-ratelimit-remaining");
      const retryable =
        response.status >= 500 ||
        response.status === 429 ||
        (response.status === 403 &&
          (retryAfter !== null ||
            (reset !== null && (remaining === null || remaining === "0")) ||
            /secondary rate limit|abuse detection/i.test(bodyText)));

      if (!retryable || attempt >= retries) {
        throw new PublishReleaseError(`GitHub API request returned HTTP ${response.status}.`, response.status);
      }
      await sleepImpl(computeRetryDelayMs(response, attempt, nowImpl(), maxBackoffMs));
    }
  }

  async function readJson(response: Response): Promise<unknown> {
    const text = await response.text();
    try {
      return JSON.parse(text) as unknown;
    } catch {
      throw new PublishReleaseError("Failed to parse GitHub API JSON response.");
    }
  }

  async function jsonRequest(url: string, method: string, body: unknown): Promise<Response> {
    return request(url, {
      method,
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
  }

  async function listPaginated<T>(url: string, parseItem: (raw: unknown) => T): Promise<T[]> {
    const items: T[] = [];
    const visited = new Set<string>();
    let next: string | undefined = `${url}?per_page=100`;
    while (next !== undefined) {
      if (visited.has(next)) throw new PublishReleaseError("GitHub pagination repeated a page.");
      visited.add(next);
      const response = await request(next);
      const payload = await readJson(response);
      if (!Array.isArray(payload)) {
        throw new PublishReleaseError("Expected array response from GitHub list API.");
      }
      for (const entry of payload) items.push(parseItem(entry));
      next = parseNextLink(response.headers.get("link"));
    }
    return items;
  }

  return {
    listReleases: () => listPaginated(`${base}/releases`, parseGitHubRelease),
    listAssets: (releaseId: number) =>
      listPaginated(`${base}/releases/${releaseId}/assets`, parseGitHubAsset),
    getRelease: async (releaseId: number) => parseGitHubRelease(await readJson(await request(`${base}/releases/${releaseId}`))),
    createDraft: async ({ tag, name, body, prerelease, target = "main" }) =>
      parseGitHubRelease(
        await readJson(
          await jsonRequest(`${base}/releases`, "POST", {
            tag_name: tag,
            target_commitish: target,
            draft: true,
            prerelease,
            make_latest: "false",
            name,
            body,
          }),
        ),
      ),
    publishDraft: async ({ id, tag, prerelease, makeLatest, name, body }) => {
      if (!tag || tag.trim().length === 0) {
        throw new PublishReleaseError("GitHub release PATCH requires explicit tag_name.");
      }
      if (makeLatest === "true" && prerelease) {
        throw new PublishReleaseError("Prerelease must not set make_latest=true.");
      }
      await jsonRequest(`${base}/releases/${id}`, "PATCH", {
        tag_name: tag,
        draft: false,
        prerelease,
        make_latest: makeLatest,
        name,
        body,
      });
    },
    deleteAsset: async (assetId: number) => {
      await request(`${base}/releases/assets/${assetId}`, { method: "DELETE" });
    },
    uploadAsset: async (releaseId: number, name: string, bytes: Uint8Array) => {
      const url = `https://uploads.github.com/repos/${repo}/releases/${releaseId}/assets?name=${encodeURIComponent(name)}`;
      const response = await request(url, {
        method: "POST",
        headers: { "Content-Type": "application/octet-stream" },
        body: Buffer.from(bytes),
      });
      return parseGitHubAsset(await readJson(response));
    },
    downloadAsset: async (assetId: number) => {
      const response = await request(`${base}/releases/assets/${assetId}`, {
        headers: { Accept: "application/octet-stream" },
      });
      return new Uint8Array(await response.arrayBuffer());
    },
    getContents: async (repoPath: string) => {
      const response = await request(`${base}/contents/${encodeRepoPath(repoPath)}?ref=main`, {}, true);
      return response.status === 404 ? null : parseGitHubContents(await readJson(response));
    },
    getLiveFeedJson: async (repoPath: string) => {
      const response = await request(`${base}/contents/${encodeRepoPath(repoPath)}?ref=main`, {}, true);
      if (response.status === 404) return null;
      const p = await readJson(response);
      if (!isObjectRecord(p) || typeof p.content !== "string") throw new PublishReleaseError(`Malformed GitHub contents payload for ${repoPath}.`);
      return Buffer.from(p.content.replace(/\s+/g, ""), "base64").toString("utf8");
    },
    putContents: async (repoPath: string, bytes: Uint8Array, tag: string, sha?: string) => {
      await jsonRequest(`${base}/contents/${encodeRepoPath(repoPath)}`, "PUT", {
        message: `chore: sync ${repoPath} for ${tag}`, content: Buffer.from(bytes).toString("base64"), branch: "main",
        ...(sha === undefined ? {} : { sha }),
      });
    },
    deleteContents: async (repoPath: string, tag: string, sha: string) => {
      await jsonRequest(`${base}/contents/${encodeRepoPath(repoPath)}`, "DELETE", {
        message: `chore: neutralize ${repoPath} for ${tag}`, branch: "main", sha,
      });
    },
  };
}

async function remoteAssetMatches(
  client: GitHubReleasesClient,
  remote: GitHubReleaseAsset,
  local: LocalReleaseAsset,
): Promise<boolean> {
  if (remote.name !== local.name || remote.size !== local.size) return false;
  if (remote.state !== undefined && remote.state !== "uploaded") return false;
  if (typeof remote.digest === "string") {
    const match = /^sha256:([0-9a-f]{64})$/i.exec(remote.digest);
    return match?.[1]?.toLowerCase() === local.sha256;
  }
  return sha256Hex(await client.downloadAsset(remote.id)) === local.sha256;
}

async function allRemoteAssetsMatch(
  client: GitHubReleasesClient,
  releaseId: number,
  localAssets: readonly LocalReleaseAsset[],
): Promise<boolean> {
  const remoteAssets = await client.listAssets(releaseId);
  if (remoteAssets.length !== localAssets.length) return false;
  for (const local of localAssets) {
    const matches = remoteAssets.filter((entry) => entry.name === local.name);
    const candidate = matches[0];
    if (matches.length !== 1 || candidate === undefined) return false;
    if (!(await remoteAssetMatches(client, candidate, local))) return false;
  }
  return true;
}

/**
 * Waits between reads of a file that was just written. GitHub can answer the first read with the old content (Stable
 * v0.1.0, run 52097809198), and a failure here leaves a public release whose feeds are only partly synced.
 */
const SYNC_READ_BACK_WAITS_MS = [1_000, 2_000, 4_000, 8_000, 15_000] as const;

async function syncRepositoryFiles(
  client: GitHubReleasesClient,
  options: PublishCliOptions,
  localByName: ReadonlyMap<string, LocalReleaseAsset>,
  sleep: (ms: number) => Promise<void>,
): Promise<void> {
  for (const target of repositorySyncTargets(options.channel)) {
    const local = localByName.get(target.localName);
    if (!local) throw new PublishReleaseError(`Missing required sync file: ${target.localName}.`);
    const bytes = NodeFS.readFileSync(NodePath.join(options.dir, target.localName));
    if (sha256Hex(bytes) !== local.sha256) {
      throw new PublishReleaseError(`Local asset changed during repo sync: ${target.localName}.`);
    }
    const expectedBlobSha = gitBlobSha(bytes);
    const existing = await client.getContents(target.repoPath);
    if (existing?.sha !== expectedBlobSha) {
      await client.putContents(target.repoPath, bytes, options.tag, existing?.sha);
      let verified = await client.getContents(target.repoPath);
      for (const wait of SYNC_READ_BACK_WAITS_MS) {
        if (verified?.sha === expectedBlobSha) break;
        await sleep(wait);
        verified = await client.getContents(target.repoPath);
      }
      if (verified?.sha !== expectedBlobSha) {
        throw new PublishReleaseError(`Synced repository file verification failed for ${target.repoPath}.`);
      }
    }
  }
}

/** Once a channel shipped an ML-DSA-65 signature it keeps shipping one: hosts that installed it refuse Ed25519 alone. */
export async function refuseMldsa65Rollback(
  client: GitHubReleasesClient,
  releases: readonly GitHubRelease[],
  channel: ReleaseChannel,
  localByName: ReadonlyMap<string, LocalReleaseAsset>,
): Promise<void> {
  if (localByName.has(SHA256SUMS_MLDSA65_SIG_FILE)) return;
  let newest: { readonly release: GitHubRelease; readonly version: string } | null = null;
  for (const release of releases) {
    if (release.draft) continue;
    const version = extractChannelReleaseVersion(release, channel);
    if (version === null) continue;
    if (newest === null || compareSemverVersions(version, newest.version) > 0) newest = { release, version };
  }
  if (newest !== null && (await client.listAssets(newest.release.id)).some((a) => a.name === SHA256SUMS_MLDSA65_SIG_FILE)) {
    throw new PublishReleaseError(
      `Refusing to publish without ${SHA256SUMS_MLDSA65_SIG_FILE}: the previous ${channel} release ${newest.release.tag_name} has one, and hosts that installed it require it.`,
    );
  }
}

export async function publishRelease(input: {
  readonly options: PublishCliOptions;
  readonly client?: GitHubReleasesClient;
  readonly highlights?: string | readonly string[];
  /** Tests pass their own, so that they do not wait. */
  readonly sleep?: (ms: number) => Promise<void>;
}): Promise<PublishResult> {
  const { options } = input;
  validatePublishOptions(options);

  const localAssets = readAndVerifyLocalReleaseAssets({
    dir: options.dir,
    version: options.version,
    channel: options.channel,
    sha: options.sha,
    requireSha256SumsSig: !options.dryRun,
    // Stable hosts refuse any release without it (crates/goat2-host-service/src/update/pq.rs).
    requireMldsa65Sig: !options.dryRun && options.channel === "stable",
  });

  const notes = renderReleaseNotes({
    name: options.name,
    version: options.version,
    channel: options.channel,
    sha: options.sha,
    tag: options.tag,
    assets: localAssets,
    highlights: input.highlights ?? options.highlights,
  });

  const fallbackUrl = `https://github.com/${options.repo}/releases/tag/${options.tag}`;
  if (options.dryRun) {
    return { outcome: "dry-run", releaseUrl: fallbackUrl, assetCount: localAssets.length, notes };
  }

  const client = input.client;
  if (!client) throw new PublishReleaseError("GitHub client is required when --dry-run is not set.");
  const sleep = input.sleep ?? ((ms: number) => new Promise<void>((resolve) => setTimeout(resolve, ms)));

  const isRcStage = options.channel === "stable" && options.stage === "rc";
  const prerelease = options.channel === "nightly" || isRcStage;
  const releases = await client.listReleases();
  const localByName = new Map(localAssets.map((asset) => [asset.name, asset]));
  const existingPublished = releases.find((r) => !r.draft && r.tag_name === options.tag);

  const feedName = feedChannelFor(options.channel);
  const liveSerial = !isRcStage && client.getLiveFeedJson ? parseFeedSerialFromJson(await client.getLiveFeedJson(`feeds/${feedName}.json`)) : null;
  const candidateSerial = liveSerial !== null ? parseFeedSerialFromJson(NodeFS.readFileSync(NodePath.join(options.dir, `${feedName}.json`), "utf8")) : null;

  if (existingPublished) {
    if (existingPublished.prerelease !== prerelease) {
      throw new PublishReleaseError(`Release tag ${options.tag} is already published with mismatched prerelease flag.`);
    }
    if (!(await allRemoteAssetsMatch(client, existingPublished.id, localAssets))) {
      throw new PublishReleaseError(`Release tag ${options.tag} is already published with different bytes.`);
    }
    const serialSuperseded = liveSerial !== null && (candidateSerial === null || liveSerial > candidateSerial);
    if (!isRcStage && findNewerPublishedVersion(releases, options.channel, options.version) === null && !serialSuperseded) {
      await syncRepositoryFiles(client, options, localByName, sleep);
      if (!prerelease) {
        await client.publishDraft({ id: existingPublished.id, tag: options.tag, prerelease: false, makeLatest: "true", name: options.name, body: notes });
      }
    }
    return { outcome: "already-published", releaseUrl: existingPublished.html_url ?? fallbackUrl, assetCount: localAssets.length, notes };
  }

  try { assertMonotonicFeedSerial({ candidateSerial, liveSerial, channelLabel: options.channel }); } catch (error) {
    throw new PublishReleaseError(error instanceof Error ? error.message : String(error));
  }

  const newerVersion = findNewerPublishedVersion(releases, options.channel, options.version);
  if (newerVersion !== null) {
    throw new PublishReleaseError(
      `Refusing to publish superseded ${options.channel} version ${options.version}: newer release ${newerVersion} is already published`,
    );
  }
  await refuseMldsa65Rollback(client, releases, options.channel, localByName);

  let draft = releases.find((release) => release.draft && release.tag_name === options.tag);
  if (!draft) {
    draft = await client.createDraft({
      tag: options.tag,
      name: options.name,
      body: notes,
      prerelease,
      target: "main",
    });
  }
  if (!draft.draft) throw new PublishReleaseError("Refusing to reconcile a published release.");

  const retained = new Set<string>();
  for (const remote of await client.listAssets(draft.id)) {
    const local = localByName.get(remote.name);
    if (!local || retained.has(remote.name) || !(await remoteAssetMatches(client, remote, local))) {
      await client.deleteAsset(remote.id);
    } else {
      retained.add(remote.name);
    }
  }

  for (const asset of localAssets) {
    if (retained.has(asset.name)) continue;
    const bytes = NodeFS.readFileSync(NodePath.join(options.dir, asset.name));
    if (bytes.byteLength !== asset.size || sha256Hex(bytes) !== asset.sha256) {
      throw new PublishReleaseError(`Local asset changed during publish: ${asset.name}.`);
    }
    await client.uploadAsset(draft.id, asset.name, bytes);
  }

  if (!(await allRemoteAssetsMatch(client, draft.id, localAssets))) {
    throw new PublishReleaseError("Draft assets differ after reconciliation.");
  }

  // Stage 1: publish non-draft with explicit tag_name and make_latest="false", verify public tag + assets + feeds.
  await client.publishDraft({ id: draft.id, tag: options.tag, prerelease, makeLatest: "false", name: options.name, body: notes });
  const published = await client.getRelease(draft.id);
  if (published.draft || published.tag_name !== options.tag || published.prerelease !== prerelease) {
    throw new PublishReleaseError(`Published release must be a non-draft ${prerelease ? "prerelease" : "stable release"} for ${options.tag}.`);
  }
  if (!(await allRemoteAssetsMatch(client, published.id, localAssets))) {
    throw new PublishReleaseError("Published release assets failed post-publish verification.");
  }
  if (!isRcStage) await syncRepositoryFiles(client, options, localByName, sleep);
  // Stage 2: promote stable non-prerelease to make_latest="true" only after public tag, assets, and feeds are verified.
  if (!prerelease) {
    await client.publishDraft({ id: published.id, tag: options.tag, prerelease: false, makeLatest: "true", name: options.name, body: notes });
  }
  return { outcome: "published", releaseUrl: published.html_url ?? fallbackUrl, assetCount: localAssets.length, notes };
}

export function parsePublishCliArgs(
  argv: readonly string[],
  env: NodeJS.ProcessEnv = {},
): PublishCliOptions {
  let repo = "";
  let dir = "";
  let version = "";
  let tag = "";
  let channel = "";
  let name = "";
  let sha = "";
  let stage: "rc" | "stable" | undefined;
  let dryRun = false;
  let highlights: string | undefined;

  const takeValue = (flag: string, index: number): string => {
    const value = argv[index + 1];
    if (value === undefined || value.startsWith("--")) throw new PublishReleaseError(`${flag} requires a value.`);
    return value;
  };

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--repo") { repo = takeValue(arg, i); i += 1; }
    else if (arg === "--dir") { dir = takeValue(arg, i); i += 1; }
    else if (arg === "--version") { version = takeValue(arg, i); i += 1; }
    else if (arg === "--tag") { tag = takeValue(arg, i); i += 1; }
    else if (arg === "--channel") { channel = takeValue(arg, i); i += 1; }
    else if (arg === "--stage") { const s = takeValue(arg, i); if (s !== "rc" && s !== "stable") throw new PublishReleaseError("--stage must be stable or rc."); stage = s; i += 1; }
    else if (arg === "--name") { name = takeValue(arg, i); i += 1; }
    else if (arg === "--sha") { sha = takeValue(arg, i); i += 1; }
    else if (arg === "--highlights") { highlights = takeValue(arg, i); i += 1; }
    else if (arg === "--dry-run") { dryRun = true; }
    else throw new PublishReleaseError(`Unknown argument: ${String(arg)}`);
  }

  if (channel !== "nightly" && channel !== "stable") throw new PublishReleaseError("--channel must be nightly or stable.");
  if (channel === "stable" && !dryRun) {
    const hold = environmentHold(env);
    if (hold) throw new PublishReleaseError(`Stable publication blocked: ${hold} is active.`);
  }
  const rawHighlights = highlights ?? env.GOAT2_RELEASE_HIGHLIGHTS;
  const trimmedHighlights = rawHighlights !== undefined && rawHighlights.trim().length > 0 ? rawHighlights : undefined;

  const parsed: PublishCliOptions = {
    repo, dir, version, tag, channel, name, sha, dryRun,
    ...(stage !== undefined ? { stage } : {}),
    ...(trimmedHighlights !== undefined ? { highlights: trimmedHighlights } : {}),
  };
  validatePublishOptions(parsed);
  return parsed;
}

export function writePublishOutputs(
  result: PublishResult,
  env: NodeJS.ProcessEnv = NodeProcess.env,
): void {
  const lines = [`release_url=${result.releaseUrl}`, `outcome=${result.outcome}`];
  for (const line of lines) NodeProcess.stdout.write(`${line}\n`);
  const outputPath = env.GITHUB_OUTPUT?.trim();
  if (outputPath) NodeFS.appendFileSync(outputPath, `${lines.join("\n")}\n`, "utf8");
}

async function runCli(): Promise<void> {
  const options = parsePublishCliArgs(NodeProcess.argv.slice(2), NodeProcess.env);
  const token = NodeProcess.env.GOAT_RELEASES_TOKEN?.trim() ?? "";
  const client = options.dryRun ? undefined : createGitHubReleasesClient(options.repo, { token });
  const result = await publishRelease({ options, client });
  writePublishOutputs(result);
}

if (import.meta.main) {
  runCli().catch((error: unknown) => {
    const message = error instanceof Error ? error.message : String(error);
    NodeProcess.stderr.write(`publish-release: ${message}\n`);
    NodeProcess.exit(1);
  });
}
