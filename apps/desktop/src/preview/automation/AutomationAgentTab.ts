// The record AutomationPorts.ts keeps for each agent tab: thread and runtime ids, controller and human-input state,
// navigation origins, and popup/keep flags.
import type { AgentScopeFields } from "./AutomationAgentScope.ts";
import type { AutomationController } from "./AutomationPort.ts";
import type { LogCollector } from "./AutomationPortLogs.ts";

export interface AgentTab extends AgentScopeFields {
  readonly threadKey: string;
  readonly tabId: string;
  logs?: LogCollector | undefined;
  logsStarting?: boolean;
  /** The renderer created the desktop tab (any state seen). */
  seen: boolean;
  generation: number;
  surfaceGeneration: number;
  controller: AutomationController;
  /** Whether a paired-person remote live-view takeover lease currently holds this tab. */
  remoteHumanTakeover?: boolean;
  /** True when the current local human episode came from an incidental click/key (recovers after 750ms idle). */
  incidentalHumanGesture?: boolean;
  /** Whether the live desktop input indicator is in a human episode. */
  humanInputActive: boolean;
  webContentsId: number | null;
  url: string | null;
  authorizedLoopbackOrigin: string | null;
  inFlightAgentNavOrigin: string | null;
  closed: boolean;
  kept: boolean;
  keptReason?: string;
  isPopup?: boolean;
  openerTabId?: string;
  adopted?: boolean;
  hidden?: boolean;
}
