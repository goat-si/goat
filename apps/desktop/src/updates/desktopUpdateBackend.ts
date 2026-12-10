import { validateVerifiedArtifactForInstall } from "./updateIntegrity.ts";
export { validateVerifiedArtifactForInstall };
import type { QuitAndInstallRequest, UpdateHostIdentity } from "./UpdaterPort.ts";
import { UpdateDiagnostic } from "./UpdateDiagnostic.ts";
import { isPersonAway, type PresencePort } from "./updatePresence.ts";
import { desktopText, type DesktopTextId } from "../i18n/desktopText.ts";
import { createPublicKey } from "node:crypto";
import { lstatSync, readFileSync } from "node:fs";
import { writeFile } from "node:fs/promises";
import { basename, dirname, join } from "node:path";
import {
  DesktopUpdates,
  type InstallChoice,
  type RunningWorkPort,
} from "./DesktopUpdates.ts";
import {
  installDesktopUpdaterIpc,
  type DesktopUpdaterIpcController,
  type UpdaterBroadcastTarget,
  type UpdaterIpcEvent,
  type UpdaterIpcMain,
} from "./DesktopUpdaterIpc.ts";
import {
  createElectronUpdaterAdapter,
  type ElectronUpdaterAdapter,
} from "./ElectronUpdaterAdapter.ts";
import type { InPlaceUpdateDeps, PreparedUpdateHandle } from "./applyVerifiedUpdate.ts";
import { capturePathDevInoSync, isPathUnlinkedOrReplacedSync, releaseSwapLock } from "./swapBootGuard.ts";
import type { StagingSubPhase } from "./updateMachine.ts";
import { liveHandoffArtifacts, writeHandoffRecord } from "./updateCache.ts";
import {
  createFileUpdateStorage,
  readSavedChannelSync,
  readSavedInstallPolicySync,
  type FileUpdateStorage,
} from "./FileUpdateStorage.ts";
import {
  detectUpdateEnvironment,
  resolveMacAppBundlePath,
  type DetectedUpdateEnvironment,
} from "./detectUpdateEnvironment.ts";
import {
  isDesktopUpdateChannelLocked,
  resolveDefaultDesktopUpdateChannel,
  type DesktopUpdateChannel,
} from "./updateChannels.ts";

export const MAX_RELEASE_PUBLIC_KEY_BYTES = 16 * 1024;
export const BUNDLED_RELEASE_PUBLIC_KEY_FILENAME = "release-public-key.pem";
/**
 * How long quitting waits for an install that is still staging (mounting, copying and checking the new app) before
 * it exits anyway; whatever that leaves behind is swept at the next start (updateLeftovers.ts).
 */
export const QUIT_WAITS_FOR_STAGING_MS = 3 * 60_000;

/** ASN.1 DER SubjectPublicKeyInfo prefix for raw 32-byte Ed25519 public keys (OID 1.3.101.112). */
const ED25519_SPKI_PREFIX = Buffer.from([
  0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
]);

const PEM_PUBLIC_KEY_BLOCK_RE =
  /-----BEGIN PUBLIC KEY-----[\s\S]*?-----END PUBLIC KEY-----/gu;
const HEX_64_RE = /^[0-9a-f]{64}$/iu;
const BASE64_STANDARD_RE = /^[A-Za-z0-9+/]+={0,2}$/u;

export interface ResolveDesktopReleasePublicKeysInput {
  readonly isPackaged?: boolean;
  readonly resourcesPath?: string | undefined;
  readonly env?: Readonly<Record<string, string | undefined>>;
}

export type ReleasePublicKeyResolution =
  | {
      readonly ok: true;
      readonly source: "bundled" | "env-path" | "env-inline";
      readonly keysPem: readonly string[];
    }
  | {
      readonly ok: false;
      readonly reason: string;
      readonly diagnostic?: UpdateDiagnostic;
    };

export interface ResolveDesktopBundlePathInput {
  readonly platform?: NodeJS.Platform;
  readonly isPackaged?: boolean;
  readonly execPath?: string;
  readonly appPath?: string;
}

export interface CreateDesktopUpdaterBackendOptions<
  TEvent extends UpdaterIpcEvent = UpdaterIpcEvent,
> {
  readonly appVersion: string;
  readonly isPackaged: boolean;
  readonly isDevChannel: boolean;
  /** CFBundleIdentifier of a channel build (apps/desktop/src/app/desktopChannel.ts); Nightly locks its channel. */
  readonly bundleId?: string;
  readonly userDataDir: string;
  readonly execPath: string;
  readonly appPath?: string;
  readonly resourcesPath?: string;
  readonly platform?: NodeJS.Platform;
  readonly arch?: string;
  readonly runningUnderARM64Translation?: boolean;
  readonly env?: Readonly<Record<string, string | undefined>>;
  readonly packagedFeedBaseUrl?: string | null;
  readonly fetch?: typeof globalThis.fetch;
  readonly runningWork: RunningWorkPort & { dispose?: () => void };
  readonly ipcMain: UpdaterIpcMain<TEvent>;
  readonly isTrustedInvoke: (event: TEvent) => boolean;
  readonly getBroadcastTargets: () => Iterable<UpdaterBroadcastTarget>;
  readonly askInstall: () => Promise<InstallChoice>;
  /** Launches a verified update installer on the host OS; empty string indicates success. */
  readonly openVerifiedArtifact: (downloadedFile: string) => Promise<string>;
  /** Opens or reveals the update helper log file. */
  readonly openUpdateLog?: (logPath: string) => Promise<boolean>;
  /** True when at least one trusted renderer window can display the in-app restart dialog. */
  readonly hasLiveWindow?: () => boolean;
  /** Escape hatch: forces immediate quit & relaunch on stalled restart or unlinked bundle. */
  readonly forceQuitAndRelaunch?: () => Promise<void> | void;
  readonly quitApp: () => void;
  /**
   * Programs the in-place updater runs (ditto, hdiutil, plutil, codesign, tar) and the detached swap helper.
   * Defaults to the real argv-only execFile/spawn; tests inject fakes.
   */
  readonly inPlaceUpdateDeps?: InPlaceUpdateDeps;
  /** PID the swap helper waits on before replacing the app; defaults to process.pid. */
  readonly processId?: number;
  /** The goat2-host this app started and still owns, if any (the Windows update helper waits for it to exit). */
  readonly hostProcessId?: () => number | null;
  /** Flush draft state and freeze trusted windows until handoff commits or is cancelled. */
  readonly rendererRestart?: {
    prepare(): Promise<boolean>;
    cancel(): Promise<void>;
  };
  /** The current host identity is distinct from the owned PID an installer waits for. */
  readonly hostHandoff?: {
    currentPid(): number | null;
    compatible(stagedPath: string, targetVersion: string, expectedPid: number): Promise<UpdateHostIdentity | null>;
    release(identity: UpdateHostIdentity): Promise<boolean>;
    stopIfIdle(targetVersion: string): Promise<boolean>;
  };
  readonly autoDownload?: boolean;
  readonly checkTimeoutMs?: number;
  readonly idleInstallDelayMs?: number;
  /**
   * How long the person has been away (main.ts: powerMonitor.getSystemIdleTime). An automatic install quits only once
   * they have been away AUTO_RESTART_AWAY_SECONDS, checked again right before the swap helper takes over.
   */
  readonly presence?: PresencePort;
  readonly log?: (line: string) => void;
}

export interface DesktopUpdaterBackend {
  readonly updates: DesktopUpdates;
  readonly adapter: ElectronUpdaterAdapter;
  readonly ipc: DesktopUpdaterIpcController;
  readonly storage: FileUpdateStorage;
  readonly environment: DetectedUpdateEnvironment;
  readonly buildDefaultChannel: DesktopUpdateChannel;
  /** False when this build has no update feed: nothing checks or downloads, and no menu item offers it. */
  readonly hasUpdateFeed: boolean;
  readonly bundlePath: string | undefined;
  readonly releaseKeyResolution: ReleasePublicKeyResolution;
  configure(): void;
  isQuittingForUpdate(): boolean;
  preservedHost(): UpdateHostIdentity | null;
  clearQuittingForUpdate(): void;
  /**
   * The app keeps running after a quit that would have installed a handed-off update (the person cancelled it, or
   * the host did not detach): the waiting swap helper is told to give up, and a newer update may stage again.
   * A successful quit calls clearQuittingForUpdate only. Hand-offs with no cancel channel (installers, Windows) stay.
   */
  cancelHandOff(): Promise<void>;
  /**
   * Runs at quit (main.ts will-quit). Waits for an install still staging, so the app never exits with an update
   * disk image attached inside a staging folder; an install already handed to its helper counts as done; otherwise
   * installs a downloaded update when the policy is install-on-quit.
   */
  installOnQuit(): Promise<boolean>;
  /**
   * Cleans what earlier update attempts left on disk: disk images attached from the update cache or inside the
   * updates folder (macOS), orphaned staging folders, and cached downloads nobody will install. configure() starts
   * it; a call while one runs joins it.
   */
  sweepLeftovers(): Promise<UpdateLeftoverSweep>;
  /** Checks whether the running bundle/executable on disk was unlinked or replaced since boot. */
  checkBundleUnlinked(): boolean;
  stopOwnedEngineGroups(dataDir: string | undefined, ownedPid: number): Promise<void>;
  dispose(): void;
}

export interface UpdateLeftoverSweep {
  readonly ejected: readonly string[];
  readonly stuck: readonly string[];
  readonly removedStaging: readonly string[];
  readonly prunedCache: readonly string[];
}

function trimNonEmpty(value: string | undefined): string | undefined {
  if (typeof value !== "string") return undefined;
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed : undefined;
}

function getErrnoCode(error: unknown): string | undefined {
  if (typeof error !== "object" || error === null) return undefined;
  const code = (error as NodeJS.ErrnoException).code;
  return typeof code === "string" ? code : undefined;
}

function spkiDerBufferToEd25519Pem(der: Buffer): string {
  const key = createPublicKey({ key: der, format: "der", type: "spki" });
  if (key.asymmetricKeyType !== "ed25519") {
    throw new UpdateDiagnostic("updateDiagnostic59");
  }
  return key.export({ type: "spki", format: "pem" }).toString();
}

function extractEd25519PemFromBytes(bytes: Buffer): string | null {
  if (bytes.length === 32) {
    return spkiDerBufferToEd25519Pem(Buffer.concat([ED25519_SPKI_PREFIX, bytes]));
  }
  if (
    bytes.length === 44 &&
    bytes.subarray(0, ED25519_SPKI_PREFIX.length).equals(ED25519_SPKI_PREFIX)
  ) {
    return spkiDerBufferToEd25519Pem(bytes);
  }
  return null;
}

/**
 * Decodes and strictly validates Ed25519 release public key(s) from:
 * - SPKI PEM (`-----BEGIN PUBLIC KEY-----`, one or more blocks; supports escaped `\n` in env vars)
 * - Raw 32-byte binary or 44-byte SPKI DER Buffer
 * - 64-char hex (32-byte raw key)
 * - Standard base64 encoding of 32-byte raw or 44-byte SPKI DER
 *
 * Fails closed (throws) on empty input, private keys, non-Ed25519 keys, trailing garbage, or
 * oversized payloads.
 */
export function decodeEd25519PublicKeysToPem(raw: Buffer | string): readonly string[] {
  const rawBuffer = Buffer.isBuffer(raw) ? raw : Buffer.from(raw, "utf8");
  if (rawBuffer.byteLength === 0) {
    throw new UpdateDiagnostic("updateDiagnostic60");
  }
  if (rawBuffer.byteLength > MAX_RELEASE_PUBLIC_KEY_BYTES) {
    throw new UpdateDiagnostic("updateDiagnostic61");
  }

  if (Buffer.isBuffer(raw)) {
    const binaryPem = extractEd25519PemFromBytes(raw);
    if (binaryPem !== null) {
      return [binaryPem];
    }
  }

  const text = Buffer.isBuffer(raw) ? raw.toString("utf8") : raw;
  const trimmed = text.trim();
  if (trimmed.length === 0) {
    throw new UpdateDiagnostic("updateDiagnostic60");
  }

  const normalizedPemText =
    trimmed.includes("-----BEGIN PUBLIC KEY-----") && !trimmed.includes("\n") && trimmed.includes("\\n")
      ? trimmed.replaceAll("\\n", "\n")
      : trimmed;

  if (normalizedPemText.includes("-----BEGIN PUBLIC KEY-----")) {
    const matches = normalizedPemText.match(PEM_PUBLIC_KEY_BLOCK_RE);
    if (matches === null || matches.length === 0) {
      throw new UpdateDiagnostic("updateDiagnostic62");
    }
    const remainder = normalizedPemText.replace(PEM_PUBLIC_KEY_BLOCK_RE, "").trim();
    if (remainder.length > 0) {
      throw new UpdateDiagnostic("updateDiagnostic63");
    }
    const keysPem: string[] = [];
    for (const block of matches) {
      let keyObj: ReturnType<typeof createPublicKey>;
      try {
        keyObj = createPublicKey(block);
      } catch {
        throw new UpdateDiagnostic("updateDiagnostic64");
      }
      if (keyObj.asymmetricKeyType !== "ed25519") {
        throw new UpdateDiagnostic("updateDiagnostic59");
      }
      keysPem.push(keyObj.export({ type: "spki", format: "pem" }).toString());
    }
    return keysPem;
  }

  if (trimmed.includes("-----BEGIN ")) {
    throw new UpdateDiagnostic("updateDiagnostic65");
  }

  if (HEX_64_RE.test(trimmed)) {
    const pem = extractEd25519PemFromBytes(Buffer.from(trimmed, "hex"));
    if (pem !== null) return [pem];
  }

  const compact = trimmed.replace(/\s+/gu, "");
  if (BASE64_STANDARD_RE.test(compact)) {
    const decoded = Buffer.from(compact, "base64");
    const roundtrip = decoded.toString("base64").replace(/=+$/u, "");
    if (roundtrip === compact.replace(/=+$/u, "")) {
      const pem = extractEd25519PemFromBytes(decoded);
      if (pem !== null) return [pem];
    }
  }

  throw new UpdateDiagnostic("updateDiagnostic66");
}

function readRegularBoundedKeyFile(
  filePath: string,
  labelId: DesktopTextId,
): { readonly kind: "missing" } | { readonly kind: "ok"; readonly keysPem: readonly string[] } {
  let info: ReturnType<typeof lstatSync>;
  try {
    info = lstatSync(filePath);
  } catch (error) {
    if (getErrnoCode(error) === "ENOENT") {
      return { kind: "missing" };
    }
    throw new UpdateDiagnostic("updateDiagnostic67", () => ({ v1: desktopText(labelId) }));
  }
  if (info.isSymbolicLink() || !info.isFile()) {
    throw new UpdateDiagnostic("updateDiagnostic68", () => ({ v1: desktopText(labelId) }));
  }
  if (info.size === 0) {
    throw new UpdateDiagnostic("updateDiagnostic69", () => ({ v1: desktopText(labelId) }));
  }
  if (info.size > MAX_RELEASE_PUBLIC_KEY_BYTES) {
    throw new UpdateDiagnostic("updateDiagnostic70", () => ({ v1: desktopText(labelId) }));
  }
  const raw = readFileSync(filePath);
  if (raw.byteLength === 0 || raw.byteLength > MAX_RELEASE_PUBLIC_KEY_BYTES) {
    throw new UpdateDiagnostic("updateDiagnostic71", () => ({ v1: desktopText(labelId) }));
  }
  return { kind: "ok", keysPem: decodeEd25519PublicKeysToPem(raw) };
}

/**
 * Resolves trusted Ed25519 release public key(s) in strict precedence order:
 * 1. Packaged builds (`isPackaged === true`): strictly require the bundled
 *    `<resourcesPath>/release-public-key.pem`. Environment variables are never consulted in
 *    packaged builds, and missing/invalid bundled keys fail closed (`ok: false`).
 * 2. Unpackaged dev builds (`isPackaged !== true`):
 *    - `GOAT2_RELEASE_PUBLIC_KEY_PATH` (regular non-symlink bounded file; fails closed if missing
 *      or invalid without falling back to inline env vars).
 *    - `GOAT2_RELEASE_PUBLIC_KEY` (inline Ed25519 public key).
 * 3. Otherwise fails closed (`ok: false`).
 */
function authoredKeyFailure(id: DesktopTextId): Extract<ReleasePublicKeyResolution, { ok: false }> {
  const diagnostic = new UpdateDiagnostic(id);
  return { ok: false, reason: diagnostic.message, diagnostic };
}
function keyFailureFromError(error: unknown, fallback: DesktopTextId): Extract<ReleasePublicKeyResolution, { ok: false }> {
  if (error instanceof UpdateDiagnostic) return { ok: false, reason: error.message, diagnostic: error };
  return error instanceof Error ? { ok: false, reason: error.message } : authoredKeyFailure(fallback);
}
export function releasePublicKeyError(failure: Extract<ReleasePublicKeyResolution, { ok: false }>): Error {
  return failure.diagnostic ? new UpdateDiagnostic(failure.diagnostic.textId, failure.diagnostic.textVars) : new Error(failure.reason);
}

export function resolveDesktopReleasePublicKeys(
  input: ResolveDesktopReleasePublicKeysInput = {},
): ReleasePublicKeyResolution {
  const env = input.env ?? process.env;

  if (input.isPackaged === true) {
    const resourcesPath = trimNonEmpty(input.resourcesPath);
    if (resourcesPath === undefined) {
      return authoredKeyFailure("updateBundledKeyMissing");
    }
    const bundledPath = join(resourcesPath, BUNDLED_RELEASE_PUBLIC_KEY_FILENAME);
    try {
      const bundled = readRegularBoundedKeyFile(
        bundledPath,
        "updateBundledKeyLabel",
      );
      if (bundled.kind === "ok") {
        return { ok: true, source: "bundled", keysPem: bundled.keysPem };
      }
      return authoredKeyFailure("updateBundledKeyMissing");
    } catch (error) {
      return keyFailureFromError(error, "updateBundledKeyInvalid");
    }
  }

  const keyPath = trimNonEmpty(env["GOAT2_RELEASE_PUBLIC_KEY_PATH"]);
  if (keyPath !== undefined) {
    try {
      const fromFile = readRegularBoundedKeyFile(
        keyPath,
        "updateTrustedKeyLabel",
      );
      if (fromFile.kind === "missing") {
        return authoredKeyFailure("updateTrustedKeyMissing");
      }
      return { ok: true, source: "env-path", keysPem: fromFile.keysPem };
    } catch (error) {
      return keyFailureFromError(error, "updateTrustedKeyInvalid");
    }
  }

  const inlineKey = trimNonEmpty(env["GOAT2_RELEASE_PUBLIC_KEY"]);
  if (inlineKey !== undefined) {
    try {
      return {
        ok: true,
        source: "env-inline",
        keysPem: decodeEd25519PublicKeysToPem(inlineKey),
      };
    } catch (error) {
      return keyFailureFromError(error, "updateDiagnostic66");
    }
  }

  return authoredKeyFailure("updateTrustedKeyNotConfigured");
}

/**
 * Resolves the running application bundle or executable path monitored for swap tampering.
 * On macOS this targets the enclosing `.app` bundle when running inside one; on all other
 * platforms (or unpackaged runs outside a `.app`) it monitors the running executable path.
 */
export function resolveDesktopBundlePath(
  input: ResolveDesktopBundlePathInput,
): string | undefined {
  const platform = input.platform ?? process.platform;
  const execPath = trimNonEmpty(input.execPath);
  if (platform === "darwin") {
    const fromExec = resolveMacAppBundlePath(execPath);
    if (fromExec !== null) return fromExec;
    const fromAppPath = resolveMacAppBundlePath(trimNonEmpty(input.appPath));
    if (fromAppPath !== null) return fromAppPath;
  }
  return execPath;
}

export function createDesktopUpdaterBackend<TEvent extends UpdaterIpcEvent = UpdaterIpcEvent>(
  options: CreateDesktopUpdaterBackendOptions<TEvent>,
): DesktopUpdaterBackend {
  const platform = options.platform ?? process.platform;
  const arch = options.arch ?? process.arch;
  const env = options.env ?? process.env;
  const updatesDir = join(options.userDataDir, "updates");
  const cacheDir = join(updatesDir, "cache");
  const storage = createFileUpdateStorage(updatesDir, options.appVersion);
  const bundlePath = resolveDesktopBundlePath({
    platform,
    isPackaged: options.isPackaged,
    execPath: options.execPath,
    ...(options.appPath !== undefined ? { appPath: options.appPath } : {}),
  });
  const macAppBundlePath =
    platform === "darwin" ? resolveMacAppBundlePath(bundlePath ?? options.execPath) : null;

  const channelBundleId = options.isDevChannel ? "si.goat.goat2.dev" : options.bundleId;
  const environment = detectUpdateEnvironment({
    appVersion: options.appVersion,
    ...(channelBundleId !== undefined ? { bundleId: channelBundleId } : {}),
    savedChannel: readSavedChannelSync(updatesDir),
    platform,
    arch,
    ...(options.runningUnderARM64Translation !== undefined
      ? { runningUnderARM64Translation: options.runningUnderARM64Translation }
      : {}),
    isPackaged: options.isPackaged,
    execPath: options.execPath,
    ...(macAppBundlePath !== null ? { appBundlePath: macAppBundlePath } : {}),
    env,
  });
  const buildDefaultChannel = resolveDefaultDesktopUpdateChannel(
    options.appVersion,
    channelBundleId,
  );
  const channelLocked = !options.isDevChannel && isDesktopUpdateChannelLocked(channelBundleId);

  const releaseKeyResolution = resolveDesktopReleasePublicKeys({
    isPackaged: options.isPackaged,
    resourcesPath: options.resourcesPath,
    env,
  });
  if (releaseKeyResolution.ok) {
    options.log?.(
      `updates: loaded ${releaseKeyResolution.keysPem.length} trusted Ed25519 release public key(s) from ${releaseKeyResolution.source}`,
    );
  } else {
    options.log?.(
      `updates: release public key unavailable (fail-closed): ${releaseKeyResolution.reason}`,
    );
  }

  // Never allow environment-variable feed overrides in packaged builds.
  const feedBaseUrl = !options.isPackaged
    ? (trimNonEmpty(env["GOAT2_UPDATE_FEED_URL"]) ?? null)
    : (trimNonEmpty(options.packagedFeedBaseUrl ?? undefined) ?? null);

  let quittingForUpdate = false;
  let preservedHost: UpdateHostIdentity | null = null;
  let installingOnQuit = false;
  let installRun: Promise<unknown> | null = null;
  let handedOff = false;
  let handOffCancelPath: string | null = null;
  let handOffSwapGeneration: string | null = null;
  let leftoverSweep: Promise<UpdateLeftoverSweep> | null = null;

  // Serialized, generation-bound owner for background pre-staged update handles (A-Gate P1 #3 & C-Gate P1 #7).
  let prepareGen = 0;
  let preparedHandle: PreparedUpdateHandle | null = null;
  let prepareChain: Promise<void> = Promise.resolve();
  const startupTargetPath = platform === "darwin" ? (macAppBundlePath ?? options.execPath) : options.execPath;
  const startupDevIno = capturePathDevInoSync(startupTargetPath);
  const updateLogPath = join(updatesDir, "install-helper.log");

  async function disposeCurrentPrepared(): Promise<void> {
    const current = preparedHandle;
    preparedHandle = null;
    if (current !== null) {
      const { disposePreparedUpdate } = await import("./applyVerifiedUpdate.ts");
      await disposePreparedUpdate(current);
    }
  }

  function enqueuePrepare<T>(fn: () => Promise<T>): Promise<T> {
    const next = prepareChain.then(fn, fn);
    prepareChain = next.then(() => undefined, () => undefined);
    return next;
  }

  function invalidatePrepared(): Promise<void> {
    prepareGen += 1;
    return enqueuePrepare(() => disposeCurrentPrepared());
  }

  function prepareBackgroundUpdate(
    downloadedFile: string,
    version: string,
    onPhase?: (phase: StagingSubPhase) => void,
  ): Promise<{ readonly preStaged: boolean }> {
    prepareGen += 1;
    const myGen = prepareGen;
    return enqueuePrepare(async () => {
      await disposeCurrentPrepared();
      if (myGen !== prepareGen) {
        return { preStaged: false };
      }
      if (!releaseKeyResolution.ok) {
        throw releasePublicKeyError(releaseKeyResolution);
      }
      // If the runtime cannot apply this artifact in place (e.g., unpackaged Linux running outside AppImage,
      // or macOS running outside a .app bundle), defer validation to install time with preStaged: false
      // so bundle-swap detection and external-installer error paths run cleanly on user click.
      const lowerFile = downloadedFile.toLowerCase();
      if (
        (platform === "darwin" && (lowerFile.endsWith(".dmg") || lowerFile.endsWith(".zip")) && !macAppBundlePath) ||
        (platform === "linux" && lowerFile.endsWith(".appimage") && !env["APPIMAGE"])
      ) {
        return { preStaged: false };
      }
      await validateVerifiedArtifactForInstall(downloadedFile, cacheDir, platform);
      if (myGen !== prepareGen) {
        return { preStaged: false };
      }
      const { prepareInPlaceUpdate, createNodeInPlaceUpdateDeps, disposePreparedUpdate } = await import("./applyVerifiedUpdate.ts");
      const prepared = await prepareInPlaceUpdate(
        {
          platform,
          arch,
          downloadedFile,
          updatesDir,
          userDataDir: options.userDataDir,
          processId: options.processId ?? process.pid,
          isPackaged: options.isPackaged,
          execPath: options.execPath,
          macAppBundlePath,
          ...(channelBundleId !== undefined ? { expectedBundleId: channelBundleId } : {}),
          expectedVersion: version,
          ...(options.hostProcessId !== undefined ? { hostProcessId: options.hostProcessId() } : {}),
          env,
          ...(onPhase !== undefined ? { onStagingPhase: onPhase } : {}),
        },
        options.inPlaceUpdateDeps ?? createNodeInPlaceUpdateDeps(),
      );
      if (prepared.kind === "not-applicable") {
        return { preStaged: false };
      }
      if (myGen !== prepareGen) {
        await disposePreparedUpdate(prepared.handle);
        return { preStaged: false };
      }
      preparedHandle = prepared.handle;
      return { preStaged: prepared.handle.preStaged };
    });
  }

  const adapter = createElectronUpdaterAdapter({
    currentVersion: options.appVersion,
    cacheDir,
    feedBaseUrl,
    isPackaged: options.isPackaged,
    platform,
    arch,
    ...(options.fetch !== undefined ? { fetch: options.fetch } : {}),
    ...(bundlePath !== undefined ? { bundlePath } : {}),
    requireSignature: true,
    requireSignedManifest: options.isPackaged,
    trustedPublicKeysPem: releaseKeyResolution.ok ? releaseKeyResolution.keysPem : [],
    ...(releaseKeyResolution.ok ? {} : { trustedPublicKeysError: () => releasePublicKeyError(releaseKeyResolution) }),
    verifyDownloadedArtifact: async (downloadedFile) => {
      if (!releaseKeyResolution.ok) {
        throw releasePublicKeyError(releaseKeyResolution);
      }
      await validateVerifiedArtifactForInstall(downloadedFile, cacheDir, platform);
    },
    protectedCacheFiles: () => liveHandoffArtifacts(updatesDir, Date.now()),
    installUpdate: async (downloadedFile, info, request) => {
      if (!releaseKeyResolution.ok) {
        quittingForUpdate = false;
        throw releasePublicKeyError(releaseKeyResolution);
      }
      if (handedOff) {
        options.log?.(`updates: an update is already handed to its install helper; ${info.version} is not staged again`);
        quittingForUpdate = true;
        if (!installingOnQuit) options.quitApp();
        return undefined;
      }
      const run = installVerified(downloadedFile, info, request);
      installRun = run;
      try {
        return await run;
      } finally {
        if (installRun === run) installRun = null;
      }
    },
  });

  async function compatibleHost(handle: PreparedUpdateHandle | null, version: string): Promise<UpdateHostIdentity | null> {
    const host = options.hostHandoff;
    const pid = host?.currentPid();
    if (!host || !pid || !handle || handle.version !== version ||
        !(handle.method === "mac-dmg" || handle.method === "mac-zip" || handle.method === "linux-tarball")) return null;
    return host.compatible(handle.stagedPath, version, pid).catch(() => null);
  }

  async function installVerified(
    downloadedFile: string,
    info: { readonly version: string },
    request: QuitAndInstallRequest,
  ): Promise<"deferred" | undefined> {
    const automatic = request.automatic === true;
    const personAway = (): boolean =>
      !automatic ||
      (isPersonAway(options.presence) &&
        updates.getState().installPolicy === "restart-when-idle" &&
        options.runningWork.count() === 0);
    const deferred = async (): Promise<"deferred"> => {
      await options.rendererRestart?.cancel().catch(() => undefined);
      quittingForUpdate = false;
      options.log?.(`updates: the automatic install of ${info.version} waits: this computer is in use`);
      return "deferred";
    };
    if (!personAway()) return deferred();
    try {
      const {
        applyVerifiedUpdateInPlace,
        createNodeInPlaceUpdateDeps,
        handoffPreparedUpdate,
      } = await import("./applyVerifiedUpdate.ts");
      const inPlaceDeps = options.inPlaceUpdateDeps ?? createNodeInPlaceUpdateDeps();
      const existingHandle = preparedHandle?.downloadedFile === downloadedFile && preparedHandle.version === info.version
        ? preparedHandle : null;
      const retain = request.preserveHost;
      if (retain && !existingHandle) throw new UpdateDiagnostic("updateConfirmFailed");
      const prepareWindows = async () => {
        if (!installingOnQuit && options.rendererRestart &&
            !await options.rendererRestart.prepare().catch(() => false)) throw new UpdateDiagnostic("updateDraftNotReady");
      };
      const beforeHandoff = async (): Promise<boolean> => {
        if (!personAway()) return false;
        await prepareWindows();
        if (!retain) return true;
        const proof = await compatibleHost(existingHandle, info.version);
        if (proof?.instance !== retain.instance || proof.pid !== retain.pid ||
            !await options.hostHandoff?.release(proof)) {
          // The person requested a UI-only restart. Never fall back to stopping their runs.
          throw new UpdateDiagnostic("updateHostReleaseFailed");
        }
        preservedHost = proof;
        return true;
      };
      const inPlaceReq = {
        platform,
        arch,
        downloadedFile,
        updatesDir,
        userDataDir: options.userDataDir,
        processId: options.processId ?? process.pid,
        isPackaged: options.isPackaged,
        execPath: options.execPath,
        macAppBundlePath,
        ...(channelBundleId !== undefined ? { expectedBundleId: channelBundleId } : {}),
        expectedVersion: info.version,
        ...(options.hostProcessId !== undefined ? { hostProcessId: options.hostProcessId() } : {}),
        env,
        ...(retain ? { hostProcessId: null } : {}),
        ...(installingOnQuit ? { stayClosed: true } : {}),
        ...(automatic ? { relaunchInBackground: true } : {}),
        beforeHandoff,
      };

      if (existingHandle !== null) {
        preparedHandle = null;
      }

      const applied =
        existingHandle !== null
          ? await handoffPreparedUpdate(existingHandle, inPlaceReq, inPlaceDeps)
          : await applyVerifiedUpdateInPlace(inPlaceReq, inPlaceDeps);

      if (applied.kind === "deferred") {
        return deferred();
      } else if (applied.kind === "helper-spawned") {
        handedOff = true;
        handOffCancelPath = applied.cancelPath ?? null;
        handOffSwapGeneration = applied.swapGeneration ?? null;
        // Wait until the helper is armed. A failed stage must never stop a healthy host.
        await prepareWindows(); // Includes any new app window opened while the helper started.
        if (!installingOnQuit && !request.force && !retain && options.hostHandoff &&
            !await options.hostHandoff.stopIfIdle(info.version).catch(() => false)) {
          await cancelHandOff();
          return deferred();
        }
        if (applied.method === "windows-installer") await recordHandoff(downloadedFile, applied.helperPid ?? null);
        options.log?.(
          `updates: handed off verified desktop update ${info.version} (${applied.method}); the helper replaces ${applied.targetPath} after quit and relaunches it (log: ${applied.logPath})`,
        );
      } else {
        if (!personAway()) return deferred();
        await prepareWindows();
        // This fallback launches an external installer with no cancellation channel.
        if (!installingOnQuit && !request.force && options.hostHandoff &&
            !await options.hostHandoff.stopIfIdle(info.version)) return deferred();
        const openError = await options.openVerifiedArtifact(downloadedFile);
        if (typeof openError === "string" && openError.trim().length > 0) {
          throw new UpdateDiagnostic("updateDiagnostic77", { v1: String(openError.trim()) });
        }
        handedOff = true;
        await recordHandoff(downloadedFile, null);
        options.log?.(`updates: launched verified desktop update installer for ${info.version}`);
      }
    } catch (error) {
      if (handedOff) await cancelHandOff();
      await options.rendererRestart?.cancel().catch(() => undefined);
      preservedHost = null;
      quittingForUpdate = false;
      throw error;
    }
    // Arm quittingForUpdate ONLY after staging & helper handoff succeeded, right before quitApp()!
    quittingForUpdate = true;
    if (!installingOnQuit) {
      options.quitApp();
    }
    return undefined;
  }

  async function recordHandoff(file: string, helperPid: number | null): Promise<void> {
    try {
      await writeHandoffRecord(updatesDir, { file, helperPid, at: Date.now() });
    } catch (error) {
      options.log?.(`updates: could not record the handed-off update (a later start may prune it): ${String(error)}`);
    }
  }

  async function runLeftoverSweep(): Promise<UpdateLeftoverSweep> {
    const { createNodeLeftoverDeps, sweepUpdateLeftovers, sweepSwapSiblings } = await import("./updateLeftovers.ts");
    const swapTarget = platform === "darwin" ? macAppBundlePath : platform === "linux" ? (env["APPIMAGE"] ?? (basename(options.execPath).startsWith("goat2-desktop") ? dirname(options.execPath) : null)) : null;
    if (swapTarget) await sweepSwapSiblings(swapTarget, updatesDir);
    const swept = await sweepUpdateLeftovers({
      platform,
      updatesDir,
      cacheDir,
      deps: options.inPlaceUpdateDeps ?? createNodeLeftoverDeps(),
    });
    if (swapTarget) await sweepSwapSiblings(swapTarget, updatesDir);
    const prunedCache = await adapter.pruneCache();
    if (swept.ejected.length > 0 || swept.stuck.length > 0 || swept.removedStaging.length > 0 || prunedCache.length > 0) {
      options.log?.(
        `updates: cleaned update leftovers: ${swept.ejected.length} disk image(s) ejected, ${swept.stuck.length} would not eject, ${swept.removedStaging.length} staging folder(s) and ${prunedCache.length} cached download(s) removed`,
      );
    }
    return { ...swept, prunedCache };
  }

  function sweepLeftovers(): Promise<UpdateLeftoverSweep> {
    if (leftoverSweep === null) {
      const run = runLeftoverSweep().finally(() => {
        if (leftoverSweep === run) leftoverSweep = null;
      });
      leftoverSweep = run;
    }
    return leftoverSweep;
  }

  async function waitForStaging(run: Promise<unknown>): Promise<void> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const timedOut = new Promise<"timeout">((resolveTimeout) => {
      timer = setTimeout(() => resolveTimeout("timeout"), QUIT_WAITS_FOR_STAGING_MS);
    });
    const outcome = await Promise.race([run.then(() => "settled" as const, () => "settled" as const), timedOut]);
    clearTimeout(timer);
    if (outcome === "timeout") options.log?.("updates: the update still stages after the quit waited for it; quitting anyway");
  }

  async function cancelHandOff(): Promise<void> {
    quittingForUpdate = false;
    preservedHost = null;
    await options.rendererRestart?.cancel().catch(() => undefined);
    const cancelPath = handOffCancelPath;
    const swapGen = handOffSwapGeneration;
    if (!handedOff || cancelPath === null) return;
    try {
      await writeFile(cancelPath, "", { flag: "w" });
    } catch (error) {
      if ((error as NodeJS.ErrnoException)?.code !== "ENOENT") {
        options.log?.(`updates: could not cancel the waiting update helper: ${String(error)}`);
        return;
      }
    }
    if (swapGen !== null) await releaseSwapLock(updatesDir, swapGen).catch(() => undefined);
    handOffSwapGeneration = null;
    handedOff = false;
    handOffCancelPath = null;
    await storage.removeInstallRecord().catch(() => undefined);
    updates.noteCancelledHandoff();
    options.log?.("updates: the app keeps running; the waiting update helper was told to leave the installed app unchanged");
  }

  // Forward all UpdaterPort calls to `adapter` directly so `this` stays bound to `adapter`
  // (keeping `backend.adapter.quitAndInstall()` and `lastDownloaded` consistent).
  const updaterPort = {
    get channel() { return adapter.channel; },
    set channel(value: string) { adapter.channel = value; },
    get allowPrerelease() { return adapter.allowPrerelease; },
    set allowPrerelease(value: boolean) { adapter.allowPrerelease = value; },
    get allowDowngrade() { return adapter.allowDowngrade; },
    set allowDowngrade(value: boolean) { adapter.allowDowngrade = value; },
    get autoDownload() { return adapter.autoDownload; },
    set autoDownload(value: boolean) { adapter.autoDownload = value; },
    get autoInstallOnAppQuit() { return adapter.autoInstallOnAppQuit; },
    set autoInstallOnAppQuit(value: boolean) { adapter.autoInstallOnAppQuit = value; },
    on: adapter.on.bind(adapter),
    off: adapter.off.bind(adapter),
    checkForUpdates: () => adapter.checkForUpdates(),
    downloadUpdate: () => adapter.downloadUpdate(),
    quitAndInstall: (request?: Parameters<typeof adapter.quitAndInstall>[0]) => adapter.quitAndInstall(request),
    detectBundleSwap: () => adapter.detectBundleSwap(),
    prepareUpdate: (downloadedFile: string, version: string, onPhase?: (phase: StagingSubPhase) => void) =>
      prepareBackgroundUpdate(downloadedFile, version, onPhase),
    invalidatePreparedUpdate: () => invalidatePrepared(),
  };

  const savedInstallPolicy = readSavedInstallPolicySync(updatesDir);
  const autoDownload =
    environment.autoDownloadBlocked === true ? false : options.autoDownload;
  const updates: DesktopUpdates = new DesktopUpdates({
    currentVersion: options.appVersion,
    channel: environment.channel,
    ...(savedInstallPolicy !== null ? { installPolicy: savedInstallPolicy } : {}),
    updater: updaterPort,
    runningWork: options.runningWork,
    ...(options.hostHandoff ? { liveHostForUpdate: async (version: string, file: string) => {
      // A failed handoff consumes its staging handle. Re-prepare the cached download for a live retry.
      if (!preparedHandle && updates.getState().preStaged) await prepareBackgroundUpdate(file, version);
      return compatibleHost(preparedHandle, version);
    } } : {}),
    storage,
    runtimeInfo: environment.runtimeInfo,
    ...(environment.installationNotice !== undefined
      ? { installationNotice: environment.installationNotice }
      : {}),
    askInstall: options.askInstall,
    ...(options.hasLiveWindow !== undefined ? { hasLiveWindow: options.hasLiveWindow } : {}),
    cancelHandOff,
    forceQuitAndRelaunch: async () => {
      if (options.forceQuitAndRelaunch !== undefined) {
        await options.forceQuitAndRelaunch();
      } else {
        quittingForUpdate = true;
        options.quitApp();
      }
    },
    updateLogPath,
    ...(options.log !== undefined ? { log: options.log } : {}),
    ...(autoDownload !== undefined ? { autoDownload } : {}),
    ...(options.checkTimeoutMs !== undefined ? { checkTimeoutMs: options.checkTimeoutMs } : {}),
    ...(options.idleInstallDelayMs !== undefined
      ? { idleInstallDelayMs: options.idleInstallDelayMs }
      : {}),
    ...(options.presence !== undefined ? { presence: options.presence } : {}),
  });

  const ipc = installDesktopUpdaterIpc({
    ipcMain: options.ipcMain,
    updates,
    buildDefaultChannel,
    ...(channelLocked ? { channelLocked: true } : {}),
    isTrustedInvoke: options.isTrustedInvoke,
    getBroadcastTargets: options.getBroadcastTargets,
    ...(typeof options.runningWork.refresh === "function"
      ? { beforeInstall: () => options.runningWork.refresh?.() ?? Promise.resolve() }
      : {}),
    onChannelChanged: (channel) => storage.writeSavedChannel(channel),
    onInstallPolicyChanged: (policy) => storage.writeSavedInstallPolicy(policy),
    confirmWorkspaceMounted: () => storage.confirmWorkspaceMounted(),
    openUpdateLog: async () => {
      if (options.openUpdateLog !== undefined) return options.openUpdateLog(updateLogPath);
      const err = await options.openVerifiedArtifact(updateLogPath).catch(() => "failed");
      return typeof err === "string" && err.trim().length === 0;
    },
    onDispose: () => options.runningWork.dispose?.(),
    ...(options.log !== undefined ? { log: options.log } : {}),
  });

  return {
    updates,
    adapter,
    ipc,
    storage,
    environment,
    buildDefaultChannel,
    hasUpdateFeed: feedBaseUrl !== null,
    bundlePath,
    releaseKeyResolution,
    configure(): void {
      // Leftovers of earlier attempts go first thing, whether or not this build checks for updates.
      void sweepLeftovers().catch((error: unknown) => {
        options.log?.(`updates: cleaning update leftovers failed: ${String(error)}`);
      });
      if (platform === "linux" && options.isPackaged) {
        void import("../app/linuxDesktopEntry.ts")
          .then(({ refreshLinuxDesktopEntries }) =>
            refreshLinuxDesktopEntries({ execPath: options.execPath, ...(options.log !== undefined ? { log: options.log } : {}) }),
          )
          .catch(() => undefined);
      }
      // GOAT 2 (Nightly) has no update feed yet: it never checks or downloads in the background, where
      // each check would only fail with "Update feed URL is not configured".
      if (channelLocked && feedBaseUrl === null) {
        options.log?.(`updates: no update feed for the ${environment.channel} channel; automatic checks are off`);
        return;
      }
      updates.configure();
    },
    isQuittingForUpdate(): boolean {
      return quittingForUpdate;
    },
    async stopOwnedEngineGroups(dataDir: string | undefined, ownedPid: number): Promise<void> {
      const { endRecordedEngineGroups } = await import("../hostEngineGroups.ts");
      await endRecordedEngineGroups(dataDir, ownedPid, undefined, options.log ?? (() => undefined));
    },
    preservedHost: () => preservedHost,
    clearQuittingForUpdate(): void {
      quittingForUpdate = false;
    },
    cancelHandOff,
    async installOnQuit(): Promise<boolean> {
      installingOnQuit = true;
      try {
        if (installRun !== null) await waitForStaging(installRun);
        if (handedOff) return true;
        return await updates.installOnQuit();
      } finally {
        installingOnQuit = false;
      }
    },
    sweepLeftovers,
    checkBundleUnlinked(): boolean {
      const unlinked = isPathUnlinkedOrReplacedSync(startupTargetPath, startupDevIno);
      if (unlinked) updates.markBundleUnlinked();
      return unlinked;
    },
    dispose(): void {
      void invalidatePrepared().catch(() => undefined);
      ipc.dispose();
    },
  };
}
