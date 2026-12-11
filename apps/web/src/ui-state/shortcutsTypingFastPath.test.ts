// @vitest-environment jsdom
// Perf-R4: a plain typed key (letters, Space, Backspace, Hangul) must not walk the DOM in the daily shortcut path.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { DEFAULT_UI, type UiState } from "./uiState.ts";
import { dispatchDailyShortcut, liveDailyShortcutLookup, type DispatchableKeyboardEvent } from "./v1ShortcutsDispatch.ts";
import { mayMatchDailyShortcutEvent, type DailyShortcutLookup, type ShortcutKeyEventLike } from "./shortcuts.ts";

function keyEvent(key: string, patch: Partial<ShortcutKeyEventLike> = {}): DispatchableKeyboardEvent & { prevented(): boolean } {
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

function deps(lookup: DailyShortcutLookup, patch: { mode?: UiState["mode"]; cards?: Record<string, unknown>; threadId?: string } = {}) {
  const command = vi.fn(async (_command: unknown) => ({ ok: true as const, value: undefined }));
  return {
    state: {
      ui: { ...DEFAULT_UI, mode: patch.mode ?? "threads", threadId: patch.threadId ?? null } as UiState,
      rows: [],
      main: null,
      bot: null,
      cards: (patch.cards ?? {}) as never,
      projects: [],
    },
    client: { command } as never,
    command,
    setUi: vi.fn(),
    toggleSidebar: vi.fn(),
    toggleShortcutsHelp: vi.fn(),
    lookup,
    doc: document,
    platform: "MacIntel",
  };
}

const PLAIN_KEYS: ReadonlyArray<Partial<ShortcutKeyEventLike> & { key: string }> = [
  { key: "a", code: "KeyA" },
  { key: "A", code: "KeyA", shiftKey: true },
  { key: " ", code: "Space" },
  { key: "Backspace", code: "Backspace" },
  { key: "Enter", code: "Enter" },
  { key: "ㅎ", code: "KeyG" },
  { key: "Process", code: "KeyG", isComposing: true, keyCode: 229 },
  // GOAT 1's usage page keys (c/t/l, when usagePageOpen) are not daily shortcuts here.
  { key: "c", code: "KeyC" },
];

let composer: HTMLTextAreaElement;
beforeEach(() => {
  document.body.innerHTML =
    '<div data-goat2-composer><textarea class="goat2-input"></textarea></div><div role="dialog" data-command-palette></div>';
  composer = document.querySelector("textarea")!;
  composer.focus();
});
afterEach(() => {
  vi.restoreAllMocks();
  localStorage.clear();
  document.body.innerHTML = "";
});

function spyDom() {
  return [
    vi.spyOn(Element.prototype, "closest"),
    vi.spyOn(Element.prototype, "matches"),
    vi.spyOn(Document.prototype, "querySelectorAll"),
    vi.spyOn(Document.prototype, "querySelector"),
    vi.spyOn(Element.prototype, "querySelectorAll"),
    vi.spyOn(Element.prototype, "querySelector"),
  ];
}
const domCalls = (spies: ReturnType<typeof spyDom>) => spies.reduce((sum, spy) => sum + spy.mock.calls.length, 0);

describe("dispatchDailyShortcut plain typing fast path", () => {
  it.each(PLAIN_KEYS)("makes no DOM query for a plain %o keydown typed into the composer", (patch) => {
    const spies = spyDom();
    const event = keyEvent(patch.key, { ...patch, target: composer });
    expect(dispatchDailyShortcut(event, deps(liveDailyShortcutLookup))).toBe(false);
    expect(domCalls(spies)).toBe(0);
    expect(event.prevented()).toBe(false);
  });

  it("still reads the DOM context for Escape, ? and Cmd/Ctrl chords", () => {
    for (const event of [
      keyEvent("Escape", { target: composer }),
      keyEvent("?", { shiftKey: true, code: "Slash", target: composer }),
      keyEvent("b", { metaKey: true, code: "KeyB", target: composer }),
      keyEvent("ㅂ", { metaKey: true, code: "KeyB", isComposing: true, target: composer }),
    ]) {
      const spies = spyDom();
      dispatchDailyShortcut(event, deps(liveDailyShortcutLookup));
      expect(domCalls(spies), event.key).toBeGreaterThan(0);
      vi.restoreAllMocks();
    }
  });

  it("keeps Escape stopping the running turn and Cmd+B (IME mid-composition too) toggling the sidebar", () => {
    document.body.innerHTML = '<textarea class="goat2-input"></textarea>';
    const input = document.querySelector("textarea")!;
    const card = { id: "t1", status: "running", fenced: null };
    const escDeps = deps(liveDailyShortcutLookup, { cards: { t1: card }, threadId: "t1" });
    const esc = keyEvent("Escape", { target: input });
    expect(dispatchDailyShortcut(esc, escDeps)).toBe(true);
    expect(escDeps.command).toHaveBeenCalledWith({ type: "stop_thread", threadId: "t1" });
    const sidebarDeps = deps(liveDailyShortcutLookup);
    expect(dispatchDailyShortcut(keyEvent("ㅠ", { metaKey: true, code: "KeyB", isComposing: true, target: input }), sidebarDeps)).toBe(true);
    expect(sidebarDeps.toggleSidebar).toHaveBeenCalledTimes(1);
  });

  it("dispatches a user's bare-key binding and the default F6 / Shift+F6 bindings", () => {
    document.body.innerHTML = "<div tabindex='0'></div>";
    const target = document.querySelector("div")!;
    const custom: DailyShortcutLookup = {
      resolveCommand: (event, ctx) => (event.key === "g" && !ctx.editableFocus ? "settings.open" : null),
    };
    const customDeps = deps(custom);
    const g = keyEvent("g", { code: "KeyG", target });
    expect(dispatchDailyShortcut(g, customDeps)).toBe(true);
    expect(customDeps.setUi).toHaveBeenCalledWith(expect.objectContaining({ mode: "settings" }));
    expect(mayMatchDailyShortcutEvent(keyEvent("f", { code: "KeyF" }), custom)).toBe(false);
    expect(mayMatchDailyShortcutEvent(keyEvent("F6", { code: "F6" }), liveDailyShortcutLookup)).toBe(true);
    expect(mayMatchDailyShortcutEvent(keyEvent("F6", { code: "F6", shiftKey: true }), liveDailyShortcutLookup)).toBe(true);
  });

  it("follows a bare-key binding the person adds and removes at runtime through the live keybindings", () => {
    const KEYBINDINGS_KEY = "goat2:keybindings.v1";
    const setRules = (rules: unknown[] | null) => {
      if (rules === null) localStorage.removeItem(KEYBINDINGS_KEY);
      else localStorage.setItem(KEYBINDINGS_KEY, JSON.stringify(rules));
      window.dispatchEvent(new StorageEvent("storage", { key: KEYBINDINGS_KEY }));
    };
    document.body.innerHTML = "<div tabindex='0'></div>";
    const target = document.querySelector("div")!;
    const g = () => keyEvent("g", { code: "KeyG", target });
    expect(mayMatchDailyShortcutEvent(g(), liveDailyShortcutLookup)).toBe(false);
    setRules([{ key: "g", command: "settings.open" }]);
    expect(mayMatchDailyShortcutEvent(g(), liveDailyShortcutLookup)).toBe(true);
    const live = deps(liveDailyShortcutLookup);
    expect(dispatchDailyShortcut(g(), live)).toBe(true);
    expect(live.setUi).toHaveBeenCalledWith(expect.objectContaining({ mode: "settings" }));
    setRules(null);
    expect(mayMatchDailyShortcutEvent(g(), liveDailyShortcutLookup)).toBe(false);
  });
});

describe("mayMatchDailyShortcutEvent", () => {
  it("drops prevented and repeated events before anything else", () => {
    expect(mayMatchDailyShortcutEvent(keyEvent("b", { metaKey: true, defaultPrevented: true }), liveDailyShortcutLookup)).toBe(false);
    expect(mayMatchDailyShortcutEvent(keyEvent("Escape", { repeat: true }), liveDailyShortcutLookup)).toBe(false);
  });

  it("passes every chord with Cmd, Ctrl or Alt, Escape and ?", () => {
    for (const patch of [{ metaKey: true }, { ctrlKey: true }, { altKey: true }]) {
      expect(mayMatchDailyShortcutEvent(keyEvent("x", patch), liveDailyShortcutLookup)).toBe(true);
      expect(mayMatchDailyShortcutEvent(keyEvent("x", patch))).toBe(true);
    }
    for (const key of ["Escape", "Esc", "?"]) {
      expect(mayMatchDailyShortcutEvent(keyEvent(key), liveDailyShortcutLookup)).toBe(true);
      expect(mayMatchDailyShortcutEvent(keyEvent(key))).toBe(true);
    }
  });

  it("rejects plain typing with the live and without any lookup, asking the lookup only with explicit context", () => {
    const resolveCommand = vi.fn<DailyShortcutLookup["resolveCommand"]>(() => null);
    for (const patch of PLAIN_KEYS) {
      expect(mayMatchDailyShortcutEvent(keyEvent(patch.key, patch), liveDailyShortcutLookup), patch.key).toBe(false);
      expect(mayMatchDailyShortcutEvent(keyEvent(patch.key, patch)), patch.key).toBe(false);
      expect(mayMatchDailyShortcutEvent(keyEvent(patch.key, patch), { resolveCommand }), patch.key).toBe(false);
    }
    for (const [, ctx] of resolveCommand.mock.calls) {
      expect(typeof ctx.terminalFocus).toBe("boolean");
      expect(typeof ctx.editableFocus).toBe("boolean");
      expect(typeof ctx.modelPickerOpen).toBe("boolean");
    }
  });

  it("finds a bare-key binding whatever focus context its when clause needs", () => {
    const terminalOnly: DailyShortcutLookup = {
      resolveCommand: (event, ctx) => (event.key === "q" && ctx.terminalFocus && ctx.modelPickerOpen ? "thread.next" : null),
    };
    expect(mayMatchDailyShortcutEvent(keyEvent("q"), terminalOnly)).toBe(true);
    expect(mayMatchDailyShortcutEvent(keyEvent("w"), terminalOnly)).toBe(false);
  });
});
