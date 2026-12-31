// L4 shell prewarm registry for Workspace routes, rail destinations, and composer/palette dialogs.
// Every target has a single dynamic import() site (avoiding duplicate __vitePreload arrays in entry JS).
import { lazy } from "react";
import { deferredOverlay } from "../deferredDialog.ts";
import { OpenCommandPaletteDialog } from "../components/CommandPalette.tsx";
import { featureSlotHost } from "../feature-slots/FeatureSlot.tsx";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm.ts";
import type { Goat2RailDestinationId } from "../surfaces.types.ts";
import { BotChatRoute, GoatAppsRoute, TerminalsRoute, ThreadModeRoute } from "./workspaceRoutes.tsx";

const loadSettings = () => import("../settings/SettingsRouteContent.tsx");
const loadFleet = () => import("../fleet/FleetMode.tsx");
const loadInbox = () => import("../inbox/InboxMode.tsx");
const loadPulls = () => import("../pulls/PullsMode.tsx");
const loadUsage = () => import("../usage/UsageMode.tsx");
const loadNewBot = () => import("../bot-home/NewBot.tsx");
const loadAppConnections = () => import("../app-connections/AppConnectionsDialog.tsx");
const loadRoutines = () => import("../settings/routines/RoutinesMode.tsx");
const loadArtifacts = () => import("../artifacts/ArtifactsMode.tsx");

export const SettingsRouteContent = lazy(() => loadSettings().then((m) => ({ default: m.SettingsRouteContent })));
export const FleetMode = lazy(() => loadFleet().then((m) => ({ default: m.FleetMode })));
export const InboxMode = lazy(() => loadInbox().then((m) => ({ default: m.InboxMode })));
export const PullsMode = lazy(() => loadPulls().then((m) => ({ default: m.PullsMode })));
export const UsageMode = lazy(() => loadUsage().then((m) => ({ default: m.UsageMode })));
export const NewBotDialog = lazy(() => loadNewBot().then((m) => ({ default: m.NewBotDialog })));
export const AppConnectionsDialog = lazy(() => loadAppConnections().then((m) => ({ default: m.AppConnectionsDialog })));
export const RoutineEdit = lazy(() => import("../settings/routines/RoutineCreatePanel.tsx").then((m) => ({ default: m.RoutineCreatePanel })));
export const RoutinesMode = lazy(() => loadRoutines().then((m) => ({ default: m.RoutinesMode })));
export const ArtifactsMode = lazy(() => loadArtifacts().then((m) => ({ default: m.ArtifactsMode })));

export const SplitThreadDialog = deferredOverlay(
  () => import("../bot-home/SplitThreadDialog.tsx").then((m) => m.SplitThreadDialog),
  (props) => props.onClose(),
);

export type WorkspaceRailPrewarmId = Goat2RailDestinationId | "threads" | "bots" | "settings";

const RAIL_PRELOADERS: Readonly<Record<WorkspaceRailPrewarmId, () => Promise<unknown>>> = {
  decisions: loadInbox,
  usage: loadUsage,
  pullRequests: loadPulls,
  memory: loadSettings,
  settings: loadSettings,
  scheduled: loadRoutines,
  fleet: () => Promise.all([loadSettings(), loadFleet()]),
  artifacts: loadArtifacts,
  media: () => featureSlotHost.preload(),
  terminals: TerminalsRoute.preload,
  apps: GoatAppsRoute.preload,
  threads: ThreadModeRoute.preload,
  bots: BotChatRoute.preload,
};

export function prewarmRailDestination(id: WorkspaceRailPrewarmId): void {
  void runPerceivedPerfPrewarm("rail-destination", id, RAIL_PRELOADERS[id]).catch(() => undefined);
}

/** Hook 3 + Hook 6 (sidebar-thread / composer-palette): dispatch BotSidebar hover prewarm without extra React closures. */
export function prewarmBotSidebarTarget(
  client: import("../host/client.ts").HostClient | null | undefined,
  target: string,
): void {
  if (target === "\0palette") {
    void runPerceivedPerfPrewarm("composer-palette", "palette", OpenCommandPaletteDialog.preload).catch(() => undefined);
  } else if (target === "\0new-bot") {
    void runPerceivedPerfPrewarm("composer-palette", "new-bot", loadNewBot).catch(() => undefined);
  } else if (target === "\0app-connections") {
    void runPerceivedPerfPrewarm("composer-palette", "app-connections", loadAppConnections).catch(() => undefined);
  } else if (client) {
    void import("../host/threadPrewarm.ts").then((m) => m.prewarmSidebarThread(client, target));
  }
}
