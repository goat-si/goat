// L4 shell prewarm registry for Workspace routes, rail destinations, and composer/palette dialogs.
// Every target stays behind dynamic import() so static entry isolation (entryIsolation.test.ts)
// and entry bundle size budgets remain untouched.
import { lazy, type ComponentType, type LazyExoticComponent } from "react";
import { OpenCommandPaletteDialog } from "../components/CommandPalette.tsx";
import { featureSlotHost } from "../feature-slots/FeatureSlot.tsx";
import { runPerceivedPerfPrewarm } from "../lib/perceivedPerfPrewarm.ts";
import type { Goat2RailDestinationId } from "../surfaces.types.ts";
import { BotChatRoute, ThreadModeRoute } from "./workspaceRoutes.tsx";

export interface PreloadableLazy<P extends object> {
  readonly Component: LazyExoticComponent<ComponentType<P>>;
  preload(): Promise<void>;
}

/**
 * Wrap a dynamic route import so React.lazy and speculative preload() share one in-flight promise.
 * Rejected fetches clear the cache so a subsequent click or hover retries cleanly.
 */
export function preloadableLazy<P extends object>(
  load: () => Promise<ComponentType<P>>,
): PreloadableLazy<P> {
  let loading: Promise<{ default: ComponentType<P> }> | null = null;
  const fetchModule = (): Promise<{ default: ComponentType<P> }> =>
    (loading ??= load().then(
      (component) => ({ default: component }),
      (error: unknown) => {
        loading = null;
        throw error;
      },
    ));
  const Component = lazy(fetchModule);
  return {
    Component,
    preload: () => fetchModule().then(() => undefined),
  };
}

export const SettingsRouteContentLazy = preloadableLazy(() =>
  import("../settings/SettingsRouteContent.tsx").then((m) => m.SettingsRouteContent),
);
export const FleetModeLazy = preloadableLazy(() =>
  import("../fleet/FleetMode.tsx").then((m) => m.FleetMode),
);
export const InboxModeLazy = preloadableLazy(() =>
  import("../inbox/InboxMode.tsx").then((m) => m.InboxMode),
);
export const PullsModeLazy = preloadableLazy(() =>
  import("../pulls/PullsMode.tsx").then((m) => m.PullsMode),
);
export const UsageModeLazy = preloadableLazy(() =>
  import("../usage/UsageMode.tsx").then((m) => m.UsageMode),
);
export const NewBotDialogLazy = preloadableLazy(() =>
  import("../bot-home/NewBot.tsx").then((m) => m.NewBotDialog),
);
export const RoutinesModeLazy = preloadableLazy(() =>
  import("../settings/routines/RoutinesMode.tsx").then((m) => m.RoutinesMode),
);
export const ArtifactsModeLazy = preloadableLazy(() =>
  import("../artifacts/ArtifactsMode.tsx").then((m) => m.ArtifactsMode),
);

export type WorkspaceRailPrewarmId = Goat2RailDestinationId | "threads" | "bots" | "settings";

/** Hook 2 (rail-destination): prewarm the lazy route chunk for a rail button on hover/focus intent. */
export function prewarmRailDestination(id: WorkspaceRailPrewarmId): void {
  void runPerceivedPerfPrewarm("rail-destination", id, async () => {
    switch (id) {
      case "decisions":
        await InboxModeLazy.preload();
        return;
      case "usage":
        await UsageModeLazy.preload();
        return;
      case "pullRequests":
        await PullsModeLazy.preload();
        return;
      case "memory":
      case "settings":
        await SettingsRouteContentLazy.preload();
        return;
      case "scheduled":
        await RoutinesModeLazy.preload();
        return;
      case "fleet":
        await Promise.all([SettingsRouteContentLazy.preload(), FleetModeLazy.preload()]);
        return;
      case "artifacts":
        await ArtifactsModeLazy.preload();
        return;
      case "media":
        await featureSlotHost.preload();
        return;
      case "threads":
        await ThreadModeRoute.preload();
        return;
      case "bots":
        await BotChatRoute.preload();
        return;
    }
  }).catch(() => undefined);
}

/** Hook 6 (composer-palette): prewarm the command palette or New Bot dialog chunk ahead of open. */
export function prewarmComposerPalette(target: "palette" | "new-bot"): void {
  void runPerceivedPerfPrewarm("composer-palette", target, async () => {
    if (target === "palette") {
      await OpenCommandPaletteDialog.preload();
    } else {
      await NewBotDialogLazy.preload();
    }
  }).catch(() => undefined);
}
