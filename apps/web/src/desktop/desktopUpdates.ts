import { useSyncExternalStore } from "react";
import type {
  DesktopUpdateChannel,
  DesktopUpdateInstallPolicy,
  DesktopUpdateState,
  Goat2DesktopBridge,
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
}

// GOAT 2 releases publish to goat-si/goat2-releases under goat2-v<version> (.github/workflows/goat2-release.yml).
export function desktopReleasePageUrl(version: string): string {
  return `https://github.com/goat-si/goat2-releases/releases/tag/goat2-v${encodeURIComponent(version)}`;
}

function manualDownload(version: string | null): { manualDownload?: { version: string; url: string } } {
  return version ? { manualDownload: { version, url: desktopReleasePageUrl(version) } } : {};
}

/**
 * Why the last update did not install, in the person's words: the Windows installer's message for its exit code
 * (package-platform-release.ts buildWindowsNsisScript) with the folder it names, or the update helper's reason
 * (windowsUpdateInstaller.ts Write-Result) with the process that kept GOAT's folder busy or its error. Without
 * either, that the version did not install (the app does not restart for it on its own, DesktopUpdates.ts).
 */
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
  if (folder !== null) {
    if (code === 6) return webT("desktop.updates.lastInstallLeftover", { version, folder }, locale);
    if (code === 7) return webT("desktop.updates.lastInstallMovedAside", { version, folder }, locale);
    if (code === 8) return webT("desktop.updates.lastInstallCustomFolder", { version, folder }, locale);
  }
  return webT("desktop.updates.lastInstallFailed", { version, code }, locale);
}

export interface DesktopUpdatesStore {
  getSnapshot(): DesktopUpdateState | null;
  subscribe(listener: () => void): () => void;
  refresh(): Promise<DesktopUpdateState | null>;
  checkForUpdate(): Promise<{ readonly checked: boolean; readonly state: DesktopUpdateState } | null>;
  downloadUpdate(): Promise<UpdateActionResult | null>;
  installUpdate(): Promise<UpdateActionResult | null>;
  setUpdateChannel(channel: DesktopUpdateChannel): Promise<DesktopUpdateState | null>;
  setInstallPolicy(policy: DesktopUpdateInstallPolicy): Promise<DesktopUpdateState | null>;
}

export function describeDesktopUpdateStatus(
  state: DesktopUpdateState | null,
  locale?: WebLocale,
): DesktopUpdateStatusSummary {
  const summary = describeStatus(state, locale);
  const failureNotice = describeLastInstallFailure(state, locale);
  return failureNotice === null ? summary : { ...summary, failureNotice };
}

function describeStatus(state: DesktopUpdateState | null, locale?: WebLocale): DesktopUpdateStatusSummary {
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
  switch (state.status) {
    case "checking":
      return {
        description: webT("desktop.updates.checkingDescription", undefined, locale),
        actionLabel: webT("desktop.updates.checkingAction", undefined, locale),
        actionKind: null,
        busy: true,
      };
    case "up-to-date":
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
    case "downloaded": {
      const version = state.downloadedVersion ? ` v${state.downloadedVersion}` : "";
      if (state.errorContext === "install" && state.message) {
        // GOAT 1 #3993: a failed install says so and offers the retry, instead of "ready to install" again.
        return {
          description: webT("desktop.updates.installFailedDescription", { version, message: state.message }, locale),
          actionLabel: webT("desktop.updates.retryInstallAction", undefined, locale),
          actionKind: "install",
          busy: false,
          ...manualDownload(state.downloadedVersion ?? state.availableVersion),
        };
      }
      const base =
        state.pendingRestartReason === "running-work"
          ? webT("desktop.updates.downloadedWaitingDescription", { version }, locale)
          : state.installPolicy === "install-on-quit"
            ? webT("desktop.updates.downloadedInstallOnQuitDescription", { version }, locale)
            : state.installPolicy === "paused" || state.pendingRestartReason === "paused"
              ? webT("desktop.updates.downloadedPausedDescription", { version }, locale)
              : webT("desktop.updates.downloadedReadyDescription", { version }, locale);
      return {
        description: state.message ? `${base} ${state.message}` : base,
        actionLabel: webT("desktop.updates.installAction", undefined, locale),
        actionKind: "install",
        busy: false,
      };
    }
    case "error": {
      const retryDownload = state.errorContext === "download" && state.availableVersion !== null;
      return {
        description: state.message ?? webT("desktop.updates.errorFallback", undefined, locale),
        actionLabel: state.canRetry
          ? webT("desktop.updates.retryAction", undefined, locale)
          : webT("desktop.updates.checkAction", undefined, locale),
        actionKind: retryDownload ? "download" : "check",
        busy: false,
        ...(retryDownload ? manualDownload(state.availableVersion) : {}),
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
  const listeners = new Set<() => void>();
  let unsubscribeBridge: (() => void) | null = null;
  let version = 0;

  const publish = (next: DesktopUpdateState | null): void => {
    version += 1;
    if (next === state) return;
    state = next;
    for (const listener of [...listeners]) {
      listener();
    }
  };

  const refresh = async (): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.getUpdateState) return null;
    const requestedVersion = version;
    try {
      const snapshot = await bridge.getUpdateState();
      // Only apply initial fetch if no newer broadcast arrived in the meantime.
      if (version === requestedVersion) {
        publish(snapshot);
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
        unsubscribeBridge = bridge.onUpdateState((next) => publish(next));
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
    try {
      const result = await bridge.checkForUpdate();
      publish(result.state);
      return result;
    } catch {
      return null;
    }
  };

  const downloadUpdate = async (): Promise<UpdateActionResult | null> => {
    const bridge = getBridge();
    if (!bridge?.downloadUpdate) return null;
    try {
      const result = await bridge.downloadUpdate();
      publish(result.state);
      return result;
    } catch {
      return null;
    }
  };

  const installUpdate = async (): Promise<UpdateActionResult | null> => {
    const bridge = getBridge();
    if (!bridge?.installUpdate) return null;
    try {
      const result = await bridge.installUpdate();
      publish(result.state);
      return result;
    } catch {
      return null;
    }
  };

  const setUpdateChannel = async (
    channel: DesktopUpdateChannel,
  ): Promise<DesktopUpdateState | null> => {
    const bridge = getBridge();
    if (!bridge?.setUpdateChannel) return null;
    try {
      const next = await bridge.setUpdateChannel(channel);
      publish(next);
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
    try {
      const next = await bridge.setInstallPolicy(policy);
      publish(next);
      return next;
    } catch {
      return null;
    }
  };

  return {
    getSnapshot: () => state,
    subscribe,
    refresh,
    checkForUpdate,
    downloadUpdate,
    installUpdate,
    setUpdateChannel,
    setInstallPolicy,
  };
}

const sharedDesktopUpdatesStore = createDesktopUpdatesStore();

export interface UseDesktopUpdatesResult {
  readonly state: DesktopUpdateState | null;
  readonly summary: DesktopUpdateStatusSummary;
  readonly checkForUpdate: DesktopUpdatesStore["checkForUpdate"];
  readonly downloadUpdate: DesktopUpdatesStore["downloadUpdate"];
  readonly installUpdate: DesktopUpdatesStore["installUpdate"];
  readonly setUpdateChannel: DesktopUpdatesStore["setUpdateChannel"];
  readonly setInstallPolicy: DesktopUpdatesStore["setInstallPolicy"];
}

export function useDesktopUpdates(
  store: DesktopUpdatesStore = sharedDesktopUpdatesStore,
): UseDesktopUpdatesResult {
  const locale = useWebLocale();
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  return {
    state,
    summary: describeDesktopUpdateStatus(state, locale),
    checkForUpdate: store.checkForUpdate,
    downloadUpdate: store.downloadUpdate,
    installUpdate: store.installUpdate,
    setUpdateChannel: store.setUpdateChannel,
    setInstallPolicy: store.setInstallPolicy,
  };
}
