// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { copyThreadReferenceMarkdown } from "../surfaces.ts";
import type { BotRowData } from "../host/store.ts";
import { threadKey } from "../host/threadIdentity.ts";
import {
  readDomShortcutContext,
  resolveAdjacentThreadId,
  resolveDailyShortcut,
  visibleSidebarThreadIds,
  type DailyShortcutContext,
  type DailyShortcutLookup,
  type ShortcutKeyEventLike,
} from "./shortcuts.ts";
import { DEFAULT_UI, type UiState } from "./uiState.ts";
import {
  dispatchDailyShortcut,
  dispatchForwardedCommand,
  type DailyShortcutDispatchDeps,
  liveDailyShortcutLookup,
  requestToggleModelPicker,
  subscribeModelPickerToggle,
  type DispatchableKeyboardEvent,
} from "./v1ShortcutsDispatch.ts";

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
  it("resolves bot navigation and rename in an input", () => {
    const ctx = macCtx({ inEditable: true, inNonComposerInput: true });
    expect(resolveDailyShortcut(keyEvent("ArrowUp", { code: "ArrowUp", altKey: true }), ctx, liveDailyShortcutLookup)).toEqual({ type: "previous_bot" });
    expect(resolveDailyShortcut(keyEvent("ArrowDown", { code: "ArrowDown", altKey: true }), ctx, liveDailyShortcutLookup)).toEqual({ type: "next_bot" });
    expect(resolveDailyShortcut(keyEvent("®", { code: "KeyR", altKey: true }), ctx, liveDailyShortcutLookup)).toEqual({ type: "rename_thread" });
  });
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

  it("blocks plain IME composition, repeat, defaultPrevented, or keybinding capture", () => {
    expect(resolveDailyShortcut(keyEvent("Escape", { isComposing: true }), macCtx({ canStopTurn: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("Escape", { keyCode: 229 }), macCtx({ canStopTurn: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, repeat: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true, defaultPrevented: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("b", { metaKey: true }), macCtx({ inKeybindingCapture: true }))).toBeNull();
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
    const palette = { type: "open_command_palette" };
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, code: "KeyK" }), macCtx())).toEqual(palette);
    for (const focus of [
      { inEditable: true, inContentEditable: true, inNonComposerInput: false },
      { inEditable: true, inNonComposerInput: true },
      { inTerminal: true },
    ]) {
      expect(resolveDailyShortcut(keyEvent("k", { metaKey: true }), macCtx(focus))).toEqual(palette);
    }
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true }), macCtx({ hasOverlay: true }))).toBeNull();
    for (const platform of ["Linux x86_64", "Win32"]) {
      expect(resolveDailyShortcut(keyEvent("k", { ctrlKey: true }), macCtx({ platform }))).toEqual(palette);
    }

    // macOS Ctrl+K stays free for readline kill-to-end-of-line; Shift/Alt+Cmd+K do not match.
    expect(resolveDailyShortcut(keyEvent("k", { ctrlKey: true }), macCtx({ inEditable: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, shiftKey: true }), macCtx())).toBeNull();
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, altKey: true }), macCtx())).toBeNull();

    // Repeat / keybinding capture still block Cmd+K; Cmd/Ctrl chords pass through IME composition.
    expect(resolveDailyShortcut(keyEvent("k", { metaKey: true, isComposing: true }), macCtx())).toEqual({ type: "open_command_palette" });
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

  it("extracts visible sidebar thread IDs in display order while skipping pagination and shelf header rows", () => {
    const list = document.createElement("div");
    const rows = [
      "goat2-local:t1", "priority:more", "shelf:settled", "goat2-local:t2", "shelf:snoozed", "t3", "settled:more", "settled:less",
      "goat2-local:cloud:local:s", "peer:cloud:peer:s", "goat2-local:external-job:job",
    ];
    list.innerHTML = `<ul data-goat2-thread-list>${rows.map(id => `<li data-sidebar-row="${id}"></li>`).join("")}</ul>`;
    expect(visibleSidebarThreadIds(list)).toEqual(["t1", "t2", "t3", "cloud:local:s", threadKey("cloud:peer:s", { nodeId: "peer" }), "external-job:job"]);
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

describe("W8-4 GOAT 1 daily shortcut parity & custom keybindings dispatch", () => {
  const KEYBINDINGS_KEY = "goat2:keybindings.v1";

  const setStoredCustomKeybindings = (rules: ReadonlyArray<{ readonly key: string; readonly command: string; readonly when?: string }>) => {
    if (rules.length === 0) localStorage.removeItem(KEYBINDINGS_KEY);
    else localStorage.setItem(KEYBINDINGS_KEY, JSON.stringify(rules));
    window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_KEY }));
  };

  const makeCard = (id: string, patch: Partial<ThreadCard> = {}): ThreadCard => ({
    id,
    kind: "user",
    title: `Thread ${id}`,
    status: "idle",
    updatedAt: "2026-11-30T10:00:00.000Z",
    appliedSeq: 1,
    latestAnswerExcerpt: "",
    needsYou: null,
    archivedAt: null,
    parent: null,
    sideChatOf: null,
    botId: null,
    projectId: null,
    activeRunId: null,
    contextUsage: null,
    workspace: null,
    engine: {
      providerInstanceId: "codex-1",
      cwd: `/repo/${id}`,
      modelSelection: { instanceId: "codex-1", model: "gpt-5.3" },
      runtimeMode: "full-access",
    },
    ...patch,
  } as ThreadCard);

  const makeProject = (id: string, workspaceRoot: string): Project => ({
    id,
    title: id,
    workspaceRoot,
    defaultModelSelection: null,
    scripts: [],
    createdAt: "2026-11-30T00:00:00.000Z",
    updatedAt: "2026-11-30T00:00:00.000Z",
    deletedAt: null,
  });

  const dispatchableEvent = (
    key: string,
    patch: Partial<ShortcutKeyEventLike> = {},
  ): DispatchableKeyboardEvent & { readonly prevented: () => boolean } => {
    let prevented = false;
    return {
      ...keyEvent(key, patch),
      preventDefault() {
        prevented = true;
      },
      prevented: () => prevented,
    };
  };

  function clearBindings() {
    localStorage.clear();
    setStoredCustomKeybindings([]);
    document.body.innerHTML = "";
  }

  beforeEach(clearBindings);
  afterEach(clearBindings);

  function dispatchDeps(ui: UiState, setUi: DailyShortcutDispatchDeps["setUi"], cards: Record<string, ThreadCard> = {}) {
    return {
      state: { ui, rows: [], main: null, bot: null, cards, projects: [] },
      client: { command: vi.fn<DailyShortcutDispatchDeps["client"]["command"]>() },
      setUi,
      toggleSidebar: vi.fn(),
      lookup: liveDailyShortcutLookup,
      doc: document,
      platform: "MacIntel",
      confirmDialogActive: false,
    };
  }

  const chords = [
    ["M", "KeyM", true, "toggle_model_picker"],
    ["{", "BracketLeft", true, "previous_thread"],
    ["}", "BracketRight", true, "next_thread"],
    ["P", "KeyP", true, "toggle_pin_thread"],
    ["S", "KeyS", true, "toggle_settle_thread"],
    ["C", "KeyC", true, "copy_thread_reference"],
    ["o", "KeyO", false, "open_favorite_editor"],
  ] as const;

  it("resolves all 7 newly wired GOAT 1 default chords on macOS and Linux/Windows (with and without lookup)", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      const linux = macCtx({ platform: "Linux x86_64" });
      for (const [key, code, shiftKey, type] of chords) {
        expect(resolveDailyShortcut(keyEvent(key, { metaKey: true, shiftKey, code }), macCtx(), lookup)).toEqual({ type });
        expect(resolveDailyShortcut(keyEvent(key, { ctrlKey: true, shiftKey, code }), linux, lookup)).toEqual({ type });
      }
    }
  });

  it("suppresses newly wired chords during IME composition, modals, terminal focus (!terminalFocus), and expanded comboboxes", () => {
    // Cmd/Ctrl chords survive CJK IME composition (isComposing / keyCode 229) on both macOS and Linux/Windows.
    const linuxImeCtx = macCtx({ platform: "Linux x86_64" });
    expect(resolveDailyShortcut(keyEvent("M", { ctrlKey: true, shiftKey: true, code: "KeyM", isComposing: true }), linuxImeCtx, liveDailyShortcutLookup)).toEqual({ type: "toggle_model_picker" });
    expect(resolveDailyShortcut(keyEvent("o", { metaKey: true, code: "KeyO", keyCode: 229 }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "open_favorite_editor" });

    // Modal/overlay blocks all 7 when a non-model overlay is open.
    const overlayCtx = macCtx({ hasOverlay: true, hasOtherOverlay: true });
    for (const [key, code, shiftKey] of chords) {
      const event = keyEvent(key, { metaKey: true, shiftKey, code });
      expect(resolveDailyShortcut(event, overlayCtx, liveDailyShortcutLookup)).toBeNull();
    }

    // When ONLY the ModelPicker dialog is open, Cmd+Shift+M still toggles it closed while other thread chords stay blocked.
    const modelPanel = document.createElement("div");
    modelPanel.setAttribute("role", "dialog");
    modelPanel.setAttribute("data-model-panel", "");
    document.body.appendChild(modelPanel);
    const modelCtx = readDomShortcutContext({ target: document.body }, { confirmDialogActive: false, canStopTurn: false, platform: "MacIntel", doc: document });
    expect(modelCtx.hasOverlay).toBe(true);
    expect(modelCtx.modelPickerOpen).toBe(true);
    expect(modelCtx.hasOtherOverlay).toBe(false);
    expect(resolveDailyShortcut(keyEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), modelCtx, liveDailyShortcutLookup)).toEqual({ type: "toggle_model_picker" });
    expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), modelCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("1", { metaKey: true, code: "Digit1" }), modelCtx, liveDailyShortcutLookup)).toBeNull();

    // Terminal focus blocks !terminalFocus commands (modelPicker, pin, settle, copyReference) while leaving prev/next/openFavorite active.
    const termCtx = macCtx({ inTerminal: true });
    expect(resolveDailyShortcut(keyEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), termCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), termCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("S", { metaKey: true, shiftKey: true, code: "KeyS" }), termCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("C", { metaKey: true, shiftKey: true, code: "KeyC" }), termCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("{", { metaKey: true, shiftKey: true, code: "BracketLeft" }), termCtx, liveDailyShortcutLookup)).toEqual({ type: "previous_thread" });
    expect(resolveDailyShortcut(keyEvent("}", { metaKey: true, shiftKey: true, code: "BracketRight" }), termCtx, liveDailyShortcutLookup)).toEqual({ type: "next_thread" });
    expect(resolveDailyShortcut(keyEvent("o", { metaKey: true, code: "KeyO" }), termCtx, liveDailyShortcutLookup)).toEqual({ type: "open_favorite_editor" });

    // Expanded combobox blocks thread.pin (matches GOAT 1 useThreadLifecycle.tsx:739-743).
    const combo = document.createElement("input");
    combo.setAttribute("role", "combobox");
    combo.setAttribute("aria-expanded", "true");
    document.body.innerHTML = "";
    document.body.appendChild(combo);
    const comboCtx = readDomShortcutContext({ target: combo }, { confirmDialogActive: false, canStopTurn: false, platform: "MacIntel", doc: document });
    expect(comboCtx.inExpandedCombobox).toBe(true);
    expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), comboCtx, liveDailyShortcutLookup)).toBeNull();
  });

  it("honors live custom rebinds and !editableFocus rules from keybindingsStore across all 7 commands", () => {
    setStoredCustomKeybindings([
      { command: "modelPicker.toggle", key: "mod+alt+m", when: "!terminalFocus" },
      { command: "thread.previous", key: "mod+alt+arrowup" },
      { command: "thread.next", key: "mod+alt+arrowdown" },
      { command: "thread.pin", key: "mod+alt+p", when: "!terminalFocus && !editableFocus" },
      { command: "thread.settle", key: "mod+alt+s", when: "!terminalFocus" },
      { command: "thread.copyReference", key: "mod+alt+c", when: "!terminalFocus" },
      { command: "editor.openFavorite", key: "mod+alt+o" },
    ]);

    // Old default chords stop firing immediately.
    expect(resolveDailyShortcut(keyEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("{", { metaKey: true, shiftKey: true, code: "BracketLeft" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("}", { metaKey: true, shiftKey: true, code: "BracketRight" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("S", { metaKey: true, shiftKey: true, code: "KeyS" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("C", { metaKey: true, shiftKey: true, code: "KeyC" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("o", { metaKey: true, code: "KeyO" }), macCtx(), liveDailyShortcutLookup)).toBeNull();

    // New custom chords fire immediately.
    expect(resolveDailyShortcut(keyEvent("µ", { metaKey: true, altKey: true, code: "KeyM" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "toggle_model_picker" });
    expect(resolveDailyShortcut(keyEvent("ArrowUp", { metaKey: true, altKey: true, code: "ArrowUp" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "previous_thread" });
    expect(resolveDailyShortcut(keyEvent("ArrowDown", { metaKey: true, altKey: true, code: "ArrowDown" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "next_thread" });
    expect(resolveDailyShortcut(keyEvent("π", { metaKey: true, altKey: true, code: "KeyP" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "toggle_pin_thread" });
    expect(resolveDailyShortcut(keyEvent("ß", { metaKey: true, altKey: true, code: "KeyS" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "toggle_settle_thread" });
    expect(resolveDailyShortcut(keyEvent("ç", { metaKey: true, altKey: true, code: "KeyC" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "copy_thread_reference" });
    expect(resolveDailyShortcut(keyEvent("ø", { metaKey: true, altKey: true, code: "KeyO" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "open_favorite_editor" });

    // Custom !editableFocus condition suppresses thread.pin inside editable inputs.
    expect(resolveDailyShortcut(keyEvent("π", { metaKey: true, altKey: true, code: "KeyP" }), macCtx({ inEditable: true }), liveDailyShortcutLookup)).toBeNull();
  });

  it("computes adjacent thread IDs without wrapping (matching GOAT 1 Sidebar.logic.ts)", () => {
    expect(resolveAdjacentThreadId({ threadIds: [], currentThreadId: null, direction: "next" })).toBeNull();
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: null, direction: "next" })).toBe("t1");
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: null, direction: "previous" })).toBe("t3");
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: "t2", direction: "previous" })).toBe("t1");
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: "t2", direction: "next" })).toBe("t3");
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: "t1", direction: "previous" })).toBeNull();
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2", "t3"], currentThreadId: "t3", direction: "next" })).toBeNull();
    expect(resolveAdjacentThreadId({ threadIds: ["t1", "t2"], currentThreadId: "missing", direction: "next" })).toBeNull();
  });

  it("dispatches modelPicker.toggle, thread.previous/next, thread.pin, thread.settle, thread.copyReference, and editor.openFavorite", async () => {
    const rows = ["t1", "t2", "t3"].map(id => `<div data-sidebar-row="goat2-local:${id}"></div>`);
    document.body.innerHTML = `<div data-goat2-thread-list>${rows.join("")}</div>`;

    const t1 = makeCard("t1", {
      projectId: "proj-1",
      engine: { providerInstanceId: "codex-1", cwd: "", modelSelection: { instanceId: "codex-1", model: "gpt-5.3" }, runtimeMode: "full-access" },
    });
    const t2 = makeCard("t2", { pinnedAt: "2026-11-30T09:00:00.000Z", settledOverride: "settled" });
    const t3 = makeCard("t3");
    const botCard = makeCard("bot-t", {
      kind: "bot",
      engine: { providerInstanceId: "codex-1", cwd: "/repo/bot", modelSelection: { instanceId: "codex-1", model: "gpt-5.3" }, runtimeMode: "full-access" },
    });
    const botRow: BotRowData = {
      botId: "main",
      name: "GOAT",
      purpose: "",
      face: null,
      role: "main",
      state: "idle",
      line: "",
      updatedAt: null,
      threadId: "bot-t",
      card: botCard,
    };
    const projects = [makeProject("proj-1", "/repo/proj-1")];

    const commands: unknown[] = [];
    const client = {
      command: vi.fn(async (cmd: unknown) => {
        commands.push(cmd);
        return { ok: true as const, value: undefined };
      }),
    };
    const uiPatches: Array<Partial<UiState>> = [];
    const setUi = (patch: Partial<UiState> | ((prev: UiState) => Partial<UiState>)) => {
      uiPatches.push(typeof patch === "function" ? patch(state.ui) : patch);
    };
    const copied: ThreadCard[] = [];
    const openedEditors: Array<{ cwd: string; projectRoot?: string | undefined }> = [];
    const errors: Array<{ title: string; description?: string | undefined }> = [];

    let state: {
      ui: UiState;
      rows: BotRowData[];
      main: BotRowData | null;
      bot: BotRowData | null;
      cards: Record<string, ThreadCard>;
      projects: Project[];
    } = {
      ui: { ...DEFAULT_UI, mode: "threads", threadId: "t2" },
      rows: [botRow],
      main: botRow,
      bot: botRow,
      cards: { t1, t2, t3, "bot-t": botCard },
      projects,
    };

    const baseDeps = () => ({
      state,
      client: client as never,
      setUi,
      toggleSidebar: vi.fn(),
      lookup: liveDailyShortcutLookup,
      doc: document,
      platform: "MacIntel",
      confirmDialogActive: false,
      copyThreadReference: (card: ThreadCard) => { copied.push(card); },
      hasFavoriteEditor: () => true,
      openFavoriteEditor: (cwd: string, projectRoot?: string) => {
        openedEditors.push({ cwd, projectRoot });
        return true;
      },
      notifyError: (title: string, description?: string) => { errors.push({ title, description }); },
    });

    // 1. modelPicker.toggle notifies active Thread subscriber (openRequestNonce bus)
    let threadNonce = 0;
    const unsubThread = subscribeModelPickerToggle(({ inSideChat }) => {
      if (inSideChat) return false;
      threadNonce += 1;
      return true;
    });
    const modelEvt = dispatchableEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" });
    expect(dispatchDailyShortcut(modelEvt, baseDeps())).toBe(true);
    expect(modelEvt.prevented()).toBe(true);
    expect(threadNonce).toBe(1);

    // Pressing Cmd+Shift+M while ModelPanel is open clicks the expanded ModelChip trigger to toggle closed.
    const chip = document.createElement("div");
    chip.setAttribute("data-model-chip", "");
    const chipBtn = document.createElement("button");
    chipBtn.setAttribute("aria-expanded", "true");
    const clickedClose = vi.fn();
    chipBtn.addEventListener("click", clickedClose);
    const panel = document.createElement("div");
    panel.setAttribute("role", "dialog");
    panel.setAttribute("data-model-panel", "");
    chip.append(chipBtn, panel);
    document.body.appendChild(chip);

    const closeModelEvt = dispatchableEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" });
    expect(dispatchDailyShortcut(closeModelEvt, baseDeps())).toBe(true);
    expect(clickedClose).toHaveBeenCalledTimes(1);
    chip.remove();
    unsubThread();

    // 2. thread.previous / thread.next navigate visible sidebar thread IDs.
    const prevEvt = dispatchableEvent("{", { metaKey: true, shiftKey: true, code: "BracketLeft" });
    expect(dispatchDailyShortcut(prevEvt, baseDeps())).toBe(true);
    expect(prevEvt.prevented()).toBe(true);
    expect(uiPatches.at(-1)).toEqual({ mode: "threads", threadId: "t1", nativeAgent: null });

    const nextEvt = dispatchableEvent("}", { metaKey: true, shiftKey: true, code: "BracketRight" });
    expect(dispatchDailyShortcut(nextEvt, baseDeps())).toBe(true);
    expect(nextEvt.prevented()).toBe(true);
    expect(uiPatches.at(-1)).toEqual({ mode: "threads", threadId: "t3", nativeAgent: null });

    // 3. thread.pin toggles unpin_thread (t2 is pinned) and pin_thread (t1 is unpinned).
    const unpinEvt = dispatchableEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" });
    expect(dispatchDailyShortcut(unpinEvt, baseDeps())).toBe(true);
    expect(commands.at(-1)).toEqual({ type: "unpin_thread", threadId: "t2" });

    state = { ...state, ui: { ...state.ui, threadId: "t1" } };
    const pinEvt = dispatchableEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" });
    expect(dispatchDailyShortcut(pinEvt, baseDeps())).toBe(true);
    expect(commands.at(-1)).toEqual({ type: "pin_thread", threadId: "t1", orderKey: "n" });

    // 4. thread.settle toggles settle_thread (t1 unsettled) and unsettle_thread (t2 settled).
    const settleEvt = dispatchableEvent("S", { metaKey: true, shiftKey: true, code: "KeyS" });
    expect(dispatchDailyShortcut(settleEvt, baseDeps())).toBe(true);
    expect(commands.at(-1)).toEqual({ type: "settle_thread", threadId: "t1" });

    state = { ...state, ui: { ...state.ui, threadId: "t2" } };
    const unsettleEvt = dispatchableEvent("S", { metaKey: true, shiftKey: true, code: "KeyS" });
    expect(dispatchDailyShortcut(unsettleEvt, baseDeps())).toBe(true);
    expect(commands.at(-1)).toEqual({ type: "unsettle_thread", threadId: "t2" });

    // 5. thread.copyReference copies active thread card reference.
    const copyEvt = dispatchableEvent("C", { metaKey: true, shiftKey: true, code: "KeyC" });
    expect(dispatchDailyShortcut(copyEvt, baseDeps())).toBe(true);
    expect(copied.map((c) => c.id)).toEqual(["t2"]);

    // 6. editor.openFavorite opens card.engine.cwd, or falls back to project.workspaceRoot when card cwd is empty.
    const openT2Evt = dispatchableEvent("o", { metaKey: true, code: "KeyO" });
    expect(dispatchDailyShortcut(openT2Evt, baseDeps())).toBe(true);
    expect(openedEditors.at(-1)).toEqual({ cwd: "/repo/t2", projectRoot: undefined });

    state = { ...state, ui: { ...state.ui, threadId: "t1" } };
    const openT1Evt = dispatchableEvent("o", { metaKey: true, code: "KeyO" });
    expect(dispatchDailyShortcut(openT1Evt, baseDeps())).toBe(true);
    expect(openedEditors.at(-1)).toEqual({ cwd: "/repo/proj-1", projectRoot: "/repo/proj-1" });

    // 7. BotChat mode supports modelPicker.toggle, copyReference, and openFavorite, while ignoring thread pin/settle/prev/next.
    state = { ...state, ui: { ...state.ui, mode: "bots" } };
    let botNonce = 0;
    const unsubBot = subscribeModelPickerToggle(() => { botNonce += 1; return true; });
    expect(dispatchDailyShortcut(dispatchableEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), baseDeps())).toBe(true);
    expect(botNonce).toBe(1);
    expect(dispatchDailyShortcut(dispatchableEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), baseDeps())).toBe(false);
    expect(dispatchDailyShortcut(dispatchableEvent("S", { metaKey: true, shiftKey: true, code: "KeyS" }), baseDeps())).toBe(false);
    expect(dispatchDailyShortcut(dispatchableEvent("{", { metaKey: true, shiftKey: true, code: "BracketLeft" }), baseDeps())).toBe(false);
    expect(dispatchDailyShortcut(dispatchableEvent("C", { metaKey: true, shiftKey: true, code: "KeyC" }), baseDeps())).toBe(true);
    expect(copied.at(-1)?.id).toBe("bot-t");
    expect(dispatchDailyShortcut(dispatchableEvent("o", { metaKey: true, code: "KeyO" }), baseDeps())).toBe(true);
    expect(openedEditors.at(-1)).toEqual({ cwd: "/repo/bot", projectRoot: undefined });
    unsubBot();

    // 8. requestToggleModelPicker returns false when no active subscriber is mounted.
    expect(requestToggleModelPicker({ doc: document })).toBe(false);
    expect(errors).toEqual([]);
  });

  it("jumps to local and remote rows in display order, skipping shelf headers and non-card sentinels", () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const remote = threadKey("t1", machine);
    document.body.innerHTML = `
      <div data-goat2-composer-editor="true" contenteditable="true"></div>
      <div data-goat2-thread-list="">
        <div data-sidebar-row="shelf:settled"></div>
        <div data-sidebar-row="goat2-local:t1"></div>
        <div inert aria-hidden="true"><div data-sidebar-row="goat2-local:t1"></div></div>
        <div data-sidebar-row="custom-sentinel"></div>
        <div data-sidebar-row="shelf:snoozed"></div>
        <div data-sidebar-row="peer:t1"></div>
        <button data-top-member="t1"></button><div data-sidebar-row="goat2-local:external-job:job"></div>
      </div>
    `;
    const uiPatches: Array<Partial<UiState>> = [];
    const ui: UiState = { ...DEFAULT_UI, mode: "threads", threadId: "t1", threadsFoldOpen: true };
    const deps = dispatchDeps(ui, patch => uiPatches.push(typeof patch === "function" ? patch(ui) : patch),
      { [remote]: makeCard("t1", { machine }), t1: makeCard("t1") });
    const target = document.querySelector("[contenteditable]");
    for (const platform of ["MacIntel", "Win32", "Linux x86_64"]) {
      for (const [index, threadId] of ["t1", remote].entries()) {
        const digit = String(index + 1);
        const evt = dispatchableEvent(digit, { code: `Digit${digit}`, target, metaKey: platform === "MacIntel", ctrlKey: platform !== "MacIntel" });
        expect(dispatchDailyShortcut(evt, { ...deps, platform })).toBe(true);
        expect(evt.prevented()).toBe(true);
        expect(uiPatches.at(-1)).toEqual({ mode: "threads", threadId, nativeAgent: null });
      }
    }
    expect(dispatchDailyShortcut(dispatchableEvent("}", { metaKey: true, shiftKey: true, code: "BracketRight" }), deps)).toBe(true);
    expect(uiPatches.at(-1)).toEqual({ mode: "threads", threadId: remote, nativeAgent: null });
    expect(dispatchForwardedCommand("thread.jump.3", deps) && uiPatches.at(-1)?.externalJobId).toBe("job");
    expect(dispatchForwardedCommand("thread.jump.1", deps) && uiPatches.at(-1)).toEqual({ mode: "threads", threadId: "t1", nativeAgent: null });
  });

  it("falls back to 'Thread' label in copyThreadReferenceMarkdown when card title is empty or whitespace", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", {
      value: { writeText },
      configurable: true,
    });

    // #5665: in a browser page the copied link opens the thread at this origin (the desktop app: its channel scheme).
    const origin = window.location.origin;
    await copyThreadReferenceMarkdown(makeCard("thr_empty", { title: "" }));
    expect(writeText).toHaveBeenLastCalledWith(`[Thread](${origin}/threads/thr_empty)`);

    await copyThreadReferenceMarkdown(makeCard("thr_blank", { title: "   " }));
    expect(writeText).toHaveBeenLastCalledWith(`[Thread](${origin}/threads/thr_blank)`);

    await copyThreadReferenceMarkdown(makeCard("thr_named", { title: "Fix build" }));
    expect(writeText).toHaveBeenLastCalledWith(`[Fix build](${origin}/threads/thr_named)`);
  });

  it("ignores RightPanelSheet (open or hidden keepMounted) and Base UI toast dialogs in readDomShortcutContext while genuine modals still block", () => {
    const read = () =>
      readDomShortcutContext(
        { target: document.body },
        { confirmDialogActive: false, canStopTurn: true, platform: "MacIntel", doc: document },
      );

    for (const nonBlockingHtml of [
      '<div data-slot="sheet-popup" role="dialog"></div>',
      '<div data-slot="sheet-popup" role="dialog" hidden></div>',
      '<div data-slot="toast-viewport"><div role="dialog">Thread copied</div></div>',
      '<div data-slot="toast-viewport-anchored"><div data-slot="toast-popup" role="alertdialog">Copied</div></div>',
    ]) {
      document.body.innerHTML = nonBlockingHtml;
      const ctx = read();
      expect(ctx.hasOverlay).toBe(false);
      expect(ctx.hasOtherOverlay).toBe(false);
      expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), ctx, liveDailyShortcutLookup)).toEqual({ type: "toggle_pin_thread" });
      expect(resolveDailyShortcut(keyEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), ctx, liveDailyShortcutLookup)).toEqual({ type: "toggle_model_picker" });
    }

    // Genuine visible modal dialog alongside sheet & toast blocks daily shortcuts.
    document.body.innerHTML = `
      <div data-slot="sheet-popup" role="dialog"></div>
      <div data-slot="toast-viewport"><div role="dialog">Thread copied</div></div>
      <div data-slot="dialog-popup" role="dialog">Modal</div>
    `;
    const modalCtx = read();
    expect(modalCtx.hasOverlay).toBe(true);
    expect(modalCtx.hasOtherOverlay).toBe(true);
    expect(resolveDailyShortcut(keyEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), modalCtx, liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("M", { metaKey: true, shiftKey: true, code: "KeyM" }), modalCtx, liveDailyShortcutLookup)).toBeNull();

    // #4 Shell Polish narrow overlays still classify as blocking overlays, and Bot Home routes Cmd+\ / Cmd+W cleanly.
    for (const overlayHtml of [
      '<div data-sidebar-overlay="true"></div>',
      '<div data-right-panel-overlay="true"></div>',
    ]) {
      document.body.innerHTML = overlayHtml;
      expect(read().hasOverlay).toBe(true);
    }
    document.body.innerHTML = "";
    const toggleBotRightPanel = vi.fn();
    const closeRightPanelOverlay = vi.fn();
    const botDeps = dispatchDeps({ ...DEFAULT_UI, mode: "bots", panelOpen: false, panelThreadId: null }, vi.fn());
    const botOverlayDeps = {
      ...botDeps,
      state: { ...botDeps.state, rightPanelOpen: true, rightPanelOverlayOpen: true },
      toggleBotRightPanel,
      closeRightPanelOverlay,
    };
    expect(dispatchDailyShortcut(dispatchableEvent("\\", { metaKey: true, code: "Backslash" }), botOverlayDeps)).toBe(true);
    expect(toggleBotRightPanel).toHaveBeenCalledTimes(1);
    expect(dispatchDailyShortcut(dispatchableEvent("w", { metaKey: true, code: "KeyW" }), botOverlayDeps)).toBe(true);
    expect(closeRightPanelOverlay).toHaveBeenCalledTimes(1);

    expect(dispatchForwardedCommand("rightPanel.toggle", botOverlayDeps)).toBe(true);
    expect(toggleBotRightPanel).toHaveBeenCalledTimes(2);
    expect(dispatchForwardedCommand("rightPanel.close", botOverlayDeps)).toBe(true);
    expect(closeRightPanelOverlay).toHaveBeenCalledTimes(2);
  });

  it("resolves and dispatches Cmd+, (macOS) and Ctrl+, (Linux/Windows) to open Settings with guards", () => {
    const macContext = macCtx({ platform: "MacIntel" });
    const linuxContext = macCtx({ platform: "Linux x86_64" });

    const macComma = keyEvent(",", { metaKey: true, code: "Comma" });
    const linuxComma = keyEvent(",", { ctrlKey: true, code: "Comma" });
    const settings = { type: "open_settings" };
    expect(resolveDailyShortcut(macComma, macContext)).toEqual(settings);
    expect(resolveDailyShortcut(macComma, macContext, liveDailyShortcutLookup)).toEqual(settings);
    expect(resolveDailyShortcut(linuxComma, linuxContext, liveDailyShortcutLookup)).toEqual(settings);
    for (const guard of [{ hasOverlay: true }, { inTerminal: true }, { inKeybindingCapture: true }]) {
      expect(resolveDailyShortcut(macComma, macCtx(guard), liveDailyShortcutLookup)).toBeNull();
    }
    expect(resolveDailyShortcut({ ...linuxComma, isComposing: true }, linuxContext, liveDailyShortcutLookup))
      .toEqual(settings);

    const patches: Array<Partial<UiState>> = [];
    const depsBase = dispatchDeps({ ...DEFAULT_UI, mode: "threads" }, (patch) => {
      patches.push(typeof patch === "function" ? patch(DEFAULT_UI) : patch);
    });

    const macEvt = dispatchableEvent(",", { metaKey: true, code: "Comma" });
    expect(dispatchDailyShortcut(macEvt, depsBase)).toBe(true);
    expect(macEvt.prevented()).toBe(true);
    expect(patches.at(-1)).toEqual({
      mode: "settings",
      settingsPath: "/settings/general",
      settingsSearch: {},
    });

    const linuxEvt = dispatchableEvent(",", { ctrlKey: true, code: "Comma" });
    expect(
      dispatchDailyShortcut(linuxEvt, {
        ...depsBase,
        platform: "Linux x86_64",
        state: {
          ...depsBase.state,
          ui: { ...DEFAULT_UI, mode: "bots", settingsPath: "/settings/appearance" },
        },
      }),
    ).toBe(true);
    expect(linuxEvt.prevented()).toBe(true);
    expect(patches.at(-1)).toEqual({
      mode: "settings",
      settingsPath: "/settings/appearance",
      settingsSearch: {},
    });
  });

  it("cycles threads (Cmd+Shift+[/]) and jumps (Cmd+1..9) when sidebar DOM is collapsed, and honors confirmThreadUnpin", async () => {
    const machine = { nodeId: "peer", name: "Peer" };
    const remote = threadKey("t1", machine);
    const pin = makeCard("t1", { pinnedAt: "2026-12-01T10:00:00.000Z", pinOrderKey: "a", organizedParentThreadId: "t2" });
    const cards: Record<string, ThreadCard> = {
      [remote]: { ...pin, machine }, t1: pin, t2: makeCard("t2", { status: "running" }),
      grouped: makeCard("grouped", { organizedParentThreadId: "t2", settledOverride: "active", unsettledAt: "2026-12-01T11:00:00.000Z" }),
      t3: makeCard("t3", { settledOverride: "active" }), t4: makeCard("t4"),
    };
    const patches: Array<Partial<UiState>> = [];
    const confirmFn = vi.fn(async () => false);
    const ui: UiState = { ...DEFAULT_UI, mode: "threads", threadId: "t1", threadsFoldOpen: false };
    const deps = {
      ...dispatchDeps(ui, patch => patches.push(typeof patch === "function" ? patch(ui) : patch), cards),
      getThreadConfirmations: () => ({ confirmThreadUnpin: true, confirmThreadArchive: false, confirmThreadDelete: false }),
      confirmDialog: confirmFn,
    };

    const jump = (n: number) => dispatchDailyShortcut(dispatchableEvent(String(n), { metaKey: true, code: `Digit${n}` }), deps);
    expect([1, 2, 3, 4, 5].map(n => jump(n) ? patches.at(-1)?.threadId : null)).toEqual(["t1", remote, "t2", "t3", null]);
    for (const [from, to] of [["t1", remote], ["t2", "t3"]] as const) {
      ui.threadId = from;
      expect(dispatchDailyShortcut(dispatchableEvent("}", { metaKey: true, shiftKey: true, code: "BracketRight" }), deps)).toBe(true);
      expect(patches.at(-1)).toEqual({ mode: "threads", threadId: to, nativeAgent: null });
    }
    ui.threadId = "t1";
    localStorage.setItem("goat:sidebar:launch-groups-expanded", JSON.stringify({ "goat2-local:t2": true }));
    expect(jump(4) && patches.at(-1)?.threadId).toBe("grouped");
    localStorage.removeItem("goat:sidebar:launch-groups-expanded");
    ui.threadsFoldOpen = true;
    expect(jump(5) && patches.at(-1)).toEqual({ mode: "threads", threadId: "t4", nativeAgent: null });

    expect(dispatchDailyShortcut(dispatchableEvent("P", { metaKey: true, shiftKey: true, code: "KeyP" }), deps)).toBe(true);
    await Promise.resolve();
    expect(confirmFn).toHaveBeenCalledTimes(1);
    expect(deps.client.command).not.toHaveBeenCalled();

    const usageEvt = dispatchableEvent("u", { metaKey: true, code: "KeyU" });
    expect(dispatchDailyShortcut(usageEvt, deps) && patches.at(-1)).toEqual({ mode: "usage" });
    expect(dispatchDailyShortcut(usageEvt, { ...deps, state: { ...deps.state, ui: { ...deps.state.ui, mode: "usage" } } })).toBe(true);
    expect(patches.at(-1)).toEqual({ mode: "threads" });
    expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, code: "KeyU" }), macCtx({ inContentEditable: true }))).toEqual({ type: "open_usage" });
    expect(resolveDailyShortcut(keyEvent("u", { ctrlKey: true, code: "KeyU" }), macCtx({ platform: "Win32" }))).toEqual({ type: "open_usage" });
    expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, code: "KeyU" }), macCtx({ hasOverlay: true }))).toBeNull();
    expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, code: "KeyU" }), macCtx({ inTerminal: true }))).toBeNull();
  });

  it("resolves sidebar.toggleActivity (Opt+Cmd+U / Ctrl+Alt+U and custom rebind) with overlay, terminal, and IME guards", () => {
    const linux = macCtx({ platform: "Linux x86_64" });
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(keyEvent("¨", { metaKey: true, altKey: true, code: "KeyU" }), macCtx(), lookup)).toEqual({ type: "toggle_sidebar_activity" });
      expect(resolveDailyShortcut(keyEvent("u", { ctrlKey: true, altKey: true, code: "KeyU" }), linux, lookup)).toEqual({ type: "toggle_sidebar_activity" });
      expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, altKey: true, code: "KeyU" }), macCtx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, altKey: true, code: "KeyU" }), macCtx({ inTerminal: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(keyEvent("u", { ctrlKey: true, altKey: true, code: "KeyU", isComposing: true }), linux, lookup)).toEqual({ type: "toggle_sidebar_activity" });
      expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, altKey: true, code: "KeyU", keyCode: 229 }), macCtx(), lookup)).toEqual({ type: "toggle_sidebar_activity" });
    }
    setStoredCustomKeybindings([{ command: "sidebar.toggleActivity", key: "mod+shift+u" }]);
    expect(resolveDailyShortcut(keyEvent("u", { metaKey: true, altKey: true, code: "KeyU" }), macCtx(), liveDailyShortcutLookup)).toBeNull();
    expect(resolveDailyShortcut(keyEvent("U", { metaKey: true, shiftKey: true, code: "KeyU" }), macCtx(), liveDailyShortcutLookup)).toEqual({ type: "toggle_sidebar_activity" });
  });

  it("allows jumps through Threads panels but keeps dialogs, menus and pending confirmations in control", () => {
    const read = (confirmDialogActive = false) => readDomShortcutContext({}, { confirmDialogActive, canStopTurn: true, platform: "MacIntel", doc: document });
    const jump = keyEvent("1", { metaKey: true, code: "Digit1" });
    const create = keyEvent("n", { metaKey: true, code: "KeyN" });
    document.body.innerHTML = '<aside data-thread-details-panel="inline"></aside>';
    expect(read().hasOverlay).toBe(false);
    for (const lookup of [undefined, liveDailyShortcutLookup]) expect(resolveDailyShortcut(create, read(), lookup)).toEqual({ type: "new_thread" });
    for (const panel of [
      '<div data-sidebar-col data-sidebar-overlay="true"></div>',
      '<div role="dialog" data-slot="popover-popup" data-workspace-area="details"><div data-thread-details-panel="popover"></div></div>',
    ]) {
      document.body.innerHTML = panel;
      expect(read().hasOverlay).toBe(true);
      expect(resolveDailyShortcut(create, read(), liveDailyShortcutLookup)).toBeNull();
      expect(resolveDailyShortcut(jump, read(), liveDailyShortcutLookup)).toEqual({ type: "jump_slot", index: 0 });
      expect(resolveDailyShortcut(jump, read(true), liveDailyShortcutLookup)).toBeNull();
      document.body.insertAdjacentHTML("beforeend", '<div role="menu"></div>');
      expect(resolveDailyShortcut(jump, read(), liveDailyShortcutLookup)).toBeNull();
    }
  });

  it("resolves Cmd+N / Ctrl+N during Korean/CJK IME composition while blocking plain Escape", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(keyEvent("Process", { metaKey: true, code: "KeyN", isComposing: true, keyCode: 229 }), macCtx(), lookup)).toEqual({ type: "new_thread" });
      expect(resolveDailyShortcut(keyEvent("ㅜ", { metaKey: true, code: "KeyN", isComposing: true, keyCode: 229 }), macCtx(), lookup)).toEqual({ type: "new_thread" });
      expect(resolveDailyShortcut(keyEvent("Process", { ctrlKey: true, code: "KeyN", isComposing: true, keyCode: 229 }), macCtx({ platform: "Win32" }), lookup)).toEqual({ type: "new_thread" });
      expect(resolveDailyShortcut(keyEvent("Escape", { isComposing: true, keyCode: 229 }), macCtx({ canStopTurn: true }), lookup)).toBeNull();
    }
  });
});
