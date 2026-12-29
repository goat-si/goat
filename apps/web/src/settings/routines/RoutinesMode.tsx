// Dedicated top-level Routines rail screen (`mode: "routines"`).
// Pairs the unified resizable RoutinesSidebar with the synchronized main floating well.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../../i18n/groups/settings.ts";
import { useState, type ReactNode } from "react";
import type { HostClient } from "../../host/client.ts";
import { useOptionalHostClient } from "../../host/HostProvider.tsx";
import { useHostCapability } from "../../host/hostCapabilityHook.ts";
import { SidebarResizeHandle, useThreadSidebarWidth } from "../../surfaces.ts";
import * as P from "../../paper/parts.tsx";
import { RAIL_WIDTH, useTitlebarLeftLayout } from "../../shell/TopBar.tsx";
import { RoutinesSettingsMain, type RoutinesSettingsMainProps } from "../RoutinesSettingsPage.tsx";
import { SETTINGS_ROUTINES_PATH } from "../SettingsMode.tsx";
import { SettingsScopeProvider } from "../settingsScope.tsx";
import { RoutinesSidebar } from "./RoutinesSidebar.tsx";
import type { RoutinesStorePort } from "./types.ts";
import { useRoutinesElsewhere, useRoutinesScope, waitingRoutinesStore, type RoutinesScope } from "./useRoutinesComputers.tsx";
import { useRoutinesController } from "./useRoutinesController.ts";

export interface RoutinesModeProps extends RoutinesSettingsMainProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  /** Optional shell sidebar wrapper (e.g. App.tsx `wrapFrameSidebar`) for responsive overlay & resize. */
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | undefined;
  /** The computer whose routines show (its node id); null shows every computer's. */
  readonly selectedMachineId?: string | null;
  readonly onSelectMachine?: (nodeId: string | null) => void;
}

type ScreenProps = Omit<RoutinesModeProps, "selectedMachineId" | "onSelectMachine" | "store">;

export function RoutinesMode({ selectedMachineId = null, onSelectMachine, store, ...screen }: RoutinesModeProps) {
  const client = useOptionalHostClient();
  // An older host drops `machine` and would answer with its own routines, so the picker needs its word first.
  const reachesOthers = useHostCapability(client, "remoteRoutines");
  const [waiting] = useState(() => (client ? waitingRoutinesStore(client) : null));
  if (client && waiting && !store && onSelectMachine && selectedMachineId && reachesOthers === null) {
    return <RoutinesScreen key="waiting" {...screen} store={waiting} scope={null} />;
  }
  // Without a choice an older host's page is this computer's, as before. A chosen computer stays chosen and says why it cannot show.
  if (!client || store || !onSelectMachine || (reachesOthers !== true && !selectedMachineId)) {
    return <RoutinesScreen {...screen} {...(store ? { store } : {})} scope={null} />;
  }
  return (
    <SettingsScopeProvider pathname={SETTINGS_ROUTINES_PATH} selectedMachineId={selectedMachineId} onSelectMachine={onSelectMachine}>
      <ScopedRoutinesScreen {...screen} client={client} reachesOthers={reachesOthers === true} />
    </SettingsScopeProvider>
  );
}

function ScopedRoutinesScreen({ client, reachesOthers, ...screen }: ScreenProps & { readonly client: HostClient; readonly reachesOthers: boolean }) {
  const { store, scope } = useRoutinesScope(client, reachesOthers);
  // Another choice is another page: no row, notice, search or half-done change of the last one stays.
  return <RoutinesScreen key={scope === null ? "here" : scope.computer?.nodeId ?? "all"} {...screen} {...(store ? { store } : {})} scope={scope} />;
}

function RoutinesScreen({
  top,
  rail,
  wrapSidebar,
  store,
  onOpenThread,
  bots = [],
  draftBotThreadId = null,
  onDraftDone,
  returnBanner = null,
  scope,
}: ScreenProps & { readonly store?: RoutinesStorePort; readonly scope: RoutinesScope | null }) {
  const controller = useRoutinesController({
    ...(store ? { store } : {}),
    draftBotThreadId,
    ...(onDraftDone ? { onDraftDone } : {}),
    selectOnCreate: true,
  });
  const empty = controller.loadState.kind === "ready" && controller.routines.length === 0;
  const elsewhere = useRoutinesElsewhere(scope, empty);
  const titlebarLayout = useTitlebarLeftLayout();
  const sidebarWidth = useThreadSidebarWidth({
    insetLeft: titlebarLayout.insetLeft,
    railWidth: RAIL_WIDTH,
  });

  const sidebarContent = (
    <RoutinesSidebar
      routines={controller.routines}
      filteredRoutines={controller.filteredRoutines}
      loadState={controller.loadState}
      summary={controller.summary}
      statusFilter={controller.statusFilter}
      searchQuery={controller.searchQuery}
      selectedRoutineId={controller.selectedRoutineId}
      createOpen={controller.createOpen}
      canCreate={controller.canCreate}
      onStatusFilterChange={controller.setStatusFilter}
      onSearchQueryChange={controller.setSearchQuery}
      onSelectRoutine={controller.selectRoutine}
      onNewRoutine={controller.openCreate}
      onClearFilters={controller.clearFilters}
      onRetry={controller.retry}
      scope={scope}
    />
  );

  const sidebar = wrapSidebar ? (
    wrapSidebar(sidebarContent)
  ) : (
    <div data-resizable-sidebar="">
      {sidebarContent}
      <SidebarResizeHandle
        width={sidebarWidth.width}
        minWidth={sidebarWidth.minWidth}
        maxWidth={sidebarWidth.maxWidth}
        onCommitWidth={sidebarWidth.setWidth}
        onReset={sidebarWidth.resetWidth}
      />
    </div>
  );

  return (
    <P.Frame
      floor="page"
      top={top}
      rail={rail}
      sidebar={sidebar}
      main={
        <RoutinesSettingsMain
          controller={controller}
          sidebarManaged
          scope={scope}
          elsewhere={elsewhere}
          bots={bots}
          draftBotThreadId={draftBotThreadId}
          returnBanner={returnBanner}
          {...(store ? { store } : {})}
          {...(onOpenThread ? { onOpenThread } : {})}
          {...(onDraftDone ? { onDraftDone } : {})}
        />
      }
    />
  );
}
