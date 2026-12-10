// Dedicated top-level Routines rail screen (`mode: "routines"`).
// Pairs the unified resizable RoutinesSidebar with the synchronized main floating well.
import type { ReactNode } from "react";
import { SidebarResizeHandle, useThreadSidebarWidth } from "@v1/surfaces";
import * as P from "../../paper/parts.tsx";
import { useTitlebarControlsLeft } from "../../shell/titlebarGeometry.ts";
import { RAIL_WIDTH } from "../../shell/TopBar.tsx";
import { RoutinesSettingsMain, type RoutinesSettingsMainProps } from "../RoutinesSettingsPage.tsx";
import { RoutinesSidebar } from "./RoutinesSidebar.tsx";
import { useRoutinesController } from "./useRoutinesController.ts";

export interface RoutinesModeProps extends RoutinesSettingsMainProps {
  readonly top: ReactNode;
  readonly rail: ReactNode;
  /** Optional shell sidebar wrapper (e.g. App.tsx `wrapFrameSidebar`) for responsive overlay & resize. */
  readonly wrapSidebar?: ((content: ReactNode) => ReactNode) | undefined;
}

export function RoutinesMode({
  top,
  rail,
  wrapSidebar,
  store,
  onOpenThread,
  bots = [],
  draftBotThreadId = null,
  onDraftDone,
  returnBanner = null,
}: RoutinesModeProps) {
  const controller = useRoutinesController({
    ...(store ? { store } : {}),
    draftBotThreadId,
    ...(onDraftDone ? { onDraftDone } : {}),
    selectOnCreate: true,
  });
  const controlsLeft = useTitlebarControlsLeft();
  const sidebarWidth = useThreadSidebarWidth({
    insetLeft: controlsLeft - RAIL_WIDTH,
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
      top={top}
      rail={rail}
      sidebar={sidebar}
      main={
        <RoutinesSettingsMain
          controller={controller}
          sidebarManaged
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
