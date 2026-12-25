// GOAT 2: split out of components/CommandPalette.tsx (the adapted v1 lift), code moved unchanged.
import { getFilesystemBrowseTabCompletion } from "@goat2/client/filesystem-browse";
import { openThreadFind } from "../../components/chat/threadFindStore";
import { type KeyboardEvent } from "react";
import {
  findHighlightedCommandPaletteItem,
  type CommandPaletteActionItem,
  type CommandPaletteSubmenuItem,
} from "../../components/CommandPalette.logic";
import { scrollCommandPaletteRowIntoView } from "../../components/CommandPaletteResults";
import { resolveShortcutCommand, threadJumpIndexFromCommand } from "../../keybindings";
import { isImeComposingEvent } from "../../ui-state/ime.ts";
import { stackedThreadToast, toastManager } from "../../components/ui/toast";
import type { PaletteSessionBag } from "./usePaletteSession";
import type { PaletteAddProjectStateBag } from "./usePaletteAddProjectState";
import type { PaletteBrowseBag } from "./usePaletteBrowse";
import type { PaletteViewNavigationBag } from "./usePaletteViewNavigation";
import type { PaletteProjectSubmitBag } from "./paletteProjectSubmit";
import type { PaletteDisplayedGroupsBag } from "./paletteGroups";
import type { PaletteInputStateBag } from "./usePaletteInputState";
import "../../i18n/groups/palette.ts";
import { webT } from "../../i18n/index.ts";

/** Input keyboard handling and item execution. */
type PaletteKeyboardInput = Pick<
  PaletteSessionBag &
    PaletteAddProjectStateBag &
    PaletteBrowseBag &
    PaletteViewNavigationBag &
    PaletteProjectSubmitBag &
    PaletteDisplayedGroupsBag &
    PaletteInputStateBag,
  | "activeThreadKey"
  | "activeThreadReferenceCopyTarget"
  | "addProjectCloneFlow"
  | "autoHighlightsFirstRow"
  | "browsePath"
  | "browseTo"
  | "browseUp"
  | "canSubmitBrowsePath"
  | "copyActiveThreadReference"
  | "displayedGroups"
  | "handleAddProject"
  | "hasHighlightedBrowseItem"
  | "hasHighlightedNewProjectItem"
  | "highlightClearedRef"
  | "highlightedItemValue"
  | "isBrowsing"
  | "isCloneDestinationStep"
  | "isSubmenu"
  | "keybindings"
  | "newProjectFlow"
  | "pinnedCloneDirectoryName"
  | "popView"
  | "pushPaletteView"
  | "query"
  | "relativePathNeedsActiveProject"
  | "resolvedAddProjectPath"
  | "resultListRef"
  | "resultRows"
  | "setHighlightedItemValue"
  | "setOpen"
  | "setQuery"
  | "submitAddProjectCloneFlow"
  | "submitNewProject"
  | "supportsThreadFind"
  | "useMetaForMod"
  | "visibleBrowseEntries"
>;

export function createPaletteKeyboard(ctx: PaletteKeyboardInput) {
  const {
    activeThreadKey,
    activeThreadReferenceCopyTarget,
    addProjectCloneFlow,
    autoHighlightsFirstRow,
    browsePath,
    browseTo,
    browseUp,
    canSubmitBrowsePath,
    copyActiveThreadReference,
    displayedGroups,
    handleAddProject,
    hasHighlightedBrowseItem,
    hasHighlightedNewProjectItem,
    highlightClearedRef,
    highlightedItemValue,
    isBrowsing,
    isCloneDestinationStep,
    isSubmenu,
    keybindings,
    newProjectFlow,
    pinnedCloneDirectoryName,
    popView,
    pushPaletteView,
    query,
    relativePathNeedsActiveProject,
    resolvedAddProjectPath,
    resultListRef,
    resultRows,
    setHighlightedItemValue,
    setOpen,
    setQuery,
    submitAddProjectCloneFlow,
    submitNewProject,
    supportsThreadFind,
    useMetaForMod,
    visibleBrowseEntries,
  } = ctx;
  function isPrimaryModifierPressed(event: KeyboardEvent<HTMLInputElement>): boolean {
    return useMetaForMod ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
  }
  function handleKeyDown(event: KeyboardEvent<HTMLInputElement>): void {
    if (event.key === "Enter" && (event.nativeEvent.isComposing || event.keyCode === 229)) {
      // Confirming an IME candidate must not submit a path or select a row.
      (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
      return;
    }

    const command = resolveShortcutCommand(event, keybindings, {
      platform: navigator.platform,
      context: { modelPickerOpen: false, editableFocus: true },
    });
    if (command === "thread.pin") {
      const highlightedItem = findHighlightedCommandPaletteItem(
        displayedGroups,
        highlightedItemValue ??
          (autoHighlightsFirstRow ? (resultRows.itemValues[0] ?? null) : null),
      );
      if (highlightedItem?.kind === "action" && highlightedItem.pin) {
        event.preventDefault();
        event.stopPropagation();
        highlightedItem.pin.toggle();
        return;
      }
    }
    // Global new-thread handlers ignore shortcuts while the palette is open.
    const imeBlocked =
      !event.metaKey && !event.ctrlKey && (event.nativeEvent.isComposing || event.keyCode === 229);
    const isJump = threadJumpIndexFromCommand(command ?? "") !== null;
    const isNewThread =
      !imeBlocked &&
      (command === "chat.new" ||
        command === "chat.newLocal" ||
        command === "chat.newWithoutProject");
    const matchingItem =
      isJump || isNewThread
        ? displayedGroups
            .flatMap((group) => group.items)
            .find((item) => item.shortcutCommand === command)
        : undefined;
    if (isJump || matchingItem) {
      (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
      event.preventDefault();
      event.stopPropagation();
      if (matchingItem) {
        executeItem(matchingItem);
      }
      return;
    }
    if (command === "thread.copyReference") {
      event.preventDefault();
      event.stopPropagation();
      if (activeThreadReferenceCopyTarget === null) return;
      setOpen(false);
      void copyActiveThreadReference();
      return;
    }
    // ChatView ignores shortcuts while the palette is open, so intercept find here.
    if (command === "chat.find" && activeThreadKey !== null && !imeBlocked) {
      event.preventDefault();
      event.stopPropagation();
      setOpen(false);
      if (supportsThreadFind) openThreadFind(activeThreadKey);
      else
        toastManager.add({
          id: "thread-find-unavailable",
          title: webT("palette.findUnavailable"),
          description: webT("palette.findUpdateServer"),
        });
      return;
    }

    if (addProjectCloneFlow?.step === "repository" && event.key === "Enter") {
      event.preventDefault();
      void submitAddProjectCloneFlow();
      return;
    }

    if (
      newProjectFlow !== null &&
      event.key === "Enter" &&
      (!hasHighlightedNewProjectItem || isPrimaryModifierPressed(event)) &&
      // Enter that confirms an IME composition is part of typing the name.
      !event.nativeEvent.isComposing &&
      event.keyCode !== 229
    ) {
      // Base UI would otherwise also click the highlighted row.
      (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
      event.preventDefault();
      void submitNewProject();
      return;
    }

    const shouldSubmitBrowsePath =
      canSubmitBrowsePath &&
      event.key === "Enter" &&
      (!hasHighlightedBrowseItem || isPrimaryModifierPressed(event));

    if (shouldSubmitBrowsePath) {
      event.preventDefault();
      if (isCloneDestinationStep) {
        void submitAddProjectCloneFlow(resolvedAddProjectPath);
      } else {
        void handleAddProject(resolvedAddProjectPath);
      }
      return;
    }

    if (event.ctrlKey || event.shiftKey || event.altKey || event.metaKey) return;

    if (
      event.key === "Backspace" &&
      query === "" &&
      isSubmenu &&
      !event.repeat &&
      !event.nativeEvent.isComposing &&
      event.keyCode !== 229
    ) {
      event.preventDefault();
      popView();
      return;
    }

    if (event.key === "Tab" && isBrowsing && !relativePathNeedsActiveProject) {
      if (event.nativeEvent.isComposing || event.keyCode === 229) return;
      (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
      event.preventDefault();
      if (highlightedItemValue === "browse:up") {
        void browseUp();
        return;
      }
      const highlightedEntry = visibleBrowseEntries.find(
        (entry) => `browse:${entry.fullPath}` === highlightedItemValue,
      );
      const completion = highlightedEntry
        ? { name: highlightedEntry.name, isComplete: true }
        : getFilesystemBrowseTabCompletion(visibleBrowseEntries, browsePath.filterQuery);
      if (completion?.isComplete) {
        void browseTo(completion.name);
      } else if (completion && !pinnedCloneDirectoryName) {
        setHighlightedItemValue(null);
        setQuery(`${browsePath.directoryPath}${completion.name}`);
      }
      return;
    }

    const firstItemValue = autoHighlightsFirstRow ? resultRows.itemValues[0] : undefined;
    if (
      event.key === "ArrowDown" &&
      highlightClearedRef.current &&
      firstItemValue &&
      !isImeComposingEvent(event)
    ) {
      (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
      event.preventDefault();
      highlightClearedRef.current = false;
      setHighlightedItemValue(firstItemValue);
      scrollCommandPaletteRowIntoView(
        resultListRef.current,
        resultRows.rowIndexByItemIndex[0] ?? 0,
        true,
      );
      return;
    }

    // Virtualization may unmount the highlighted row; handle Enter directly instead of Base UI's click.
    if (event.key === "Enter" && !isImeComposingEvent(event)) {
      const highlightedItem = findHighlightedCommandPaletteItem(
        displayedGroups,
        highlightedItemValue ?? firstItemValue ?? null,
      );
      if (highlightedItem) {
        (event as typeof event & { preventBaseUIHandler?: () => void }).preventBaseUIHandler?.();
        event.preventDefault();
        event.stopPropagation();
        executeItem(highlightedItem);
      }
    }
  }
  function executeItem(item: CommandPaletteActionItem | CommandPaletteSubmenuItem): void {
    if (item.disabled) {
      return;
    }

    if (item.kind === "submenu") {
      pushPaletteView(item);
      return;
    }

    if (!item.keepOpen) {
      setOpen(false);
    }

    void item.run().catch((error: unknown) => {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: webT("palette.runFailed"),
          description: error instanceof Error ? error.message : webT("palette.unexpectedError"),
        }),
      );
    });
  }
  return { executeItem, handleKeyDown };
}

export type PaletteKeyboardBag = ReturnType<typeof createPaletteKeyboard>;
