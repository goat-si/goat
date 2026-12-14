// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { captureCommandPaletteOpener } from "../commandPaletteBus.ts";
import { persistencePaletteItems } from "../palette/persistencePaletteItems.tsx";
import { resolveDailyShortcut, type DailyShortcutContext } from "./shortcuts.ts";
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
    <div data-thread-main><button data-persistence-toggle="composer"></button></div>
    <div data-thread-main><button id="focus"></button><button aria-pressed="true" data-persistence-toggle="composer"></button></div>
    <div data-command-palette="true"><input></div>`;
  const toggles = document.querySelectorAll<HTMLButtonElement>("[data-persistence-toggle]");
  const first = vi.fn();
  const second = vi.fn();
  toggles[0]!.onclick = first;
  toggles[1]!.onclick = second;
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
  expect(action.checked).toBe(true);
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  toggles[1]!.disabled = true;
  await action.run();
  expect(second).toHaveBeenCalledTimes(2);
  expect(first).not.toHaveBeenCalled();
  expect(persistencePaletteItems()).toEqual([]);
});
