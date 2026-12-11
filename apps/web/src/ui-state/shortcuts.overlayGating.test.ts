// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import {
  readDomShortcutContext,
  resolveDailyShortcut,
  type DailyShortcutContext,
  type ShortcutKeyEventLike,
} from "./shortcuts.ts";
import { liveDailyShortcutLookup } from "./v1ShortcutsDispatch.ts";

function macCtx(overrides: Partial<DailyShortcutContext> = {}): DailyShortcutContext {
  return {
    platform: "MacIntel",
    inTerminal: false,
    inEditable: false,
    inNonComposerInput: false,
    inContentEditable: false,
    inSideChat: false,
    inBrowserSurface: false,
    inKeybindingCapture: false,
    hasOverlay: false,
    inExpandedCombobox: false,
    canStopTurn: false,
    ...overrides,
  };
}

function keyEvent(key: string, overrides: Partial<ShortcutKeyEventLike> = {}): ShortcutKeyEventLike {
  return {
    key,
    code: "",
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    repeat: false,
    defaultPrevented: false,
    isComposing: false,
    keyCode: 0,
    ...overrides,
  };
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("global panel and palette shortcut overlay gating", () => {
  it("gates Cmd+B, Cmd+D, Cmd+\\, Cmd+Alt+B, and Cmd+K behind ctx.hasOverlay", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, code: "KeyB" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("d", { metaKey: true, code: "KeyD" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("\\", { metaKey: true, code: "Backslash" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, altKey: true, code: "KeyB" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
    }

    // Command Palette itself (with no other overlay open) toggles closed on Cmd+K.
    expect(
      resolveDailyShortcut(
        keyEvent("k", { metaKey: true, code: "KeyK" }),
        macCtx({ hasOverlay: true, commandPaletteOpen: true, hasOtherOverlay: false }),
      ),
    ).toEqual({ type: "open_command_palette" });

    expect(
      resolveDailyShortcut(
        keyEvent("k", { metaKey: true, code: "KeyK" }),
        macCtx({ hasOverlay: true, commandPaletteOpen: true, hasOtherOverlay: true }),
      ),
    ).toBeNull();
  });

  it("blocks Cmd+K when another overlay coexists with or nests inside the Command Palette", () => {
    const read = () =>
      readDomShortcutContext(
        { target: document.body },
        { confirmDialogActive: false, canStopTurn: false, platform: "MacIntel", doc: document },
      );

    // Unobstructed palette alone allows Cmd+K to toggle itself closed.
    document.body.innerHTML = `<div role="dialog" data-command-palette="true" data-slot="command-dialog-popup"></div>`;
    const paletteOnly = read();
    expect(paletteOnly.commandPaletteOpen).toBe(true);
    expect(paletteOnly.hasOtherOverlay).toBe(false);
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), paletteOnly, liveDailyShortcutLookup)).toEqual({
      type: "open_command_palette",
    });

    // Model picker or shortcuts help open alongside palette must block Cmd+K.
    for (const extra of [
      `<div role="dialog" data-model-panel="true"></div>`,
      `<div role="dialog" data-shortcuts-cheatsheet="true"></div>`,
    ]) {
      document.body.innerHTML = `<div role="dialog" data-command-palette="true" data-slot="command-dialog-popup"></div>${extra}`;
      const ctx = read();
      expect(ctx.commandPaletteOpen).toBe(true);
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), ctx, liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), ctx)).toBeNull();
    }

    // A nested overlay (menu or alertdialog) mounted inside the palette counts as hasOtherOverlay and blocks Cmd+K.
    for (const nested of [
      `<div role="menu">Nested menu</div>`,
      `<div role="alertdialog" aria-modal="true">Nested confirm</div>`,
    ]) {
      document.body.innerHTML = `<div role="dialog" data-command-palette="true" data-slot="command-dialog-popup">${nested}</div>`;
      const ctx = read();
      expect(ctx.commandPaletteOpen).toBe(true);
      expect(ctx.hasOtherOverlay).toBe(true);
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), ctx, liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), ctx)).toBeNull();
    }
  });
});
