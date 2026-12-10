// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { act, createElement, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  isGoat2RailCustomized,
  RailMorePopover,
  resolveGoat2RailDestinations,
  SidebarResizeHandle,
  useThreadSidebarWidth,
} from "../surfaces.ts";
import {
  addToRail,
  moveRailItem,
  removeFromRail,
  resetRailPrefs,
  setRailItemShown,
  UiStore,
} from "./uiState.ts";
import { readDomShortcutContext, resolveDailyShortcut } from "./shortcuts.ts";
import { NARROW_VIEWPORT_QUERY, useResponsiveSidebar } from "./useNarrowViewport.ts";
import { ThreadFrame } from "../threads/ThreadFrame.tsx";
import { TopBar, useTitlebarLeftLayout } from "../shell/TopBar.tsx";
import * as P from "../paper/parts.tsx";
import { popupRoot } from "../popup/popupRoot.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function createMatchMediaController(initialMatches: boolean) {
  let matches = initialMatches;
  const listeners = new Set<() => void>();
  const mql = {
    get matches() {
      return matches;
    },
    media: NARROW_VIEWPORT_QUERY,
    onchange: null,
    addEventListener: (_type: string, cb: () => void) => listeners.add(cb),
    removeEventListener: (_type: string, cb: () => void) => listeners.delete(cb),
    addListener: (cb: () => void) => listeners.add(cb),
    removeListener: (cb: () => void) => listeners.delete(cb),
    dispatchEvent: () => true,
  };
  const stub = vi.fn().mockImplementation((query: string) => {
    if (query === NARROW_VIEWPORT_QUERY) return mql;
    return {
      matches: false,
      media: query,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => true,
    };
  });
  Object.defineProperty(window, "matchMedia", { writable: true, configurable: true, value: stub });
  return {
    setMatches(next: boolean) {
      matches = next;
      act(() => {
        for (const listener of listeners) listener();
      });
    },
  };
}

beforeEach(() => {
  window.localStorage.clear();
  Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1440 });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
  vi.restoreAllMocks();
});

describe("G23 Item B: resizable second sidebar (useThreadSidebarWidth + SidebarResizeHandle)", () => {
  it("clamps width using v1's 640px main-content reserve (capped at 480px), persists to localStorage, and resets to 236", () => {
    let latest: ReturnType<typeof useThreadSidebarWidth> | null = null;
    function Harness() {
      latest = useThreadSidebarWidth({ insetLeft: 47, railWidth: 44, bellCount: 0 });
      return createElement("div", { "data-width": latest.width }, latest.probe);
    }

    render(createElement(Harness));
    expect(latest).not.toBeNull();
    expect(latest!.width).toBe(236);
    expect(latest!.minWidth).toBeGreaterThanOrEqual(168);
    expect(latest!.maxWidth).toBe(480);

    // Persists clamped value.
    act(() => latest!.setWidth(360));
    expect(latest!.width).toBe(360);
    expect(window.localStorage.getItem("chat_thread_sidebar_width")).toBe("360");

    // Clamps above maxWidth (480) and below minWidth (168).
    act(() => latest!.setWidth(999));
    expect(latest!.width).toBe(480);
    expect(window.localStorage.getItem("chat_thread_sidebar_width")).toBe("480");

    act(() => latest!.setWidth(90));
    expect(latest!.width).toBe(latest!.minWidth);

    // Matches v1 resolveThreadSidebarMaximumWidth on 900px (900 - 44 - 640 = 216) and 1024px (1024 - 44 - 640 = 340).
    Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 900 });
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(latest!.maxWidth).toBe(216);

    Object.defineProperty(window, "innerWidth", { writable: true, configurable: true, value: 1024 });
    act(() => {
      window.dispatchEvent(new Event("resize"));
    });
    expect(latest!.maxWidth).toBe(340);
    act(() => latest!.setWidth(450));
    expect(latest!.width).toBe(340);

    // Double-click / resetWidth restores 236px.
    act(() => latest!.resetWidth());
    expect(latest!.width).toBe(236);
    expect(window.localStorage.getItem("chat_thread_sidebar_width")).toBe("236");
  });

  it("keeps last written width in memory fallback when localStorage.setItem throws (private mode)", () => {
    const setItemSpy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
      throw new DOMException("QuotaExceededError", "QuotaExceededError");
    });

    let latest: ReturnType<typeof useThreadSidebarWidth> | null = null;
    function Harness() {
      latest = useThreadSidebarWidth({ insetLeft: 0, railWidth: 44, bellCount: 0, minWidth: 208 });
      return createElement("div", { "data-width": latest.width });
    }

    render(createElement(Harness));
    expect(latest!.minWidth).toBe(208);
    expect(latest!.width).toBe(236);

    act(() => latest!.setWidth(332));
    expect(setItemSpy).toHaveBeenCalled();
    expect(latest!.width).toBe(332);

    act(() => latest!.resetWidth());
    expect(latest!.width).toBe(236);
  });

  it("supports accessible separator attrs, keyboard ArrowLeft/ArrowRight (16px step), Home reset, and double-click reset", () => {
    const onCommitWidth = vi.fn();
    const onReset = vi.fn();
    const host = render(
      createElement(
        "div",
        { "data-shell-root": "" },
        createElement(SidebarResizeHandle, {
          width: 280,
          minWidth: 180,
          maxWidth: 480,
          onCommitWidth,
          onReset,
        }),
      ),
    );

    const sep = host.querySelector<HTMLDivElement>('[role="separator"][data-sidebar-resize-handle]');
    expect(sep).not.toBeNull();
    expect(sep?.getAttribute("aria-orientation")).toBe("vertical");
    expect(sep?.getAttribute("aria-label")).toBe("Resize sidebar");
    expect(sep?.getAttribute("aria-valuenow")).toBe("280");
    expect(sep?.getAttribute("aria-valuemin")).toBe("180");
    expect(sep?.getAttribute("aria-valuemax")).toBe("480");

    act(() => {
      sep!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    expect(onCommitWidth).toHaveBeenLastCalledWith(296);

    act(() => {
      sep!.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }));
    });
    expect(onCommitWidth).toHaveBeenLastCalledWith(264);

    act(() => {
      sep!.dispatchEvent(new KeyboardEvent("keydown", { key: "Home", bubbles: true }));
    });
    expect(onReset).toHaveBeenCalledTimes(1);

    act(() => {
      sep!.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
    expect(onReset).toHaveBeenCalledTimes(2);
  });

  it("mutates [data-thread-frame] --goat2-sidebar-width directly during live drag in ThreadMode (never shadowed by [data-shell-root])", () => {
    const onCommitWidth = vi.fn();
    const rafCallbacks: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafCallbacks.push(cb);
      return rafCallbacks.length;
    });
    vi.spyOn(window, "cancelAnimationFrame").mockImplementation(() => {});

    const host = render(
      createElement(
        "div",
        { "data-shell-root": "", style: { ["--goat2-sidebar-width" as string]: "256px" } },
        createElement(ThreadFrame, {
          rail: createElement("div"),
          main: createElement("div"),
          header: createElement("div"),
          lights: null,
          sidebar: createElement("div"),
          toggle: createElement("div"),
          bottom: {},
          panel: {},
          stamp: null,
          sidebarWidth: 256,
          sidebarResizeHandle: createElement(SidebarResizeHandle, {
            width: 256,
            minWidth: 180,
            maxWidth: 480,
            onCommitWidth,
            onReset: () => {},
          }),
        }),
      ),
    );

    const threadFrame = host.querySelector<HTMLDivElement>("[data-thread-frame]")!;
    const sep = host.querySelector<HTMLDivElement>("[data-sidebar-resize-handle]")!;
    sep.setPointerCapture = vi.fn();
    sep.hasPointerCapture = vi.fn(() => true);
    sep.releasePointerCapture = vi.fn();

    const makePointerEvent = (type: string, clientX: number) => {
      const ev = new MouseEvent(type, { bubbles: true, cancelable: true, button: 0, clientX });
      Object.defineProperty(ev, "pointerId", { value: 1 });
      return ev;
    };

    act(() => {
      sep.dispatchEvent(makePointerEvent("pointerdown", 300));
      sep.dispatchEvent(makePointerEvent("pointermove", 364));
      for (const cb of rafCallbacks.splice(0)) cb(16);
    });

    // Live drag updates [data-thread-frame] directly before pointerup!
    expect(threadFrame.style.getPropertyValue("--goat2-sidebar-width")).toBe("320px");
    expect(sep.getAttribute("aria-valuenow")).toBe("320");
    expect(onCommitWidth).not.toHaveBeenCalled();

    act(() => {
      sep.dispatchEvent(makePointerEvent("pointerup", 364));
    });
    expect(onCommitWidth).toHaveBeenCalledWith(320);
  });
});

describe("G23 Item C: narrow-window (< 768px) auto-collapse + overlay drawer", () => {
  it("auto-collapses inline sidebar below 768px without mutating desktop preference, toggles overlay, dismisses on Escape, and restores on widen", () => {
    const mm = createMatchMediaController(false);
    let desktopOpen = true;
    const toggleDesktop = vi.fn(() => {
      desktopOpen = !desktopOpen;
    });
    let state: ReturnType<typeof useResponsiveSidebar> | null = null;

    function Harness({ open }: { open: boolean }) {
      state = useResponsiveSidebar(open, toggleDesktop);
      return createElement("div", {
        "data-narrow": String(state.isNarrow),
        "data-inline": String(state.inlineOpen),
        "data-overlay": String(state.overlayOpen),
      });
    }

    const host = render(createElement(Harness, { open: desktopOpen }));
    expect(state!.isNarrow).toBe(false);
    expect(state!.inlineOpen).toBe(true);
    expect(state!.overlayOpen).toBe(false);
    expect(state!.effectiveOpen).toBe(true);

    // Narrow below 768px -> inline auto-collapses, desktop preference untouched.
    mm.setMatches(true);
    expect(state!.isNarrow).toBe(true);
    expect(state!.inlineOpen).toBe(false);
    expect(state!.overlayOpen).toBe(false);
    expect(state!.effectiveOpen).toBe(false);
    expect(toggleDesktop).not.toHaveBeenCalled();

    // Toggling while narrow opens overlay drawer instead of mutating desktopOpen.
    act(() => state!.toggle());
    expect(state!.overlayOpen).toBe(true);
    expect(state!.inlineOpen).toBe(false);
    expect(state!.effectiveOpen).toBe(true);
    expect(toggleDesktop).not.toHaveBeenCalled();

    // Pressing Escape dismisses overlay drawer.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(state!.overlayOpen).toBe(false);
    expect(state!.effectiveOpen).toBe(false);

    // Re-open overlay, then widen back >= 768px -> overlay closes and desktopOpen (true) is restored!
    act(() => state!.toggle());
    expect(state!.overlayOpen).toBe(true);
    mm.setMatches(false);
    expect(state!.isNarrow).toBe(false);
    expect(state!.overlayOpen).toBe(false);
    expect(state!.inlineOpen).toBe(true);
    expect(state!.effectiveOpen).toBe(true);
    expect(host.querySelector("[data-inline='true']")).not.toBeNull();
  });

  it("blocks stop_turn on Escape while [data-sidebar-overlay='true'] or [data-right-panel-overlay='true'] is mounted", () => {
    for (const attr of ["data-sidebar-overlay", "data-right-panel-overlay"] as const) {
      document.body.innerHTML = "";
      const overlay = document.createElement("div");
      overlay.setAttribute(attr, "true");
      document.body.appendChild(overlay);

      const escapeEvent = new KeyboardEvent("keydown", { key: "Escape", bubbles: true });
      const ctx = readDomShortcutContext(
        { target: document.body },
        { confirmDialogActive: false, canStopTurn: true, platform: "MacIntel", doc: document },
      );
      expect(ctx.hasOverlay).toBe(true);
      expect(resolveDailyShortcut(escapeEvent, ctx)).toBeNull();
    }
  });
});

describe("G23 Item D: railPrefs + unified RailMorePopover", () => {
  it("hides Routines and Fleet (now inside Settings) by default, offers no Activity destination until Part 10 builds it, keeps live + memory shown, and supports forge pullRequests context", () => {
    const store = new UiStore({}, "goat2-test-rail-defaults");
    expect(resolveGoat2RailDestinations(store.get().railPrefs)).toEqual([
      { id: "decisions", shown: true },
      { id: "usage", shown: true },
      { id: "pullRequests", shown: false },
      { id: "memory", shown: true },
      { id: "scheduled", shown: false },
      { id: "fleet", shown: false },
      { id: "artifacts", shown: false },
      { id: "media", shown: true },
      { id: "terminals", shown: true },
    ]);
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(false);

    // When forge is enabled, pullRequests defaults to shown without marking the rail customized.
    expect(resolveGoat2RailDestinations(store.get().railPrefs, { pullRequestsSupported: true })).toEqual([
      { id: "decisions", shown: true },
      { id: "usage", shown: true },
      { id: "pullRequests", shown: true },
      { id: "memory", shown: true },
      { id: "scheduled", shown: false },
      { id: "fleet", shown: false },
      { id: "artifacts", shown: false },
      { id: "media", shown: true },
      { id: "terminals", shown: true },
    ]);
    expect(isGoat2RailCustomized(store.get().railPrefs, { pullRequestsSupported: true })).toBe(false);

    // GOAT Artifacts P1-D: Artifacts joins the rail while the host has artifacts, without marking it customized.
    expect(resolveGoat2RailDestinations(store.get().railPrefs, { artifactsAvailable: true }).find((d) => d.id === "artifacts")?.shown).toBe(true);
    expect(isGoat2RailCustomized(store.get().railPrefs, { artifactsAvailable: true })).toBe(false);

    // Explicitly opting into a hidden destination (scheduled or fleet) marks the rail customized and shows it.
    store.set((s) => setRailItemShown(s, "scheduled", true));
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(true);
    expect(resolveGoat2RailDestinations(store.get().railPrefs).find((d) => d.id === "scheduled")?.shown).toBe(true);

    // Reset restores the clean defaults.
    store.set(() => resetRailPrefs());
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(false);
    expect(resolveGoat2RailDestinations(store.get().railPrefs).find((d) => d.id === "scheduled")?.shown).toBe(false);
    expect(resolveGoat2RailDestinations(store.get().railPrefs).find((d) => d.id === "fleet")?.shown).toBe(false);
  });

  it("supports show/hide, reorder up/down, reset via UiStore, and bot pin/unpin", () => {
    // Retired Activity destination (Part 10 builds the feed): prefs saved before 2026-12-10 that name it still resolve.
    const legacy = { order: ["activity", "fleet", "decisions"], shown: ["activity"], hidden: ["activity"] };
    const defaults = resolveGoat2RailDestinations(undefined);
    const resolved = resolveGoat2RailDestinations(legacy);
    expect(resolved.map((d) => d.id)).toEqual(["fleet", "decisions", "usage", "pullRequests", "memory", "scheduled", "artifacts", "media", "terminals"]);
    expect(isGoat2RailCustomized(legacy)).toBe(true);
    expect(isGoat2RailCustomized({ order: ["activity"], shown: ["activity"], hidden: [] })).toBe(false);
    expect(resolveGoat2RailDestinations({ order: ["activity"], shown: [], hidden: ["activity"] })).toEqual(defaults);
    const legacyStore = new UiStore({}, "goat2-test-rail-legacy-activity");
    legacyStore.set((s) => ({ ...s, railPrefs: legacy }));
    legacyStore.set((s) => moveRailItem(s, "decisions", -1));
    legacyStore.set((s) => setRailItemShown(s, "scheduled", true));
    const moved = resolveGoat2RailDestinations(legacyStore.get().railPrefs);
    expect(moved.map((d) => d.id).slice(0, 2)).toEqual(["decisions", "fleet"]);
    expect(moved.find((d) => d.id === "scheduled")?.shown).toBe(true);
    expect(moved.some((d) => (d.id as string) === "activity")).toBe(false);

    const store = new UiStore({}, "goat2-test-rail-prefs");
    expect(resolveGoat2RailDestinations(store.get().railPrefs).map((d) => d.id)).toEqual([
      "decisions",
      "usage",
      "pullRequests",
      "memory",
      "scheduled",
      "fleet",
      "artifacts",
      "media",
      "terminals",
    ]);
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(false);

    // Hide Inbox ("decisions") & Usage ("usage")
    store.set((s) => setRailItemShown(s, "decisions", false));
    store.set((s) => setRailItemShown(s, "usage", false));
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(true);
    const afterHide = resolveGoat2RailDestinations(store.get().railPrefs);
    expect(afterHide.find((d) => d.id === "decisions")?.shown).toBe(false);
    expect(afterHide.find((d) => d.id === "usage")?.shown).toBe(false);
    expect(afterHide.find((d) => d.id === "fleet")?.shown).toBe(false);

    // Move Fleet up two slots
    store.set((s) => moveRailItem(s, "fleet", -1));
    store.set((s) => moveRailItem(s, "fleet", -1));
    expect(resolveGoat2RailDestinations(store.get().railPrefs).map((d) => d.id)).toEqual([
      "decisions",
      "usage",
      "pullRequests",
      "fleet",
      "memory",
      "scheduled",
      "artifacts",
      "media",
      "terminals",
    ]);

    // Persisted reload keeps exact railPrefs
    const reloaded = new UiStore({}, "goat2-test-rail-prefs");
    expect(resolveGoat2RailDestinations(reloaded.get().railPrefs).map((d) => [d.id, d.shown])).toEqual([
      ["decisions", false],
      ["usage", false],
      ["pullRequests", false],
      ["fleet", false],
      ["memory", true],
      ["scheduled", false],
      ["artifacts", false],
      ["media", true],
      ["terminals", true],
    ]);

    // Reset restores defaults (live + memory shown; Routines & Fleet hidden)
    store.set(() => resetRailPrefs());
    expect(isGoat2RailCustomized(store.get().railPrefs)).toBe(false);
    expect(resolveGoat2RailDestinations(store.get().railPrefs).map((d) => [d.id, d.shown])).toEqual([
      ["decisions", true],
      ["usage", true],
      ["pullRequests", false],
      ["memory", true],
      ["scheduled", false],
      ["fleet", false],
      ["artifacts", false],
      ["media", true],
      ["terminals", true],
    ]);

    // Bot pin/unpin helpers
    store.set((s) => addToRail(s, "reviewer"));
    expect(store.get().railBots).toEqual(["reviewer"]);
    store.set((s) => removeFromRail(s, "reviewer"));
    expect(store.get().railBots).toEqual([]);
  });

  it("portals RailMorePopover to the shared popup root, cleanly toggles closed via trigger click, restores focus on Escape, and wires all 3 sections", async () => {
    const onPinBot = vi.fn();
    const onUnpinBot = vi.fn();
    const onToggleDestination = vi.fn();
    const onMoveDestination = vi.fn();
    const onResetDestinations = vi.fn();
    const onOpenInbox = vi.fn();

    function PopoverHarness() {
      const [open, setOpen] = useState(true);
      const anchorRef = useRef<HTMLDivElement>(null);
      return createElement(
        "div",
        { ref: anchorRef },
        createElement(
          "button",
          {
            type: "button",
            "data-test-trigger": "",
            onClick: () => setOpen((v) => !v),
          },
          "More",
        ),
        open
          ? createElement(RailMorePopover, {
              bots: [
                { botId: "main", name: "GOAT", line: "Main assistant", role: "main", face: createElement("span") },
                { botId: "reviewer", name: "Reviewer", line: "PR reviews", role: "worker", face: createElement("span") },
                { botId: "ops", name: "Ops", line: "Deployments", role: "worker", face: createElement("span") },
              ],
              railBots: ["reviewer"],
              onPinBot,
              onUnpinBot,
              destinations: [
                { id: "memory", label: "Memory", shown: true, live: true, icon: createElement("span"), onOpen: () => {} },
                { id: "decisions", label: "Inbox", shown: false, live: true, badgeCount: 3, icon: createElement("span"), onOpen: onOpenInbox },
                { id: "usage", label: "Usage", shown: false, live: false, icon: createElement("span"), onOpen: () => {} },
                { id: "fleet", label: "Fleet", shown: true, live: true, icon: createElement("span"), onOpen: () => {} },
              ],
              onToggleDestination,
              onMoveDestination,
              onResetDestinations,
              isCustomized: true,
              anchorRef,
              onClose: () => setOpen(false),
            })
          : null,
      );
    }

    const host = render(createElement(PopoverHarness));
    // Exercise the first open before idle preload, then the synchronous reopen below.
    await act(async () => { await vi.dynamicImportSettled(); });

    // Portaled into the shared popup root under document.body (gap G33: one popup layer), outside host, position fixed.
    const popover = document.body.querySelector<HTMLDivElement>("[data-rail-more-popover]");
    expect(popover).not.toBeNull();
    expect(popover?.parentElement).toBe(popupRoot());
    expect(popupRoot().parentElement).toBe(document.body);
    expect(host.contains(popover)).toBe(false);
    expect(popover?.style.position).toBe("fixed");
    expect(popover?.style.zIndex).toBe("60");

    // Clicking the trigger button (pointerdown + click) cleanly toggles closed instead of close-then-reopen!
    const trigger = host.querySelector<HTMLButtonElement>("[data-test-trigger]")!;
    act(() => {
      trigger.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true }));
      trigger.click();
    });
    expect(document.body.querySelector("[data-rail-more-popover]")).toBeNull();

    // Re-open via trigger click
    act(() => trigger.click());
    expect(document.body.querySelector("[data-rail-more-popover]")).not.toBeNull();

    // Planned hidden destination does NOT highlight on pointerenter
    const usageJump = document.body.querySelector<HTMLButtonElement>('[data-rail-hidden-jump="usage"]')!;
    const bgBefore = usageJump.style.backgroundColor;
    act(() => {
      usageJump.dispatchEvent(new MouseEvent("pointerenter", { bubbles: true }));
    });
    expect(usageJump.style.backgroundColor).toBe(bgBefore);

    // Section 2: Main bot is locked; Reviewer unpins; Ops pins.
    const mainBtn = document.body.querySelector<HTMLButtonElement>('[data-rail-option="main"]');
    expect(mainBtn?.disabled).toBe(true);
    expect(mainBtn?.textContent).toContain("Always on rail");
    expect(document.body.querySelector("[data-rail-bot-locked]")).not.toBeNull();

    act(() => document.body.querySelector<HTMLButtonElement>('[data-rail-option="reviewer"]')!.click());
    expect(onUnpinBot).toHaveBeenCalledWith("reviewer");

    act(() => document.body.querySelector<HTMLButtonElement>('[data-rail-option="ops"]')!.click());
    expect(onPinBot).toHaveBeenCalledWith("ops");

    // Section 3: Toggle switch, Up/Down reorder, Reset to defaults.
    const inboxSwitch = document.body.querySelector<HTMLButtonElement>('[data-rail-toggle="decisions"]');
    expect(inboxSwitch?.getAttribute("aria-checked")).toBe("false");
    act(() => inboxSwitch!.click());
    expect(onToggleDestination).toHaveBeenCalledWith("decisions", true);

    act(() => document.body.querySelector<HTMLButtonElement>('[data-rail-move-up="fleet"]')!.click());
    expect(onMoveDestination).toHaveBeenCalledWith("fleet", -1);

    expect(document.body.querySelector<HTMLButtonElement>('[data-rail-move-up="memory"]')?.disabled).toBe(true);

    act(() => document.body.querySelector<HTMLButtonElement>("[data-rail-reset]")!.click());
    expect(onResetDestinations).toHaveBeenCalledTimes(1);

    // Escape closes popover and restores focus to trigger!
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.body.querySelector("[data-rail-more-popover]")).toBeNull();
    expect(document.activeElement).toBe(trigger);

    // Re-open and test Section 1 Hidden destination quick-jump closes without un-hiding.
    act(() => trigger.click());
    const hiddenJump = document.body.querySelector<HTMLButtonElement>('[data-rail-hidden-jump="decisions"]')!;
    expect(hiddenJump.textContent).toContain("Inbox");
    expect(hiddenJump.textContent).toContain("3");
    act(() => hiddenJump.click());
    expect(onOpenInbox).toHaveBeenCalledTimes(1);
    expect(document.body.querySelector("[data-rail-more-popover]")).toBeNull();
  });
});

describe("G23 Items A & C + R1 guards: ThreadFrame, FleetSidebar, SideChat gutters, and ExpandedImageDialog portal", () => {
  it("renders ThreadFrame data-rail-col as flex-column anchored to bottom and supports overlay scrim", () => {
    const onDismissOverlay = vi.fn();
    const host = render(
      createElement(ThreadFrame, {
        rail: createElement("div", { "data-test-rail": "" }),
        main: createElement("div"),
        header: createElement("div"),
        lights: null,
        sidebar: createElement("div", { "data-test-sidebar": "" }),
        toggle: createElement("div"),
        bottom: {},
        panel: {},
        stamp: null,
        sidebarWidth: 256,
        sidebarOverlay: true,
        onDismissOverlay,
      }),
    );

    const railCol = host.querySelector<HTMLDivElement>("[data-rail-col]");
    expect(railCol).not.toBeNull();
    expect(railCol?.style.display).toBe("flex");
    expect(railCol?.style.flexDirection).toBe("column");
    expect(railCol?.style.bottom).toBe("0px");
    expect(railCol?.style.top).toBe("40px");

    const workspaceRow = host.querySelector<HTMLDivElement>("[data-workspace-row]");
    expect(workspaceRow?.style.left).toBe("44px");

    const scrim = host.querySelector<HTMLDivElement>("[data-sidebar-scrim]");
    expect(scrim).not.toBeNull();
    act(() => scrim!.click());
    expect(onDismissOverlay).toHaveBeenCalledTimes(1);

    const overlayCol = host.querySelector<HTMLDivElement>('[data-sidebar-col][data-sidebar-overlay="true"]');
    expect(overlayCol).not.toBeNull();
  });

  it("wires fluid gutters on ancestor containers, portals ExpandedImageDialog, and lets FleetSidebar fill resizable width", () => {
    const srcRoot = path.resolve(import.meta.dirname, "..");

    const timelineSrc = fs.readFileSync(path.join(srcRoot, "timeline/V1ThreadTimeline.tsx"), "utf8");
    expect(timelineSrc).toContain('data-goat2-timeline-root=""');
    expect(timelineSrc).toContain("min-w-0");

    const entryCss = fs.readFileSync(path.join(srcRoot, "lift-entry.css"), "utf8");
    expect(entryCss).toContain("[data-v1] [data-goat2-timeline-root]");
    expect(entryCss).toContain("container: goat2-markdown-pane / inline-size;");
    expect(entryCss).toContain("padding-inline: clamp(16px, 4.5cqi, 48px);");
    // Composer sets its own fluid paddingInline directly without !important or self container-type.
    expect(entryCss).not.toMatch(/\[data-v1\]\[data-goat2-composer\]/);

    const composerSrc = fs.readFileSync(path.join(srcRoot, "composer/V1ThreadComposer.tsx"), "utf8");
    // Footer row keeps its fluid base gutters; the GOAT 1 narrow compacting (ComposerControlsBar: <=560px mode and
    // effort go icon-only, <=420px the model label too) is layered on in the same cn() call.
    expect(composerSrc).toContain('"flex min-w-0 flex-nowrap items-center justify-between gap-0 overflow-visible ps-1.5 pe-2 pb-1.5 [--composer-control-text-scale:0.8]",');
    expect(composerSrc).toContain("@max-[560px]/composer-surface:[&_[data-model-effort-label]]:sr-only");
    expect(composerSrc).toContain("@max-[420px]/composer-surface:[&_[data-model-chip-label]]:hidden!");
    expect(composerSrc).toContain('className="ms-0 flex shrink-0 flex-nowrap items-center justify-end gap-0.5"');
    expect(composerSrc).toContain("clamp(12px, 3.5cqi, 24px)");

    const sideChatSrc = fs.readFileSync(path.join(srcRoot, "sideChat/V1SideChatSurface.tsx"), "utf8");
    expect(sideChatSrc).toContain('containerType: "inline-size"');

    const threadColumnSrc = fs.readFileSync(path.join(srcRoot, "threads/thread-mode/ThreadColumn.tsx"), "utf8");
    expect(threadColumnSrc).toContain('data-thread-main=""');
    expect(threadColumnSrc).toContain('containerType: "inline-size"');

    const expandedImgSrc = fs.readFileSync(path.join(srcRoot, "components/chat/ExpandedImageDialog.tsx"), "utf8");
    expect(expandedImgSrc).toContain("createPortal(dialog, v1PortalRoot())");

    const fleetScreenSrc = fs.readFileSync(path.join(srcRoot, "fleet/FleetScreen.tsx"), "utf8");
    expect(fleetScreenSrc).toContain('<nav aria-label={tr("fleet.sidebar.ariaLabel")}');
    expect(fleetScreenSrc).toContain('width: "100%"');
    expect(fleetScreenSrc).not.toMatch(/<nav aria-label=\{tr\("fleet\.sidebar\.ariaLabel"\)\}[^>]*width:\s*256/);

    // DECISIONS 2143e084920: the rail has one Account menu and no Search icon. The footer is its default position.
    // Compact Option 1 redesign: RailAccountMenu no longer dumps all 14 LIVE_SETTINGS_SECTIONS in the popover.
    // The app shell is App.tsx and the modules it re-exports from src/app/.
    const appSrc = [path.join(srcRoot, "App.tsx"), ...fs.readdirSync(path.join(srcRoot, "app")).filter((f) => f.endsWith(".tsx")).map((f) => path.join(srcRoot, "app", f))]
      .map((file) => fs.readFileSync(file, "utf8"))
      .join("\n");
    expect(appSrc).not.toContain("P.RailSearch");
    expect(appSrc).not.toContain("LIVE_SETTINGS_SECTIONS");
    expect(appSrc).toContain("settingsPath={ui.settingsPath ?? SETTINGS_GENERAL_PATH}");
    // e2e/workspace-rail-order.spec.ts checks the rendered scrolling region's flex sizing.
    // RailMemory is live and opens Settings > Memory directly without plannedProps.
    expect(appSrc).toMatch(/memory:\s*\{[\s\S]*?live:\s*true[\s\S]*?SETTINGS_MEMORY_PATH/);
    expect(appSrc).not.toContain('<P.RailMemory key="memory" button={plannedProps("library-memory")}');
    // R3 P2: V1CommandPalette.onToggleRightPanel routes via toggleBotRightPanel & narrow overlay closes on mode switch / Cmd+W.
    // The mode switch closes it through useModeOverlays (its behavior: app/modeOverlays.test.tsx).
    expect(appSrc).toContain('useModeOverlays({ botsMode: ui.mode === "bots", modeHasSidebar, splitThreadId, panelOpen: ui.panelOpen, rightPanel: responsiveRightPanel, sidebar: responsiveSidebar });');
    // Keys pressed in the app and chords forwarded out of a focused web page share one deps factory.
    expect(appSrc).toMatch(/const deps = \(\) => \(\{[\s\S]*?toggleBotRightPanel,\s*closeRightPanelOverlay,[^}]*\}\);/);
    expect(appSrc).toContain("dispatchDailyShortcut(e, deps());");
    expect(appSrc).toContain("dispatchForwardedCommand(command, deps());");
    const dispatchSrc = fs.readFileSync(path.join(srcRoot, "ui-state/v1ShortcutsDispatch.ts"), "utf8");
    expect(dispatchSrc).toContain("else if (cur.rightPanelOverlayOpen && deps.closeRightPanelOverlay) deps.closeRightPanelOverlay();");
    expect(appSrc).toMatch(/onToggleRightPanel=\{[\s\S]*?toggleBotRightPanel\(\)/);

    const appCss = fs.readFileSync(path.join(srcRoot, "app.css"), "utf8");
    expect(appCss).toContain('[data-frame] > div > div > div:first-child:has(~ [data-card=""])');
    // A :has() tested on every div in the frame restyles whole subtrees on each DOM insertion (perf_timeline_layout).
    expect(appCss).not.toContain('div:has(> [data-card=""])');
    expect(appCss).toContain('[data-thread-frame] [data-rail-col]');
    // Shared TopBar Electron 44 drag-region parity.
    expect(appCss).toContain("[data-desktop] [data-topbar] a");
    expect(appCss).toContain('[data-desktop] [data-topbar] [role="tab"]');
    expect(appCss).toContain("@layer base");
    expect(appCss).toContain("[data-desktop] [data-topbar] > *");
    expect(appCss).toContain("[data-desktop] [data-right-panel-tabbar] > *");
    expect(appCss).toContain("[data-desktop] [data-topbar-left-drag]");
  });

  it("publishes data-sidebar-state and collapsed titlebar left-edge CSS vars on ThreadFrame", () => {
    const host = render(
      createElement(ThreadFrame, {
        rail: createElement("div"),
        main: createElement("div"),
        header: createElement("div"),
        lights: null,
        sidebar: null,
        toggle: createElement("div"),
        bottom: {},
        panel: {},
        stamp: null,
        sidebarWidth: 0,
        headerInset: 191,
        collapsedInset: 191,
      }),
    );

    const frame = host.querySelector<HTMLDivElement>("[data-thread-frame]");
    expect(frame?.getAttribute("data-sidebar-state")).toBe("collapsed");
    expect(frame?.style.getPropertyValue("--workspace-titlebar-content-left")).toBe("191px");
    expect(frame?.style.getPropertyValue("--workspace-collapsed-brand-inline-size")).toBe("0px");
    expect(host.querySelector("[data-topbar-left-drag]")).not.toBeNull();
  });

  it("renders docked left-rounded 14px nested sheets (zero right/bottom floating gap) with whisper-quiet rims and hover-reveal resize borders on ThreadFrame and P.Frame", () => {
    const threadHost = render(
      createElement(ThreadFrame, {
        rail: createElement("div"),
        main: createElement("div", { "data-test-thread-main": "" }),
        header: createElement("div"),
        lights: null,
        sidebar: createElement("div"),
        toggle: createElement("div"),
        bottom: {},
        panel: {},
        stamp: null,
        sidebarWidth: 236,
        sidebarResizeHandle: createElement(SidebarResizeHandle, {
          width: 236,
          minWidth: 168,
          maxWidth: 480,
          onCommitWidth: () => {},
          onReset: () => {},
        }),
      }),
    );

    const threadWell = threadHost.querySelector<HTMLDivElement>("[data-main-well]");
    expect(threadWell).not.toBeNull();
    expect(threadWell?.style.borderTopLeftRadius).toBe("var(--well-radius)");
    expect(threadWell?.style.borderBottomLeftRadius).toBe("var(--well-radius)");
    expect(threadWell?.style.borderTopRightRadius).toBe("");
    expect(threadWell?.style.borderBottomRightRadius).toBe("");
    expect(threadWell?.style.borderLeftWidth).toBe("1px");
    expect(threadWell?.style.borderTopWidth).toBe("1px");
    expect(threadWell?.style.borderLeftColor).toBe("var(--well-rim)");
    expect(threadWell?.style.borderTopColor).toBe("var(--well-rim-top)");
    expect(threadWell?.style.top).toBe("40px");
    expect(threadWell?.style.bottom).toBe("0px");
    expect(threadWell?.style.right).toBe("0px");
    expect(threadWell?.style.left).toBe("0px");
    expect(threadWell?.style.overflow).toBe("clip");
    expect(threadWell?.style.boxShadow).toBe("");

    const chatColumn = threadHost.querySelector<HTMLDivElement>("[data-chat-column]");
    expect(chatColumn?.style.backgroundColor).toBe("var(--surface-shell)");
    expect(chatColumn?.style.backgroundImage).toContain("var(--surface-sidebar)");
    expect(chatColumn?.style.backgroundPosition).toBe("left bottom");

    const workspaceBg = threadHost.querySelector<HTMLDivElement>("[data-workspace-bg]");
    expect(workspaceBg).not.toBeNull();
    expect(workspaceBg?.style.backgroundColor).toBe("var(--surface-sidebar)");
    expect(workspaceBg?.style.borderTopLeftRadius).toBe("var(--well-radius)");
    expect(workspaceBg?.style.borderBottomLeftRadius).toBe("var(--well-radius)");
    expect(workspaceBg?.style.borderLeftColor).toBe("var(--shell-rim)");
    expect(workspaceBg?.style.borderTopColor).toBe("var(--well-rim-top)");
    expect(workspaceBg?.style.bottom).toBe("0px");
    expect(threadHost.querySelector("[data-bottom-merge-fade]")).toBeNull();

    const handle = threadHost.querySelector<HTMLDivElement>("[data-sidebar-resize-handle]");
    expect(handle?.style.top).toBe("var(--sidebar-resize-top, 14px)");
    expect(handle?.style.bottom).toBe("var(--sidebar-resize-bottom, 14px)");

    // Hovering the resize handle illuminates the docked main well's curved left rim.
    act(() => {
      handle?.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
    });
    expect(threadWell?.getAttribute("data-edge-hover")).toBe("true");
    act(() => {
      handle?.dispatchEvent(new MouseEvent("mouseout", { bubbles: true }));
    });
    expect(threadWell?.getAttribute("data-edge-hover")).toBeNull();

    cleanup?.();
    cleanup = null;

    const frameHost = render(
      createElement(P.Frame, {
        top: createElement("div"),
        rail: createElement("div"),
        sidebar: createElement(P.Sidebar, { children: createElement("div") }),
        main: createElement("div", { "data-test-frame-main": "" }),
      }),
    );

    const card = frameHost.querySelector<HTMLDivElement>("[data-card]");
    expect(card).not.toBeNull();
    expect(card?.style.backgroundColor).toBe("var(--surface-sidebar)");
    expect(card?.style.borderTopLeftRadius).toBe("var(--well-radius)");
    expect(card?.style.borderBottomLeftRadius).toBe("var(--well-radius)");
    expect(card?.style.borderLeftWidth).toBe("1px");
    expect(card?.style.borderTopWidth).toBe("1px");
    expect(card?.style.borderLeftColor).toBe("var(--shell-rim)");
    expect(card?.style.borderTopColor).toBe("var(--well-rim-top)");

    const sidebar = frameHost.querySelector<HTMLDivElement>("[data-sidebar]");
    expect(sidebar).not.toBeNull();
    expect(sidebar?.style.backgroundColor).toBe("var(--surface-sidebar)");
    expect(sidebar?.style.borderRightWidth).toBe("");

    const frameWell = frameHost.querySelector<HTMLDivElement>("[data-main-well]");
    expect(frameWell).not.toBeNull();
    expect(frameWell?.style.backgroundColor).toBe("var(--surface-well)");
    expect(frameWell?.style.borderTopLeftRadius).toBe("var(--well-radius)");
    expect(frameWell?.style.borderBottomLeftRadius).toBe("var(--well-radius)");
    expect(frameWell?.style.borderLeftWidth).toBe("1px");
    expect(frameWell?.style.borderTopWidth).toBe("1px");
    expect(frameWell?.style.borderLeftColor).toBe("var(--well-rim)");
    expect(frameWell?.style.borderTopColor).toBe("var(--well-rim-top)");
    expect(frameWell?.style.margin).toBe("0px");
    expect(frameWell?.style.overflow).toBe("clip");
    expect(frameWell?.style.boxShadow).toBe("");
    expect(frameHost.querySelector("[data-bottom-merge-fade]")).toBeNull();

    const srcRoot = path.resolve(import.meta.dirname, "..");
    const appCss = fs.readFileSync(path.join(srcRoot, "app.css"), "utf8");
    expect(appCss).toContain("--well-radius: 14px;");
    expect(appCss).not.toContain("[data-bottom-merge-fade");
    expect(appCss).toContain('[data-resizable-sidebar=""] > [data-sidebar-resize-handle=""]');
    expect(appCss).toContain("--sidebar-resize-top: 14px;");
    expect(appCss).toContain('[data-thread-frame] [data-sidebar-resize-handle=""]');
    expect(appCss).toContain("--sidebar-resize-top: 54px;");
    expect(appCss).toContain("--sidebar-resize-bottom: 14px;");
    expect(appCss).toContain('[data-main-well=""][data-edge-hover="true"]');

    const settingsNavSrc = fs.readFileSync(path.join(srcRoot, "settings/SettingsNav.tsx"), "utf8");
    expect(settingsNavSrc).not.toMatch(/data-settings-nav=""[\s\S]{0,240}borderRight/);
  });
});

describe("macOS top-left chrome follows the page zoom and full screen (traffic lights never cover the sidebar toggle)", () => {
  afterEach(() => {
    delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  });

  function installMacDesktop(generation: "tahoe" | "sequoia") {
    const state = { zoom: 1, fullscreen: false };
    const listeners = new Set<(fullscreen: boolean) => void>();
    window.goat2Desktop = {
      platform: "darwin",
      revealWindow: async () => undefined,
      setNotificationBadge: async () => undefined,
      getWindowZoomFactor: () => state.zoom,
      getWindowFullscreenState: () => state.fullscreen,
      onWindowFullscreenStateChange: (listener) => {
        listeners.add(listener);
        return () => listeners.delete(listener);
      },
      getMacosTitlebarMetrics: () => ({ generation, buttonsRightEdge: generation === "tahoe" ? 76 : 70 }),
    };
    return {
      zoom(next: number) {
        state.zoom = next;
        act(() => {
          window.dispatchEvent(new Event("resize"));
        });
      },
      fullscreen(next: boolean) {
        state.fullscreen = next;
        act(() => {
          for (const listener of listeners) listener(next);
        });
      },
    };
  }

  function Harness() {
    const layout = useTitlebarLeftLayout();
    const sidebar = useThreadSidebarWidth({ insetLeft: layout.insetLeft, railWidth: 44, bellCount: 0 });
    return createElement(
      "div",
      { "data-collapsed-inset": sidebar.collapsedInset, "data-inset-left": layout.insetLeft },
      createElement(TopBar, {
        lights: createElement("div", { "data-no-drag": "", style: { width: 52, height: 12 } }),
        controlsLeft: layout.controlsLeft,
        sidebarOpen: false,
        expandedWithSidebar: false,
        onToggleSidebar: () => {},
        onOpenGoat: () => {},
        title: "Workspace",
      }),
    );
  }

  const toggleLeft = (host: HTMLElement) =>
    Number.parseFloat(host.querySelector<HTMLElement>("[data-topleft]")!.style.paddingLeft);

  it("moves the toggle past the green light at 75/80/90/100/125% zoom on Tahoe and Sequoia, and the sidebar inset with it", () => {
    for (const generation of ["tahoe", "sequoia"] as const) {
      const mac = installMacDesktop(generation);
      const host = render(createElement(Harness));
      const clearance = (generation === "tahoe" ? 76 : 70) + 18;
      for (const zoom of [0.75, 0.8, 0.9, 1, 1.25]) {
        mac.zoom(zoom);
        const left = toggleLeft(host);
        expect(left * zoom, generation + " at " + zoom).toBeGreaterThanOrEqual(clearance);
        const root = host.firstElementChild as HTMLElement;
        expect(Number(root.dataset.insetLeft)).toBe(left - 44);
        // The collapsed header starts after the toggle row, never under it.
        expect(Number(root.dataset.collapsedInset)).toBeGreaterThanOrEqual(left - 44 + 12);
      }
      // The traffic-light placeholder sits out of the flow: it no longer sets the toggle at a fixed 16 + 52 + 23 = 91px.
      const lights = host.querySelector<HTMLElement>("[data-topbar-lights]");
      expect(lights?.style.position).toBe("absolute");
      cleanup?.();
      cleanup = null;
      delete (window as { goat2Desktop?: unknown }).goat2Desktop;
    }
  });

  it("collapses to the compact 8px offset in native full screen and comes back when it ends", () => {
    const mac = installMacDesktop("tahoe");
    const host = render(createElement(Harness));
    expect(toggleLeft(host)).toBe(94);
    mac.fullscreen(true);
    expect(toggleLeft(host)).toBe(8);
    mac.fullscreen(false);
    mac.zoom(0.8);
    expect(toggleLeft(host)).toBe(118);
  });
});

