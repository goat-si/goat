import { useSyncExternalStore } from "react";
import type {
  DesktopUpdateChannel,
  DesktopUpdateInstallPolicy,
  DesktopUpdateInstallRequest,
  DesktopUpdateState,
  DesktopUpdateStatus,
  Goat2DesktopBridge,
  RestartHostResult,
  UpdateActionResult,
} from "../env.d.ts";
import { useWebLocale, webT, type WebLocale } from "../i18n/index.ts";

export type DesktopUpdateActionKind = "check" | "download" | "install";

export interface DesktopUpdateStatusSummary {
  readonly description: string;
  readonly actionLabel: string | null;
  readonly actionKind: DesktopUpdateActionKind | null;
  readonly busy: boolean;
  /** After a failed install or download (GOAT 1 #3993): the version's release page, to install it by hand. */
  readonly manualDownload?: { readonly version: string; readonly url: string };
  /** Why the last update did not install, as the Windows installer said (#4262); shown as an error line. */
  readonly failureNotice?: string;
  /** True when the update log can be opened for troubleshooting. */
  readonly canOpenLog?: boolean;
}

export interface PendingRestartAction {
  readonly kind: "restart";
  readonly requestGen: number;
  readonly baselineSeq: number;
  readonly startedAtMs: number;
}

export interface DesktopUpdatesSnapshot {
  readonly state: DesktopUpdateState | null;
  readonly checking: boolean;
  readonly pendingAction: PendingRestartAction | null;
  readonly actionError: string | null;
}

export function isReadyDesktopUpdateStatus(status: DesktopUpdateStatus | undefined): boolean {
  return status === "ready" || status === "downloaded";
}

export function isRestartingDesktopUpdateStatus(status: DesktopUpdateStatus | undefined): boolean {
  return (
    status === "restarting_confirm_active" ||
    status === "restarting_stopping_work" ||
    status === "restarting_swapping" ||
    status === "relaunching"
  );
}

export function isErrorDesktopUpdateStatus(status: DesktopUpdateStatus | undefined): boolean {
  return (
    status === "error" ||
    status === "error_retryable" ||
    status === "error_permission" ||
    status === "error_disk_space" ||
    status === "error_translocated_or_readonly" ||
    status === "timeout_stalled"
  );
}

// GOAT 2 releases publish to goat-si/goat2-releases under goat2-v<version> (.github/workflows/goat2-release.yml).
export function desktopReleasePageUrl(version: string): string {
  return `https://github.com/goat-si/goat2-releases/releases/tag/goat2-v${encodeURIComponent(version)}`;
}

function manualDownload(version: string | null | undefined): { manualDownload?: { version: string; url: string } } {
  return version ? { manualDownload: { version, url: desktopReleasePageUrl(version) } } : {};
}

export function describeLastInstallFailure(state: DesktopUpdateState | null, locale?: WebLocale): string | null {
  const failure = state?.lastInstallFailure;
  if (failure === undefined) {
    const notApplied = state?.notAppliedVersion;
    return notApplied ? webT("desktop.updates.lastInstallNotApplied", { version: notApplied }, locale) : null;
  }
  const { version, installerExitCode: code, folder } = failure;
  if (code === null) {
    switch (failure.reason) {
      case "blocked":
        return failure.blocker
          ? webT("desktop.updates.lastInstallBlocked", { version, process: failure.blocker }, locale)
          : webT("desktop.updates.lastInstallInUse", { version }, locale);
      case "setup-missing":
        return webT("desktop.updates.lastInstallSetupMissing", { version }, locale);
      case "installed-missing":
        return webT("desktop.updates.lastInstallInstalledMissing", { version }, locale);
      case "installer-timeout":
        if (failure.detail) return webT("desktop.updates.lastInstallHelperError", { version, detail: failure.detail }, locale);
        break;
      case "helper-error":
        if (failure.detail) return webT("desktop.updates.lastInstallHelperError", { version, detail: failure.detail }, locale);
        break;
      default:
        break;
    }
    return failure.helperExitCode !== undefined
      ? webT("desktop.updates.lastInstallHelperExit", { version, code: failure.helperExitCode }, locale)
      : webT("desktop.updates.lastInstallNotApplied", { version }, locale);
  }
  if (code === 4) return webT("desktop.updates.lastInstallInUse", { version }, locale);
  if (code === 11) return webT("desktop.updates.lastInstallBusy", { version }, locale);
  if (folder !== null) {
    if (code === 6) return webT("desktop.updates.lastInstallLeftover", { version, folder }, locale);
    if (code === 7) return webT("desktop.updates.lastInstallMovedAside", { version, folder }, locale);
    if (code === 8) return webT("desktop.updates.lastInstallCustomFolder", { version, folder }, locale);
  }
  return webT("desktop.updates.lastInstallFailed", { version, code }, locale);
}

export interface DesktopUpdatesStore {
  getSnapshot(): DesktopUpdateState | null;
  getStoreSnapshot(): DesktopUpdatesSnapshot;
  subscribe(listener: () => void): () => void;
  refresh(): Promise<DesktopUpdateState | null>;
  checkForUpdate(): Promise<{ readonly checked: boolean; readonly state: DesktopUpdateState } | null>;
  downloadUpdate(): Promise<UpdateActionResult | null>;
  installUpdate(request?: DesktopUpdateInstallRequest): Promise<UpdateActionResult | null>;
  forceQuitAndRelaunch(): Promise<UpdateActionResult | null>;
  openUpdateLog(): Promise<boolean>;
  /** Null when this app cannot restart its host. */
  restartHostCore(force: boolean): Promise<RestartHostResult | null>;
  dismissPostUpdateNotice(): Promise<DesktopUpdateState | null>;
  setUpdateChannel(channel: DesktopUpdateChannel): Promise<DesktopUpdateState | null>;
  setInstallPolicy(policy: DesktopUpdateInstallPolicy): Promise<DesktopUpdateState | null>;
}

export function describeDesktopUpdateStatus(
  state: DesktopUpdateState | null,
  locale?: WebLocale,
  restartingPending = false,
): DesktopUpdateStatusSummary {
  const summary = describeStatus(state, locale, restartingPending);
  const failureNotice = describeLastInstallFailure(state, locale);
  if (failureNotice === null) return summary;
  // After a failed install the person can always install that version by hand, whatever the updater does now.
  const failedVersion = state?.lastInstallFailure?.version ?? state?.notAppliedVersion;
  return { ...manualDownload(failedVersion), ...summary, failureNotice, canOpenLog: true };
}

function describeStatus(
  state: DesktopUpdateState | null,
  locale?: WebLocale,
  restartingPending = false,
): DesktopUpdateStatusSummary {
  if (state === null) {
    return {
      description: webT("desktop.updates.disabledDescription", undefined, locale),
      actionLabel: null,
      actionKind: null,
      busy: false,
    };
  }
  if (!state.enabled || state.status === "disabled") {
    return {
      description:
        state.installationNotice ?? webT("desktop.updates.disabledDescription", undefined, locale),
      actionLabel: null,
      actionKind: null,
      busy: false,
    };
  }
  if (restartingPending || isRestartingDesktopUpdateStatus(state.status)) {
    return {
      description: webT("desktop.updates.restartStepRelaunching", undefined, locale),
      actionLabel: webT("desktop.updates.restartingAction", undefined, locale),
      actionKind: null,
      busy: true,
    };
  }
  switch (state.status) {
    case "checking":
      return {
        description: webT("desktop.updates.checkingDescription", undefined, locale),
        actionLabel: webT("desktop.updates.checkingAction", undefined, locale),
        actionKind: null,
        busy: true,
      };
    case "up-to-date":
    case "up_to_date":
      return {
        description: webT(
          "desktop.updates.upToDateDescription",
          { version: state.currentVersion },
          locale,
        ),
        actionLabel: webT("desktop.updates.checkAction", undefined, locale),
        actionKind: "check",
        busy: false,
      };
    case "available": {
      const base = state.availableVersion
        ? webT("desktop.updates.availableVersion", { version: state.availableVersion }, locale)
        : webT("desktop.updates.availableGeneric", undefined, locale);
      return {
        description: state.message ? `${base} ${state.message}` : base,
        actionLabel: webT("desktop.updates.downloadAction", undefined, locale),
        actionKind: "download",
        busy: false,
      };
    }
    case "downloading": {
      const version = state.availableVersion ? ` v${state.availableVersion}` : "";
      const percent =
        state.downloadPercent !== null ? ` (${Math.round(state.downloadPercent)}%)` : "";
      return {
        description: webT(
          "desktop.updates.downloadingDescription",
          { version, percent },
          locale,
        ),
        actionLabel: webT("desktop.updates.downloadingAction", undefined, locale),
        actionKind: null,
        busy: true,
      };
    }
    case "staging": {
      const version = state.availableVersion ? ` v${state.availableVersion}` : "";
      return {
        description: webT("desktop.updates.stagingDescription", { version }, locale),
        actionLabel: webT("desktop.updates.stagingAction", undefined, locale),
        actionKind: null,
        busy: true,
      };
    }
    case "ready":
    case "downloaded": {
      const readyVer = state.stagedVersion ?? state.downloadedVersion;
      const version = readyVer ? ` v${readyVer}` : "";
      if (state.errorContext === "install" && state.message) {
        return {
          description: webT("desktop.updates.installFailedDescription", { version, message: state.message }, locale),
          actionLabel: webT("desktop.updates.retryInstallAction", undefined, locale),
          actionKind: "install",
          busy: false,
          canOpenLog: true,
          ...manualDownload(readyVer ?? state.availableVersion),
        };
      }
      const isExternalInstaller = state.status === "ready" && state.preStaged === false;
      const base =
        state.pendingRestartReason === "running-work"
          ? webT("desktop.updates.downloadedWaitingDescription", { version }, locale)
          : state.installPolicy === "install-on-quit"
            ? webT("desktop.updates.downloadedInstallOnQuitDescription", { version }, locale)
            : state.installPolicy === "paused" || state.pendingRestartReason === "paused"
              ? webT("desktop.updates.downloadedPausedDescription", { version }, locale)
              : isExternalInstaller
                ? webT("desktop.updates.readyInstallerDescription", { version }, locale)
                : state.status === "ready"
                  ? webT("desktop.updates.readyInstantDescription", { version }, locale)
                  : webT("desktop.updates.downloadedReadyDescription", { version }, locale);
      return {
        description: state.message ? `${base} ${state.message}` : base,
        actionLabel: isExternalInstaller
          ? webT("desktop.updates.installInstallerAction", undefined, locale)
          : webT("desktop.updates.installAction", undefined, locale),
        actionKind: "install",
        busy: false,
      };
    }
    case "unlinked_bundle_restart_required":
      return {
        description: webT("desktop.updates.unlinkedBundleDescription", undefined, locale),
        actionLabel: webT("desktop.updates.quitAndReopen", undefined, locale),
        actionKind: "install",
        busy: false,
        canOpenLog: true,
      };
    case "error_disk_space":
      return {
        description: state.message ?? webT("desktop.updates.errorDiskSpace", undefined, locale),
        actionLabel: webT("desktop.updates.retryAction", undefined, locale),
        actionKind: state.availableVersion ? "download" : "check",
        busy: false,
        canOpenLog: true,
        ...manualDownload(state.errorDetail?.manualDownloadVersion ?? state.availableVersion),
      };
    case "error_permission": {
      const retryKind: DesktopUpdateActionKind | null = !state.canRetry
        ? null
        : state.downloadedVersion
          ? "install"
          : state.availableVersion
            ? "download"
            : "check";
      return {
        description: state.message ?? state.installationNotice ?? webT("desktop.updates.errorFallback", undefined, locale),
        actionLabel: retryKind ? webT("desktop.updates.retryAction", undefined, locale) : null,
        actionKind: retryKind,
        busy: false,
        canOpenLog: true,
        ...manualDownload(state.errorDetail?.manualDownloadVersion ?? state.downloadedVersion ?? state.availableVersion),
      };
    }
    case "error_translocated_or_readonly":
      return {
        description: state.message ?? state.installationNotice ?? webT("desktop.updates.errorFallback", undefined, locale),
        actionLabel: state.canRetry ? webT("desktop.updates.retryAction", undefined, locale) : null,
        actionKind: state.canRetry ? "check" : null,
        busy: false,
        canOpenLog: true,
        ...manualDownload(state.errorDetail?.manualDownloadVersion ?? state.availableVersion),
      };
    case "timeout_stalled":
      return {
        description: state.message ?? webT("desktop.updates.errorStalled", undefined, locale),
        actionLabel: webT("desktop.updates.retryAction", undefined, locale),
        actionKind: state.downloadedVersion ? "install" : "check",
        busy: false,
        canOpenLog: true,
        ...manualDownload(state.errorDetail?.manualDownloadVersion ?? state.downloadedVersion ?? state.availableVersion),
      };
    case "error":
    case "error_retryable": {
      const retryDownload = state.errorContext === "download" && state.availableVersion !== null;
      const retryInstall = state.errorContext === "install" && (state.stagedVersion !== null || state.downloadedVersion !== null);
      return {
        description: state.message ?? webT("desktop.updates.errorFallback", undefined, locale),
        actionLabel: state.canRetry
          ? webT("desktop.updates.retryAction", undefined, locale)
          : webT("desktop.updates.checkAction", undefined, locale),
        actionKind: retryInstall ? "install" : retryDownload ? "download" : "check",
        busy: false,
        ...(state.errorContext === "install" ? { canOpenLog: true } : {}),
        ...(retryDownload || retryInstall ? manualDownload(state.errorDetail?.manualDownloadVersion ?? state.availableVersion) : {}),
      };
    }
    case "idle":
    default:
      return {
        description:
          state.installationNotice ??
          webT("desktop.updates.idleDescription", { channel: state.channel }, locale),
        actionLabel: webT("desktop.updates.checkAction", undefined, locale),
        actionKind: "check",
        busy: false,
      };
  }
}

type DesktopUpdatesBridge = Pick<
  Goat2DesktopBridge,
  | "getUpdateState"
  | "setUpdateChannel"
  | "setInstallPolicy"
  | "checkForUpdate"
  | "downloadUpdate"
  | "installUpdate"
  | "forceQuitAndRelaunchUpdate"
  | "openUpdateLog"
  | "restartHostCore"
  | "dismissPostUpdateNotice"
  | "onUpdateState"
>;

function readDefaultBridge(): DesktopUpdatesBridge | null {
  if (typeof window === "undefined") return null;
  return window.goat2Desktop ?? null;
}

export function createDesktopUpdatesStore(
  getBridge: () => DesktopUpdatesBridge | null = readDefaultBridge,
): DesktopUpdatesStore {
  let state: DesktopUpdateState | null = null;
  let activeEpoch: string | null = null;
  let activeSeq = -1;
  const retiredEpochs = new Set<string>();
  let pendingAction: PendingRestartAction | null = null;
  let checksPending = 0;
  let actionError: string | null = null;
  let nextRequestGen = 0;
  let snapshot: DesktopUpdatesSnapshot = { state: null, checking: false, pendingAction: null, actionError: null };
  const listeners = new Set<() => void>();
  let unsubscribeBridge: (() => void) | null = null;
  let localCounter = 0;

  const emit = (): void => {
    snapshot = { state, checking: checksPending > 0, pendingAction, actionError };
    for (const listener of [...listeners]) {
      listener();
    }
  };

  /**
   * Monotonic `{ epoch, seq }` convergence gate (Terra A-Gate P1 #6):
   * - Never lets `null` erase live non-null state.
   * - Drops delayed responses from retired epochs so an old session can never roll back a new one.
   * - Within an epoch, accepts only strictly newer `seq` (or legacy payloads without `seq`).
   */
  const publishIfNewer = (
    next: DesktopUpdateState | null,
    source: "push" | "invoke",
    requestEpoch?: string | null,
  ): boolean => {
    if (next === null) return false;
    const nextEpoch = typeof next.epoch === "string" && next.epoch.length > 0 ? next.epoch : null;
    const nextSeq = typeof next.seq === "number" && Number.isSafeInteger(next.seq) ? next.seq : null;

    if (nextEpoch !== null && retiredEpochs.has(nextEpoch)) {
      return false;
    }

    if (activeEpoch === null) {
      if (nextEpoch !== null) activeEpoch = nextEpoch;
      if (nextSeq !== null) activeSeq = nextSeq;
    } else if (nextEpoch !== null && nextEpoch !== activeEpoch) {
      if (source === "push") {
        retiredEpochs.add(activeEpoch);
        activeEpoch = nextEpoch;
        activeSeq = nextSeq ?? 0;
      } else {
        // Delayed invoke reply from another epoch after push already moved activeEpoch: retire & drop if requestEpoch mismatched.
        if (requestEpoch !== undefined && requestEpoch !== activeEpoch) {
          retiredEpochs.add(nextEpoch);
          return false;
        }
        retiredEpochs.add(activeEpoch);
        activeEpoch = nextEpoch;
        activeSeq = nextSeq ?? 0;
      }
    } else if (nextSeq !== null) {
      if (nextSeq <= activeSeq) {
        return false;
      }
      activeSeq = nextSeq;
    }

    localCounter += 1;
    const prev = state;
    state = next;
    // Clear optimistic restart lock once authoritative state advances out of ready/downloaded or reports a new install
    // failure (a push about something else still carries the failure the person is retrying).
    if (
      pendingAction !== null &&
      (!isReadyDesktopUpdateStatus(next.status) ||
        (nextSeq !== null && nextSeq > pendingAction.baselineSeq && next.errorContext === "install" && prev?.errorContext !== "install"))
    ) {
      pendingAction = null;
    }
    if (prev !== next) {
      emit();
    }
    return true;
  };

  const refresh = async (): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.getUpdateState) return null;
    const requestedCounter = localCounter;
    const reqEpoch = activeEpoch;
    try {
      const fetched = await bridge.getUpdateState();
      if (fetched && (fetched.seq !== undefined || localCounter === requestedCounter)) {
        publishIfNewer(fetched, "invoke", reqEpoch);
      }
      return state;
    } catch {
      return state;
    }
  };

  const subscribe = (listener: () => void): (() => void) => {
    listeners.add(listener);
    if (listeners.size === 1) {
      const bridge = getBridge();
      if (bridge?.onUpdateState) {
        unsubscribeBridge = bridge.onUpdateState((next) => {
          publishIfNewer(next, "push");
        });
      }
      void refresh();
    }
    return () => {
      listeners.delete(listener);
      if (listeners.size === 0 && unsubscribeBridge !== null) {
        const cleanup = unsubscribeBridge;
        unsubscribeBridge = null;
        cleanup();
      }
    };
  };

  const checkForUpdate = async (): Promise<{
    readonly checked: boolean;
    readonly state: DesktopUpdateState;
  } | null> => {
    const bridge = getBridge();
    if (!bridge?.checkForUpdate) return null;
    const reqEpoch = activeEpoch;
    checksPending += 1;
    emit();
    try {
      actionError = null;
      const result = await bridge.checkForUpdate();
      publishIfNewer(result.state, "invoke", reqEpoch);
      return result;
    } catch (error) {
      actionError = error instanceof Error ? error.message : String(error);
      emit();
      return null;
    } finally {
      checksPending -= 1;
      emit();
    }
  };

  const downloadUpdate = async (): Promise<UpdateActionResult | null> => {
    const bridge = getBridge();
    if (!bridge?.downloadUpdate) return null;
    const reqEpoch = activeEpoch;
    try {
      actionError = null;
      const result = await bridge.downloadUpdate();
      publishIfNewer(result.state, "invoke", reqEpoch);
      return result;
    } catch (error) {
      actionError = error instanceof Error ? error.message : String(error);
      emit();
      return null;
    }
  };

  const installUpdate = async (
    request?: DesktopUpdateInstallRequest,
  ): Promise<UpdateActionResult | null> => {
    const bridge = getBridge();
    if (!bridge?.installUpdate) return null;
    const mode = request?.mode ?? "interactive";
    const isRestartInitiation = mode === "interactive" || mode === "force" || mode === "ui-only";

    if (isRestartInitiation && pendingAction !== null) {
      return null;
    }

    const reqEpoch = activeEpoch;
    const myGen = ++nextRequestGen;
    if (isRestartInitiation) {
      pendingAction = {
        kind: "restart",
        requestGen: myGen,
        baselineSeq: activeSeq,
        startedAtMs: Date.now(),
      };
      actionError = null;
      emit();
    } else {
      pendingAction = null;
      actionError = null;
      emit();
    }

    try {
      const result = request === undefined ? await bridge.installUpdate() : await bridge.installUpdate(request);
      publishIfNewer(result.state, "invoke", reqEpoch);
      // Explicit refusal or no-op (e.g. !accepted or stayed in ready) clears optimistic lock immediately so button never sticks!
      if (
        pendingAction?.requestGen === myGen &&
        (!result.accepted || (!result.completed && isReadyDesktopUpdateStatus(result.state.status)))
      ) {
        pendingAction = null;
        emit();
      }
      return result;
    } catch (error) {
      if (pendingAction?.requestGen === myGen) {
        pendingAction = null;
      }
      actionError = error instanceof Error ? error.message : String(error);
      emit();
      return null;
    }
  };

  const forceQuitAndRelaunch = async (): Promise<UpdateActionResult | null> => {
    const bridge = getBridge();
    if (!bridge?.forceQuitAndRelaunchUpdate) return null;
    const reqEpoch = activeEpoch;
    try {
      actionError = null;
      const result = await bridge.forceQuitAndRelaunchUpdate();
      publishIfNewer(result.state, "invoke", reqEpoch);
      return result;
    } catch (error) {
      actionError = error instanceof Error ? error.message : String(error);
      emit();
      return null;
    }
  };

  const openUpdateLog = async (): Promise<boolean> => {
    const bridge = getBridge();
    if (!bridge?.openUpdateLog) return false;
    try {
      return await bridge.openUpdateLog();
    } catch {
      return false;
    }
  };

  const restartHostCore = async (force: boolean): Promise<RestartHostResult | null> => {
    const bridge = getBridge();
    if (!bridge?.restartHostCore) return null;
    try {
      return await bridge.restartHostCore(force);
    } catch (error) {
      return { kind: "refused", reason: error instanceof Error ? error.message : String(error) };
    }
  };

  const dismissPostUpdateNotice = async (): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.dismissPostUpdateNotice) return null;
    const reqEpoch = activeEpoch;
    try {
      const next = await bridge.dismissPostUpdateNotice();
      publishIfNewer(next, "invoke", reqEpoch);
      return next;
    } catch {
      return null;
    }
  };

  const setUpdateChannel = async (
    channel: DesktopUpdateChannel,
  ): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.setUpdateChannel) return null;
    const reqEpoch = activeEpoch;
    try {
      const next = await bridge.setUpdateChannel(channel);
      publishIfNewer(next, "invoke", reqEpoch);
      return next;
    } catch {
      return null;
    }
  };

  const setInstallPolicy = async (
    policy: DesktopUpdateInstallPolicy,
  ): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.setInstallPolicy) return null;
    const reqEpoch = activeEpoch;
    try {
      const next = await bridge.setInstallPolicy(policy);
      publishIfNewer(next, "invoke", reqEpoch);
      return next;
    } catch {
      return null;
    }
  };

  return {
    getSnapshot: () => state,
    getStoreSnapshot: () => snapshot,
    subscribe,
    refresh,
    checkForUpdate,
    downloadUpdate,
    installUpdate,
    forceQuitAndRelaunch,
    openUpdateLog,
    restartHostCore,
    dismissPostUpdateNotice,
    setUpdateChannel,
    setInstallPolicy,
  };
}

const sharedDesktopUpdatesStore = createDesktopUpdatesStore();

export interface UseDesktopUpdatesResult {
  readonly state: DesktopUpdateState | null;
  readonly summary: DesktopUpdateStatusSummary;
  readonly restartingPending: boolean;
  readonly actionError: string | null;
  readonly checkForUpdate: DesktopUpdatesStore["checkForUpdate"];
  readonly downloadUpdate: DesktopUpdatesStore["downloadUpdate"];
  readonly installUpdate: DesktopUpdatesStore["installUpdate"];
  readonly forceQuitAndRelaunch: DesktopUpdatesStore["forceQuitAndRelaunch"];
  readonly openUpdateLog: DesktopUpdatesStore["openUpdateLog"];
  readonly restartHostCore: DesktopUpdatesStore["restartHostCore"];
  readonly dismissPostUpdateNotice: DesktopUpdatesStore["dismissPostUpdateNotice"];
  readonly setUpdateChannel: DesktopUpdatesStore["setUpdateChannel"];
  readonly setInstallPolicy: DesktopUpdatesStore["setInstallPolicy"];
}

export function useDesktopUpdates(
  store: DesktopUpdatesStore = sharedDesktopUpdatesStore,
): UseDesktopUpdatesResult {
  const locale = useWebLocale();
  const snap = useSyncExternalStore(
    store.subscribe,
    store.getStoreSnapshot,
    store.getStoreSnapshot,
  );
  const restartingPending =
    snap.pendingAction !== null || isRestartingDesktopUpdateStatus(snap.state?.status);
  return {
    state: snap.state,
    summary: describeDesktopUpdateStatus(snap.checking && snap.state ? { ...snap.state, status: "checking" } : snap.state, locale, restartingPending),
    restartingPending,
    actionError: snap.actionError,
    checkForUpdate: store.checkForUpdate,
    downloadUpdate: store.downloadUpdate,
    installUpdate: store.installUpdate,
    forceQuitAndRelaunch: store.forceQuitAndRelaunch,
    openUpdateLog: store.openUpdateLog,
    restartHostCore: store.restartHostCore,
    dismissPostUpdateNotice: store.dismissPostUpdateNotice,
    setUpdateChannel: store.setUpdateChannel,
    setInstallPolicy: store.setInstallPolicy,
  };
}
