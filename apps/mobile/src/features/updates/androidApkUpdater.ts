import { useSyncExternalStore } from "react";
import { AppState, Platform } from "react-native";

import {
  createAndroidReleaseChecker,
  type AndroidReleaseCandidate,
  type AndroidReleaseChecker,
} from "./androidReleaseChecker";
import {
  isAndroidSelfUpdateBuildEnabled,
  loadAndroidUpdaterNative,
  type AndroidUpdaterDeviceInfo,
  type AndroidVerifiedApkResult,
  type GoatAndroidUpdaterNative,
} from "./androidUpdaterNative";

export type AndroidApkUpdateStatus =
  | "unavailable"
  | "idle"
  | "checking"
  | "up-to-date"
  | "available"
  | "downloading"
  | "verifying"
  | "permission-required"
  | "ready-to-install"
  | "installing"
  | "error";

export type AndroidApkUpdateErrorCode =
  | "offline"
  | "rate-limited"
  | "network"
  | "invalid-response"
  | "sha256-mismatch"
  | "signature-mismatch"
  | "package-mismatch"
  | "version-downgrade"
  | "cancelled"
  | "install-failed"
  | "unknown";

export interface AndroidApkUpdateError {
  readonly code: AndroidApkUpdateErrorCode;
  readonly message: string;
  readonly stage: "check" | "download" | "install";
}

export interface AndroidApkUpdateState {
  readonly enabled: boolean;
  readonly status: AndroidApkUpdateStatus;
  readonly installedVersionName: string;
  readonly installedVersionCode: number;
  readonly availableRelease: AndroidReleaseCandidate | null;
  readonly downloadProgress: number | null;
  readonly downloadedBytes: number;
  readonly totalBytes: number;
  readonly verifiedApk: AndroidVerifiedApkResult | null;
  readonly error: AndroidApkUpdateError | null;
  readonly dismissedTag: string | null;
  readonly lastCheckedAtMs: number | null;
}

export interface AndroidApkUpdaterController {
  readonly getSnapshot: () => AndroidApkUpdateState;
  readonly subscribe: (listener: () => void) => () => void;
  readonly checkForUpdate: (options?: { readonly manual?: boolean }) => Promise<void>;
  readonly downloadAndInstall: () => Promise<void>;
  readonly installVerifiedDownload: () => Promise<void>;
  readonly openInstallPermissionSettings: () => Promise<boolean>;
  readonly cancelDownload: () => void;
  readonly retry: () => Promise<void>;
  readonly dismissBanner: () => void;
}

export interface AndroidApkUpdaterControllerOptions {
  readonly isBuildEnabled?: () => boolean;
  readonly loadNative?: () => Promise<GoatAndroidUpdaterNative | null>;
  readonly releaseChecker?: AndroidReleaseChecker;
  readonly now?: () => number;
  readonly subscribeAppState?: (listener: (state: string) => void) => { readonly remove: () => void };
}

function mapNativeErrorCode(error: unknown): AndroidApkUpdateErrorCode {
  if (typeof error === "object" && error !== null && "code" in error) {
    const code = String((error as { readonly code?: unknown }).code ?? "").toUpperCase();
    if (code === "SHA256_MISMATCH" || code === "INVALID_SHA256") return "sha256-mismatch";
    if (code === "SIGNATURE_MISMATCH") return "signature-mismatch";
    if (code === "PACKAGE_MISMATCH") return "package-mismatch";
    if (code === "VERSION_DOWNGRADE") return "version-downgrade";
    if (code === "CANCELLED") return "cancelled";
    if (code === "NETWORK_ERROR" || code === "HTTP_ERROR") return "network";
    if (code === "INSTALLER_UNAVAILABLE" || code === "FILE_NOT_FOUND") return "install-failed";
  }
  return "unknown";
}

function defaultInitialState(enabled: boolean): AndroidApkUpdateState {
  return {
    enabled,
    status: enabled ? "idle" : "unavailable",
    installedVersionName: "",
    installedVersionCode: 0,
    availableRelease: null,
    downloadProgress: null,
    downloadedBytes: 0,
    totalBytes: -1,
    verifiedApk: null,
    error: null,
    dismissedTag: null,
    lastCheckedAtMs: null,
  };
}

export function createAndroidApkUpdaterController(
  options: AndroidApkUpdaterControllerOptions = {},
): AndroidApkUpdaterController {
  const isBuildEnabled = options.isBuildEnabled ?? isAndroidSelfUpdateBuildEnabled;
  const loadNative = options.loadNative ?? loadAndroidUpdaterNative;
  const now = options.now ?? (() => Date.now());
  const releaseChecker =
    options.releaseChecker ??
    createAndroidReleaseChecker({
      isForeground: () => AppState.currentState === "active",
    });

  let state: AndroidApkUpdateState = defaultInitialState(isBuildEnabled());
  const listeners = new Set<() => void>();
  let checkInFlight: Promise<void> | null = null;
  let activeNative: GoatAndroidUpdaterNative | null = null;
  let appStateSubscription: { readonly remove: () => void } | null = null;

  function setState(patch: Partial<AndroidApkUpdateState>): void {
    state = { ...state, ...patch };
    for (const listener of Array.from(listeners)) {
      listener();
    }
  }

  function ensurePermissionResumeListener(native: GoatAndroidUpdaterNative): void {
    if (appStateSubscription !== null) return;
    const subscribe =
      options.subscribeAppState ??
      ((cb: (nextState: string) => void) => AppState.addEventListener("change", cb));
    appStateSubscription = subscribe((nextAppState) => {
      if (nextAppState !== "active") return;
      if (state.status !== "permission-required" || state.verifiedApk === null) return;
      if (native.canRequestPackageInstalls()) {
        setState({ status: "ready-to-install", error: null });
      }
    });
  }

  async function resolveReadyNative(): Promise<{
    readonly native: GoatAndroidUpdaterNative;
    readonly device: AndroidUpdaterDeviceInfo;
  } | null> {
    if (!isBuildEnabled()) {
      setState({ enabled: false, status: "unavailable" });
      return null;
    }
    const native = await loadNative();
    if (native === null) {
      setState({ enabled: false, status: "unavailable" });
      return null;
    }
    const device = native.getDeviceInfo();
    if (device === null) {
      setState({ enabled: false, status: "unavailable" });
      return null;
    }
    activeNative = native;
    setState({
      enabled: true,
      installedVersionName: device.versionName,
      installedVersionCode: device.versionCode,
    });
    return { native, device };
  }

  async function runInstallVerified(
    native: GoatAndroidUpdaterNative,
    verified: AndroidVerifiedApkResult,
  ): Promise<void> {
    setState({ status: "installing", error: null });
    try {
      const result = await native.installVerifiedApk(verified.fileName, verified.sha256);
      if (result.status === "permission_required") {
        ensurePermissionResumeListener(native);
        setState({ status: "permission-required", error: null });
        return;
      }
      setState({ status: "ready-to-install", error: null });
    } catch (error) {
      const code = mapNativeErrorCode(error);
      const invalidated =
        code === "sha256-mismatch" ||
        code === "signature-mismatch" ||
        code === "package-mismatch" ||
        code === "version-downgrade" ||
        code === "install-failed";
      setState({
        status: "error",
        verifiedApk: invalidated ? null : state.verifiedApk,
        error: {
          code,
          message: error instanceof Error ? error.message : "Could not start the Android installer.",
          stage: "install",
        },
      });
    }
  }

  const controller: AndroidApkUpdaterController = {
    getSnapshot: () => state,

    subscribe(listener) {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },

    async checkForUpdate(callOptions = {}) {
      if (checkInFlight !== null) {
        await checkInFlight;
        return;
      }
      if (
        state.status === "downloading" ||
        state.status === "verifying" ||
        state.status === "installing"
      ) {
        return;
      }
      const manual = callOptions.manual === true;
      const run = (async () => {
        const ready = await resolveReadyNative();
        if (ready === null) return;

        if (manual || state.status === "idle" || state.status === "error") {
          setState({ status: "checking", error: null });
        }

        const result = await releaseChecker.check(ready.device, { manual });
        if (result.status === "skipped") {
          if (state.status === "checking") {
            setState({ status: state.availableRelease ? "available" : "idle" });
          }
          return;
        }
        if (result.status === "error") {
          setState({
            status: manual ? "error" : state.availableRelease ? "available" : "idle",
            error: manual
              ? { code: result.code, message: result.message, stage: "check" }
              : state.error,
          });
          return;
        }
        if (result.status === "up-to-date") {
          setState({
            status: "up-to-date",
            availableRelease: null,
            verifiedApk: null,
            error: null,
            lastCheckedAtMs: now(),
          });
          return;
        }

        const releaseChanged = state.availableRelease?.tagName !== result.release.tagName;
        setState({
          status:
            !releaseChanged && state.verifiedApk !== null ? "ready-to-install" : "available",
          availableRelease: result.release,
          verifiedApk: releaseChanged ? null : state.verifiedApk,
          downloadProgress: releaseChanged ? null : state.downloadProgress,
          error: null,
          lastCheckedAtMs: now(),
        });
      })();

      checkInFlight = run;
      try {
        await run;
      } finally {
        if (checkInFlight === run) checkInFlight = null;
      }
    },

    async downloadAndInstall() {
      const release = state.availableRelease;
      if (release === null) return;
      if (state.status === "downloading" || state.status === "verifying" || state.status === "installing") {
        return;
      }

      const ready = await resolveReadyNative();
      if (ready === null) return;

      if (state.verifiedApk !== null) {
        await runInstallVerified(ready.native, state.verifiedApk);
        return;
      }

      setState({
        status: "downloading",
        downloadProgress: 0,
        downloadedBytes: 0,
        totalBytes: release.asset.apkSizeBytes,
        error: null,
      });

      const subscription = ready.native.addListener?.("onDownloadProgress", (event) => {
        setState({
          status: event.phase === "verifying" ? "verifying" : "downloading",
          downloadedBytes: event.downloadedBytes,
          totalBytes: event.totalBytes > 0 ? event.totalBytes : release.asset.apkSizeBytes,
          downloadProgress: event.progress >= 0 ? Math.min(1, Math.max(0, event.progress)) : null,
        });
      });

      let verified: AndroidVerifiedApkResult;
      try {
        verified = await ready.native.downloadAndVerifyApk(
          release.asset.apkDownloadUrl,
          release.asset.sha256DownloadUrl,
          release.asset.apkFileName,
        );
      } catch (error) {
        const code = mapNativeErrorCode(error);
        if (code === "cancelled") {
          setState({
            status: "available",
            downloadProgress: null,
            downloadedBytes: 0,
            error: null,
          });
          return;
        }
        setState({
          status: "error",
          downloadProgress: null,
          verifiedApk: null,
          error: {
            code,
            message: error instanceof Error ? error.message : "Could not download the update.",
            stage: "download",
          },
        });
        return;
      } finally {
        subscription?.remove();
      }

      setState({
        verifiedApk: verified,
        downloadProgress: 1,
        downloadedBytes: verified.sizeBytes,
        totalBytes: verified.sizeBytes,
        error: null,
      });
      await runInstallVerified(ready.native, verified);
    },

    async installVerifiedDownload() {
      const verified = state.verifiedApk;
      if (verified === null) {
        await controller.downloadAndInstall();
        return;
      }
      const ready = await resolveReadyNative();
      if (ready === null) return;
      await runInstallVerified(ready.native, verified);
    },

    async openInstallPermissionSettings() {
      const ready = await resolveReadyNative();
      if (ready === null) return false;
      ensurePermissionResumeListener(ready.native);
      return ready.native.openUnknownSourcesSettings();
    },

    cancelDownload() {
      if (state.status !== "downloading" && state.status !== "verifying") return;
      activeNative?.cancelDownload();
    },

    async retry() {
      const failedStage = state.error?.stage;
      if (failedStage === "install" && state.verifiedApk !== null) {
        await controller.installVerifiedDownload();
        return;
      }
      if (failedStage === "download" || (failedStage === "install" && state.availableRelease !== null)) {
        await controller.downloadAndInstall();
        return;
      }
      await controller.checkForUpdate({ manual: true });
    },

    dismissBanner() {
      if (state.availableRelease === null) return;
      setState({ dismissedTag: state.availableRelease.tagName });
    },
  };

  return controller;
}

export const androidApkUpdater = createAndroidApkUpdaterController();

export function useAndroidApkUpdate(
  controller: AndroidApkUpdaterController = androidApkUpdater,
): AndroidApkUpdateState & {
  readonly checkForUpdate: (options?: { readonly manual?: boolean }) => Promise<void>;
  readonly downloadAndInstall: () => Promise<void>;
  readonly installVerifiedDownload: () => Promise<void>;
  readonly openInstallPermissionSettings: () => Promise<boolean>;
  readonly cancelDownload: () => void;
  readonly retry: () => Promise<void>;
  readonly dismissBanner: () => void;
} {
  const snapshot = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot,
    controller.getSnapshot,
  );
  return {
    ...snapshot,
    checkForUpdate: controller.checkForUpdate,
    downloadAndInstall: controller.downloadAndInstall,
    installVerifiedDownload: controller.installVerifiedDownload,
    openInstallPermissionSettings: controller.openInstallPermissionSettings,
    cancelDownload: controller.cancelDownload,
    retry: controller.retry,
    dismissBanner: controller.dismissBanner,
  };
}

let androidLaunchCheckStarted = false;
let androidForegroundRecheckStarted = false;
const FOREGROUND_RECHECK_AFTER_MS = 15 * 60 * 1000;

export function triggerAndroidApkLaunchCheck(): Promise<void> | undefined {
  if (Platform?.OS !== "android" || !isAndroidSelfUpdateBuildEnabled()) return undefined;
  if (androidLaunchCheckStarted) return undefined;
  androidLaunchCheckStarted = true;
  return androidApkUpdater.checkForUpdate({ manual: false });
}

export function startAndroidApkForegroundRecheck(): void {
  if (Platform?.OS !== "android" || !isAndroidSelfUpdateBuildEnabled()) return;
  if (androidForegroundRecheckStarted) return;
  androidForegroundRecheckStarted = true;
  let backgroundedAtMs: number | null = null;
  AppState.addEventListener("change", (state) => {
    if (state === "background") {
      backgroundedAtMs = Date.now();
      return;
    }
    if (state !== "active") return;
    const elapsed = backgroundedAtMs !== null ? Date.now() - backgroundedAtMs : 0;
    backgroundedAtMs = null;
    if (elapsed >= FOREGROUND_RECHECK_AFTER_MS) {
      void androidApkUpdater.checkForUpdate({ manual: false });
    }
  });
}
