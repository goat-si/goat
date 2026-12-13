export const ANDROID_RELEASES_REPOSITORY = "goat-si/goat2-releases";
export const ANDROID_RELEASE_TAG_PREFIX = "goat2-android-v";
export const ANDROID_RELEASES_API_URL =
  `https://api.github.com/repos/${ANDROID_RELEASES_REPOSITORY}/releases?per_page=100`;
export const ANDROID_RELEASE_DOWNLOAD_PREFIX =
  `https://github.com/${ANDROID_RELEASES_REPOSITORY}/releases/download/`;

export const SUPPORTED_ANDROID_ABIS = ["arm64-v8a", "armeabi-v7a", "x86_64", "x86"] as const;
export type AndroidAbi = (typeof SUPPORTED_ANDROID_ABIS)[number];

export const DEFAULT_RELEASE_CHECK_TTL_MS = 15 * 60 * 1000;
export const DEFAULT_RELEASE_CHECK_TIMEOUT_MS = 12 * 1000;
export const MAX_RELEASE_API_PAGES = 3;
const DEFAULT_RATE_LIMIT_BACKOFF_MS = 5 * 60 * 1000;
const MAX_RATE_LIMIT_BACKOFF_MS = 60 * 60 * 1000;

export interface GitHubReleaseAsset {
  readonly name: string;
  readonly size: number;
  readonly browser_download_url: string;
}

export interface GitHubReleasePayload {
  readonly tag_name: string;
  readonly name: string | null;
  readonly body: string | null;
  readonly draft?: boolean;
  readonly prerelease?: boolean;
  readonly published_at: string | null;
  readonly html_url?: string;
  readonly assets: readonly GitHubReleaseAsset[];
}

export interface ParsedAndroidVersion {
  readonly raw: string;
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  readonly prerelease: readonly (number | string)[];
}

export interface AndroidReleaseBodyMetadata {
  readonly versionCode: number | null;
  readonly versionName: string | null;
  readonly packageName: string | null;
}

export interface MatchedAndroidApkAsset {
  readonly abi: AndroidAbi;
  readonly apkFileName: string;
  readonly apkDownloadUrl: string;
  readonly apkSizeBytes: number;
  readonly sha256FileName: string;
  readonly sha256DownloadUrl: string;
}

export interface AndroidReleaseCandidate {
  readonly tagName: string;
  readonly versionName: string;
  readonly versionCode: number | null;
  readonly packageName: string | null;
  readonly displayName: string;
  readonly publishedAt: string | null;
  readonly releaseUrl: string;
  readonly asset: MatchedAndroidApkAsset;
}

export interface InstalledAndroidAppInfo {
  readonly packageName: string;
  readonly versionName: string;
  readonly versionCode: number;
  readonly supportedAbis: readonly string[];
}

export type AndroidReleaseCheckResult =
  | { readonly status: "available"; readonly release: AndroidReleaseCandidate; readonly fromCache: boolean }
  | { readonly status: "up-to-date"; readonly fromCache: boolean }
  | { readonly status: "skipped"; readonly reason: "offline" | "background" | "rate-limited" }
  | {
      readonly status: "error";
      readonly code: "offline" | "rate-limited" | "network" | "invalid-response";
      readonly message: string;
      readonly retryAfterMs?: number;
    };

export interface AndroidReleaseCheckerOptions {
  readonly fetchImpl?: typeof fetch;
  readonly now?: () => number;
  readonly isOnline?: () => Promise<boolean>;
  readonly isForeground?: () => boolean;
  readonly cacheTtlMs?: number;
  readonly timeoutMs?: number;
  readonly maxPages?: number;
}

export interface AndroidReleaseChecker {
  readonly check: (
    installed: InstalledAndroidAppInfo,
    options?: { readonly manual?: boolean },
  ) => Promise<AndroidReleaseCheckResult>;
  readonly resetCache: () => void;
}

const SEMVER_PATTERN = /^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?(?:\+[0-9A-Za-z.-]+)?$/;
const SAFE_APK_FILENAME_PATTERN = /^[A-Za-z0-9][A-Za-z0-9._-]*\.apk$/;
const BODY_VERSION_CODE_PATTERN = /versionCode\s+(\d+)/i;
const BODY_VERSION_NAME_PATTERN = /versionName\s+([0-9A-Za-z._-]+)/i;
const BODY_PACKAGE_PATTERN = /Package:\s*`?([A-Za-z][A-Za-z0-9_]*(?:\.[A-Za-z][A-Za-z0-9_]*)+)`?/i;
const NEXT_LINK_PATTERN = /<([^>]+)>;\s*rel="next"/i;

export function parseAndroidVersion(rawInput: string): ParsedAndroidVersion | null {
  const trimmed = rawInput.trim();
  const normalized = trimmed.startsWith(ANDROID_RELEASE_TAG_PREFIX)
    ? trimmed.slice(ANDROID_RELEASE_TAG_PREFIX.length)
    : trimmed.startsWith("v")
      ? trimmed.slice(1)
      : trimmed;
  const match = SEMVER_PATTERN.exec(normalized);
  if (match === null) return null;

  const major = Number(match[1]);
  const minor = Number(match[2]);
  const patch = Number(match[3]);
  if (!Number.isSafeInteger(major) || !Number.isSafeInteger(minor) || !Number.isSafeInteger(patch)) {
    return null;
  }

  const prereleaseRaw = match[4];
  const prerelease: (number | string)[] =
    prereleaseRaw === undefined
      ? []
      : prereleaseRaw
          .split(".")
          .filter((part) => part.length > 0)
          .map((part) => (/^\d+$/.test(part) ? Number(part) : part.toLowerCase()));

  return { raw: normalized, major, minor, patch, prerelease };
}

/** Standard SemVer precedence comparison (-1 if a < b, 0 if equal, 1 if a > b). */
export function compareAndroidVersions(a: ParsedAndroidVersion, b: ParsedAndroidVersion): number {
  if (a.major !== b.major) return a.major > b.major ? 1 : -1;
  if (a.minor !== b.minor) return a.minor > b.minor ? 1 : -1;
  if (a.patch !== b.patch) return a.patch > b.patch ? 1 : -1;

  const aPre = a.prerelease;
  const bPre = b.prerelease;
  if (aPre.length === 0 && bPre.length === 0) return 0;
  if (aPre.length === 0) return 1;
  if (bPre.length === 0) return -1;

  const limit = Math.max(aPre.length, bPre.length);
  for (let index = 0; index < limit; index += 1) {
    const left = aPre[index];
    const right = bPre[index];
    if (left === undefined) return -1;
    if (right === undefined) return 1;
    if (left === right) continue;
    if (typeof left === "number" && typeof right === "number") {
      return left > right ? 1 : -1;
    }
    if (typeof left === "number") return -1;
    if (typeof right === "number") return 1;
    return left > right ? 1 : -1;
  }
  return 0;
}

export function parseAndroidReleaseBodyMetadata(body: string | null): AndroidReleaseBodyMetadata {
  if (!body) return { versionCode: null, versionName: null, packageName: null };
  const codeMatch = BODY_VERSION_CODE_PATTERN.exec(body);
  const parsedCode = codeMatch ? Number(codeMatch[1]) : NaN;
  const versionCode = Number.isSafeInteger(parsedCode) && parsedCode > 0 ? parsedCode : null;
  const versionName = BODY_VERSION_NAME_PATTERN.exec(body)?.[1] ?? null;
  const packageName = BODY_PACKAGE_PATTERN.exec(body)?.[1] ?? null;
  return { versionCode, versionName, packageName };
}

export function isPinnedGitHubReleaseDownloadUrl(rawUrl: string): boolean {
  if (!rawUrl.startsWith(ANDROID_RELEASE_DOWNLOAD_PREFIX)) return false;
  try {
    const parsed = new URL(rawUrl);
    if (parsed.protocol !== "https:") return false;
    if (parsed.hostname.toLowerCase() !== "github.com") return false;
    if (parsed.username !== "" || parsed.password !== "") return false;
    if (parsed.port !== "" && parsed.port !== "443") return false;
    if (parsed.pathname.includes("..") || rawUrl.includes("\\")) return false;
    return parsed.pathname.startsWith(`/${ANDROID_RELEASES_REPOSITORY}/releases/download/`);
  } catch {
    return false;
  }
}

export function isReleaseNewerThanInstalled(
  installed: Pick<InstalledAndroidAppInfo, "versionName" | "versionCode">,
  release: Pick<AndroidReleaseCandidate, "tagName" | "versionName" | "versionCode">,
): boolean {
  if (
    installed.versionCode > 0 &&
    release.versionCode !== null &&
    release.versionCode > 0
  ) {
    return release.versionCode > installed.versionCode;
  }
  const installedSemver = parseAndroidVersion(installed.versionName);
  const releaseSemver =
    parseAndroidVersion(release.versionName) ?? parseAndroidVersion(release.tagName);
  if (installedSemver === null || releaseSemver === null) return false;
  return compareAndroidVersions(releaseSemver, installedSemver) > 0;
}

/**
 * Selects the highest-priority ABI APK + paired `.sha256` sidecar matching the device's supported ABIs.
 * Uses exact `-${abi}.apk` suffix matching so `x86` never matches `x86_64`, and fails closed when
 * the `.sha256` sidecar is missing or either URL fails GitHub release pinning.
 */
export function selectAndroidReleaseAsset(
  assets: readonly GitHubReleaseAsset[],
  supportedAbis: readonly string[],
): MatchedAndroidApkAsset | null {
  const byName = new Map<string, GitHubReleaseAsset>();
  for (const asset of assets) {
    byName.set(asset.name, asset);
  }

  for (const candidateAbi of supportedAbis) {
    if (!isSupportedAndroidAbi(candidateAbi)) continue;
    const suffix = `-${candidateAbi}.apk`;
    const apkAsset = assets.find(
      (asset) =>
        asset.name.endsWith(suffix) &&
        SAFE_APK_FILENAME_PATTERN.test(asset.name) &&
        !asset.name.includes(".."),
    );
    if (apkAsset === undefined) continue;
    const sha256Asset = byName.get(`${apkAsset.name}.sha256`);
    if (sha256Asset === undefined) continue;
    if (
      !isPinnedGitHubReleaseDownloadUrl(apkAsset.browser_download_url) ||
      !isPinnedGitHubReleaseDownloadUrl(sha256Asset.browser_download_url)
    ) {
      continue;
    }
    return {
      abi: candidateAbi,
      apkFileName: apkAsset.name,
      apkDownloadUrl: apkAsset.browser_download_url,
      apkSizeBytes: apkAsset.size,
      sha256FileName: sha256Asset.name,
      sha256DownloadUrl: sha256Asset.browser_download_url,
    };
  }
  return null;
}

export function selectLatestAndroidRelease(
  releases: readonly GitHubReleasePayload[],
  installed: InstalledAndroidAppInfo,
): AndroidReleaseCandidate | null {
  const candidates: AndroidReleaseCandidate[] = [];

  for (const release of releases) {
    if (release.draft === true) continue;
    if (!release.tag_name.startsWith(ANDROID_RELEASE_TAG_PREFIX)) continue;

    const bodyMeta = parseAndroidReleaseBodyMetadata(release.body);
    // Avoid offering a production APK to a dev/preview package that cannot install over it.
    if (
      bodyMeta.packageName !== null &&
      installed.packageName !== "" &&
      bodyMeta.packageName !== installed.packageName
    ) {
      continue;
    }

    const asset = selectAndroidReleaseAsset(release.assets, installed.supportedAbis);
    if (asset === null) continue;

    const tagVersion = release.tag_name.slice(ANDROID_RELEASE_TAG_PREFIX.length);
    const versionName = bodyMeta.versionName ?? tagVersion;
    const fallbackUrl = `https://github.com/${ANDROID_RELEASES_REPOSITORY}/releases/tag/${encodeURIComponent(release.tag_name)}`;
    candidates.push({
      tagName: release.tag_name,
      versionName,
      versionCode: bodyMeta.versionCode,
      packageName: bodyMeta.packageName,
      displayName: release.name?.trim() || versionName,
      publishedAt: release.published_at,
      releaseUrl: release.html_url || fallbackUrl,
      asset,
    });
  }

  if (candidates.length === 0) return null;

  // Use copy + sort (Hermes does not ship Array.prototype.toSorted).
  const sorted = [...candidates].sort((left, right) => {
    if (left.versionCode !== null && right.versionCode !== null && left.versionCode !== right.versionCode) {
      return right.versionCode - left.versionCode;
    }
    const leftVer = parseAndroidVersion(left.versionName) ?? parseAndroidVersion(left.tagName);
    const rightVer = parseAndroidVersion(right.versionName) ?? parseAndroidVersion(right.tagName);
    if (leftVer !== null && rightVer !== null) {
      const cmp = compareAndroidVersions(rightVer, leftVer);
      if (cmp !== 0) return cmp;
    }
    return (right.publishedAt ?? "").localeCompare(left.publishedAt ?? "");
  });

  return sorted[0] ?? null;
}

function isSupportedAndroidAbi(value: string): value is AndroidAbi {
  return (SUPPORTED_ANDROID_ABIS as readonly string[]).includes(value);
}

function parseNextGitHubReleasesPageUrl(linkHeader: string | null): string | null {
  if (!linkHeader) return null;
  const match = NEXT_LINK_PATTERN.exec(linkHeader);
  const nextUrl = match?.[1]?.trim();
  if (!nextUrl) return null;
  try {
    const parsed = new URL(nextUrl);
    if (parsed.protocol !== "https:" || parsed.hostname.toLowerCase() !== "api.github.com") {
      return null;
    }
    if (!parsed.pathname.startsWith(`/repos/${ANDROID_RELEASES_REPOSITORY}/releases`)) {
      return null;
    }
    return parsed.toString();
  } catch {
    return null;
  }
}

function parseRateLimitBackoffMs(headers: Headers, nowMs: number): number {
  const retryAfter = headers.get("retry-after");
  if (retryAfter !== null) {
    const seconds = Number(retryAfter.trim());
    if (Number.isFinite(seconds) && seconds > 0) {
      return Math.min(MAX_RATE_LIMIT_BACKOFF_MS, Math.ceil(seconds * 1000));
    }
  }
  const resetHeader = headers.get("x-ratelimit-reset");
  if (resetHeader !== null) {
    const resetSeconds = Number(resetHeader.trim());
    if (Number.isFinite(resetSeconds) && resetSeconds > 0) {
      const deltaMs = resetSeconds * 1000 - nowMs;
      if (deltaMs > 0) return Math.min(MAX_RATE_LIMIT_BACKOFF_MS, deltaMs);
    }
  }
  return DEFAULT_RATE_LIMIT_BACKOFF_MS;
}

function isRateLimitedResponse(status: number, headers: Headers): boolean {
  if (status === 429) return true;
  if (status === 403 && headers.get("x-ratelimit-remaining") === "0") return true;
  return false;
}

export function createAndroidReleaseChecker(
  options: AndroidReleaseCheckerOptions = {},
): AndroidReleaseChecker {
  const fetchImpl = options.fetchImpl ?? fetch;
  const now = options.now ?? (() => Date.now());
  const cacheTtlMs = options.cacheTtlMs ?? DEFAULT_RELEASE_CHECK_TTL_MS;
  const timeoutMs = options.timeoutMs ?? DEFAULT_RELEASE_CHECK_TIMEOUT_MS;
  const maxPages = options.maxPages ?? MAX_RELEASE_API_PAGES;

  let cachedReleases: readonly GitHubReleasePayload[] | null = null;
  let cachedPageOneEtag: string | null = null;
  let lastCheckedAtMs = 0;
  let rateLimitedUntilMs = 0;

  function evaluateCached(installed: InstalledAndroidAppInfo, fromCache: boolean): AndroidReleaseCheckResult {
    const latest = selectLatestAndroidRelease(cachedReleases ?? [], installed);
    if (latest !== null && isReleaseNewerThanInstalled(installed, latest)) {
      return { status: "available", release: latest, fromCache };
    }
    return { status: "up-to-date", fromCache };
  }

  return {
    resetCache() {
      cachedReleases = null;
      cachedPageOneEtag = null;
      lastCheckedAtMs = 0;
      rateLimitedUntilMs = 0;
    },

    async check(installed, callOptions = {}) {
      const manual = callOptions.manual === true;
      const currentMs = now();

      if (!manual && options.isForeground && !options.isForeground()) {
        return { status: "skipped", reason: "background" };
      }

      if (options.isOnline) {
        const online = await options.isOnline().catch(() => true);
        if (!online) {
          return manual
            ? { status: "error", code: "offline", message: "Device is offline." }
            : { status: "skipped", reason: "offline" };
        }
      }

      if (currentMs < rateLimitedUntilMs) {
        if (!manual && cachedReleases !== null) {
          return evaluateCached(installed, true);
        }
        return manual
          ? {
              status: "error",
              code: "rate-limited",
              message: "GitHub update check is temporarily rate-limited.",
              retryAfterMs: rateLimitedUntilMs - currentMs,
            }
          : { status: "skipped", reason: "rate-limited" };
      }

      if (!manual && cachedReleases !== null && currentMs - lastCheckedAtMs < cacheTtlMs) {
        return evaluateCached(installed, true);
      }

      const collected: GitHubReleasePayload[] = [];
      let nextUrl: string | null = ANDROID_RELEASES_API_URL;
      let pageCount = 0;

      while (nextUrl !== null && pageCount < maxPages) {
        pageCount += 1;
        const controller = new AbortController();
        const timer = setTimeout(() => controller.abort(), timeoutMs);
        let response: Response;
        try {
          const headers: Record<string, string> = {
            Accept: "application/vnd.github+json",
          };
          if (pageCount === 1 && cachedPageOneEtag !== null) {
            headers["If-None-Match"] = cachedPageOneEtag;
          }
          response = await fetchImpl(nextUrl, { headers, signal: controller.signal });
        } catch (error) {
          clearTimeout(timer);
          return {
            status: "error",
            code: "network",
            message: error instanceof Error ? error.message : "Could not reach GitHub Releases.",
          };
        }
        clearTimeout(timer);

        if (response.status === 304 && pageCount === 1 && cachedReleases !== null) {
          lastCheckedAtMs = now();
          return evaluateCached(installed, true);
        }

        if (isRateLimitedResponse(response.status, response.headers)) {
          const backoffMs = parseRateLimitBackoffMs(response.headers, now());
          rateLimitedUntilMs = now() + backoffMs;
          return {
            status: "error",
            code: "rate-limited",
            message: "GitHub API rate limit reached.",
            retryAfterMs: backoffMs,
          };
        }

        if (!response.ok) {
          return {
            status: "error",
            code: "network",
            message: `GitHub Releases returned HTTP ${response.status}.`,
          };
        }

        let pagePayload: unknown;
        try {
          pagePayload = await response.json();
        } catch {
          return {
            status: "error",
            code: "invalid-response",
            message: "GitHub Releases response was not valid JSON.",
          };
        }

        if (!Array.isArray(pagePayload)) {
          return {
            status: "error",
            code: "invalid-response",
            message: "GitHub Releases response did not contain a release list.",
          };
        }

        if (pageCount === 1) {
          const etag = response.headers.get("etag");
          if (etag) cachedPageOneEtag = etag;
        }

        for (const item of pagePayload) {
          if (isGitHubReleasePayload(item)) {
            collected.push(item);
          }
        }

        // Stop paging as soon as we find a matching Android release for this device.
        const earlyCandidate = selectLatestAndroidRelease(collected, installed);
        if (earlyCandidate !== null) break;

        nextUrl = parseNextGitHubReleasesPageUrl(response.headers.get("link"));
      }

      cachedReleases = collected;
      lastCheckedAtMs = now();
      return evaluateCached(installed, false);
    },
  };
}

function isGitHubReleasePayload(value: unknown): value is GitHubReleasePayload {
  if (typeof value !== "object" || value === null) return false;
  const record = value as Record<string, unknown>;
  return typeof record.tag_name === "string" && Array.isArray(record.assets);
}
