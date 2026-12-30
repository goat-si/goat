import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { assertPartialIdentity, matchesResumeValidator, openPartial, partialIdentity, PartialChangedError } from "./partialDownload.ts";
import { desktopText } from "../i18n/desktopText.ts";
import { createHash } from "node:crypto";
import { lstat, mkdir, open, readFile, rm, stat, writeFile } from "node:fs/promises";
import { resolve } from "node:path";
import { compareSemverVersions, parseSemver } from "@goat2/client/semver";
import { PARTIAL_DOWNLOAD_KEEP_MS, pruneUpdateCache, renameWithTransientRetry } from "./updateCache.ts";
import { admitAdapterFeedSerial, type AdmitFeedSerialParams } from "./feedSerial.ts";
import { detectCurrentOsVersion, isOsVersionCompatible } from "./minOs.ts";
import {
  DEFAULT_MAX_IN_MEMORY_ED25519_BYTES, assertSignedFeedFields, captureBundleSnapshot, createCanonicalManifestPayload,
  digestHexEqual, hashFileOnDisk,
  isArtifactFingerprintSwapped, isBundleSnapshotSwapped, isLoopbackHost, keysRequireInMemoryEd25519,
  normalizeUpdateChannelName, parseContentRange, parseSignatureBytes, readBoundedJsonResponse,
  resolveContainedPath, validateFeedUrl, validateSafeFileName,
  verifyDetachedSignatureBytes, verifyDetachedSignatureFile,
  type ArtifactFingerprint, type BundleSnapshot, type ValidateFeedUrlOptions,
} from "./updateIntegrity.ts";
export { MAX_UPDATE_MANIFEST_BYTES, validateFeedUrl, type ValidateFeedUrlOptions } from "./updateIntegrity.ts";
import { buildManifestUrl, isRecord, parseOfferFromManifest, type PendingOffer } from "./updateFeedOffer.ts";
import { DeltaSecurityError, DesktopDeltas } from "./deltaOta.ts";
import type { UpdateFetch } from "./updateFetch.ts";
import { isRolloutOpen, rolloutBucket } from "./updateRollout.ts";
import { RELEASE_MLDSA65_PUBLIC_KEY_PEM } from "./deltaManifest.ts";
import type { DownloadedUpdateInfo, QuitAndInstallOutcome, QuitAndInstallRequest, UpdaterEvent, UpdaterListener, UpdaterPort } from "./UpdaterPort.ts";

export interface NativeAutoUpdaterLike {
  quitAndInstall(): void | Promise<void>;
}

export interface UpdateFeedArtifact {
  readonly url: string;
  readonly channel?: string;
  readonly sha256?: string;
  readonly sha512?: string;
  readonly signature?: string;
  readonly signatureAlgorithm?: string;
  readonly size?: number;
  readonly fileName?: string;
  readonly minOs?: string;
  readonly minimumSystemVersion?: string;
}

export interface UpdateFeedManifest {
  readonly version: string;
  readonly channel?: string;
  readonly serial?: number;
  readonly minOs?: string;
  readonly minimumSystemVersion?: string;
  readonly expiresAt?: string;
  readonly manifestSignature?: string;
  readonly manifestSignatureAlgorithm?: string;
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
  readonly isPackaged?: boolean;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly osVersion?: string | null;
  /** The proxy-aware client of updateFetch.ts. Required: Node's own fetch knows no proxy. */
  readonly fetch: UpdateFetch;
  readonly requestTimeoutMs?: number;
  readonly downloadTimeoutMs?: number;
  readonly maxDownloadBytes?: number;
  readonly maxEd25519Bytes?: number;
  /** Updater log line sink (delta fallback reasons). */
  readonly log?: (line: string) => void;
  /** Always download full installers. */
  readonly disableDeltas?: boolean;
  /** Trusted ML-DSA-65 key for delta manifests (default: the built-in one); null checks Ed25519 alone. */
  readonly mldsa65PublicKeyPem?: string | null;
  readonly now?: () => number;
  readonly nativeAutoUpdater?: NativeAutoUpdaterLike;
  /** Trusted PEM-encoded public keys used for detached artifact/manifest signature verification. */
  readonly trustedPublicKeysPem?: readonly string[];
  /** Explicit fail-closed reason when release public key resolution failed or is missing. */
  readonly trustedPublicKeysError?: string | (() => Error);
  /** When true, refuse any artifact that lacks a valid detached cryptographic signature. */
  readonly requireSignature?: boolean;
  /** When true, refuse any manifest that lacks a valid detached cryptographic manifestSignature. */
  readonly requireSignedManifest?: boolean;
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
    request: QuitAndInstallRequest,
    verifiedSha256: string,
  ) => QuitAndInstallOutcome | Promise<QuitAndInstallOutcome>;
  /** Cached files an installer of an earlier app process may still read (kept by every cache prune). */
  readonly protectedCacheFiles?: () => Promise<readonly string[]>;
  /** Optional persistent per-channel monotonic feed serial store (anti-rollback / anti-replay). */
  readonly readFeedSerial?: (channel: string) => Promise<number | null>;
  readonly writeFeedSerial?: (channel: string, serial: number) => Promise<void>;
  /** Atomic under-lock compare-and-advance admission for cross-process rollback protection. */
  readonly admitFeedSerial?: (params: AdmitFeedSerialParams) => Promise<number | null>;
  readonly requireFeedSerial?: boolean;
  /** This machine's rollout seed (updateRollout.ts). Without one it takes a phased release at the end of its window. */
  readonly rolloutSeed?: () => Promise<string>;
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
const REDIRECT_STATUSES: ReadonlySet<number> = new Set([301, 302, 303, 307, 308]);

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
  private readonly fetchImpl: UpdateFetch;
  private readonly requestTimeoutMs: number;
  private readonly downloadTimeoutMs: number;
  private readonly maxDownloadBytes: number;
  private readonly maxEd25519Bytes: number;
  private readonly listeners = new Map<UpdaterEvent, Set<UpdaterListener>>();
  private readonly lastSeenFeedSerial = new Map<string, number>();

  private readonly deltas: DesktopDeltas;
  private pendingOffer: PendingOffer | null = null;
  private lastDownloaded: {
    readonly file: string;
    readonly info: DownloadedUpdateInfo;
    readonly downgradeAuthorized: boolean;
    readonly fingerprint: ArtifactFingerprint;
    readonly signature: Buffer | null;
    readonly signatureAlgorithm: string | null;
    readonly signatureVerified: boolean;
  } | null = null;
  private bundleSnapshot: BundleSnapshot | null = null;
  private bundleSnapshotCaptured = false;
  private manifestWasSigned = false;
  private checkInFlight = false;
  private downloadInFlight = false;
  private installInFlight = false;
  /** The artifact an install handed to a helper that may still read it after this app exits (kept in the cache). */
  private handedOffFile: string | null = null;

  constructor(options: ElectronUpdaterAdapterOptions) {
    if (
      options.installUpdate !== undefined &&
      options.verifyDownloadedArtifact === undefined &&
      (options.trustedPublicKeysPem === undefined || options.trustedPublicKeysPem.length === 0)
    ) {
      throw new UpdateDiagnostic("updateDiagnostic16");
    }
    this.options = options;
    this.platform = options.platform ?? process.platform;
    this.arch = options.arch ?? process.arch;
    this.fetchImpl = options.fetch;
    this.requestTimeoutMs = options.requestTimeoutMs ?? DEFAULT_REQUEST_TIMEOUT_MS;
    this.downloadTimeoutMs = options.downloadTimeoutMs ?? DEFAULT_DOWNLOAD_TIMEOUT_MS;
    this.maxDownloadBytes = options.maxDownloadBytes ?? DEFAULT_MAX_DOWNLOAD_BYTES;
    this.maxEd25519Bytes = options.maxEd25519Bytes ?? DEFAULT_MAX_IN_MEMORY_ED25519_BYTES;
    const mldsa65KeyPem = options.mldsa65PublicKeyPem !== undefined ? options.mldsa65PublicKeyPem : RELEASE_MLDSA65_PUBLIC_KEY_PEM;
    this.deltas = new DesktopDeltas({
      cacheDir: resolve(options.cacheDir),
      currentVersion: options.currentVersion,
      platform: this.platform,
      arch: this.arch,
      // With a built-in key a stable app requires the second signature, like a stable host.
      trust: {
        ed25519KeysPem: options.trustedPublicKeysPem ?? [],
        mldsa65KeyPem,
        requireMldsa65: mldsa65KeyPem !== null && !options.currentVersion.includes("-"),
      },
      maxDownloadBytes: this.maxDownloadBytes,
      disabled: options.disableDeltas === true,
      now: () => options.now?.() ?? Date.now(),
      fetch: (url, init) =>
        this.fetchValidated(url, { timeoutMs: init.timeout === "request" ? this.requestTimeoutMs : this.downloadTimeoutMs, urlPolicy: init.urlPolicy }),
      log: (line) => options.log?.(line),
    });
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

  private deriveTransitionUrlPolicy(initialUrl: URL): ValidateFeedUrlOptions {
    const allowLoopbackHttp = initialUrl.protocol === "http:" && this.options.isPackaged !== true;
    const rejectNonPublicTargets = initialUrl.protocol === "https:" && !isLoopbackHost(initialUrl.hostname);
    return { allowLoopbackHttp, rejectNonPublicTargets };
  }

  private async fetchValidated(
    initialUrl: URL,
    init: {
      readonly headers?: Readonly<Record<string, string>>;
      readonly cache?: RequestCache;
      readonly timeoutMs: number;
      readonly urlPolicy?: ValidateFeedUrlOptions;
    },
  ): Promise<Response> {
    const policy = init.urlPolicy ?? this.deriveTransitionUrlPolicy(initialUrl);
    let currentUrl = validateFeedUrl(initialUrl.toString(), policy);
    const signal = AbortSignal.timeout(init.timeoutMs);
    for (let hop = 0; hop <= MAX_REDIRECT_HOPS; hop += 1) {
      const response = await this.fetchImpl(currentUrl.toString(), {
        method: "GET",
        ...(init.headers !== undefined ? { headers: init.headers } : {}),
        ...(init.cache !== undefined ? { cache: init.cache } : {}),
        redirect: "manual",
        signal,
      });
      const hopPolicy: ValidateFeedUrlOptions = {
        allowLoopbackHttp: currentUrl.protocol === "http:" && policy.allowLoopbackHttp === true,
        rejectNonPublicTargets:
          policy.rejectNonPublicTargets === true ||
          (currentUrl.protocol === "https:" && !isLoopbackHost(currentUrl.hostname)),
      };
      if (typeof response.url === "string" && response.url.length > 0) {
        try {
          validateFeedUrl(response.url, hopPolicy);
        } catch (error) {
          await response.body?.cancel().catch(() => undefined);
          throw error;
        }
      }
      if (REDIRECT_STATUSES.has(response.status)) {
        const location = response.headers.get("location");
        await response.body?.cancel().catch(() => undefined);
        if (location === null || location.trim().length === 0) {
          throw new UpdateDiagnostic("updateDiagnostic17", { v1: String(response.status) });
        }
        if (hop === MAX_REDIRECT_HOPS) {
          throw new UpdateDiagnostic("updateDiagnostic18");
        }
        currentUrl = validateFeedUrl(new URL(location, currentUrl).toString(), hopPolicy);
        continue;
      }
      return response;
    }
    throw new UpdateDiagnostic("updateDiagnostic18");
  }

  private verifyManifestEnvelopeIfRequired(rawManifest: Record<string, unknown>): void {
    const rawSig = rawManifest["manifestSignature"];
    const mustVerify = this.options.requireSignedManifest === true || rawSig !== undefined;
    if (!mustVerify) return;
    const trustedKeys = this.options.trustedPublicKeysPem ?? [];
    if (trustedKeys.length === 0) {
      const reason = this.options.trustedPublicKeysError;
      throw typeof reason === "function" ? reason() : typeof reason === "string" ? new Error(reason) : new UpdateDiagnostic("updateNoTrustedKeys");
    }
    const sigBytes = parseSignatureBytes(rawSig);
    if (sigBytes === null) {
      throw new UpdateDiagnostic("updateDiagnostic38");
    }
    const rawAlg = rawManifest["manifestSignatureAlgorithm"];
    const sigAlg = typeof rawAlg === "string" && rawAlg.trim().length > 0 ? rawAlg.trim() : null;
    const canonical = createCanonicalManifestPayload(rawManifest);
    if (!verifyDetachedSignatureBytes(canonical, sigBytes, trustedKeys, sigAlg)) {
      throw new UpdateDiagnostic("updateDiagnostic39");
    }
  }

  async checkForUpdates(): Promise<unknown> {
    if (this.checkInFlight) {
      throw new UpdateDiagnostic("updateDiagnostic19");
    }
    if (this.downloadInFlight) {
      throw new UpdateDiagnostic("updateDiagnostic20");
    }
    this.checkInFlight = true;
    try {
      await this.ensureBundleSnapshot();
      this.emit("checking-for-update");
      if (parseSemver(this.options.currentVersion) === null) {
        throw new UpdateDiagnostic("updateDiagnostic24");
      }
      const rawFeed = this.options.feedBaseUrl?.trim() ?? "";
      if (rawFeed.length === 0) {
        throw new UpdateDiagnostic("updateDiagnostic21");
      }
      const initialUrlPolicy: ValidateFeedUrlOptions = { allowLoopbackHttp: this.options.isPackaged !== true };
      const manifestUrl = buildManifestUrl(rawFeed, this.channel, initialUrlPolicy);
      const transitionPolicy = this.deriveTransitionUrlPolicy(manifestUrl);
      const response = await this.fetchValidated(manifestUrl, {
        headers: { accept: "application/json" },
        // Skip any client-side HTTP cache so a fresh release is seen as soon as the feed changes.
        cache: "no-store",
        timeoutMs: this.requestTimeoutMs,
        urlPolicy: transitionPolicy,
      });
      if (!response.ok) {
        await response.body?.cancel().catch(() => undefined);
        throw new UpdateDiagnostic("updateDiagnostic22", { v1: String(response.status) });
      }

      const manifestJson = await readBoundedJsonResponse(response);
      if (!isRecord(manifestJson)) {
        throw new UpdateDiagnostic("updateDiagnostic09");
      }
      this.verifyManifestEnvelopeIfRequired(manifestJson);
      this.manifestWasSigned = typeof manifestJson["manifestSignature"] === "string" && manifestJson["manifestSignature"].trim().length > 0;
      assertSignedFeedFields(manifestJson, this.options.now?.(), this.options.requireSignedManifest === true);
      const offer = parseOfferFromManifest(manifestJson, manifestUrl, this.platform, this.arch, transitionPolicy, this.channel, this.allowPrerelease);
      const parsedOffer = parseSemver(offer.version);
      if (parsedOffer === null) throw new UpdateDiagnostic("updateDiagnostic24");
      // Atomically validate serial >= persisted floor and advance only when the offer is installable.
      await admitAdapterFeedSerial({
        channelKey: normalizeUpdateChannelName(this.channel),
        rawSerial: manifestJson["serial"],
        required: this.options.requireFeedSerial === true,
        canAdvance: !(this.options.requireSignature === true && offer.signature === null) && offer.expectedSize <= this.maxDownloadBytes,
        memMap: this.lastSeenFeedSerial,
        ...(this.options.admitFeedSerial !== undefined ? { admitFeedSerial: this.options.admitFeedSerial } : {}),
        ...(this.options.readFeedSerial !== undefined ? { readFeedSerial: this.options.readFeedSerial } : {}),
        ...(this.options.writeFeedSerial !== undefined ? { writeFeedSerial: this.options.writeFeedSerial } : {}),
      });
      if (offer.minOs !== null) {
        const currentOs = this.options.osVersion !== undefined ? this.options.osVersion : detectCurrentOsVersion(this.platform);
        if (!isOsVersionCompatible(currentOs, offer.minOs)) {
          this.pendingOffer = null;
          this.emit("update-not-available", offer.info);
          return { updateInfo: offer.info };
        }
      }
      if (!this.allowPrerelease && parsedOffer.prerelease.length > 0) {
        this.pendingOffer = null;
        this.emit("update-not-available", offer.info);
        return { updateInfo: offer.info };
      }

      const cmp = compareSemverVersions(offer.version, this.options.currentVersion);
      if (cmp < 0 && !this.allowDowngrade) {
        // A verified feed that still names an older build (for example a CDN serving a cached feed
        // right after a newer build was installed by hand) means there is nothing to install. Never
        // keep it as an offer: downloadUpdate() and quitAndInstall() still reject any downgrade.
        this.pendingOffer = null;
        this.emit("update-not-available", offer.info);
        return { updateInfo: offer.info };
      }
      if (cmp === 0) {
        this.pendingOffer = null;
        this.emit("update-not-available", offer.info);
        return { updateInfo: offer.info };
      }

      if (cmp > 0 && offer.rollout !== null) {
        const seed = await this.options.rolloutSeed?.();
        const bucket = seed === undefined ? 1 : rolloutBucket(seed, offer.version);
        if (!isRolloutOpen(offer.rollout, bucket, this.options.now?.() ?? Date.now())) {
          this.pendingOffer = null;
          this.emit("update-not-available", offer.info);
          return { updateInfo: offer.info };
        }
      }

      this.pendingOffer = { ...offer, downgradeAuthorized: cmp < 0 && this.allowDowngrade };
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

  /** What no cache cleanup may remove: installers a helper still reads, and the base of the next delta update. */
  private async protectedFiles(): Promise<readonly string[]> {
    return [...((await this.options.protectedCacheFiles?.()) ?? []), ...(await this.deltas.keptFiles())];
  }

  private async finishDownloadedFile(
    offer: PendingOffer,
    cacheDir: string,
    partPath: string,
    finalPath: string,
    metaPath: string,
  ): Promise<readonly string[]> {
    const hashes = await hashFileOnDisk(partPath);
    if (hashes.bytes !== offer.expectedSize) {
      throw new UpdateDiagnostic("updateDiagnostic35", { v1: String(offer.expectedSize), v2: String(hashes.bytes) });
    }
    if (offer.sha256 !== null && !digestHexEqual(offer.sha256, hashes.sha256Hex)) {
      throw new UpdateDiagnostic("updateDiagnostic36");
    }
    if (offer.sha512Hex !== null && !digestHexEqual(offer.sha512Hex, hashes.sha512Hex)) {
      throw new UpdateDiagnostic("updateDiagnostic37");
    }
    let signatureVerified = false;
    const trustedKeys = this.options.trustedPublicKeysPem ?? [];
    const mustVerifySignature =
      this.options.requireSignature === true || offer.signature !== null || trustedKeys.length > 0;
    if (mustVerifySignature) {
      if (trustedKeys.length === 0) {
        const reason = this.options.trustedPublicKeysError;
        throw typeof reason === "function" ? reason() : typeof reason === "string" ? new Error(reason) : new UpdateDiagnostic("updateNoTrustedKeys");
      }
      if (offer.signature === null) throw new UpdateDiagnostic("updateDiagnostic38");
      const ok = await verifyDetachedSignatureFile(
        partPath,
        hashes.bytes,
        offer.signature,
        trustedKeys,
        offer.signatureAlgorithm,
        this.maxEd25519Bytes,
      );
      if (!ok) throw new UpdateDiagnostic("updateDiagnostic39");
      signatureVerified = true;
    }
    await rm(metaPath, { force: true }).catch(() => undefined);
    await renameWithTransientRetry(partPath, finalPath);
    const finalStat = await lstat(finalPath);
    const downloadedInfo: DownloadedUpdateInfo = { ...offer.info, downloadedFile: finalPath };
    this.lastDownloaded = {
      file: finalPath,
      info: downloadedInfo,
      downgradeAuthorized: offer.downgradeAuthorized,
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
    this.emit("download-progress", { percent: 100, bytesTransferred: offer.expectedSize, total: offer.expectedSize });
    await this.deltas.remember(offer, finalPath).catch(() => this.options.log?.("updates: could not record a delta base"));
    const protectedFiles = await this.protectedFiles().catch(() => []);
    await pruneUpdateCache({ cacheDir, keep: [finalPath, this.handedOffFile, ...protectedFiles], partialMaxAgeMs: 0, now: Date.now(), mayContinue: () => true });
    this.emit("update-downloaded", downloadedInfo);
    return [finalPath];
  }

  async downloadUpdate(): Promise<readonly string[]> {
    if (this.downloadInFlight) {
      throw new UpdateDiagnostic("updateDiagnostic25");
    }
    if (this.checkInFlight) {
      throw new UpdateDiagnostic("updateDiagnostic26");
    }
    const offer = this.pendingOffer;
    if (offer === null) {
      throw new UpdateDiagnostic("updateDiagnostic27");
    }
    this.downloadInFlight = true;
    const cacheDir = resolve(this.options.cacheDir);
    const finalPath = resolveContainedPath(cacheDir, offer.targetFileName);
    const { partPath, metaPath } = this.partialPaths(cacheDir, offer);
    let fileHandle: Awaited<ReturnType<typeof open>> | null = null;
    let preservePartialForResume = false;
    try {
      await this.ensureBundleSnapshot();
      const cmp = compareSemverVersions(offer.version, this.options.currentVersion);
      if (cmp === 0 || (cmp < 0 && !offer.downgradeAuthorized)) {
        throw new UpdateDiagnostic("updateDiagnostic10");
      }
      const artifactUrl = validateFeedUrl(offer.artifactUrl, offer.urlPolicy);
      await mkdir(cacheDir, { recursive: true, mode: 0o700 });
      const totalBytes = offer.expectedSize;
      if (totalBytes > this.maxDownloadBytes) {
        throw new UpdateDiagnostic("updateDiagnostic28");
      }
      const preflightTrustedKeys = this.options.trustedPublicKeysPem ?? [];
      const preflightMustVerifySignature =
        this.options.requireSignature === true ||
        offer.signature !== null ||
        preflightTrustedKeys.length > 0;
      const preflightSigAlg = (offer.signatureAlgorithm ?? "").trim().toLowerCase();
      if (
        preflightMustVerifySignature &&
        offer.signature !== null &&
        preflightSigAlg !== "ed25519-sha512" &&
        totalBytes > this.maxEd25519Bytes &&
        keysRequireInMemoryEd25519(preflightTrustedKeys)
      ) {
        throw new UpdateDiagnostic("updateDiagnostic50");
      }
      let reconstructed: string | null;
      try {
        reconstructed = await this.deltas.stage(offer, this.manifestWasSigned);
      } catch (error) {
        // A partial full download has nothing to do with the refused delta: it can still resume later.
        preservePartialForResume = true;
        throw error instanceof DeltaSecurityError ? new UpdateDiagnostic("updateDeltaRefused", { v1: error.message }) : error;
      }
      if (reconstructed !== null) {
        try {
          return await this.finishDownloadedFile(offer, cacheDir, reconstructed, finalPath, metaPath);
        } catch (deltaError) {
          this.options.log?.(`updates: the rebuilt installer was not accepted (${deltaError instanceof Error ? deltaError.message : "error"}); downloading the full installer`);
          await rm(reconstructed, { force: true }).catch(() => undefined);
        }
      }
      let resumable = await this.readResumableState(partPath, metaPath, offer);
      const resumeIdentity = resumable.offset > 0 ? await partialIdentity(partPath) : null;
      preservePartialForResume = resumable.offset > 0;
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
        urlPolicy: offer.urlPolicy,
      });

      preservePartialForResume = false;
      if (response.status === 416 && resumable.offset > 0) {
        await response.body?.cancel().catch(() => undefined);
        await rm(partPath, { force: true }).catch(() => undefined);
        await rm(metaPath, { force: true }).catch(() => undefined);
        resumable = { offset: 0, ifRange: null };
        response = await this.fetchValidated(artifactUrl, {
          timeoutMs: this.downloadTimeoutMs,
          urlPolicy: offer.urlPolicy,
        });
      }

      if (!response.ok) {
        await response.body?.cancel().catch(() => undefined);
        preservePartialForResume = resumable.offset > 0 && response.status >= 500;
        throw new UpdateDiagnostic("updateDiagnostic29", { v1: String(response.status) });
      }

      let bytesTransferred = 0;
      let writePos = 0;
      let partialFileIdentity: Awaited<ReturnType<typeof partialIdentity>>;
      if (response.status === 206 && resumable.offset > 0) {
        const range = parseContentRange(response.headers.get("content-range"));
        if (range === null || range.start !== resumable.offset || range.total !== offer.expectedSize || !matchesResumeValidator(response, resumable.ifRange)) {
          await response.body?.cancel().catch(() => undefined);
          throw new UpdateDiagnostic("updateDiagnostic30");
        }
        const expectedRemaining = range.end - range.start + 1;
        const contentLength = parseContentLength(response.headers.get("content-length"));
        if (contentLength !== null && contentLength !== expectedRemaining) {
          await response.body?.cancel().catch(() => undefined);
          throw new UpdateDiagnostic("updateDiagnostic31");
        }
        bytesTransferred = resumable.offset;
        writePos = resumable.offset;
        ({ handle: fileHandle, identity: partialFileIdentity } = await openPartial(partPath, writePos, resumeIdentity));
      } else {
        const contentLength = parseContentLength(response.headers.get("content-length"));
        if (contentLength !== null && contentLength !== offer.expectedSize) {
          await response.body?.cancel().catch(() => undefined);
          throw new UpdateDiagnostic("updateDiagnostic32", { v1: String(offer.expectedSize), v2: String(contentLength) });
        }
        ({ handle: fileHandle, identity: partialFileIdentity } = await openPartial(partPath, 0, null));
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
        if (bytesTransferred > this.maxDownloadBytes || bytesTransferred > totalBytes) {
          preservePartialForResume = false;
          throw new UpdateDiagnostic("updateDiagnostic33");
        }
        if (fileHandle !== null) {
          let offset = 0;
          while (offset < chunk.byteLength) {
            await assertPartialIdentity(partPath, fileHandle, partialFileIdentity, writePos);
            const { bytesWritten } = await fileHandle.write(
              chunk,
              offset,
              chunk.byteLength - offset,
              writePos,
            );
            if (bytesWritten <= 0) {
              throw new UpdateDiagnostic("updateDiagnostic34");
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
          !(streamError instanceof PartialChangedError) &&
          !(streamError instanceof Error && /maximum allowed download size/i.test(streamError.message))
        ) {
          preservePartialForResume = true;
        }
        throw streamError;
      }

      await assertPartialIdentity(partPath, fileHandle, partialFileIdentity, writePos);
      await fileHandle.close();
      fileHandle = null;

      if (bytesTransferred !== offer.expectedSize) {
        throw new UpdateDiagnostic("updateDiagnostic35", { v1: String(offer.expectedSize), v2: String(bytesTransferred) });
      }

      // Always verify full-file cryptographic digests from byte 0 (covers both fresh and resumed bytes).
      const hashes = await hashFileOnDisk(partPath);
      if (hashes.bytes !== offer.expectedSize) {
        throw new UpdateDiagnostic("updateDiagnostic35", { v1: String(offer.expectedSize), v2: String(hashes.bytes) });
      }
      if (offer.sha256 !== null && !digestHexEqual(offer.sha256, hashes.sha256Hex)) {
        throw new UpdateDiagnostic("updateDiagnostic36");
      }
      if (offer.sha512Hex !== null && !digestHexEqual(offer.sha512Hex, hashes.sha512Hex)) {
        throw new UpdateDiagnostic("updateDiagnostic37");
      }

      let signatureVerified = false;
      const trustedKeys = this.options.trustedPublicKeysPem ?? [];
      const mustVerifySignature =
        this.options.requireSignature === true ||
        offer.signature !== null ||
        trustedKeys.length > 0;
      if (mustVerifySignature) {
        if (trustedKeys.length === 0) {
          const reason = this.options.trustedPublicKeysError;
          throw typeof reason === "function" ? reason() : typeof reason === "string" ? new Error(reason) : new UpdateDiagnostic("updateNoTrustedKeys");
        }
        if (offer.signature === null) {
          throw new UpdateDiagnostic("updateDiagnostic38");
        }
        const ok = await verifyDetachedSignatureFile(
          partPath,
          hashes.bytes,
          offer.signature,
          trustedKeys,
          offer.signatureAlgorithm,
          this.maxEd25519Bytes,
        );
        if (!ok) {
          throw new UpdateDiagnostic("updateDiagnostic39");
        }
        signatureVerified = true;
      }

      await rm(metaPath, { force: true }).catch(() => undefined);
      await renameWithTransientRetry(partPath, finalPath);
      const finalStat = await lstat(finalPath);

      const downloadedInfo: DownloadedUpdateInfo = {
        ...offer.info,
        downloadedFile: finalPath,
      };
      this.lastDownloaded = {
        file: finalPath,
        info: downloadedInfo,
        downgradeAuthorized: offer.downgradeAuthorized,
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
      // One artifact in the cache: older releases and partial downloads of other offers go (an artifact handed to a
      // waiting helper stays).
      await this.deltas.remember(offer, finalPath).catch(() => this.options.log?.("updates: could not record a delta base"));
      const protectedFiles = await this.protectedFiles().catch(() => []);
      await pruneUpdateCache({ cacheDir, keep: [finalPath, this.handedOffFile, ...protectedFiles], partialMaxAgeMs: 0, now: Date.now(), mayContinue: () => true });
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

  async quitAndInstall(request: QuitAndInstallRequest = {}): Promise<QuitAndInstallOutcome> {
    if (this.installInFlight) {
      throw new UpdateDiagnostic("updateDiagnostic40");
    }
    const downloaded = this.lastDownloaded;
    if (downloaded === null) {
      throw new UpdateDiagnostic("updateDiagnostic41");
    }
    let fileExists = false;
    try {
      fileExists = (await stat(downloaded.file)).isFile();
    } catch {
      fileExists = false;
    }
    if (!fileExists) {
      throw new UpdateDiagnostic("updateDiagnostic42");
    }

    this.installInFlight = true;
    try {
      const installCmp = compareSemverVersions(downloaded.info.version, this.options.currentVersion);
      if (installCmp === 0 || (installCmp < 0 && !downloaded.downgradeAuthorized)) {
        this.lastDownloaded = null;
        throw new UpdateDiagnostic("updateDiagnostic10");
      }
      if (await this.detectBundleSwap()) {
        this.lastDownloaded = null;
        throw new UpdateDiagnostic("updateDiagnostic43");
      }
      if (this.options.requireSignature === true) {
        const trustedKeys = this.options.trustedPublicKeysPem ?? [];
        if (trustedKeys.length === 0) {
          const reason = this.options.trustedPublicKeysError;
          throw typeof reason === "function" ? reason() : typeof reason === "string" ? new Error(reason) : new UpdateDiagnostic("updateNoTrustedKeys");
        }
        if (!downloaded.signatureVerified || downloaded.signature === null) {
          throw new UpdateDiagnostic("updateDiagnostic44");
        }
        const ok = await verifyDetachedSignatureFile(
          downloaded.file,
          downloaded.fingerprint.size,
          downloaded.signature,
          trustedKeys,
          downloaded.signatureAlgorithm,
          this.maxEd25519Bytes,
        );
        if (!ok) {
          this.lastDownloaded = null;
          throw new UpdateDiagnostic("updateDiagnostic39");
        }
      }
      if (this.options.installUpdate !== undefined) {
        if (this.options.verifyDownloadedArtifact === undefined && !downloaded.signatureVerified) {
          throw new UpdateDiagnostic("updateDiagnostic44");
        }
        if (this.options.verifyDownloadedArtifact !== undefined) {
          await this.options.verifyDownloadedArtifact(downloaded.file, downloaded.info);
        }
        if (this.options.onBeforeQuitAndInstall !== undefined) {
          await this.options.onBeforeQuitAndInstall(downloaded.file, downloaded.info);
        }
        const verifiedSha256 = downloaded.fingerprint.sha256Hex;
        if (verifiedSha256 === null) throw new UpdateDiagnostic("updateDiagnostic43");
        const outcome = await this.options.installUpdate(downloaded.file, downloaded.info, request, verifiedSha256);
        // The first handoff wins: a later request only joins it, its helper still reads the first artifact.
        if (outcome === undefined && this.handedOffFile === null) this.handedOffFile = downloaded.file;
        return outcome;
      } else if (this.options.nativeAutoUpdater !== undefined) {
        if (this.options.verifyDownloadedArtifact !== undefined) {
          await this.options.verifyDownloadedArtifact(downloaded.file, downloaded.info);
        }
        if (this.options.onBeforeQuitAndInstall !== undefined) {
          await this.options.onBeforeQuitAndInstall(downloaded.file, downloaded.info);
        }
        await this.options.nativeAutoUpdater.quitAndInstall();
      } else {
        throw new UpdateDiagnostic("updateDiagnostic45");
      }
    } catch (error) {
      this.emit("error", error);
      throw error;
    } finally {
      this.installInFlight = false;
    }
  }

  /** Startup: drops every cached artifact except the one waiting to install, and partial downloads gone stale. */
  async pruneCache(): Promise<readonly string[]> {
    if (this.downloadInFlight) return [];
    const keep = [this.lastDownloaded?.file, this.handedOffFile, ...(await this.protectedFiles())];
    const now = this.options.now?.() ?? Date.now();
    return pruneUpdateCache({ cacheDir: this.options.cacheDir, keep, partialMaxAgeMs: PARTIAL_DOWNLOAD_KEEP_MS, now, mayContinue: () => !this.downloadInFlight });
  }
}

export function createElectronUpdaterAdapter(
  options: ElectronUpdaterAdapterOptions,
): ElectronUpdaterAdapter {
  return new ElectronUpdaterAdapter(options);
}
