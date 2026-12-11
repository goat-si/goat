// @vitest-environment jsdom
import type { KeyboardEvent as ReactKeyboardEvent } from "react";
import { describe, expect, it, vi } from "vitest";
import { createPaletteKeyboard } from "./paletteKeyboard.tsx";

function makeKeyboardHarness() {
  const highlightClearedRef = { current: true };
  const setHighlightedItemValue = vi.fn();
  const keyboard = createPaletteKeyboard({
    addProjectCloneFlow: null,
    autoHighlightsFirstRow: true,
    browsePath: { directoryPath: "", filterQuery: "" },
    browseTo: vi.fn(async () => {}),
    browseUp: vi.fn(async () => {}),
    canSubmitBrowsePath: false,
    displayedGroups: [],
    handleAddProject: vi.fn(async () => {}),
    hasHighlightedBrowseItem: false,
    hasHighlightedNewProjectItem: false,
    highlightClearedRef,
    highlightedItemValue: null,
    isBrowsing: false,
    isCloneDestinationStep: false,
    isSubmenu: false,
    newProjectFlow: null,
    pinnedCloneDirectoryName: null,
    popView: vi.fn(),
    pushPaletteView: vi.fn(),
    query: "",
    relativePathNeedsActiveProject: false,
    resolvedAddProjectPath: "",
    resultListRef: { current: null },
    resultRows: {
      itemValues: ["item:first"],
      rowIndexByItemIndex: [0],
      rows: [],
      totalHeight: 0,
    } as never,
    setHighlightedItemValue,
    setOpen: vi.fn(),
    setQuery: vi.fn(),
    submitAddProjectCloneFlow: vi.fn(async () => {}),
    submitNewProject: vi.fn(async () => {}),
    activeThreadKey: null,
    keybindings: [],
    supportsThreadFind: false,
  } as never);
  return { keyboard, highlightClearedRef, setHighlightedItemValue };
}

function makeArrowDownEvent(opts: { isComposing: boolean; keyCode: number }): ReactKeyboardEvent<HTMLInputElement> {
  return {
    key: "ArrowDown",
    keyCode: opts.keyCode,
    ctrlKey: false,
    shiftKey: false,
    altKey: false,
    metaKey: false,
    repeat: false,
    isComposing: opts.isComposing,
    nativeEvent: { isComposing: opts.isComposing, keyCode: opts.keyCode },
    preventDefault: vi.fn(),
    stopPropagation: vi.fn(),
  } as unknown as ReactKeyboardEvent<HTMLInputElement>;
}

describe("paletteKeyboard ArrowDown IME guard (PR-027)", () => {
  it("ignores ArrowDown highlight recovery when keyCode is 229 even if nativeEvent.isComposing is false", () => {
    const { keyboard, highlightClearedRef, setHighlightedItemValue } = makeKeyboardHarness();
    const imeEvent = makeArrowDownEvent({ isComposing: false, keyCode: 229 });

    keyboard.handleKeyDown(imeEvent);

    expect(setHighlightedItemValue).not.toHaveBeenCalled();
    expect(highlightClearedRef.current).toBe(true);
    expect(imeEvent.preventDefault).not.toHaveBeenCalled();

    // Plain ArrowDown recovers the first highlighted row as expected.
    const plainEvent = makeArrowDownEvent({ isComposing: false, keyCode: 40 });
    keyboard.handleKeyDown(plainEvent);
    expect(setHighlightedItemValue).toHaveBeenCalledWith("item:first");
    expect(highlightClearedRef.current).toBe(false);
    expect(plainEvent.preventDefault).toHaveBeenCalledTimes(1);
  });
});
