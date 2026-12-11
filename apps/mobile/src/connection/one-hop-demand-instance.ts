import { EnvironmentId } from "@goat2/contracts";

import {
  defaultHotShellKvStore,
  readStoredHubEnvironmentIdSync,
  type HotShellKvStore,
} from "../persistence/hot-shell-store";
import { MOBILE_HYBRID_SOCKET_CAP_ENABLED } from "./governor-instance";
import {
  MOBILE_LAST_ENTRY_HOST_KEY,
  createMobileOneHopDemand,
  type MobileConnectionTab,
  type MobileOneHopDemand,
} from "./one-hop-demand";

/** Same key as state/steadyShells FLEET_PREFERENCES_KEY (a test keeps them equal). */
export const MOBILE_FLEET_PREFERENCES_KEY = "goat.fleet.preferences.v1";

export function readLastActiveEntryHostSync(
  kv: HotShellKvStore = defaultHotShellKvStore,
): EnvironmentId | null {
  try {
    const raw = kv.getStringSync(MOBILE_LAST_ENTRY_HOST_KEY);
    return raw === null || raw.trim() === "" ? null : EnvironmentId.make(raw);
  } catch {
    // An unreadable value only loses the "last active" hint; Home and catalog order remain.
    return null;
  }
}

export function writeLastActiveEntryHostSync(
  environmentId: EnvironmentId,
  kv: HotShellKvStore = defaultHotShellKvStore,
): void {
  try {
    kv.setStringSync(MOBILE_LAST_ENTRY_HOST_KEY, environmentId);
  } catch {
    // Non-fatal like the other hot-shell hints: the in-memory controller keeps the value.
  }
}

/** The persisted focused machine (fleet preferences): the Threads tab's peer at boot. */
export function readPersistedFocusedMachineSync(
  kv: HotShellKvStore = defaultHotShellKvStore,
): EnvironmentId | null {
  try {
    const raw = kv.getStringSync(MOBILE_FLEET_PREFERENCES_KEY);
    if (raw === null || raw.trim() === "") return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const focused = (parsed as { readonly focusedMachineId?: unknown }).focusedMachineId;
    return typeof focused === "string" && focused.length > 0 ? EnvironmentId.make(focused) : null;
  } catch {
    // Unreadable preferences: the Threads tab dials no peer until the user picks one.
    return null;
  }
}

/** The app's one 1-hop controller, shared by the workspace and the connection runtime. */
export const mobileOneHopDemand: MobileOneHopDemand = createMobileOneHopDemand({
  readConfiguredHome: () => readStoredHubEnvironmentIdSync(),
  readLastActiveEntry: () => readLastActiveEntryHostSync(),
  writeLastActiveEntry: (environmentId) => writeLastActiveEntryHostSync(environmentId),
  readFocusedMachine: () => readPersistedFocusedMachineSync(),
  // With the governor attached, focusMobileMachine alone owns the peer and the governor focus.
  explicitPeersOnly: MOBILE_HYBRID_SOCKET_CAP_ENABLED,
});

/** The workspace root reports its selected tab (and whether Settings covers it). */
export function setMobileConnectionTab(tab: MobileConnectionTab, settingsOpen: boolean): void {
  mobileOneHopDemand.setSurface({ tab, settingsOpen });
}

/** Navigation reports the machine of the focused pushed screen, or null on a list. */
export function setMobileConnectionRoute(environmentId: EnvironmentId | null): void {
  mobileOneHopDemand.setSurface({ routeEnvironmentId: environmentId });
}

/** Dial this machine now (it was just paired or picked), whatever tab is showing. */
export function requestMobilePeerConnection(environmentId: EnvironmentId): void {
  mobileOneHopDemand.requestPeer({ environmentId, nodeId: null });
}
