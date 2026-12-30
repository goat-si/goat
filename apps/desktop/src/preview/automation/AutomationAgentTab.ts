import type { AgentScopeFields } from "./AutomationAgentScope.ts";
import type { NetworkIdleTracker } from "./AutomationNetworkIdle.ts";
import type { AutomationController } from "./AutomationPort.ts";
import type { LogCollector } from "./AutomationPortLogs.ts";
import type { DesktopPreviewTabState } from "../previewContracts.ts";

export interface AgentTab extends AgentScopeFields {
  readonly threadKey: string;
  readonly tabId: string;
  /** Who opened the tab: a person's tab is only borrowed, and goes back to them open (AutomationPersonTabs.ts). */
  readonly origin: "agent" | "person";
  /** A tab borrowed from the person: the latest request that claimed it, and the popups that were already open. */
  claim?: { readonly client: string; readonly seq: number; readonly privatePopups: Set<string>; readonly privateContents: Set<number> };
  networkIdle?: NetworkIdleTracker | undefined;
  logs?: LogCollector | undefined;
  logsStarting?: boolean;
  /** The renderer created the desktop tab (any state seen). */
  seen: boolean;
  generation: number;
  surfaceGeneration: number;
  controller: AutomationController;
  remoteHumanTakeover?: boolean;
  /** True when the current local human episode came from an incidental click/key (recovers after 750ms idle). */
  incidentalHumanGesture?: boolean;
  humanInputActive: boolean;
  webContentsId: number | null;
  url: string | null;
  /** The nav status kind of the last state event: Loading after a settled state at the same URL is a new document. */
  lastNavKind?: string;
  /** Its renderer died and no document has loaded since (RendererCrashRecovery.ts). */
  rendererGone?: boolean;
  authorizedLoopbackOrigin: string | null;
  inFlightAgentNavOrigin: string | null;
  closed: boolean;
  kept: boolean;
  keptReason?: string;
  isPopup?: boolean;
  openerTabId?: string;
  adopted?: boolean;
  hidden?: boolean;
  /** Hibernated for idleness (AutomationAgentTabSleep.ts): no guest, its last state kept for list_tabs until a wake. */
  asleep?: { readonly state: DesktopPreviewTabState; readonly partition: string | null } | undefined;
  lastTouchAt?: number;
  stepsInFlight?: number;
}
