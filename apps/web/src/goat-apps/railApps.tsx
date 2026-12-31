import type { ReactNode } from "react";
import { btn, railTrigger } from "../app/rail.tsx";
import type { RailSlot } from "../app/railSlots.ts";
import { RailDestinationTooltip } from "../shell/RailDestinationTooltip.tsx";
import type { RailMoreAppEntry, RailMoreAppsProps } from "../sidebar/RailMoreApps.tsx";
import { addAppToRail, removeAppFromRail, type UiState, type UiStore } from "../ui-state/uiState.ts";
import { appRailIcon } from "../ui-state/workspaceRailOrder.ts";
import { goatAppsStore, type AppWindowRequest, type GoatAppsStoreSnapshot } from "./GoatAppsStore.ts";
import { AppKindIcon } from "./GoatAppsIcons.tsx";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { goatAppSurfaceId } from "../rightPanelContentTabs.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { SidebarPin } from "./appPins.tsx";
import { openGoatAppInRightPanel } from "./navigation.ts";
import type { InstalledGoatApp } from "./types.ts";

function openPinnedRailApp(
  installed: readonly InstalledGoatApp[],
  activeThreadId: string | null,
  setUi: (patch: Partial<UiState>) => void,
  appId: string,
  slot: "right_dock" | "tab",
): void {
  const target = installed.find((item) => item.manifest.id === appId);
  const title = target?.manifest.name ?? appId;
  if (slot === "tab") {
    goatAppsStore.openTab(appId);
    setUi({ mode: "apps" });
  } else {
    openGoatAppInRightPanel(activeThreadId, { appId, title, slot: "right_dock" });
    setUi({ mode: "threads" });
  }
}

function PinnedRailAppIcon({
  app,
  active,
  slot,
  onOpen,
}: {
  readonly app: InstalledGoatApp;
  readonly active: boolean;
  readonly slot: RailSlot;
  readonly onOpen: (appId: string, targetSlot: "right_dock" | "tab") => void;
}): ReactNode {
  const defaultSlot = app.manifest.ui?.defaultSlot === "tab" ? "tab" : "right_dock";
  return (
    <RailDestinationTooltip label={app.manifest.name} slot={slot}>
      {(trigger) => (
        <div
          {...railTrigger(
            btn(app.manifest.name, () => onOpen(app.manifest.id, defaultSlot), {
              "data-rail-app": app.manifest.id,
              "data-active": active,
            }),
            trigger,
          )}
          style={{
            alignItems: "center",
            backgroundColor: active ? "var(--surface-row-selected)" : "transparent",
            borderRadius: "calc(var(--radius-control) - 2px)",
            boxSizing: "border-box",
            color: active ? "var(--fg-primary)" : "var(--fg-muted)",
            cursor: "pointer",
            display: "flex",
            flexShrink: 0,
            height: 30,
            justifyContent: "center",
            position: "relative",
            width: 30,
          }}
        >
          <AppKindIcon icon={app.manifest.ui?.icon ?? "apps"} size={15} />
          {active ? (
            <span
              data-rail-app-active-dot=""
              aria-hidden="true"
              style={{
                backgroundColor: "var(--fg-primary)",
                borderRadius: 9999,
                bottom: 2,
                height: 4,
                position: "absolute",
                right: 2,
                width: 4,
              }}
            />
          ) : null}
        </div>
      )}
    </RailDestinationTooltip>
  );
}

/** Where the person is, and how to take them elsewhere. */
export type AppsUi = Pick<UiStore, "get" | "set">;

/** Answers an agent that asked for an app, where the person is now: in the open thread's panel, or on the Apps page. */
export function answerWindowRequest(ui: AppsUi, { app, open, slot }: AppWindowRequest): void {
  const { id } = app.manifest;
  const { threadId } = ui.get();
  if (open) return openPinnedRailApp([app], threadId, (patch) => ui.set(patch), id, slot);
  goatAppsStore.closeTab(id);
  useRightPanelStore.getState().closeSurface(rightPanelThreadRef(threadId), goatAppSurfaceId(id));
}

export type SetUi = (patch: Partial<UiState> | ((state: UiState) => Partial<UiState>)) => void;

export interface RailAppsModel {
  readonly pinnedIds: readonly string[];
  readonly pinnedIconIds: readonly string[];
  readonly popoverProps: RailMoreAppsProps;
  readonly addRailIcons: (
    railIcons: Map<string, ReactNode>,
    railSlot: (id: string, name: string) => RailSlot,
  ) => void;
}

export function railAppsModel(appsState: GoatAppsStoreSnapshot, ui: Pick<UiState, "railApps" | "threadId">, setUi: SetUi): RailAppsModel {
  const interactive = appsState.installed.filter(app => app.manifest.ui);
  const pinned = new Set(ui.railApps);
  for (const app of appsState.installed) {
    if (!app.manifest.ui || app.railPinned === false) pinned.delete(app.manifest.id);
    else if (app.railPinned === true) pinned.add(app.manifest.id);
  }
  const pinnedIds = [...pinned];
  const setPin = (id: string, pinned: boolean) => {
    if (interactive.find(a => a.manifest.id === id)?.railPinned !== undefined) {
      return goatAppsStore.configure(id, { method: "pin_rail", slot: "rail", pinned });
    }
    setUi(s => pinned ? addAppToRail(s, id) : removeAppFromRail(s, id));
  };
  const mountedAppIds = new Set<string>(appsState.openTabIds);
  const onOpenApp = (appId: string, slot: "right_dock" | "tab") =>
    openPinnedRailApp(appsState.installed, ui.threadId, setUi, appId, slot);
  const apps: RailMoreAppEntry[] = interactive.map((app) => ({
    sidebarPin: <SidebarPin app={app} compact />,
    appId: app.manifest.id,
    name: app.manifest.name,
    description: app.manifest.description,
    level: app.manifest.level,
    defaultSlot: app.manifest.ui?.defaultSlot === "tab" ? ("tab" as const) : ("right_dock" as const),
    active: mountedAppIds.has(app.manifest.id),
    icon: <AppKindIcon icon={app.manifest.ui?.icon ?? "apps"} size={15} />,
  }));
  const pinnedRows = pinnedIds
    .map((id) => appsState.installed.find((item) => item.manifest.id === id))
    .filter((item): item is InstalledGoatApp => item !== undefined);

  return {
    pinnedIds,
    pinnedIconIds: pinnedRows.map((app) => appRailIcon(app.manifest.id)),
    popoverProps: {
      apps,
      railApps: pinnedIds,
      onPinApp: (id: string) => setPin(id, true),
      onUnpinApp: (id: string) => setPin(id, false),
      onOpenApp,
      onBrowseApps: () => {
        goatAppsStore.showHub();
        setUi({ mode: "apps" });
      },
    },
    addRailIcons(railIcons, railSlot) {
      for (const app of pinnedRows) {
        const iconId = appRailIcon(app.manifest.id);
        railIcons.set(
          iconId,
          <PinnedRailAppIcon app={app} active={mountedAppIds.has(app.manifest.id)} slot={railSlot(iconId, app.manifest.name)} onOpen={onOpenApp} />,
        );
      }
    },
  };
}
