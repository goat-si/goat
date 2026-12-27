// The agent-scoped state of an agent tab (#4816 emulation + Browser 4.1 routes) behind one keeper, so AutomationPorts
// hooks both at the same points: a new guest or a closed tab drops them, every state event retries pending clears and
// clears them on a real takeover, and a disposed port clears the routes of its thread.
import { createAgentEmulationKeeper, type AgentEmulationFields } from "./AutomationEmulation.ts";
import type { AutomationController } from "./AutomationPort.ts";
import type { AutomationTabSource } from "./AutomationPortsContract.ts";
import { createAgentRouteKeeper, type AgentRouteFields } from "./AutomationRoutes.ts";
import type { AgentEgressOptions } from "./egressGuard.ts";

/** Fields an agent tab carries for its agent-scoped state; lastEffectAt is the latest step and lastEffectStartedAt marks the latest page action's start for download waits. */
export interface AgentScopeFields extends AgentEmulationFields, AgentRouteFields {
  lastEffectAt?: number;
  lastEffectStartedAt?: number;
}

interface ScopedTab extends AgentScopeFields {
  readonly threadKey: string;
  readonly webContentsId: number | null;
  readonly closed: boolean;
  readonly controller: AutomationController;
  readonly incidentalHumanGesture?: boolean;
  readonly authorizedLoopbackOrigin?: string | null;
}

export function createAgentScopeKeeper(deps: {
  readonly tabs: Pick<AutomationTabSource, "cdp" | "state" | "hasOpenDialog" | "waitForDialogClosed">;
  readonly tabOf: (runtimeTabId: string) => ScopedTab | undefined;
  readonly tabIds: () => Iterable<string>;
  readonly egress?: AgentEgressOptions | undefined;
  readonly maskUrl?: (runtimeTabId: string, url: string) => string | null;
}) {
  const emulation = createAgentEmulationKeeper(deps);
  const routes = createAgentRouteKeeper(deps);
  return {
    routes,
    requestClear: emulation.requestClear,
    drop(tab: ScopedTab): void {
      routes.drop(tab);
      emulation.drop(tab);
    },
    afterState(runtimeTabId: string, tab: ScopedTab): void {
      routes.afterState(runtimeTabId, tab);
      emulation.afterState(runtimeTabId, tab);
    },
    /** The port of a thread went away: let every held request of its tabs go, and give their pages back as they were. */
    disposeThread(threadKey: string): void {
      const ids = [...deps.tabIds()].filter((id) => deps.tabOf(id)?.threadKey === threadKey);
      routes.clearAll(ids);
      for (const id of ids) void emulation.requestClear(id);
    },
  };
}
