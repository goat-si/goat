import { describe, expect, it } from "vitest";
import { readDomShortcutContext, resolveDailyShortcut, visibleSidebarThreadIds, type DailyShortcutContext, type DailyShortcutLookup, type ShortcutKeyEventLike } from "./shortcuts.ts";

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

describe("daily keyboard shortcuts", () => {
  it("resolves Cmd+B, Cmd+N, Cmd+1..9, Cmd+D, Cmd+\\, Cmd+Alt+B, and Cmd+W on macOS", () => {
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), macCtx())).toEqual({ type: "toggle_sidebar" });
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true }), macCtx())).toEqual({ type: "new_thread" });
    expect(resolveDailyShortcut(keyEvent("1", { metaKey: true, code: "Digit1" }), macCtx())).toEqual({ type: "jump_slot", index: 0 });
    expect(resolveDailyShortcut(keyEvent("9", { metaKey: true, code: "Digit9" }), macCtx())).toEqual({ type: "jump_slot", index: 8 });
    expect(resolveDailyShortcut(keyEvent("d", { metaKey: true }), macCtx())).toEqual({ type: "toggle_diff" });
    expect(resolveDailyShortcut(keyEvent("\\", { metaKey: true, code: "Backslash" }), macCtx())).toEqual({ type: "toggle_right_panel" });
    expect(resolveDailyShortcut(keyEvent("∫", { metaKey: true, altKey: true, code: "KeyB" }), macCtx())).toEqual({ type: "toggle_right_panel" });
    expect(resolveDailyShortcut(keyEvent("w", { metaKey: true }), macCtx())).toEqual({ type: "close_active" });
  });

  it("does not clobber macOS Ctrl+B/D/N/W readline text editing bindings", () => {
    for (const k of ["b", "d", "n", "w"]) {
      expect(resolveDailyShortcut(keyEvent(k, { ctrlKey: true }), macCtx({ inEditable: true }))).toBeNull();
    }
    // On Linux/Windows, Ctrl is the mod key.
    expect(resolveDailyShortcut(keyEvent("b", { ctrlKey: true }), macCtx({ platform: "Linux x86_64" }))).toEqual({ type: "toggle_sidebar" });
    expect(resolveDailyShortcut(keyEvent("n", { ctrlKey: true }), macCtx({ platform: "Win32" }))).toEqual({ type: "new_thread" });
  });

  it("blocks all shortcuts during IME composition, repeat, defaultPrevented, or keybinding capture", () => {
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, isComposing: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, keyCode: 229 }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, repeat: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, defaultPrevented: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), macCtx({ inKeybindingCapture: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape", { isComposing: true }), macCtx({ canStopTurn: true }))).toBeNull();
  });

  it("guards Escape stop_turn when no turn is running, a modal/popover is open, or focus is in terminal/search input", () => {
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true }))).toEqual({ type: "stop_turn" });
    // Allowed from main composer textarea (inEditable=true, inNonComposerInput=false).
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true, inEditable: true, inNonComposerInput: false }))).toEqual({ type: "stop_turn" });
    // Blocked when not running, modal/popover open, terminal focused, side-chat focused, search/rename input focused, or modifier held.
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: false }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true, hasOverlay: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true, inTerminal: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true, inSideChat: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true, inEditable: true, inNonComposerInput: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape", { shiftKey: true }), macCtx({ canStopTurn: true }))).toBeNull();
  });

  it("blocks Cmd+N, Cmd+W, and Cmd+1..9 while a modal or confirm dialog overlay is open", () => {
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true }), macCtx({ hasOverlay: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("w", { metaKey: true }), macCtx({ hasOverlay: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("1", { metaKey: true, code: "Digit1" }), macCtx({ hasOverlay: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("5", { metaKey: true, code: "Digit5" }), macCtx({ hasOverlay: true }))).toBeNull();
  });

  it("leaves terminal-owned shortcuts (Cmd+N, Cmd+D, Cmd+W) alone when terminal has focus, and Cmd+B in contentEditable", () => {
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true }), macCtx({ inTerminal: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("d", { metaKey: true }), macCtx({ inTerminal: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("w", { metaKey: true }), macCtx({ inTerminal: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), macCtx({ inTerminal: true }))).toEqual({ type: "toggle_sidebar" });
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), macCtx({ inContentEditable: true }))).toBeNull();
  });

  it("resolves Cmd+K / Ctrl+K globally for Command Palette without touching Cmd+F or macOS Ctrl+K", () => {
    // macOS Cmd+K works everywhere: normal focus, composer, inputs, terminal, and while overlay is open (toggle).
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), macCtx())).toEqual({
      type: "open_command_palette",
    });
    expect(
      resolveDailyShortcut(
        keyEvent("k", { metaKey: true }),
        macCtx({ inEditable: true, inContentEditable: true, inNonComposerInput: false }),
      ),
    ).toEqual({ type: "open_command_palette" });
    expect(
      resolveDailyShortcut(
        keyEvent("k", { metaKey: true }),
        macCtx({ inEditable: true, inNonComposerInput: true }),
      ),
    ).toEqual({ type: "open_command_palette" });
    expect(
      resolveDailyShortcut(keyEvent("k", { metaKey: true }), macCtx({ inTerminal: true })),
    ).toEqual({ type: "open_command_palette" });
    expect(
      resolveDailyShortcut(keyEvent("k", { metaKey: true }), macCtx({ hasOverlay: true })),
    ).toEqual({ type: "open_command_palette" });

    // Windows / Linux use Ctrl+K.
    expect(
      resolveDailyShortcut(keyEvent("k", { ctrlKey: true }), macCtx({ platform: "Linux x86_64" })),
    ).toEqual({ type: "open_command_palette" });
    expect(
      resolveDailyShortcut(keyEvent("k", { ctrlKey: true }), macCtx({ platform: "Win32" })),
    ).toEqual({ type: "open_command_palette" });

    // macOS Ctrl+K stays free for readline kill-to-end-of-line; Shift/Alt+Cmd+K do not match.
    expect(resolveDailyShortcut(keyEvent("k", { ctrlKey: true }), macCtx({ inEditable: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, shiftKey: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, altKey: true }), macCtx())).toBeNull();

    // IME / repeat / keybinding capture still block Cmd+K.
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, isComposing: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, repeat: true }), macCtx())).toBeNull();
    expect(
      resolveDailyShortcut(keyEvent("k", { metaKey: true }), macCtx({ inKeybindingCapture: true })),
    ).toBeNull();

    // Cmd+F / Ctrl+F remain completely untouched (owned by P5-U ThreadFindBar).
    expect(resolveDailyShortcut(keyEvent("f", { metaKey: true }), macCtx())).toBeNull();
    expect(
      resolveDailyShortcut(keyEvent("f", { ctrlKey: true }), macCtx({ platform: "Win32" })),
    ).toBeNull();
  });

  it("extracts visible sidebar thread IDs in display order while skipping pagination rows", () => {
    const fakeRows = [
      { getAttribute: () => "goat2-local::t1" },
      { getAttribute: () => "priority:more" },
      { getAttribute: () => "goat2-local::t2" },
      { getAttribute: () => "t3" },
      { getAttribute: () => "settled:more" },
    ];
    const ids = visibleSidebarThreadIds({
      querySelectorAll: () => fakeRows as unknown as NodeListOf<HTMLElement>,
    });
    expect(ids).toEqual(["t1", "t2", "t3"]);
  });

  it("classifies a TipTap contenteditable main composer as isMainComposer (allows Escape stop_turn, skips Cmd+B)", () => {
    const fakeComposerNode = {
      tagName: "DIV",
      isContentEditable: true,
      classList: { contains: (cls: string) => cls === "goat2-input" },
      closest: (selector: string) =>
        selector.includes("goat2-input") || selector.includes("data-goat2-composer-editor") || selector.includes("contenteditable")
          ? fakeComposerNode
          : null,
    } as unknown as HTMLElement;

    const fakeOtherEditable = {
      tagName: "DIV",
      isContentEditable: true,
      classList: { contains: () => false },
      closest: (selector: string) => (selector.includes("contenteditable") ? fakeOtherEditable : null),
    } as unknown as HTMLElement;

    const composerCtx = readDomShortcutContext(
      { target: fakeComposerNode },
      { confirmDialogActive: false, canStopTurn: true, platform: "MacIntel", doc: null },
    );
    expect(composerCtx.inEditable).toBe(true);
    expect(composerCtx.inContentEditable).toBe(true);
    expect(composerCtx.inNonComposerInput).toBe(false);
    expect(resolveDailyShortcut(keyEvent("Escape"), composerCtx)).toEqual({ type: "stop_turn" });
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), composerCtx)).toBeNull();

    const otherCtx = readDomShortcutContext(
      { target: fakeOtherEditable },
      { confirmDialogActive: false, canStopTurn: true, platform: "MacIntel", doc: null },
    );
    expect(otherCtx.inNonComposerInput).toBe(true);
    expect(resolveDailyShortcut(keyEvent("Escape"), otherCtx)).toBeNull();
  });
});

describe("daily keyboard shortcuts with resolved lookup", () => {
  const makeLookup = (
    bindings: Readonly<Record<string, string | null>>,
    defaultRightPanel = true,
  ): DailyShortcutLookup => ({
    resolveCommand: (event, context) => {
      const mod = /mac/i.test(context.platform) ? event.metaKey && !event.ctrlKey : event.ctrlKey && !event.metaKey;
      const parts = [
        ...(mod ? ["mod"] : []),
        ...(event.altKey ? ["alt"] : []),
        ...(event.shiftKey ? ["shift"] : []),
        event.key.toLowerCase(),
      ].join("+");
      return bindings[parts] ?? null;
    },
    isDefaultCommandBinding: (command) => command === "rightPanel.toggle" && defaultRightPanel,
  });

  it("dispatches rebound sidebar.toggle, chat.new, diff.toggle, rightPanel.toggle, rightPanel.close, and thread.jump.1..9", () => {
    const lookup = makeLookup(
      {
        "mod+shift+l": "sidebar.toggle",
        "mod+alt+n": "chat.new",
        "mod+shift+d": "diff.toggle",
        "mod+shift+r": "rightPanel.toggle",
        "mod+shift+w": "rightPanel.close",
        "mod+alt+1": "thread.jump.1",
      },
      false,
    );

    // Old defaults stop firing once rebound.
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, code: "KeyB" }), macCtx(), lookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, code: "KeyN" }), macCtx(), lookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("d", { metaKey: true, code: "KeyD" }), macCtx(), lookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("\\", { metaKey: true, code: "Backslash" }), macCtx(), lookup)).toBeNull();

    // New rebound chords fire immediately.
    expect(resolveDailyShortcut(keyEvent("l", { metaKey: true, shiftKey: true, code: "KeyL" }), macCtx(), lookup)).toEqual({ type: "toggle_sidebar" });
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, altKey: true, code: "KeyN" }), macCtx(), lookup)).toEqual({ type: "new_thread" });
    expect(resolveDailyShortcut(keyEvent("d", { metaKey: true, shiftKey: true, code: "KeyD" }), macCtx(), lookup)).toEqual({ type: "toggle_diff" });
    expect(resolveDailyShortcut(keyEvent("r", { metaKey: true, shiftKey: true, code: "KeyR" }), macCtx(), lookup)).toEqual({ type: "toggle_right_panel" });
    expect(resolveDailyShortcut(keyEvent("w", { metaKey: true, shiftKey: true, code: "KeyW" }), macCtx(), lookup)).toEqual({ type: "close_active" });
    expect(resolveDailyShortcut(keyEvent("1", { metaKey: true, altKey: true, code: "Digit1" }), macCtx(), lookup)).toEqual({ type: "jump_slot", index: 0 });

    // Rebound sidebar.toggle (not bare Cmd+B) still works inside contentEditable, while overlay/terminal guards hold.
    expect(resolveDailyShortcut(keyEvent("l", { metaKey: true, shiftKey: true, code: "KeyL" }), macCtx({ inContentEditable: true }), lookup)).toEqual({ type: "toggle_sidebar" });
    expect(resolveDailyShortcut(keyEvent("n", { metaKey: true, altKey: true, code: "KeyN" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("d", { metaKey: true, shiftKey: true, code: "KeyD" }), macCtx({ inTerminal: true }), lookup)).toBeNull();
  });

  it("keeps Cmd+\\ fallback only when rightPanel.toggle is unchanged and preserves Escape & data-keybinding-capture guards", () => {
    const unchangedLookup = makeLookup({ "mod+b": "sidebar.toggle" }, true);
    const unassignedLookup = makeLookup({}, false);

    expect(resolveDailyShortcut(keyEvent("\\", { metaKey: true, code: "Backslash" }), macCtx(), unchangedLookup)).toEqual({ type: "toggle_right_panel" });
    expect(resolveDailyShortcut(keyEvent("\\", { metaKey: true, code: "Backslash" }), macCtx(), unassignedLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, code: "KeyB" }), macCtx({ inKeybindingCapture: true }), unchangedLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape"), macCtx({ canStopTurn: true }), unchangedLookup)).toEqual({ type: "stop_turn" });
  });
});
