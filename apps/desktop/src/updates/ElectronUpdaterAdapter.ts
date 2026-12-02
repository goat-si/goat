import { createHash } from "node:crypto";
import { lstat, mkdir, open, readFile, rename, rm, stat, writeFile } from "node:fs/promises";
import { basename, resolve, sep } from "node:path";
import { compareSemverVersions, parseSemver } from "./semver.ts";
import {
  captureBundleSnapshot,
  digestHexEqual,
  hashFileOnDisk,
  isArtifactFingerprintSwapped,
  isBundleSnapshotSwapped,
  parseContentRange,
  parseSha512Hex,
  parseSignatureBytes,
  verifyDetachedSignatureFile,
  type ArtifactFingerprint,
  type BundleSnapshot,
} from "./updateIntegrity.ts";
import type {
  DownloadedUpdateInfo,
  UpdateInfo,
  UpdaterEvent,
  UpdaterListener,
  UpdaterPort,
} from "./UpdaterPort.ts";

export interface NativeAutoUpdaterLike {
  quitAndInstall(): void | Promise<void>;
}

export interface UpdateFeedArtifact {
  readonly url: string;
  readonly sha256?: string;
  readonly sha512?: string;
  readonly signature?: string;
  readonly signatureAlgorithm?: string;
  readonly size?: number;
  readonly fileName?: string;
}

export interface UpdateFeedManifest {
  readonly version: string;
  readonly url?: string;
  readonly sha256?: string;
  readonly sha512?: string;
  readonly signature?: string;
  readonly signatureAlgorithm?: string;
  readonly size?: number;
  readonly fileName?: string;
  readonly releaseDate?: string;
  readonly releaseName?: string;
  readonly releaseNotes?: unknown;
  readonly platforms?: Readonly<Record<string, UpdateFeedArtifact>>;
}

export interface ElectronUpdaterAdapterOptions {
  readonly currentVersion: string;
  readonly cacheDir: string;
  readonly feedBaseUrl?: string | null;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly fetch?: typeof globalThis.fetch;
  readonly requestTimeoutMs?: number;
  readonly downloadTimeoutMs?: number;
  readonly maxDownloadBytes?: number;
  readonly nativeAutoUpdater?: NativeAutoUpdaterLike;
  /** Trusted PEM-encoded public keys used for detached artifact signature verification. */
  readonly trustedPublicKeysPem?: readonly string[];
  /** Explicit fail-closed reason when release public key resolution failed or is missing. */
  readonly trustedPublicKeysError?: string;
  /** When true, refuse any artifact that lacks a valid detached cryptographic signature. */
  readonly requireSignature?: boolean;
  /** Optional path to the running application bundle or executable monitored for swap tampering. */
  readonly bundlePath?: string;
  /**
   * Signature/trust verification hook executed BEFORE `onBeforeQuitAndInstall` or `installUpdate`.
   * Required whenever `installUpdate` is supplied so no unsigned artifact can ever be opened or run.
   */
  readonly verifyDownloadedArtifact?: (
    downloadedFile: string,
    info: DownloadedUpdateInfo,
  ) => void | Promise<void>;
  readonly onBeforeQuitAndInstall?: (
    downloadedFile: string,
    info: DownloadedUpdateInfo,
  ) => void | Promise<void>;
  readonly installUpdate?: (
    downloadedFile: string,
    info: DownloadedUpdateInfo,
  ) => void | Promise<void>;
}

interface PendingOffer {
  readonly version: string;
  readonly artifactUrl: string;
  readonly sha256: string | null;
  readonly sha512Hex: string | null;
  readonly signature: Buffer | null;
  readonly signatureAlgorithm: string | null;
  readonly expectedSize: number;
  readonly targetFileName: string;
  readonly info: UpdateInfo;
}

interface PartialMeta {
  readonly url: string;
  readonly expectedSize: number;
  readonly sha256: string | null;
  readonly sha512Hex: string | null;
  readonly etag: string | null;
  readonly lastModified: string | null;
}

const DEFAULT_REQUEST_TIMEOUT_MS = 30_000;
const DEFAULT_DOWNLOAD_TIMEOUT_MS = 10 * 60_000;
const DEFAULT_MAX_DOWNLOAD_BYTES = 2 * 1024 * 1024 * 1024; // 2 GiB
const MAX_REDIRECT_HOPS = 3;
const SAFE_CHANNEL_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/iu;
const SHA256_HEX_RE = /^[0-9a-f]{64}$/iu;
const LOOPBACK_HOSTS: ReadonlySet<string> = new Set(["127.0.0.1", "localhost", "::1", "[::1]"]);
const REDIRECT_STATUSES: ReadonlySet<number> = new Set([301, 302, 303, 307, 308]);

export function validateFeedUrl(rawUrl: string): URL {
  let parsed: URL;
  try {
    parsed = new URL(rawUrl);
  } catch {
    throw new Error("Update URL is malformed.");
  }
  if (parsed.username !== "" || parsed.password !== "") {
    throw new Error("Update URL must not contain embedded credentials.");
  }
  if (parsed.protocol === "https:") return parsed;
  if (parsed.protocol === "http:" && LOOPBACK_HOSTS.has(parsed.hostname.toLowerCase())) {
    return parsed;
  }
  throw new Error(`Update URL must use HTTPS (got ${parsed.protocol}).`);
}

function validateSafeFileName(candidate: string): string {
  const trimmed = candidate.trim();
  if (
    trimmed.length === 0 ||
    trimmed.length > 180 ||
    trimmed === "." ||
    trimmed === ".." ||
    trimmed.includes("/") ||
    trimmed.includes("\\") ||
    trimmed.includes("\0") ||
    trimmed.includes("..") ||
    basename(trimmed) !== trimmed
  ) {
    throw new Error("Update artifact filename is unsafe.");
  }
  if (!/^[a-zA-Z0-9._-]+$/u.test(trimmed)) {
    throw new Error("Update artifact filename contains disallowed characters.");
  }
  return trimmed;
}

function resolveArtifactFileName(explicitFileName: unknown, artifactUrl: URL, version: string): string {
  if (explicitFileName !== undefined) {
    if (typeof explicitFileName !== "string") {
      throw new Error("Update manifest fileName must be a string.");
    }
    return validateSafeFileName(explicitFileName);
  }
  const urlBase = decodeURIComponent(basename(artifactUrl.pathname));
  if (urlBase.length > 0 && urlBase !== "/" && /^[a-zA-Z0-9._-]+$/u.test(urlBase) && !urlBase.includes("..")) {
    return validateSafeFileName(urlBase);
  }
  const safeVersion = version.replace(/[^a-zA-Z0-9._-]/gu, "_");
  return validateSafeFileName(`goat2-update-${safeVersion}.bin`);
}

function resolveContainedPath(cacheDir: string, fileName: string): string {
  const root = resolve(cacheDir);
  const full = resolve(root, fileName);
  const prefix = root.endsWith(sep) ? root : `${root}${sep}`;
  if (!full.startsWith(prefix)) {
    throw new Error("Resolved update path escapes cache directory.");
  }
  return full;
}

function isRecord(value: unknown): value is Record<string, unknown> {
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
      throw new Error("Update manifest platforms field must be an object.");
    }
    const exact = platforms[`${platform}-${arch}`];
    if (isRecord(exact)) return exact;
    const byPlatform = platforms[platform];
    if (isRecord(byPlatform)) return byPlatform;
    if (manifest["url"] === undefined) {
      throw new Error(`No update artifact available for ${platform}-${arch}.`);
    }
  }
  return manifest;
}

function parseOfferFromManifest(
  rawManifest: unknown,
  manifestUrl: URL,
  platform: NodeJS.Platform,
  arch: string,
): PendingOffer {
  if (!isRecord(rawManifest)) {
    throw new Error("Update manifest must be a JSON object.");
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
    throw new Error("Update manifest contains an invalid version.");
  }

  const artifact = resolvePlatformArtifact(rawManifest, platform, arch);
  const rawArtifactUrl = artifact["url"];
  if (typeof rawArtifactUrl !== "string" || rawArtifactUrl.trim().length === 0) {
    throw new Error("Update manifest is missing a valid artifact URL.");
  }
  let resolvedArtifactUrl: URL;
  try {
    resolvedArtifactUrl = validateFeedUrl(new URL(rawArtifactUrl, manifestUrl).toString());
  } catch (error) {
    throw new Error(
      error instanceof Error ? error.message : "Update manifest artifact URL is invalid.",
    );
  }

  const rawSha256 = artifact["sha256"];
  let sha256: string | null = null;
  if (rawSha256 !== undefined) {
    if (typeof rawSha256 !== "string" || !SHA256_HEX_RE.test(rawSha256)) {
      throw new Error("Update manifest must include a valid 64-character hex sha256 checksum.");
    }
    sha256 = rawSha256.toLowerCase();
  }
  const sha512Hex = parseSha512Hex(artifact["sha512"]);
  if (sha256 === null && sha512Hex === null) {
    throw new Error("Update manifest must include a valid sha256 or sha512 checksum.");
  }

  const signature = parseSignatureBytes(artifact["signature"] ?? rawManifest["signature"]);
  const rawSigAlg = artifact["signatureAlgorithm"] ?? rawManifest["signatureAlgorithm"];
  const signatureAlgorithm = typeof rawSigAlg === "string" && rawSigAlg.trim().length > 0 ? rawSigAlg.trim() : null;

  const rawSize = artifact["size"];
  if (typeof rawSize !== "number" || !Number.isSafeInteger(rawSize) || rawSize <= 0) {
    throw new Error("Update manifest must include a valid positive integer size.");
  }
  const expectedSize = rawSize;

  const targetFileName = resolveArtifactFileName(artifact["fileName"], resolvedArtifactUrl, version);
  const info: UpdateInfo = {
    version,
    ...(rawManifest["releaseNotes"] !== undefined ? { releaseNotes: rawManifest["releaseNotes"] } : {}),
    ...(typeof rawManifest["releaseName"] === "string" || rawManifest["releaseName"] === null
      ? { releaseName: rawManifest["releaseName"] }
      : {}),
    ...(typeof rawManifest["releaseDate"] === "string" ? { releaseDate: rawManifest["releaseDate"] } : {}),
  };

  return {
    version,
    artifactUrl: resolvedArtifactUrl.toString(),
    sha256,
    sha512Hex,
    signature,
    signatureAlgorithm,
    expectedSize,
    targetFileName,
    info,
  };
}

function buildManifestUrl(feedBaseUrl: string, channel: string): URL {
  if (!SAFE_CHANNEL_RE.test(channel) || channel.includes("..")) {
    throw new Error("Update channel name is invalid.");
  }
  const base = validateFeedUrl(feedBaseUrl);
  if (base.pathname.endsWith(".json")) {
    return base;
  }
  const normalizedBase = base.toString().endsWith("/") ? base.toString() : `${base.toString()}/`;
  return validateFeedUrl(new URL(`${encodeURIComponent(channel)}.json`, normalizedBase).toString());
}

function parseContentLength(header: string | null): number | null {
  if (header === null || header.trim() === "") return null;
  const parsed = Number(header);
  return Number.isSafeInteger(parsed) && parsed > 0 ? parsed : null;
}

export class ElectronUpdaterAdapter implements UpdaterPort {
  channel = "latest";
  allowPrerelease = false;
  allowDowngrade = false;
  autoDownload = false;
  autoInstallOnAppQuit = false;

  private readonly options: ElectronUpdaterAdapterOptions;
  private readonly platform: NodeJS.Platform;
  private readonly arch: string;
  private readonly fetchImpl: typeof globalThis.fetch;
  private readonly requestTimeoutMs: number;
  private readonly downloadTimeoutMs: number;
  private readonly maxDownloadBytes: number;
  private readonly listeners = new Map<UpdaterEvent, Set<UpdaterListener>>();

  private pendingOffer: PendingOffer | null = null;
  private lastDownloaded: {
    readonly file: string;
    readonly info: DownloadedUpdateInfo;
    readonly fingerprint: ArtifactFingerprint;
    readonly signature: Buffer | null;
    readonly signatureAlgorithm: string | null;
    readonly signatureVerified: boolean;
  } | null = null;
  private bundleSnapshot: BundleSnapshot | null = null;
  private bundleSnapshotCaptured = false;
  private checkInFlight = false;
  private downloadInFlight = false;
  private installInFlight = false;

  constructor(options: ElectronUpdaterAdapterOptions) {
    if (
      options.installUpdate !== undefined &&
      options.verifyDownloadedArtifact === undefined &&
      (options.trustedPublicKeysPem === undefined || options.trustedPublicKeysPem.length === 0)
    ) {
      throw new Error(
        "Refusing to configure installUpdate without code-signature verification (verifyDownloadedArtifact or trustedPublicKeysPem).",
      );
    }
    this.options = options;
    this.platform = options.platform ?? process.platform;
    this.arch = options.arch ?? process.arch;
    this.fetchImpl = options.fetch ?? globalThis.fetch;
    this.requestTimeoutMs = options.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS;
    this.downloadTimeoutMs = options.downloadTimeoutMs ?? DEFAULT_DOWNLOAD_TIMEOUT_MS;
    this.maxDownloadBytes = options.maxDownloadBytes ?? DEFAULT_MAX_DOWNLOAD_BYTES;
  }

  on(event: UpdaterEvent, listener: UpdaterListener): void {
    let set = this.listeners.get(event);
    if (set === undefined) {
      set = new Set();
      this.listeners.set(event, set);
    }
    set.add(listener);
  }

  off(event: UpdaterEvent, listener: UpdaterListener): void {
    this.listeners.get(event)?.delete(listener);
  }

  private emit(event: UpdaterEvent, ...args: unknown[]): void {
    const set = this.listeners.get(event);
    if (set === undefined) return;
    for (const listener of [...set]) {
      listener(...args);
    }
  }

  private async ensureBundleSnapshot(): Promise<void> {
    if (this.bundleSnapshotCaptured || !this.options.bundlePath) return;
    this.bundleSnapshotCaptured = true;
    this.bundleSnapshot = await captureBundleSnapshot(this.options.bundlePath);
  }

  /**
   * Detects whether either the verified downloaded update artifact or the monitored running
   * application bundle has been swapped or modified on disk since verification.
   */
  async detectBundleSwap(): Promise<boolean> {
    const downloaded = this.lastDownloaded;
    if (downloaded !== null && (await isArtifactFingerprintSwapped(downloaded.fingerprint))) {
      return true;
    }

    if (this.options.bundlePath) {
      if (!this.bundleSnapshotCaptured) {
        await this.ensureBundleSnapshot();
      }
      if (this.bundleSnapshot !== null && (await isBundleSnapshotSwapped(this.bundleSnapshot))) {
        return true;
      }
    }

    return false;
  }

  private async fetchValidated(
    initialUrl: URL,
    init: { readonly headers?: Readonly<Record<string, string>>; readonly timeoutMs: number },
  ): Promise<Response> {
    let currentUrl = validateFeedUrl(initialUrl.toString());
    const signal = AbortSignal.timeout(init.timeoutMs);
    for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
      const response = await this.fetchImpl(currentUrl.toString(), {
        method: "GET",
        ...(init.headers !== undefined ? { headers: init.headers } : {}),
        redirect: "manual",
        signal,
      });
      if (typeof response.url === "string" && response.url.length > 0) {
        try {
          validateFeedUrl(response.url);
        } catch (error) {
          await response.body?.cancel().catch(() => undefined);
          throw error;
        }
      }
      if (REDIRECT_STATUSES.has(response.status)) {
        const location = response.headers.get("location");
        await response.body?.cancel().catch(() => undefined);
        if (location === null || location.trim().length === 0) {
          throw new Error(`Update server returned HTTP ${response.status} without a Location header.`);
        }
        if (hop === MAX_REDIRECT_HOPS) {
          throw new Error("Update server exceeded maximum redirect limit.");
        }
        currentUrl = validateFeedUrl(new URL(location, currentUrl).toString());
        continue;
      }
      return response;
    }
    throw new Error("Update server exceeded maximum redirect limit.");
  }

  async checkForUpdates(): Promise<unknown> {
    if (this.checkInFlight) {
      throw new Error("An update check is already in progress.");
    }
    if (this.downloadInFlight) {
      throw new Error("Cannot check for updates while a download is in progress.");
    }
    this.checkInFlight = true;
    try {
      await this.ensureBundleSnapshot();
      this.emit("checking-for-update");
      const rawFeed = this.options.feedBaseUrl?.trim() ?? "";
      if (rawFeed.length === 0) {
        throw new Error("Update feed URL is not configured.");
      }
      const manifestUrl = buildManifestUrl(rawFeed, this.channel);
      const response = await this.fetchValidated(manifestUrl, {
        headers: { accept: "application/json" },
        timeoutMs: this.requestTimeoutMs,
      });
      if (!response.ok) {
        await response.body?.cancel().catch(() => undefined);
        throw new Error(`Update server responded with HTTP ${response.status}.`);
      }

      let manifestJson: unknown;
      try {
        manifestJson = await response.json();
      } catch {
        throw new Error("Update manifest is not valid JSON.");
      }

      const offer = parseOfferFromManifest(manifestJson, manifestUrl, this.platform, this.arch);
      const parsedOffer = parseSemver(offer.version);
      if (parsedOffer === null) {
        throw new Error("Update manifest contains an invalid semver version.");
      }
      if (!this.allowPrerelease && parsedOffer.prerelease.length > 0) {
        this.pendingOffer = null;
        this.emit("update-not-available", offer.info);
        return { updateInfo: offer.info };
      }

      const cmp = compareSemverVersions(offer.version, this.options.currentVersion);
      if ((!this.allowDowngrade && cmp <= 0) || (this.allowDowngrade && cmp === 0)) {
        this.pendingOffer = null;
        this.emit("update-not-available", offer.info);
        return { updateInfo: offer.info };
      }

      this.pendingOffer = offer;
      this.emit("update-available", offer.info);
      return { updateInfo: offer.info };
    } catch (error) {
      this.emit("error", error);
      throw error;
    } finally {
      this.checkInFlight = false;
    }
  }

  private partialPaths(cacheDir: string, offer: PendingOffer): {
    readonly partPath: string;
    readonly metaPath: string;
  } {
    const key = createHash("sha256")
      .update(`${offer.version}|${offer.artifactUrl}|${offer.sha256 ?? ""}|${offer.sha512Hex ?? ""}`)
      .digest("hex")
      .slice(0, 16);
    const partName = validateSafeFileName(`.${offer.targetFileName}.${key}.part`);
    const metaName = validateSafeFileName(`.${offer.targetFileName}.${key}.part.meta.json`);
    return {
      partPath: resolveContainedPath(cacheDir, partName),
      metaPath: resolveContainedPath(cacheDir, metaName),
    };
  }

  private async readResumableState(
    partPath: string,
    metaPath: string,
    offer: PendingOffer,
  ): Promise<{ readonly offset: number; readonly ifRange: string | null }> {
    try {
      const partStat = await lstat(partPath);
      if (partStat.isSymbolicLink() || !partStat.isFile()) {
        await rm(partPath, { force: true }).catch(() => undefined);
        await rm(metaPath, { force: true }).catch(() => undefined);
        return { offset: 0, ifRange: null };
      }
      const rawMeta = await readFile(metaPath, "utf8");
      const meta = JSON.parse(rawMeta) as Partial<PartialMeta>;
      if (
        meta.url !== offer.artifactUrl ||
        meta.expectedSize !== offer.expectedSize ||
        meta.sha256 !== offer.sha256 ||
        meta.sha512Hex !== offer.sha512Hex ||
        partStat.size <= 0 ||
        partStat.size >= offer.expectedSize
      ) {
        await rm(partPath, { force: true }).catch(() => undefined);
        await rm(metaPath, { force: true }).catch(() => undefined);
        return { offset: 0, ifRange: null };
      }
      const ifRange =
        typeof meta.etag === "string" && meta.etag.length > 0
          ? meta.etag
          : typeof meta.lastModified === "string" && meta.lastModified.length > 0
            ? meta.lastModified
            : null;
      return { offset: partStat.size, ifRange };
    } catch {
      return { offset: 0, ifRange: null };
    }
  }

  async downloadUpdate(): Promise<readonly string[]> {
    if (this.downloadInFlight) {
      throw new Error("An update download is already in progress.");
    }
    if (this.checkInFlight) {
      throw new Error("Cannot download an update while an update check is in progress.");
    }
    const offer = this.pendingOffer;
    if (offer === null) {
      throw new Error("No update offer available to download.");
    }

    this.downloadInFlight = true;
    const cacheDir = resolve(this.options.cacheDir);
    const finalPath = resolveContainedPath(cacheDir, offer.targetFileName);
    const { partPath, metaPath } = this.partialPaths(cacheDir, offer);

    let fileHandle: Awaited<ReturnType<typeof open>> | null = null;
    let preservePartialForResume = false;

    try {
      await this.ensureBundleSnapshot();
      const artifactUrl = validateFeedUrl(offer.artifactUrl);
      await mkdir(cacheDir, { recursive: true, mode: 0o700 });

      const totalBytes = offer.expectedSize;
      if (totalBytes > this.maxDownloadBytes) {
        throw new Error("Update artifact exceeds maximum allowed download size.");
      }

      let resumable = await this.readResumableState(partPath, metaPath, offer);
      let response = await this.fetchValidated(artifactUrl, {
        ...(resumable.offset > 0
          ? {
              headers: {
                range: `bytes=${resumable.offset}-`,
                ...(resumable.ifRange !== null ? { "if-range": resumable.ifRange } : {}),
              },
            }
          : {}),
        timeoutMs: this.downloadTimeoutMs,
      });

      if (response.status === 416 && resumable.offset > 0) {
        await response.body?.cancel().catch(() => undefined);
        await rm(partPath, { force: true }).catch(() => undefined);
        await rm(metaPath, { force: true }).catch(() => undefined);
        resumable = { offset: 0, ifRange: null };
        response = await this.fetchValidated(artifactUrl, {
          timeoutMs: this.downloadTimeoutMs,
        });
      }

      if (!response.ok) {
        await response.body?.cancel().catch(() => undefined);
        preservePartialForResume = resumable.offset > 0 && response.status >= 500;
        throw new Error(`Update download failed with HTTP ${response.status}.`);
      }

      let bytesTransferred = 0;
      let writePos = 0;
      if (response.status === 206 && resumable.offset > 0) {
        const range = parseContentRange(response.headers.get("content-range"));
        if (range === null || range.start !== resumable.offset || range.total !== offer.expectedSize) {
          await response.body?.cancel().catch(() => undefined);
          throw new Error("Update server returned an invalid Content-Range header for resumed download.");
        }
        const expectedRemaining = range.end - range.start + 1;
        const contentLength = parseContentLength(response.headers.get("content-length"));
        if (contentLength !== null && contentLength !== expectedRemaining) {
          await response.body?.cancel().catch(() => undefined);
          throw new Error("Resumed update artifact content-length mismatch.");
        }
        bytesTransferred = resumable.offset;
        writePos = resumable.offset;
        fileHandle = await open(partPath, "r+");
      } else {
        const contentLength = parseContentLength(response.headers.get("content-length"));
        if (contentLength !== null && contentLength !== offer.expectedSize) {
          await response.body?.cancel().catch(() => undefined);
          throw new Error(
            `Update artifact content-length mismatch (expected ${offer.expectedSize}, got ${contentLength}).`,
          );
        }
        fileHandle = await open(partPath, "w", 0o600);
      }

      const meta: PartialMeta = {
        url: offer.artifactUrl,
        expectedSize: offer.expectedSize,
        sha256: offer.sha256,
        sha512Hex: offer.sha512Hex,
        etag: response.headers.get("etag"),
        lastModified: response.headers.get("last-modified"),
      };
      await writeFile(metaPath, JSON.stringify(meta), { mode: 0o600 });

      let lastPercent = 0;
      const emitProgress = (percent: number) => {
        const clamped = Math.max(lastPercent, Math.min(100, percent));
        lastPercent = clamped;
        this.emit("download-progress", {
          percent: clamped,
          bytesTransferred,
          total: totalBytes,
        });
      };

      if (bytesTransferred > 0) {
        emitProgress(Math.min(99, Math.floor((bytesTransferred / totalBytes) * 100)));
      }

      const processChunk = async (chunk: Uint8Array) => {
        if (chunk.byteLength === 0) return;
        bytesTransferred += chunk.byteLength;
        if (bytesTransferred > this.maxDownloadBytes) {
          preservePartialForResume = false;
          throw new Error("Update artifact exceeded maximum allowed download size.");
        }
        if (fileHandle !== null) {
          let offset = 0;
          while (offset < chunk.byteLength) {
            const { bytesWritten } = await fileHandle.write(
              chunk,
              offset,
              chunk.byteLength - offset,
              writePos,
            );
            if (bytesWritten <= 0) {
              throw new Error("Short write while saving downloaded update artifact.");
            }
            offset += bytesWritten;
            writePos += bytesWritten;
          }
        }
        const rawPercent = Math.floor((bytesTransferred / totalBytes) * 100);
        emitProgress(Math.min(99, rawPercent));
      };

      try {
        if (response.body !== null) {
          const reader = response.body.getReader();
          try {
            for (;;) {
              const { done, value } = await reader.read();
              if (done) break;
              if (value !== undefined) {
                await processChunk(value);
              }
            }
          } finally {
            reader.releaseLock();
          }
        } else {
          const data = new Uint8Array(await response.arrayBuffer());
          await processChunk(data);
        }
      } catch (streamError) {
        // Preserve valid partial bytes on transient stream interruption so the next call can resume.
        if (
          bytesTransferred > 0 &&
          bytesTransferred < offer.expectedSize &&
          !(streamError instanceof Error && /maximum allowed download size/i.test(streamError.message))
        ) {
          preservePartialForResume = true;
        }
        throw streamError;
      }

      await fileHandle.close();
      fileHandle = null;

      if (bytesTransferred !== offer.expectedSize) {
        throw new Error(
          `Downloaded update size mismatch (expected ${offer.expectedSize}, got ${bytesTransferred}).`,
        );
      }

      // Always verify full-file cryptographic digests from byte 0 (covers both fresh and resumed bytes).
      const hashes = await hashFileOnDisk(partPath);
      if (hashes.bytes !== offer.expectedSize) {
        throw new Error(
          `Downloaded update size mismatch (expected ${offer.expectedSize}, got ${hashes.bytes}).`,
        );
      }
      if (offer.sha256 !== null && !digestHexEqual(offer.sha256, hashes.sha256Hex)) {
        throw new Error("Downloaded update SHA-256 checksum mismatch.");
      }
      if (offer.sha512Hex !== null && !digestHexEqual(offer.sha512Hex, hashes.sha512Hex)) {
        throw new Error("Downloaded update SHA-512 checksum mismatch.");
      }

      let signatureVerified = false;
      const trustedKeys = this.options.trustedPublicKeysPem ?? [];
      const mustVerifySignature =
        this.options.requireSignature === true ||
        offer.signature !== null ||
        trustedKeys.length > 0;
      if (mustVerifySignature) {
        if (trustedKeys.length === 0) {
          throw new Error(
            this.options.trustedPublicKeysError ??
              "No trusted public keys are configured to verify the update signature.",
          );
        }
        if (offer.signature === null) {
          throw new Error("Downloaded update is missing a required cryptographic signature.");
        }
        const ok = await verifyDetachedSignatureFile(
          partPath,
          hashes.bytes,
          offer.signature,
          trustedKeys,
          offer.signatureAlgorithm,
        );
        if (!ok) {
          throw new Error("Downloaded update cryptographic signature verification failed.");
        }
        signatureVerified = true;
      }

      await rm(metaPath, { force: true }).catch(() => undefined);
      await rename(partPath, finalPath);
      const finalStat = await lstat(finalPath);

      const downloadedInfo: DownloadedUpdateInfo = {
        ...offer.info,
        downloadedFile: finalPath,
      };
      this.lastDownloaded = {
        file: finalPath,
        info: downloadedInfo,
        fingerprint: {
          file: finalPath,
          size: finalStat.size,
          dev: finalStat.dev,
          ino: finalStat.ino,
          sha256Hex: hashes.sha256Hex,
          sha512Hex: hashes.sha512Hex,
        },
        signature: offer.signature,
        signatureAlgorithm: offer.signatureAlgorithm,
        signatureVerified,
      };
      emitProgress(100);
      this.emit("update-downloaded", downloadedInfo);
      return [finalPath];
    } catch (error) {
      if (fileHandle !== null) {
        await fileHandle.close().catch(() => undefined);
        fileHandle = null;
      }
      if (!preservePartialForResume) {
        await rm(partPath, { force: true }).catch(() => undefined);
        await rm(metaPath, { force: true }).catch(() => undefined);
      }
      this.emit("error", error);
      throw error;
    } finally {
      this.downloadInFlight = false;
    }
  }

  async quitAndInstall(): Promise<void> {
    if (this.installInFlight) {
      throw new Error("An update installation is already in progress.");
    }
    const downloaded = this.lastDownloaded;
    if (downloaded === null) {
      throw new Error("No downloaded update is ready to install.");
    }
    let fileExists = false;
    try {
      fileExists = (await stat(downloaded.file)).isFile();
    } catch {
      fileExists = false;
    }
    if (!fileExists) {
      throw new Error("Downloaded update file is missing.");
    }

    this.installInFlight = true;
    try {
      if (await this.detectBundleSwap()) {
        this.lastDownloaded = null;
        throw new Error("Detected unexpected bundle or update artifact swap before installation.");
      }
      if (this.options.requireSignature === true) {
        const trustedKeys = this.options.trustedPublicKeysPem ?? [];
        if (trustedKeys.length === 0) {
          throw new Error(
            this.options.trustedPublicKeysError ??
              "No trusted public keys are configured to verify the update signature.",
          );
        }
        if (!downloaded.signatureVerified || downloaded.signature === null) {
          throw new Error(
            "Refusing to install downloaded update without code-signature verification.",
          );
        }
        const ok = await verifyDetachedSignatureFile(
          downloaded.file,
          downloaded.fingerprint.size,
          downloaded.signature,
          trustedKeys,
          downloaded.signatureAlgorithm,
        );
        if (!ok) {
          this.lastDownloaded = null;
          throw new Error("Downloaded update cryptographic signature verification failed.");
        }
      }
      if (this.options.installUpdate !== undefined) {
        if (this.options.verifyDownloadedArtifact === undefined && !downloaded.signatureVerified) {
          throw new Error(
            "Refusing to install downloaded update without code-signature verification.",
          );
        }
        if (this.options.verifyDownloadedArtifact !== undefined) {
          await this.options.verifyDownloadedArtifact(downloaded.file, downloaded.info);
        }
        if (this.options.onBeforeQuitAndInstall !== undefined) {
          await this.options.onBeforeQuitAndInstall(downloaded.file, downloaded.info);
        }
        await this.options.installUpdate(downloaded.file, downloaded.info);
      } else if (this.options.nativeAutoUpdater !== undefined) {
        if (this.options.verifyDownloadedArtifact !== undefined) {
          await this.options.verifyDownloadedArtifact(downloaded.file, downloaded.info);
        }
        if (this.options.onBeforeQuitAndInstall !== undefined) {
          await this.options.onBeforeQuitAndInstall(downloaded.file, downloaded.info);
        }
        await this.options.nativeAutoUpdater.quitAndInstall();
      } else {
        throw new Error("No verified native update installer is configured.");
      }
    } catch (error) {
      this.emit("error", error);
      throw error;
    } finally {
      this.installInFlight = false;
    }
  }
}

export function createElectronUpdaterAdapter(
  options: ElectronUpdaterAdapterOptions,
): ElectronUpdaterAdapter {
  return new ElectronUpdaterAdapter(options);
}
