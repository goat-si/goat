// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import {
  handlePreviewFindShortcut,
  hasActiveBrowserPreview,
  isPreviewFindShortcut,
  type DailyShortcutContext,
  type ShortcutKeyEventLike,
} from "./shortcuts.ts";
import type { DispatchableKeyboardEvent } from "./v1ShortcutsDispatch.ts";

const macCtx = (patch: Partial<DailyShortcutContext> = {}): DailyShortcutContext => ({
  platform: "MacIntel",
  inTerminal: false,
  inEditable: false,
  inNonComposerInput: false,
  inContentEditable: false,
  inSideChat: false,
  inKeybindingCapture: false,
  hasOverlay: false,
  canStopTurn: false,
  ...patch,
});

const keyEvent = (key: string, patch: Partial<ShortcutKeyEventLike> = {}): ShortcutKeyEventLike => ({
  key,
  metaKey: false,
  ctrlKey: false,
  altKey: false,
  shiftKey: false,
  ...patch,
});

const dispatchableEvent = (
  key: string,
  patch: Partial<ShortcutKeyEventLike> = {},
): DispatchableKeyboardEvent & { readonly prevented: () => boolean } => {
  let defaultPrevented = patch.defaultPrevented ?? false;
  return {
    ...keyEvent(key, patch),
    get defaultPrevented() {
      return defaultPrevented;
    },
    preventDefault() {
      defaultPrevented = true;
    },
    prevented: () => defaultPrevented,
  };
};

describe("browser preview find shortcut", () => {
  it("dispatches browser preview find on Mod+F only when a preview tab is active and unguarded", () => {
    const dispatched: string[] = [];
    const dispatch = (action: "find") => {
      dispatched.push(action);
    };

    // Active preview tab + Cmd+F on macOS -> dispatches "find" and prevents default.
    const macFind = dispatchableEvent("f", { metaKey: true, code: "KeyF" });
    expect(
      handlePreviewFindShortcut(macFind, {
        platform: "MacIntel",
        hasActivePreview: true,
        doc: null,
        dispatch,
      }),
    ).toBe(true);
    expect(macFind.prevented()).toBe(true);
    expect(dispatched).toEqual(["find"]);

    // Active preview tab + Ctrl+F on Linux -> dispatches "find".
    const linuxFind = dispatchableEvent("f", { ctrlKey: true, code: "KeyF" });
    expect(
      handlePreviewFindShortcut(linuxFind, {
        platform: "Linux x86_64",
        hasActivePreview: true,
        doc: null,
        dispatch,
      }),
    ).toBe(true);
    expect(linuxFind.prevented()).toBe(true);
    expect(dispatched).toEqual(["find", "find"]);

    // No active preview tab -> does NOT hijack browser find.
    const noPreview = dispatchableEvent("f", { metaKey: true, code: "KeyF" });
    expect(
      handlePreviewFindShortcut(noPreview, {
        platform: "MacIntel",
        hasActivePreview: false,
        doc: null,
        dispatch,
      }),
    ).toBe(false);
    expect(noPreview.prevented()).toBe(false);

    // Guards: IME composition, overlay/modal, terminal, shift/alt, defaultPrevented.
    expect(
      isPreviewFindShortcut(keyEvent("f", { metaKey: true, isComposing: true }), {
        ...macCtx(),
        hasActivePreview: true,
      }),
    ).toBe(false);
    expect(
      isPreviewFindShortcut(keyEvent("f", { metaKey: true }), {
        ...macCtx({ hasOverlay: true }),
        hasActivePreview: true,
      }),
    ).toBe(false);
    expect(
      isPreviewFindShortcut(keyEvent("f", { metaKey: true }), {
        ...macCtx({ inTerminal: true }),
        hasActivePreview: true,
      }),
    ).toBe(false);
    expect(
      isPreviewFindShortcut(keyEvent("f", { metaKey: true, shiftKey: true }), {
        ...macCtx(),
        hasActivePreview: true,
      }),
    ).toBe(false);

    // DOM detection ignores hidden preview views and recognizes visible loaded tabs.
    const makeDoc = (elements: Array<{ hidden?: boolean; insideHidden?: boolean }>) =>
      ({
        querySelectorAll: () =>
          elements.map((el) => ({
            hasAttribute: (attr: string) => attr === "hidden" && Boolean(el.hidden),
            closest: (sel: string) => (sel === "[hidden]" && el.insideHidden ? {} : null),
          })),
      }) as unknown as Document;

    expect(hasActiveBrowserPreview(makeDoc([]))).toBe(false);
    expect(hasActiveBrowserPreview(makeDoc([{ hidden: true }]))).toBe(false);
    expect(hasActiveBrowserPreview(makeDoc([{ insideHidden: true }]))).toBe(false);
    expect(hasActiveBrowserPreview(makeDoc([{}]))).toBe(true);
  });
});
