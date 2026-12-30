// Delta updates of the Desktop app. With the installer of the running version still in the update cache and a signed delta
// manifest beside the new installer, the new installer is rebuilt from a small patch (g2dt.ts). The caller checks the
// result against the signed feed like a downloaded installer.
//
// Two kinds of failure: DeltaFallback (and any network or disk error) leads to the full download, DeltaSecurityError stops
// the update.
import { randomBytes } from "node:crypto";
import { constants } from "node:fs";
import { lstat, open, readFile, rm } from "node:fs/promises";
import { basename, join } from "node:path";
import { DEFAULT_G2DT_LIMITS, DeltaFallback, applyG2dtPatch } from "./g2dt.ts";
import {
  DeltaSecurityError, MAX_DELTA_MANIFEST_BYTES, checkDeltaManifestTarget, deltaManifestFileName, deltaPlatform, parseDeltaManifest,
  verifyDeltaManifest, type DeltaDescriptor, type DeltaTrust, type SignedDeltaManifest,
} from "./deltaManifest.ts";
import { applyLegacyDelta } from "./legacyDeltaG2d1.ts";
import { compareSemverVersions } from "@goat2/client/semver";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { validateFeedUrl, validateSafeFileName, type ValidateFeedUrlOptions } from "./updateIntegrity.ts";
import type { PendingOffer } from "./updateFeedOffer.ts";
import { writeFileAtomic } from "./writeFileAtomic.ts";

export { DeltaFallback } from "./g2dt.ts";
export { DeltaSecurityError } from "./deltaManifest.ts";

/** GOAT2_UPDATE_DISABLE_DELTA, read like goat2-host does (disables_delta in update/delta_apply.rs). */
export function deltasDisabled(env: Readonly<Record<string, string | undefined>>): boolean {
  return /^(?:1|true)$/iu.test((env["GOAT2_UPDATE_DISABLE_DELTA"] ?? "").trim());
}

/** In the update cache: which cached installers belong to releases that publish deltas. */
export const DELTA_BASE_RECORD = ".delta-base.json";

interface DeltaBase {
  readonly version: string;
  readonly file: string;
  readonly sha256: string;
}

export interface DesktopDeltasOptions {
  readonly cacheDir: string;
  readonly currentVersion: string;
  readonly platform: NodeJS.Platform;
  readonly arch: string;
  readonly trust: DeltaTrust;
  readonly maxDownloadBytes: number;
  /** Always download full installers and keep no base. */
  readonly disabled: boolean;
  readonly now: () => number;
  readonly fetch: (url: URL, init: { readonly timeout: "request" | "download"; readonly urlPolicy: ValidateFeedUrlOptions }) => Promise<Response>;
  readonly log: (line: string) => void;
}

/** A URL or redirect the updater may not follow, as opposed to a server that does not answer. */
function isDisallowedUrl(error: unknown): boolean {
  return error instanceof UpdateDiagnostic &&
    ["updateUrlMalformed", "updateDiagnostic01", "updateDiagnostic02", "updateArtifactUrlInvalid"].includes(error.textId);
}

/** Streams a response into a new file, never past `max` bytes. */
export async function saveCapped(response: Response, path: string, max: number): Promise<number> {
  if (response.body === null) throw new DeltaFallback("the delta response has no body");
  const file = await open(path, constants.O_CREAT | constants.O_EXCL | constants.O_WRONLY | (constants.O_NOFOLLOW ?? 0), 0o600);
  const reader = response.body.getReader();
  let size = 0;
  try {
    for (;;) {
      const { done, value } = await reader.read();
      if (done) return size;
      size += value.byteLength;
      if (size > max) throw new DeltaFallback("the delta download exceeds its declared size");
      for (let at = 0; at < value.byteLength;) at += (await file.write(value, at, value.byteLength - at)).bytesWritten;
    }
  } finally {
    await reader.cancel().catch(() => undefined);
    await file.close();
  }
}

export class DesktopDeltas {
  private readonly options: DesktopDeltasOptions;
  /** The offered installer (its SHA-256) whose release publishes a delta for it. */
  private publishedFor: string | null = null;

  constructor(options: DesktopDeltasOptions) {
    this.options = options;
  }

  private async records(): Promise<DeltaBase[]> {
    try {
      const raw = JSON.parse(await readFile(join(this.options.cacheDir, DELTA_BASE_RECORD), "utf8")) as { readonly bases?: unknown };
      if (!Array.isArray(raw.bases)) return [];
      return (raw.bases as Array<Partial<DeltaBase>>).flatMap(({ version, file, sha256 }) => {
        if (typeof version !== "string" || typeof file !== "string" || typeof sha256 !== "string") return [];
        return [{ version, file: validateSafeFileName(file), sha256 }];
      });
    } catch {
      return [];
    }
  }

  /** The kept installer of the running version. Anything there but a regular file is refused. */
  private async currentBase(): Promise<{ readonly path: string; readonly sha256: string } | null> {
    const base = (await this.records()).find((entry) => entry.version === this.options.currentVersion);
    if (base === undefined) return null;
    const path = join(this.options.cacheDir, base.file);
    const info = await lstat(path).catch(() => null);
    if (info === null) return null;
    if (!info.isFile()) throw new DeltaSecurityError("the kept installer is not a regular file");
    return { path, sha256: base.sha256 };
  }

  /** Files no cache cleanup may remove: the installer of the running version, as a base for its next update. */
  async keptFiles(): Promise<string[]> {
    if (this.options.disabled) return [];
    const kept = (await this.records()).filter((entry) => entry.version === this.options.currentVersion);
    return kept.map((entry) => join(this.options.cacheDir, entry.file));
  }

  /** After a verified download: keeps the installer once its version runs, when its release publishes deltas for it. */
  async remember(offer: PendingOffer, finalPath: string): Promise<void> {
    if (offer.sha256 === null || this.publishedFor !== offer.sha256) return;
    const kept = (await this.records()).filter((entry) => entry.version === this.options.currentVersion);
    const bases: DeltaBase[] = [...kept, { version: offer.version, file: basename(finalPath), sha256: offer.sha256 }];
    await writeFileAtomic(join(this.options.cacheDir, DELTA_BASE_RECORD), JSON.stringify({ bases }) + "\n", { mode: 0o600 });
  }

  private async fetchFile(url: URL, timeout: "request" | "download", offer: PendingOffer, max: number): Promise<string | null> {
    let response: Response;
    try {
      response = await this.options.fetch(validateFeedUrl(url.toString(), offer.urlPolicy), { timeout, urlPolicy: offer.urlPolicy });
    } catch (error) {
      if (isDisallowedUrl(error)) throw new DeltaSecurityError("a delta URL or redirect is not allowed");
      throw error;
    }
    if (!response.ok) {
      await response.body?.cancel().catch(() => undefined);
      if (response.status === 404) return null;
      throw new DeltaFallback(`the delta server answered HTTP ${response.status}`);
    }
    // ".part": a file a crash leaves behind goes with the stale partial downloads (updateCache.ts).
    const path = join(this.options.cacheDir, `.delta.${process.pid}.${randomBytes(8).toString("hex")}.part`);
    try {
      await saveCapped(response, path, max);
      return path;
    } catch (error) {
      await rm(path, { force: true });
      throw error;
    }
  }

  /** The verified manifest for this offer; null when the release publishes none. */
  private async readManifest(offer: PendingOffer): Promise<SignedDeltaManifest | null> {
    const platform = deltaPlatform(this.options.platform, this.options.arch);
    const path = await this.fetchFile(new URL(deltaManifestFileName(platform), offer.artifactUrl), "request", offer, MAX_DELTA_MANIFEST_BYTES);
    if (path === null) return null;
    let raw: unknown;
    try {
      raw = JSON.parse(await readFile(path, "utf8"));
    } catch {
      throw new DeltaSecurityError("the delta manifest is not JSON");
    } finally {
      await rm(path, { force: true });
    }
    const manifest = parseDeltaManifest(raw);
    verifyDeltaManifest(manifest, this.options.trust);
    checkDeltaManifestTarget(manifest, { toVersion: `goat2-v${offer.version}`, platform, now: this.options.now() });
    return manifest;
  }

  private async rebuild(offer: PendingOffer, delta: DeltaDescriptor, basePath: string): Promise<string> {
    if (delta.targetSha256 !== offer.sha256 || delta.targetSize !== offer.expectedSize) throw new DeltaFallback("the delta builds another installer");
    if (delta.patchSize > Math.min(DEFAULT_G2DT_LIMITS.maxPatchBytes, this.options.maxDownloadBytes)) throw new DeltaFallback("the delta patch is too large");
    const patchPath = await this.fetchFile(new URL(delta.url), "download", offer, delta.patchSize);
    if (patchPath === null) throw new DeltaFallback("the delta patch is not published");
    const outPath = join(this.options.cacheDir, `.delta.${process.pid}.${randomBytes(8).toString("hex")}.part`);
    try {
      await applyG2dtPatch({ basePath, patchPath, outPath, pins: delta });
      return outPath;
    } finally {
      await rm(patchPath, { force: true });
    }
  }

  /**
   * Rebuilds the offered installer into a new scratch file in the cache and answers its path, or null for the full
   * download. Throws DeltaSecurityError only; without a base for this update a bad manifest just means no base is kept.
   */
  async stage(offer: PendingOffer, feedWasSigned: boolean): Promise<string | null> {
    this.publishedFor = null;
    if (this.options.disabled || offer.sha256 === null) return null;
    const forward = compareSemverVersions(offer.version, this.options.currentVersion) > 0;
    // Until there turns out to be no base, a security error stops the update.
    let usable = forward;
    try {
      const base = forward ? await this.currentBase() : null;
      usable = base !== null;
      const manifest = await this.readManifest(offer);
      if (manifest !== null) {
        if (manifest.deltas.some((delta) => delta.targetSha256 === offer.sha256)) this.publishedFor = offer.sha256;
        const from = `goat2-v${this.options.currentVersion}`;
        const delta = base === null ? undefined : manifest.deltas.find((entry) => entry.fromVersion === from && entry.baseSha256 === base.sha256);
        if (base !== null && delta !== undefined) return await this.rebuild(offer, delta, base.path);
      } else if (offer.delta !== undefined && feedWasSigned) {
        return await applyLegacyDelta(offer, offer.delta, this.options);
      }
      return null;
    } catch (error) {
      const reason = error instanceof DeltaFallback || error instanceof DeltaSecurityError ? error.message : "error";
      if (error instanceof DeltaSecurityError && usable) {
        this.options.log(`updates: delta refused (${reason})`);
        throw error;
      }
      this.options.log(`updates: delta not used (${reason}); downloading the full installer`);
      return null;
    }
  }
}
