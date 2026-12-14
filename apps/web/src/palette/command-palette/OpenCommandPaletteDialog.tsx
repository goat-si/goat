// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
// The lazy English strings this screen names (src/i18n/groups, P14-4b): registered before any of its modules render.
import "../../i18n/groups/settings.ts";
import {
  CommandPaletteFooter,
  paletteFooterLabel,
} from "../../components/CommandPaletteFooter";
import { canCreateProjectInEnvironment } from "@goat2/client/connection-phase";
import { ArrowLeftIcon, FolderPlusIcon } from "../../components/solar";
import { useId } from "react";
import { BotTaskSearchStatus } from "../../components/goatBot/useGoatBotTaskSearch";
import { browseInputEndPaddingClass } from "../../components/CommandPalette.logic";
import { CommandPaletteContent } from "../../components/CommandPaletteContent";
import { CommandPaletteDialog } from "../../components/CommandPaletteDialog";
import { CommandPaletteSubmitButton } from "../../components/CommandPaletteAddProject";
import { CommandPaletteProjectSummaries } from "../../components/CommandPaletteProjectSummaries";
import { CommandPaletteThreadQueryContext } from "../../components/CommandPaletteThreadItems";
import {
  CommandPaletteVirtualizedResults,
  scrollCommandPaletteRowIntoView,
} from "../../components/CommandPaletteResults";
import type { OpenCommandPaletteDialogProps } from "./types";
import { usePaletteSession } from "./usePaletteSession";
import { usePaletteAddProjectState } from "./usePaletteAddProjectState";
import { usePaletteBrowse } from "./usePaletteBrowse";
import { usePaletteProjectRows } from "./usePaletteProjectRows";
import { usePaletteViewNavigation } from "./usePaletteViewNavigation";
import { usePaletteActionItems } from "./usePaletteActionItems";
import { usePaletteOpenIntent } from "./usePaletteOpenIntent";
import { usePaletteFilteredGroups, buildPaletteDisplayedGroups } from "./paletteGroups";
import { createPaletteProjectSubmit } from "./paletteProjectSubmit";
import { usePaletteInputState } from "./usePaletteInputState";
import { createPaletteKeyboard } from "./paletteKeyboard";
import { useWebT } from "~/i18n/index";
import { createPaletteFolderPicker } from "./paletteFolderPicker";

export function OpenCommandPaletteDialog(props: OpenCommandPaletteDialogProps) {
  return (
    <CommandPaletteDialog mode={props.mode} setOpen={props.setOpen}>
      <CommandPaletteActions {...props} />
    </CommandPaletteDialog>
  );
}

function CommandPaletteActions(props: OpenCommandPaletteDialogProps) {
  const t = useWebT();
  const ctx1 = usePaletteSession(props);
  const ctx2 = { ...ctx1, ...usePaletteAddProjectState(ctx1) };
  const ctx3 = { ...ctx2, ...usePaletteBrowse(ctx2) };
  const ctx4 = { ...ctx3, ...usePaletteProjectRows(ctx3) };
  const ctx5 = { ...ctx4, ...usePaletteViewNavigation(ctx4) };
  const ctx6 = { ...ctx5, ...usePaletteActionItems(ctx5) };
  const ctx7 = { ...ctx6, ...usePaletteOpenIntent(ctx6) };
  const ctx8 = { ...ctx7, ...usePaletteFilteredGroups(ctx7) };
  const ctx9 = { ...ctx8, ...createPaletteProjectSubmit(ctx8) };
  const ctx10 = { ...ctx9, ...buildPaletteDisplayedGroups(ctx9) };
  const ctx11 = { ...ctx10, ...usePaletteInputState(ctx10) };
  const ctx12 = { ...ctx11, ...createPaletteKeyboard(ctx11) };
  const ctx13 = { ...ctx12, ...createPaletteFolderPicker(ctx12) };
  const {
    addProjectCloneFlow,
    addShortcutLabel,
    autoHighlightsFirstRow,
    botTaskSearch,
    browseAccessError,
    browseEnvironment,
    browseGeneration,
    browseResult,
    canCloneProject,
    canCreateProject,
    canOpenProjectFromFileManager,
    canSubmitBrowsePath,
    canSubmitNewProject,
    canSubmitRemoteProjectFlow,
    createShortcutLabel,
    executeItem,
    fileManagerName,
    gt,
    handleAddProject,
    handleKeyDown,
    handleOpenProjectFromFileManager,
    handleQueryChange,
    hasHighlightedBrowseItem,
    hasHighlightedNewProjectItem,
    highlightClearedRef,
    highlightedItemValue,
    inputPlaceholder,
    isActionsOnly,
    isBrowsePending,
    isBrowsing,
    isCloneDestinationStep,
    isCreatingNewProject,
    isLinkedThreadSearch,
    isPickingProjectFolder,
    isRemoteProjectPending,
    isSubmenu,
    isThreadSearchFailed,
    isThreadSearchPending,
    keybindings,
    m,
    newProjectEnvironmentLabel,
    newProjectFlow,
    newProjectName,
    newProjectPathPreview,
    newProjectPublishToggleValue,
    newProjectsRoot,
    paletteNotice,
    popView,
    query,
    relativePathNeedsActiveProject,
    remoteProjectButtonLabel,
    remountSelectionRef,
    resolvedAddProjectPath,
    resultListRef,
    resultRows,
    setHighlightedItemValue,
    submitActionLabel,
    submitAddProjectCloneFlow,
    submitNewProject,
    threadSearchQuery,
    viewStack,
    willCreateProjectPath,
  } = ctx13;
  const submitButtonId = useId();
  const browseSubmitLabel =
    isCloneDestinationStep && !canCloneProject
      ? t("search.palette.needsSourceControl")
      : canCreateProject
        ? `${submitActionLabel} (${addShortcutLabel})`
        : t("search.palette.cannotAddProjects");
  const createLabel = t("search.palette.create");
  const continueLabel = remoteProjectButtonLabel ?? t("search.palette.continue");
  const inputAccessory =
    newProjectFlow !== null ? (
      <CommandPaletteSubmitButton
        id={submitButtonId}
        label={isCreatingNewProject ? t("search.palette.creating") : createLabel}
        shortcutLabel={createShortcutLabel}
        ariaLabel={`${createLabel} (${createShortcutLabel})`}
        tooltip={`${createLabel} (${createShortcutLabel})`}
        disabled={!canSubmitNewProject}
        onSubmit={() => {
          void submitNewProject();
        }}
      />
    ) : addProjectCloneFlow?.step === "repository" ? (
      <CommandPaletteSubmitButton
        id={submitButtonId}
        label={isRemoteProjectPending ? t("search.palette.working") : remoteProjectButtonLabel}
        shortcutLabel="Enter"
        ariaLabel={`${continueLabel} (Enter)`}
        tooltip={`${continueLabel} (Enter)`}
        disabled={!canSubmitRemoteProjectFlow}
        onSubmit={() => {
          void submitAddProjectCloneFlow();
        }}
      />
    ) : isBrowsing ? (
      <CommandPaletteSubmitButton
        id={submitButtonId}
        label={
          isCloneDestinationStep && isRemoteProjectPending
            ? t("search.palette.cloning")
            : submitActionLabel
        }
        shortcutLabel={addShortcutLabel}
        ariaLabel={browseSubmitLabel}
        tooltip={browseSubmitLabel}
        disabled={
          !canCreateProject ||
          !canCreateProjectInEnvironment(browseEnvironment?.connection.phase) ||
          relativePathNeedsActiveProject ||
          (isCloneDestinationStep && (!canCloneProject || isRemoteProjectPending))
        }
        onSubmit={() => {
          if (relativePathNeedsActiveProject) {
            return;
          }
          if (isCloneDestinationStep) {
            void submitAddProjectCloneFlow(resolvedAddProjectPath);
          } else {
            void handleAddProject(resolvedAddProjectPath);
          }
        }}
      />
    ) : null;
  const footerActionLabel = paletteFooterLabel({
    isNew: newProjectFlow !== null,
    highlighted: highlightedItemValue,
    toggleValue: newProjectPublishToggleValue,
    cloneFlow: addProjectCloneFlow,
    remoteLabel: remoteProjectButtonLabel,
    canSubmitBrowsePath,
    hasHighlightedBrowseItem,
  });
  const footerTrailing = (
    <CommandPaletteFooter
      canOpen={canOpenProjectFromFileManager}
      disabled={isPickingProjectFolder}
      fileManagerName={fileManagerName}
      onOpen={handleOpenProjectFromFileManager}
      searching={isThreadSearchPending && !isLinkedThreadSearch && !isBrowsing}
    />
  );
  return (
    <CommandPaletteContent
      key={`${viewStack.length}-${browseGeneration}-${isBrowsing}-${newProjectFlow ? "new-project" : (addProjectCloneFlow?.step ?? "none")}`}
      aria-label={gt("Command palette")}
      autoHighlight={autoHighlightsFirstRow ? "always" : false}
      footerActionLabel={footerActionLabel === undefined ? undefined : m(footerActionLabel)}
      footerTrailing={footerTrailing}
      inputAccessory={inputAccessory}
      inputProps={{
        className: hasHighlightedNewProjectItem
          ? "*:data-[slot=autocomplete-input]:pe-38!"
          : addProjectCloneFlow?.step === "repository" || newProjectFlow !== null
            ? "*:data-[slot=autocomplete-input]:pe-32!"
            : isBrowsing
              ? browseInputEndPaddingClass({
                  willCreateProjectPath,
                  hasHighlightedBrowseItem,
                })
              : undefined,
        placeholder: inputPlaceholder,
        "aria-describedby": inputAccessory ? submitButtonId : undefined,
        ...(isSubmenu
          ? {
              startAddon: (
                <button
                  type="button"
                  className="flex size-6 cursor-pointer items-center justify-center rounded-[6px] text-muted-foreground transition-colors duration-[90ms] ease-out hover:duration-0 hover:bg-[var(--goat2-overlay-item-hover)] hover:text-foreground motion-reduce:transition-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  aria-label={gt("Back")}
                  onClick={popView}
                >
                  <ArrowLeftIcon aria-hidden="true" />
                </button>
              ),
            }
          : isBrowsing
            ? { startAddon: <FolderPlusIcon /> }
            : {}),
        onKeyDown: handleKeyDown,
      }}
      mode="none"
      items={resultRows.itemValues}
      virtualized
      onItemHighlighted={(value, eventDetails) => {
        if (eventDetails.reason === "none" && highlightClearedRef.current) return;
        highlightClearedRef.current = false;
        setHighlightedItemValue(typeof value === "string" ? value : null);
        const rowIndex = resultRows.rowIndexByItemIndex[eventDetails.index];
        if (eventDetails.reason === "keyboard" && rowIndex !== undefined) {
          scrollCommandPaletteRowIntoView(
            resultListRef.current,
            rowIndex,
            eventDetails.index === 0,
          );
        }
      }}
      onValueChange={(nextQuery, { event }) => handleQueryChange(nextQuery, event.target)}
      pendingSelectionRef={remountSelectionRef}
      showBackHint={isSubmenu}
      value={query}
    >
      <CommandPaletteProjectSummaries
        pathPreview={newProjectPathPreview}
        name={newProjectName}
        projectsRoot={newProjectsRoot}
        environmentLabel={newProjectEnvironmentLabel}
        cloneFlow={addProjectCloneFlow}
      />
      {paletteNotice ? (
        <div
          role="alert"
          data-palette-notice=""
          className="px-4 py-3 text-sm text-[var(--goat2-danger-text)]"
        >
          {paletteNotice}
        </div>
      ) : browseAccessError ? (
        <div role="alert" className="px-4 py-3 text-sm text-[var(--goat2-danger-text)]">
          {browseAccessError}
        </div>
      ) : isBrowsePending && browseResult === null ? (
        <div role="status" className="px-4 py-3 text-sm text-muted-foreground">
          {t("search.palette.loadingFolders")}
        </div>
      ) : null}
      <BotTaskSearchStatus status={botTaskSearch.status} />
      <CommandPaletteThreadQueryContext value={threadSearchQuery}>
        <CommandPaletteVirtualizedResults
          searchFailed={isThreadSearchFailed}
          onDragStart={() => props.setOpen(false)}
          rows={resultRows.rows}
          listRef={resultListRef}
          highlightedItemValue={highlightedItemValue}
          isActionsOnly={isActionsOnly}
          keybindings={keybindings}
          onExecuteItem={executeItem}
          {...(paletteNotice
            ? { emptyStateMessage: "" }
            : addProjectCloneFlow?.step === "repository"
              ? {
                  emptyStateMessage:
                    addProjectCloneFlow.source === "url"
                      ? t("search.palette.cloneUrlHint")
                      : t("search.palette.repoPathHint"),
                }
              : addProjectCloneFlow?.step === "confirm"
                ? { emptyStateMessage: t("search.palette.destinationHint") }
                : relativePathNeedsActiveProject
                  ? { emptyStateMessage: t("search.palette.relativeNeedsProject") }
                  : willCreateProjectPath
                    ? { emptyStateMessage: t("search.palette.createFolderHint") }
                    : isThreadSearchPending
                      ? { emptyStateMessage: t("search.palette.searchingMessages") }
                      : isThreadSearchFailed
                        ? { emptyStateMessage: t("search.palette.searchFailed") }
                        : {})}
        />
      </CommandPaletteThreadQueryContext>
    </CommandPaletteContent>
  );
}
