// Dedicated top-level Routines rail screen (`mode: "routines"`).
// Pairs the unified resizable RoutinesSidebar with the synchronized main floating well.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../../i18n/groups/settings.ts";
import type { ReactNode } from "react";
import { SidebarResizeHandle, useThreadSidebarWidth } from "../../surfaces.ts";
import * as P from "../../paper/parts.tsx";
import { RAIL_WIDTH, useTitlebarLeftLayout } from "../../shell/TopBar.tsx";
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
