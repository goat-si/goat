// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ThreadCard } from "@goat2/contracts-rs";
import type { BotRowData } from "../host/store.ts";
import { resolveDailyShortcut, type DailyShortcutContext, type ShortcutKeyEventLike } from "./shortcuts.ts";
import { DEFAULT_UI, type UiState } from "./uiState.ts";
import {
  dispatchDailyShortcut,
  dispatchForwardedCommand,
  liveDailyShortcutLookup,
  type DispatchableKeyboardEvent,
} from "./v1ShortcutsDispatch.ts";

const ctx = (patch: Partial<DailyShortcutContext> = {}): DailyShortcutContext => ({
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

const key = (k: string, patch: Partial<ShortcutKeyEventLike> = {}): ShortcutKeyEventLike =>
  ({ key: k, metaKey: false, ctrlKey: false, altKey: false, shiftKey: false, ...patch });

const event = (k: string, patch: Partial<ShortcutKeyEventLike> = {}): DispatchableKeyboardEvent & { prevented: () => boolean } => {
  let prevented = false;
  return { ...key(k, patch), preventDefault: () => { prevented = true; }, prevented: () => prevented };
};

// macOS Option changes the produced character (Option+1 is "¡"); the physical code stays Digit1.
const MAC_OPTION_DIGITS = ["¡", "™", "£", "¢", "∞", "§", "¶", "•", "ª"];

function harness(ui: Partial<UiState>, extra: { rows?: BotRowData[]; cards?: Record<string, ThreadCard> } = {}) {
  const patches: Array<Partial<UiState>> = [];
  const rows = extra.rows ?? [];
  const deps = {
    state: { ui: { ...DEFAULT_UI, ...ui } as UiState, rows, main: rows.find((r) => r.role === "main") ?? null, bot: null, cards: extra.cards ?? {}, projects: [] },
    client: { command: vi.fn(async () => ({ ok: true as const, value: undefined })) } as never,
    setUi: (patch: Partial<UiState> | ((prev: UiState) => Partial<UiState>)) => {
      patches.push(typeof patch === "function" ? patch(deps.state.ui) : patch);
    },
    toggleSidebar: vi.fn(),
    lookup: liveDailyShortcutLookup,
    doc: document,
    platform: "MacIntel",
    confirmDialogActive: false,
  };
  return { deps, patches };
}

/** The far-left rail as Workspace renders it: every destination carries its rail slot. */
function mountRail(): Array<ReturnType<typeof vi.fn>> {
  const rail = document.createElement("div");
  rail.setAttribute("data-rail", "");
  const clicks: Array<ReturnType<typeof vi.fn>> = [];
  for (const [slot, label] of ["Main bot", "Threads", "Inbox", "Artifacts"].entries()) {
    const button = document.createElement("button");
    button.setAttribute("data-rail-slot", String(slot));
    button.textContent = label;
    const spy = vi.fn();
    button.addEventListener("click", spy);
    clicks.push(spy);
    rail.append(button);
  }
  // More and the account menu sit in the rail without a slot.
  const more = document.createElement("button");
  more.setAttribute("data-rail-hover-target", "");
  rail.append(more);
  document.body.append(rail);
  return clicks;
}

beforeEach(() => { document.body.innerHTML = ""; localStorage.clear(); });
afterEach(() => { document.body.innerHTML = ""; localStorage.clear(); });

describe("Cmd+1..9 inner sidebar vs Cmd+Option+1..9 far-left rail: resolver", () => {
  it("resolves Cmd+N to the inner sidebar and Cmd+Option+N to the rail on macOS", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      for (let n = 1; n <= 9; n += 1) {
        expect(resolveDailyShortcut(key(String(n), { metaKey: true, code: `Digit${n}` }), ctx(), lookup)).toEqual({ type: "jump_slot", index: n - 1 });
        expect(resolveDailyShortcut(key(MAC_OPTION_DIGITS[n - 1]!, { metaKey: true, altKey: true, code: `Digit${n}` }), ctx(), lookup)).toEqual({ type: "jump_rail", index: n - 1 });
      }
    }
  });

  it("resolves Ctrl+N to the inner sidebar and Ctrl+Alt+N to the rail on Windows and Linux", () => {
    for (const platform of ["Win32", "Linux x86_64"]) {
      for (const lookup of [undefined, liveDailyShortcutLookup]) {
        expect(resolveDailyShortcut(key("3", { ctrlKey: true, code: "Digit3" }), ctx({ platform }), lookup)).toEqual({ type: "jump_slot", index: 2 });
        expect(resolveDailyShortcut(key("3", { ctrlKey: true, altKey: true, code: "Digit3" }), ctx({ platform }), lookup)).toEqual({ type: "jump_rail", index: 2 });
        // Cmd (Meta) chords are not the mod key off macOS.
        expect(resolveDailyShortcut(key("3", { metaKey: true, altKey: true, code: "Digit3" }), ctx({ platform }), lookup)).toBeNull();
      }
    }
  });

  it("never treats AltGr characters (Ctrl+Alt on European Windows layouts) as a rail jump", () => {
    // German layout: AltGr+7 types "{"; Windows reports it as Ctrl+Alt with AltGraph set.
    const altGr = key("{", { ctrlKey: true, altKey: true, code: "Digit7", getModifierState: (name) => name === "AltGraph" });
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(altGr, ctx({ platform: "Win32" }), lookup)).toBeNull();
    }
  });

  it("keeps Cmd+Shift+3/4 (macOS screenshots) and Cmd+Option+Shift+N free", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(key("#", { metaKey: true, shiftKey: true, code: "Digit3" }), ctx(), lookup)).toBeNull();
      expect(resolveDailyShortcut(key("$", { metaKey: true, shiftKey: true, code: "Digit4" }), ctx(), lookup)).toBeNull();
      expect(resolveDailyShortcut(key("‹", { metaKey: true, altKey: true, shiftKey: true, code: "Digit3" }), ctx(), lookup)).toBeNull();
    }
  });

  it("holds both chords while a dialog, menu or the command palette is open", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(key("1", { metaKey: true, code: "Digit1" }), ctx({ hasOverlay: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(key("¡", { metaKey: true, altKey: true, code: "Digit1" }), ctx({ hasOverlay: true }), lookup)).toBeNull();
    }
  });

  it("leaves Ctrl+Alt+digit to a focused terminal", () => {
    for (const lookup of [undefined, liveDailyShortcutLookup]) {
      expect(resolveDailyShortcut(key("2", { ctrlKey: true, altKey: true, code: "Digit2" }), ctx({ platform: "Linux x86_64", inTerminal: true }), lookup)).toBeNull();
      expect(resolveDailyShortcut(key("™", { metaKey: true, altKey: true, code: "Digit2" }), ctx({ inTerminal: true }), lookup)).toBeNull();
    }
  });
});

describe("Cmd+Option+1..9 far-left rail dispatch", () => {
  it("does nothing past the last rail slot or while an overlay is open", () => {
    const railClicks = mountRail();
    const { deps } = harness({ mode: "threads" });
    const ninth = event("ª", { metaKey: true, altKey: true, code: "Digit9" });
    expect(dispatchDailyShortcut(ninth, deps)).toBe(false);
    expect(ninth.prevented()).toBe(false);
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    dialog.setAttribute("data-slot", "dialog-popup");
    document.body.append(dialog);
    expect(dispatchDailyShortcut(event("¡", { metaKey: true, altKey: true, code: "Digit1" }), deps)).toBe(false);
    for (const click of railClicks) expect(click).not.toHaveBeenCalled();
  });

  it("runs a rail jump the desktop forwarded out of a focused web page", () => {
    const railClicks = mountRail();
    const { deps } = harness({ mode: "threads" });
    expect(dispatchForwardedCommand("rail.jump.3", deps)).toBe(true);
    expect(railClicks[2]).toHaveBeenCalledOnce();
  });
});
