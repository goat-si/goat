// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { captureCommandPaletteOpener } from "../commandPaletteBus.ts";
import { persistencePaletteItems } from "../palette/persistencePaletteItems.tsx";
import { resolveDailyShortcut, type DailyShortcutContext } from "./shortcuts.ts";
import { persistenceActions } from "./persistenceTarget.ts";
import { DEFAULT_UI } from "./uiState.ts";
import { dispatchDailyShortcut, liveDailyShortcutLookup } from "./v1ShortcutsDispatch.ts";

afterEach(() => { document.body.replaceChildren(); });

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

it("routes persistence only to the opener in split views and respects IME, overlays, rebinds and a newly locked pane", async () => {
  document.body.innerHTML = `
    <div data-thread-main></div>
    <div data-thread-main><button id="focus"></button></div>
    <div data-command-palette="true"><input></div>`;
  const panes = document.querySelectorAll<HTMLElement>("[data-thread-main]");
  const first = vi.fn();
  const second = vi.fn();
  const off = { enabled: false, supported: true, disabled: false, toggle: second };
  persistenceActions.bind("left", { ...off, toggle: first })(panes[0]!);
  const clear = persistenceActions.bind("right", off)(panes[1]!);
  const opener = document.getElementById("focus")!;
  opener.focus();
  const chord = { code: "KeyP", target: opener, metaKey: true, altKey: true };
  const key = { key: "π", ...chord, shiftKey: false, ctrlKey: false };
  expect(resolveDailyShortcut(key, macCtx({ hasOverlay: true }), liveDailyShortcutLookup)).toBeNull();
  expect(resolveDailyShortcut({ ...key, isComposing: true }, macCtx(), liveDailyShortcutLookup)).toBeNull();
  expect(resolveDailyShortcut(key, macCtx(), { resolveCommand: () => "thread.pin" })).toEqual({ type: "toggle_pin_thread" });
  const deps = {
    state: { ui: { ...DEFAULT_UI, mode: "threads" as const }, rows: [], main: null, bot: null, cards: {}, projects: [] },
    client: { command: vi.fn() }, setUi: vi.fn(), toggleSidebar: vi.fn(), doc: document, platform: "MacIntel",
  };
  expect(dispatchDailyShortcut({ ...key, preventDefault: vi.fn() }, deps)).toBe(true);
  expect(second).toHaveBeenCalledTimes(1);
  captureCommandPaletteOpener();
  document.querySelector("input")!.focus();
  const action = persistencePaletteItems()[0]!;
  expect(action.checked).toBe(false);
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  clear?.();
  const other = persistenceActions.bind("replacement", off)(panes[1]!);
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  other?.();
  const enabled = persistenceActions.bind("right", { ...off, enabled: true })(panes[1]!);
  expect(persistencePaletteItems()[0]?.checked).toBe(true);
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  enabled?.();
  persistenceActions.bind("right", { ...off, disabled: true })(panes[1]!);
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  expect(first).not.toHaveBeenCalled();
  expect(persistencePaletteItems()).toEqual([]);
});
