import { useSyncExternalStore } from "react";
import type {
  DesktopUpdateChannel,
  DesktopUpdateState,
  Goat2DesktopBridge,
  UpdateActionResult,
} from "../env.d.ts";

export type DesktopUpdateActionKind = "check" | "download" | "install";

export interface DesktopUpdateStatusSummary {
  readonly description: string;
  readonly actionLabel: string | null;
  readonly actionKind: DesktopUpdateActionKind | null;
  readonly busy: boolean;
}

export interface DesktopUpdatesStore {
  getSnapshot(): DesktopUpdateState | null;
  subscribe(listener: () => void): () => void;
  refresh(): Promise<DesktopUpdateState | null>;
  checkForUpdate(): Promise<{ readonly checked: boolean; readonly state: DesktopUpdateState } | null>;
  downloadUpdate(): Promise<UpdateActionResult | null>;
  installUpdate(): Promise<UpdateActionResult | null>;
  setUpdateChannel(channel: DesktopUpdateChannel): Promise<DesktopUpdateState | null>;
}

const DEFAULT_DISABLED_DESCRIPTION =
  "Automatic updates are not available in this build. Install a newer Dev build to update.";

export function describeDesktopUpdateStatus(
  state: DesktopUpdateState | null,
): DesktopUpdateStatusSummary {
  if (state === null) {
    return {
      description: DEFAULT_DISABLED_DESCRIPTION,
      actionLabel: null,
      actionKind: null,
      busy: false,
    };
  }
  if (!state.enabled || state.status === "disabled") {
    return {
      description: state.installationNotice ?? DEFAULT_DISABLED_DESCRIPTION,
      actionLabel: null,
      actionKind: null,
      busy: false,
    };
  }
  switch (state.status) {
    case "checking":
      return {
        description: "Checking for updates…",
        actionLabel: "Checking…",
        actionKind: null,
        busy: true,
      };
    case "up-to-date":
      return {
        description: `GOAT is up to date (v${state.currentVersion}).`,
        actionLabel: "Check for updates",
        actionKind: "check",
        busy: false,
      };
    case "available": {
      const base = state.availableVersion
        ? `Update v${state.availableVersion} is available.`
        : "An update is available.";
      return {
        description: state.message ? `${base} ${state.message}` : base,
        actionLabel: "Download update",
        actionKind: "download",
        busy: false,
      };
    }
    case "downloading": {
      const versionPart = state.availableVersion ? ` v${state.availableVersion}` : "";
      const percentPart =
        state.downloadPercent !== null ? ` (${Math.round(state.downloadPercent)}%)` : "";
      return {
        description: `Downloading update${versionPart}${percentPart}…`,
        actionLabel: "Downloading…",
        actionKind: null,
        busy: true,
      };
    }
    case "downloaded": {
      const versionPart = state.downloadedVersion ? ` v${state.downloadedVersion}` : "";
      const base =
        state.pendingRestartReason === "running-work"
          ? `Update${versionPart} is downloaded and will install once running work finishes.`
          : `Update${versionPart} is ready to install.`;
      return {
        description: state.message ? `${base} ${state.message}` : base,
        actionLabel: "Install & restart",
        actionKind: "install",
        busy: false,
      };
    }
    case "error": {
      const retryDownload = state.errorContext === "download" && state.availableVersion !== null;
      return {
        description: state.message ?? "Could not check for updates.",
        actionLabel: state.canRetry ? "Retry" : "Check for updates",
        actionKind: retryDownload ? "download" : "check",
        busy: false,
      };
    }
    case "idle":
    default:
      return {
        description:
          state.installationNotice ?? `Automatic updates are enabled (${state.channel} channel).`,
        actionLabel: "Check for updates",
        actionKind: "check",
        busy: false,
      };
  }
}

type DesktopUpdatesBridge = Pick<
  Goat2DesktopBridge,
  | "getUpdateState"
  | "setUpdateChannel"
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

  return {
    getSnapshot: () => state,
    subscribe,
    refresh,
    checkForUpdate,
    downloadUpdate,
    installUpdate,
    setUpdateChannel,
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
}

export function useDesktopUpdates(
  store: DesktopUpdatesStore = sharedDesktopUpdatesStore,
): UseDesktopUpdatesResult {
  const state = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  return {
    state,
    summary: describeDesktopUpdateStatus(state),
    checkForUpdate: store.checkForUpdate,
    downloadUpdate: store.downloadUpdate,
    installUpdate: store.installUpdate,
    setUpdateChannel: store.setUpdateChannel,
  };
}
