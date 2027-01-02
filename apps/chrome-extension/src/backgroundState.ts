// Session state persistence/rehydration (storage.session), UI snapshot construction,
// and toolbar action badge updates for BridgeController.

import type { PersistentIdentityStore, ProfileIdentity } from "./auth.ts";
import type { BrowserRuntimeCapabilities } from "./browserRuntime.ts";
import type { DebuggerManager } from "./debugger.ts";
import type { HumanYieldManager } from "./humanYield.ts";
import type { KeptPauses } from "./takeoverGuards.ts";
import type { NativePortManager } from "./nativePort.ts";
import { attachPopupPortHub, notifyPopupPorts } from "./popupPortHub.ts";
import {
  NATIVE_HOST_NAME,
  PROTOCOL_VERSION,
  isRecord,
  type BridgeConnectionStatus,
  type BridgeUiSnapshot,
  type ControlledTabUiInfo,
} from "./protocol.ts";
import type { TabLifecycleManager, TabLifecycleSessionSnapshot } from "./tabLifecycle.ts";
import type { UrlGuard } from "./urlGuard.ts";
import type { WsCarrier } from "./wsCarrier.ts";

export const SESSION_STATE_KEY = "goatBridge.sessionState";
/** In local storage: a pause outlives an update and a browser restart. The tabs it took do not, and stay in the session. */
export const AGENT_PAUSED_KEY = "goatBridge.agentPaused";

export interface PersistedSessionState {
  readonly agentTabIds: readonly number[];
  readonly claimedTabIds: readonly number[];
  readonly groupIdByThread: Readonly<Record<string, number>>;
  readonly threadByTabId: Readonly<Record<string, string>>;
  readonly expectedGroupByTabId: Readonly<Record<string, number>>;
  readonly pausedTabIds: readonly number[];
  readonly userCanceledTabIds: readonly number[];
  readonly withheldTabIds: readonly number[];
  readonly mustLookAgainTabIds: readonly number[];
  readonly blockedHosts: readonly string[];
  readonly allowlistedPrivateHosts: readonly string[];
  readonly quarantinedHosts: Readonly<Record<string, string>>;
  readonly profileLabel: string;
  readonly epoch: string | null;
  readonly updatePending: boolean;
  readonly tabsTakenByPause: readonly number[];
}

export interface BridgeStateDeps {
  readonly api: ChromeGlobalApi;
  readonly capabilities: BrowserRuntimeCapabilities;
  readonly urlGuard: UrlGuard;
  readonly identityStore: PersistentIdentityStore;
  readonly humanYield: HumanYieldManager;
  readonly debuggerManager: DebuggerManager;
  readonly tabLifecycle: TabLifecycleManager;
  readonly nativePort: NativePortManager;
  readonly wsCarrier: WsCarrier;
  readonly getCachedIdentity: () => ProfileIdentity | null;
  readonly setCachedIdentity: (identity: ProfileIdentity) => void;
  readonly setCachedFileSchemeAllowed: (allowed: boolean) => void;
  readonly isUpdatePending: () => boolean;
  readonly restoreUpdatePending: () => void;
  readonly keptPauses: KeptPauses;
}

function filterNumberRecord(obj: Record<string, unknown>): Record<string, number> {
  const out: Record<string, number> = {};
  for (const [k, v] of Object.entries(obj)) {
    if (typeof v === "number") out[k] = v;
  }
  return out;
}

function filterStringRecord(obj: Record<string, unknown>): Record<string, string> {
  const out: Record<string, string> = {};
  for (const [k, v] of Object.entries(obj)) {
    if (typeof v === "string") out[k] = v;
  }
  return out;
}

export function computeEffectiveStatus(deps: Pick<BridgeStateDeps, "nativePort" | "humanYield">): BridgeConnectionStatus {
  const base = deps.nativePort.getStatus();
  if (base === "on" && (deps.humanYield.isAgentPaused() || deps.humanYield.hasAnyPausedTab())) {
    return "paused";
  }
  return base;
}

export function updateActionBadgeHelper(deps: Pick<BridgeStateDeps, "api" | "nativePort" | "humanYield">): void {
  const status = computeEffectiveStatus(deps);
  const badgeConfig: Record<
    BridgeConnectionStatus,
    { readonly text: string; readonly color: string; readonly title: string }
  > = {
    off: { text: "", color: "#5C5C62", title: "GOAT Browser Bridge — Off" },
    connecting: { text: "...", color: "#5C5C62", title: "GOAT Browser Bridge — Connecting" },
    on: { text: "ON", color: "#0169CC", title: "GOAT Browser Bridge — Connected" },
    paused: { text: "||", color: "#5C5C62", title: "GOAT Browser Bridge — User in control" },
    error: { text: "!", color: "#D83A3A", title: "GOAT Browser Bridge — Attention needed" },
  };
  const cfg = badgeConfig[status];
  try {
    deps.api.action.setBadgeText({ text: cfg.text });
    deps.api.action.setBadgeBackgroundColor({ color: cfg.color });
    deps.api.action.setTitle({ title: cfg.title });
  } catch {
    // Ignore action updates in headless/minimal contexts.
  }
  notifyPopupPorts(deps.api);
}

/** Every tab the agent has, or had until the person took it. */
export function controlledTabIds(deps: Pick<BridgeStateDeps, "tabLifecycle" | "debuggerManager" | "humanYield">): Set<number> {
  return new Set<number>([
    ...deps.tabLifecycle.getTrackedTabIds(),
    ...deps.debuggerManager.getAttachedTabIds(),
    ...deps.debuggerManager.getWithheldTabIds(),
    ...deps.debuggerManager.getUserCanceledTabIds(),
    ...deps.humanYield.getPausedTabIds(),
  ]);
}

export async function buildUiSnapshotHelper(deps: BridgeStateDeps): Promise<BridgeUiSnapshot> {
  const api = deps.api;
  const identity = deps.getCachedIdentity() ?? (await deps.identityStore.loadOrCreate());
  deps.setCachedIdentity(identity);

  const controlledTabs: ControlledTabUiInfo[] = [];
  for (const tabId of controlledTabIds(deps)) {
    const tab = await api.tabs.get(tabId).catch(() => null);
    if (!tab) continue;
    const rawUrl = tab.url ?? tab.pendingUrl ?? "";
    let origin = "";
    try {
      origin = new URL(rawUrl).origin;
    } catch {
      origin = rawUrl;
    }
    const pause = deps.humanYield.getPauseState(tabId);
    const canceled = deps.debuggerManager.isUserCanceled(tabId);
    controlledTabs.push({
      tabId,
      title: tab.title ?? origin,
      origin,
      agentOwned: deps.tabLifecycle.isAgentOwned(tabId),
      attached: deps.debuggerManager.isAttached(tabId),
      paused: deps.humanYield.isPaused(tabId) || canceled,
      ...(pause !== undefined
        ? { pauseReason: pause.reason }
        : canceled
          ? { pauseReason: "canceled_by_user" as const }
          : {}),
      mustLookAgain: deps.humanYield.isMustLookAgain(tabId),
    });
  }

  const [downloadsGranted, notificationsGranted, fileAccess] = await Promise.all([
    deps.capabilities.supportsOptionalDownloads
      ? api.permissions.contains({ permissions: ["downloads"] }).catch(() => false)
      : Promise.resolve(false),
    deps.capabilities.supportsOptionalNotifications
      ? api.permissions.contains({ permissions: ["notifications"] }).catch(() => false)
      : Promise.resolve(false),
    (async (): Promise<boolean> => {
      if (typeof api.extension?.isAllowedFileSchemeAccess !== "function") return false;
      try {
        const allowed = (await api.extension.isAllowedFileSchemeAccess()) === true;
        deps.setCachedFileSchemeAllowed(allowed);
        return allowed;
      } catch {
        return false;
      }
    })(),
  ]);

  const lastError = deps.nativePort.getLastError();
  const effectiveStatus = computeEffectiveStatus(deps);

  return {
    status: effectiveStatus,
    agentPaused: deps.humanYield.isAgentPaused(),
    agentPauseSaved: deps.humanYield.isAgentPauseSaved,
    profileLabel: identity.profileLabel,
    instanceIdShort: identity.instanceId.slice(0, 6),
    profileKey: deps.nativePort.getProfileKey(),
    epoch: deps.nativePort.getEpoch(),
    hostVersion: deps.nativePort.getHostVersion(),
    extensionVersion: api.runtime.getManifest().version,
    nativeHostName: NATIVE_HOST_NAME,
    protocolVersion: PROTOCOL_VERSION,
    lastErrorCode: lastError.code,
    lastErrorMessage: lastError.message,
    controlledTabs,
    downloadsPermissionGranted: downloadsGranted,
    downloadsApiAvailable: deps.capabilities.supportsOptionalDownloads,
    notificationsPermissionGranted: notificationsGranted,
    fileSchemeAccessAllowed: fileAccess,
    wsPaired: deps.wsCarrier.isPaired(),
    wsFailure: deps.wsCarrier.failure,
  };
}

export async function rehydrateSessionStateHelper(deps: BridgeStateDeps): Promise<void> {
  let resolveReady: () => void = () => {};
  const ready = new Promise<void>((resolve) => {
    resolveReady = resolve;
  });
  // Registered synchronously before the first await so MV3 service worker wakeup delivers onConnect.
  attachPopupPortHub(deps.api, ready, () => buildUiSnapshotHelper(deps));
  try {
    await rehydrateSessionStateBody(deps);
  } finally {
    resolveReady();
  }
}

async function rehydrateSessionStateBody(deps: BridgeStateDeps): Promise<void> {
  // A pause that cannot be read may be there, so it counts as one.
  const kept = await deps.api.storage.local.get([AGENT_PAUSED_KEY]).catch(() => {
    deps.humanYield.isAgentPauseSaved = false;
    return { [AGENT_PAUSED_KEY]: true };
  });
  const isPaused = kept[AGENT_PAUSED_KEY] === true;
  deps.humanYield.rehydrateAgentPause(isPaused ? [] : null);
  const sessionArea = deps.api.storage.session;
  if (!sessionArea) return;
  try {
    const raw = await sessionArea.get(SESSION_STATE_KEY);
    const data = raw[SESSION_STATE_KEY];
    if (!isRecord(data)) {
      await deps.keptPauses.recall(deps, await deps.api.tabs.query({}));
      return;
    }

    const snapshot: Partial<TabLifecycleSessionSnapshot> = {
      ...(Array.isArray(data["agentTabIds"])
        ? {
            agentTabIds: data["agentTabIds"].filter((v): v is number => typeof v === "number"),
          }
        : {}),
      ...(Array.isArray(data["claimedTabIds"])
        ? {
            claimedTabIds: data["claimedTabIds"].filter((v): v is number => typeof v === "number"),
          }
        : {}),
      ...(isRecord(data["groupIdByThread"])
        ? { groupIdByThread: filterNumberRecord(data["groupIdByThread"]) }
        : {}),
      ...(isRecord(data["threadByTabId"])
        ? { threadByTabId: filterStringRecord(data["threadByTabId"]) }
        : {}),
      ...(isRecord(data["expectedGroupByTabId"])
        ? { expectedGroupByTabId: filterNumberRecord(data["expectedGroupByTabId"]) }
        : {}),
    };
    deps.tabLifecycle.rehydrate(snapshot);
    if (data["updatePending"] === true) deps.restoreUpdatePending();
    if (isPaused && Array.isArray(data["tabsTakenByPause"])) {
      deps.humanYield.rehydrateAgentPause(data["tabsTakenByPause"].filter((v): v is number => typeof v === "number"));
    }

    if (Array.isArray(data["pausedTabIds"])) {
      const paused = data["pausedTabIds"].filter((v): v is number => typeof v === "number");
      deps.humanYield.rehydratePausedTabs(paused);
    }
    if (Array.isArray(data["userCanceledTabIds"])) {
      const canceled = data["userCanceledTabIds"].filter((v): v is number => typeof v === "number");
      deps.debuggerManager.rehydrateUserCanceledTabs(canceled);
    }
    if (Array.isArray(data["withheldTabIds"])) {
      const withheld = data["withheldTabIds"].filter((v): v is number => typeof v === "number");
      deps.debuggerManager.rehydrateWithheldTabs(withheld);
    }
    if (Array.isArray(data["mustLookAgainTabIds"])) {
      const lookAgain = data["mustLookAgainTabIds"].filter(
        (v): v is number => typeof v === "number",
      );
      deps.humanYield.rehydrateMustLookAgainTabs(lookAgain);
    }
    if (Array.isArray(data["blockedHosts"])) {
      const hosts = data["blockedHosts"].filter((v): v is string => typeof v === "string");
      deps.urlGuard.setBlockedHosts(hosts);
    }
    if (Array.isArray(data["allowlistedPrivateHosts"])) {
      const allowlisted = data["allowlistedPrivateHosts"].filter(
        (v): v is string => typeof v === "string",
      );
      deps.urlGuard.setAllowlistedPrivateHosts(allowlisted);
    }
    if (isRecord(data["quarantinedHosts"])) {
      deps.urlGuard.rehydrateQuarantinedHosts(filterStringRecord(data["quarantinedHosts"]));
    }
  } catch {
    // storage.session may be empty on fresh startup.
  }
}

export async function persistSessionStateHelper(deps: BridgeStateDeps): Promise<void> {
  notifyPopupPorts(deps.api);
  const sessionArea = deps.api.storage.session;
  if (!sessionArea) return;
  const lifecycle = deps.tabLifecycle.getSessionSnapshot();
  const state: PersistedSessionState = {
    agentTabIds: lifecycle.agentTabIds,
    claimedTabIds: lifecycle.claimedTabIds,
    groupIdByThread: lifecycle.groupIdByThread,
    threadByTabId: lifecycle.threadByTabId,
    expectedGroupByTabId: lifecycle.expectedGroupByTabId,
    pausedTabIds: deps.humanYield.getPausedTabIds(),
    userCanceledTabIds: deps.debuggerManager.getUserCanceledTabIds(),
    withheldTabIds: deps.debuggerManager.getWithheldTabIds(),
    mustLookAgainTabIds: deps.humanYield.getMustLookAgainTabIds(),
    blockedHosts: deps.urlGuard.getBlockedHosts(),
    allowlistedPrivateHosts: deps.urlGuard.getAllowlistedPrivateHosts(),
    quarantinedHosts: deps.urlGuard.getQuarantinedHosts(),
    profileLabel: deps.getCachedIdentity()?.profileLabel ?? "Profile",
    epoch: deps.nativePort.getEpoch(),
    updatePending: deps.isUpdatePending(),
    tabsTakenByPause: deps.humanYield.getTabsTakenByPause(),
  };
  try {
    await sessionArea.set({ [SESSION_STATE_KEY]: state });
    await deps.keptPauses.keep(deps);
  } catch {
    // Ignore transient storage.session write errors.
  }
}
