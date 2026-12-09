// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import {
  __resetKeybindingsForTests,
  upsertLocalKeybindingRule,
} from "./keybindingsStore.ts";
import { bindUiHistory } from "../../../ui-state/history.ts";
import {
  readDomShortcutContext,
  resolveDailyShortcut,
  type DailyShortcutContext,
  type ShortcutKeyEventLike,
} from "../../../ui-state/shortcuts.ts";
import { DEFAULT_UI, UiStore } from "../../../ui-state/uiState.ts";
import {
  dispatchDailyShortcut,
  dispatchForwardedCommand,
  liveDailyShortcutLookup,
  type DispatchableKeyboardEvent,
} from "../../../ui-state/v1ShortcutsDispatch.ts";

function makeEvent(
  key: string,
  patch: Partial<ShortcutKeyEventLike> = {},
): DispatchableKeyboardEvent & { readonly prevented: () => boolean } {
  let prevented = false;
  return {
    key,
    metaKey: false,
    ctrlKey: false,
    altKey: false,
    shiftKey: false,
    ...patch,
    preventDefault() {
      prevented = true;
    },
    prevented: () => prevented,
  };
}

function makeDeps(overrides: Partial<Parameters<typeof dispatchDailyShortcut>[1]> = {}) {
  return {
    state: {
      ui: { ...DEFAULT_UI, mode: "threads" as const, threadId: "t1" },
      rows: [],
      main: null,
      bot: null,
      cards: {},
      projects: [],
    },
    client: { command: vi.fn(async () => ({ ok: true as const, value: undefined })) } as never,
    setUi: vi.fn(),
    toggleSidebar: vi.fn(),
    toggleShortcutsHelp: vi.fn(),
    lookup: liveDailyShortcutLookup,
    doc: document,
    platform: "MacIntel",
    confirmDialogActive: false,
    ...overrides,
  };
}

const ctxOf = (patch: Partial<DailyShortcutContext> = {}): DailyShortcutContext => ({
  platform: "MacIntel",
  inTerminal: false,
  inEditable: false,
  inNonComposerInput: false,
  inContentEditable: false,
  inSideChat: false,
  inBrowserSurface: false,
  inKeybindingCapture: false,
  hasOverlay: false,
  canStopTurn: false,
  ...patch,
});

afterEach(() => {
  __resetKeybindingsForTests();
  localStorage.clear();
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("keyboard shortcuts alignment", () => {
  it("dispatches navigation.back and navigation.forward only within in-app history bounds and yields to browser surface", () => {
    window.history.replaceState(null, "");
    const store = new UiStore({ mode: "threads", threadId: "t1" }, null);
    const unbind = bindUiHistory(store);
    const backSpy = vi.spyOn(window.history, "back").mockImplementation(() => {});
    const forwardSpy = vi.spyOn(window.history, "forward").mockImplementation(() => {});

    // At history root: Mod+[ does nothing and must not preventDefault.
    const rootBack = makeEvent("[", { metaKey: true, code: "BracketLeft" });
    expect(dispatchDailyShortcut(rootBack, makeDeps())).toBe(false);
    expect(rootBack.prevented()).toBe(false);
    expect(backSpy).not.toHaveBeenCalled();

    const firstState = window.history.state;
    store.set({ threadId: "t2" });
    // Now back is available; forward is still unavailable.
    const backEvt = makeEvent("[", { metaKey: true, code: "BracketLeft" });
    expect(dispatchDailyShortcut(backEvt, makeDeps())).toBe(true);
    expect(backEvt.prevented()).toBe(true);
    expect(backSpy).toHaveBeenCalledTimes(1);

    const noFwd = makeEvent("]", { metaKey: true, code: "BracketRight" });
    expect(dispatchDailyShortcut(noFwd, makeDeps())).toBe(false);
    expect(noFwd.prevented()).toBe(false);
    expect(forwardSpy).not.toHaveBeenCalled();

    // After popping back, forward becomes available.
    window.dispatchEvent(new PopStateEvent("popstate", { state: firstState }));
    const fwdEvt = makeEvent("]", { metaKey: true, code: "BracketRight" });
    expect(dispatchDailyShortcut(fwdEvt, makeDeps())).toBe(true);
    expect(fwdEvt.prevented()).toBe(true);
    expect(forwardSpy).toHaveBeenCalledTimes(1);

    // Focused browser surface yields Mod+[ / Mod+], while non-browser right panel (Files/Diff) keeps it.
    const browserTab = document.createElement("div");
    browserTab.setAttribute("data-goat2-browser-tab", "tab-1");
    const browserBtn = document.createElement("button");
    browserTab.appendChild(browserBtn);
    document.body.appendChild(browserTab);
    const browserFwd = makeEvent("]", { metaKey: true, code: "BracketRight", target: browserBtn });
    expect(dispatchDailyShortcut(browserFwd, makeDeps())).toBe(false);
    expect(browserFwd.prevented()).toBe(false);

    const filesPanel = document.createElement("div");
    filesPanel.setAttribute("data-preview-panel-mode", "files");
    const fileItem = document.createElement("button");
    filesPanel.appendChild(fileItem);
    document.body.appendChild(filesPanel);
    const filesFwd = makeEvent("]", { metaKey: true, code: "BracketRight", target: fileItem });
    expect(dispatchDailyShortcut(filesFwd, makeDeps())).toBe(true);
    expect(filesFwd.prevented()).toBe(true);

    unbind();
  });

  it("honors custom rebinds and unassigns for settings.open and usage.open with overlay guard", () => {
    // Default Cmd+, opens settings, blocked behind an overlay.
    expect(
      resolveDailyShortcut(
        makeEvent(",", { metaKey: true, code: "Comma" }),
        ctxOf({ hasOverlay: true }),
        liveDailyShortcutLookup,
      ),
    ).toBeNull();
    expect(
      resolveDailyShortcut(
        makeEvent(",", { metaKey: true, code: "Comma" }),
        ctxOf(),
        liveDailyShortcutLookup,
      ),
    ).toEqual({ type: "open_settings" });

    // Unassigning settings.open and usage.open stops the default chords from firing.
    upsertLocalKeybindingRule({
      command: "settings.open",
      key: "mod+,",
      when: "false",
      replace: { command: "settings.open", key: "mod+,", when: "!terminalFocus" },
    });
    upsertLocalKeybindingRule({
      command: "usage.open",
      key: "mod+u",
      when: "false",
      replace: { command: "usage.open", key: "mod+u", when: "!terminalFocus" },
    });
    expect(
      resolveDailyShortcut(
        makeEvent(",", { metaKey: true, code: "Comma" }),
        ctxOf(),
        liveDailyShortcutLookup,
      ),
    ).toBeNull();
    expect(
      resolveDailyShortcut(
        makeEvent("u", { metaKey: true, code: "KeyU" }),
        ctxOf(),
        liveDailyShortcutLookup,
      ),
    ).toBeNull();

    // Forwarded desktop menu action still opens settings by command name.
    const deps = makeDeps();
    expect(dispatchForwardedCommand("settings.open", deps)).toBe(true);
    expect(deps.setUi).toHaveBeenCalledWith(expect.objectContaining({ mode: "settings" }));
  });

  it("toggles shortcuts.help on Mod+Shift+/ and closes only when the cheatsheet itself is the open overlay", () => {
    const deps = makeDeps();
    const openEvt = makeEvent("?", { metaKey: true, shiftKey: true, code: "Slash" });
    expect(dispatchDailyShortcut(openEvt, deps)).toBe(true);
    expect(openEvt.prevented()).toBe(true);
    expect(deps.toggleShortcutsHelp).toHaveBeenCalledTimes(1);

    // Mount cheatsheet dialog -> Mod+Shift+/ still toggles it closed, while other shortcuts stay blocked.
    const cheatsheet = document.createElement("div");
    cheatsheet.setAttribute("role", "dialog");
    cheatsheet.setAttribute("data-shortcuts-cheatsheet", "");
    document.body.appendChild(cheatsheet);
    const closeEvt = makeEvent("?", { metaKey: true, shiftKey: true, code: "Slash" });
    expect(dispatchDailyShortcut(closeEvt, deps)).toBe(true);
    expect(deps.toggleShortcutsHelp).toHaveBeenCalledTimes(2);
    expect(dispatchDailyShortcut(makeEvent(",", { metaKey: true, code: "Comma" }), deps)).toBe(false);

    // Mount another modal dialog -> Mod+Shift+/ is blocked.
    const otherDialog = document.createElement("div");
    otherDialog.setAttribute("role", "dialog");
    document.body.appendChild(otherDialog);
    expect(dispatchDailyShortcut(makeEvent("?", { metaKey: true, shiftKey: true, code: "Slash" }), deps)).toBe(false);
    expect(deps.toggleShortcutsHelp).toHaveBeenCalledTimes(2);
    otherDialog.remove();
    cheatsheet.remove();

    // Forwarded desktop menu action triggers cheatsheet toggle.
    expect(dispatchForwardedCommand("shortcuts.help", deps)).toBe(true);
    expect(deps.toggleShortcutsHelp).toHaveBeenCalledTimes(3);
  });

  it("wires custom thread.stop bindings with the same guards as Escape", () => {
    upsertLocalKeybindingRule({
      command: "thread.stop",
      key: "mod+.",
      when: "!terminalFocus",
    });
    const chord = makeEvent(".", { metaKey: true, code: "Period" });
    expect(resolveDailyShortcut(chord, ctxOf({ canStopTurn: true }), liveDailyShortcutLookup)).toEqual({
      type: "stop_turn",
    });
    expect(resolveDailyShortcut(chord, ctxOf({ canStopTurn: false }), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(chord, ctxOf({ canStopTurn: true, hasOverlay: true }), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(chord, ctxOf({ canStopTurn: true, inTerminal: true }), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(chord, ctxOf({ canStopTurn: true, inSideChat: true }), liveDailyShortcutLookup)).toBeNull();
    expect(
      resolveDailyShortcut(chord, ctxOf({ canStopTurn: true, inNonComposerInput: true }), liveDailyShortcutLookup),
    ).toBeNull();
  });

  it("yields Windows/Linux Ctrl+B, Ctrl+O, and Ctrl+\\ inside terminal while preserving macOS Cmd chords", () => {
    for (const platform of ["Linux x86_64", "Win32"]) {
      const termCtx = ctxOf({ platform, inTerminal: true });
      expect(resolveDailyShortcut(makeEvent("b", { ctrlKey: true, code: "KeyB" }), termCtx, liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(makeEvent("o", { ctrlKey: true, code: "KeyO" }), termCtx, liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(makeEvent("\\", { ctrlKey: true, code: "Backslash" }), termCtx, liveDailyShortcutLookup)).toBeNull();
    }
    const macTerm = ctxOf({ platform: "MacIntel", inTerminal: true });
    expect(resolveDailyShortcut(makeEvent("b", { metaKey: true, code: "KeyB" }), macTerm, liveDailyShortcutLookup)).toEqual({
      type: "toggle_sidebar",
    });
    expect(resolveDailyShortcut(makeEvent("o", { metaKey: true, code: "KeyO" }), macTerm, liveDailyShortcutLookup)).toEqual({
      type: "open_favorite_editor",
    });
    expect(resolveDailyShortcut(makeEvent("\\", { metaKey: true, code: "Backslash" }), macTerm, liveDailyShortcutLookup)).toEqual({
      type: "toggle_right_panel",
    });
  });

  it("never hijacks macOS Ctrl+F/B/P/N/A/E/K Emacs editing chords", () => {
    for (const letter of ["f", "b", "p", "n", "a", "e", "k"]) {
      const evt = makeEvent(letter, { ctrlKey: true, code: `Key${letter.toUpperCase()}` });
      expect(resolveDailyShortcut(evt, ctxOf({ inEditable: true }), liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(evt, ctxOf({ inEditable: false }), liveDailyShortcutLookup)).toBeNull();
    }
  });

  it("classifies cheatsheet dialog separately from other overlays in readDomShortcutContext", () => {
    const cheatsheet = document.createElement("div");
    cheatsheet.setAttribute("role", "dialog");
    cheatsheet.setAttribute("data-shortcuts-cheatsheet", "");
    document.body.appendChild(cheatsheet);
    const ctx = readDomShortcutContext(
      { target: document.body },
      { confirmDialogActive: false, canStopTurn: false, doc: document },
    );
    expect(ctx.shortcutsHelpOpen).toBe(true);
    expect(ctx.hasOtherOverlay).toBe(false);
    expect(ctx.hasOverlay).toBe(true);
  });

  it("executes native menu open-settings and open-shortcuts-help unconditionally even in focused terminal or over overlays, while keeping forwarded chords guarded", () => {
    // 1. Focused xterm terminal blocks keyboard-forwarded settings.open / shortcuts.help,
    //    but explicit native menu clicks (open-settings / open-shortcuts-help) still run.
    const term = document.createElement("div");
    term.className = "xterm";
    const termInput = document.createElement("textarea");
    term.appendChild(termInput);
    document.body.appendChild(term);
    termInput.focus();

    const patches: Array<unknown> = [];
    let helpToggles = 0;
    let helpCloses = 0;
    const deps = {
      state: { ui: { ...DEFAULT_UI }, rows: [], main: null, bot: null, cards: {}, projects: [] },
      client: { command: vi.fn() },
      setUi: (patch: unknown) => patches.push(patch),
      toggleSidebar: vi.fn(),
      toggleShortcutsHelp: () => {
        helpToggles += 1;
      },
      closeShortcutsHelp: () => {
        helpCloses += 1;
      },
      doc: document,
    };

    expect(dispatchForwardedCommand("settings.open", deps)).toBe(false);
    expect(dispatchForwardedCommand("shortcuts.help", deps)).toBe(false);
    expect(patches).toHaveLength(0);
    expect(helpToggles).toBe(0);

    expect(dispatchForwardedCommand("open-settings", deps)).toBe(true);
    expect(helpCloses).toBe(1);
    expect(patches).toEqual([{ mode: "settings", settingsPath: "/settings/general", settingsSearch: {} }]);

    expect(dispatchForwardedCommand("open-shortcuts-help", deps)).toBe(true);
    expect(helpToggles).toBe(1);

    // 2. Another open dialog overlay also blocks forwarded chords, but native menu clicks still run.
    document.body.innerHTML = "";
    const otherDialog = document.createElement("div");
    otherDialog.setAttribute("role", "dialog");
    document.body.appendChild(otherDialog);

    expect(dispatchForwardedCommand("settings.open", deps)).toBe(false);
    expect(dispatchForwardedCommand("shortcuts.help", deps)).toBe(false);
    expect(dispatchForwardedCommand("open-settings", deps)).toBe(true);
    expect(dispatchForwardedCommand("open-shortcuts-help", deps)).toBe(true);
    expect(helpCloses).toBe(2);
    expect(helpToggles).toBe(2);
    expect(patches).toHaveLength(2);
  });
});
