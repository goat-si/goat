// @vitest-environment jsdom
// The narrow-window overlays across workspace modes (modeOverlays.ts): the bot's split sheet opens only in bots mode, so
// leaving bots mode with a split open settles at once instead of reopening and closing it on every commit (the plain
// unit project has no compiler memoization, so the sheet opener is new on each render there).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useResponsiveSidebar, type ResponsiveSidebarState } from "../ui-state/useNarrowViewport.ts";
import { useModeOverlays } from "./modeOverlays.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const originalMatchMedia = window.matchMedia;
let root: Root | null = null;
let host: HTMLDivElement | null = null;
let renders = 0;
let latest!: { rightPanel: ResponsiveSidebarState; sidebar: ResponsiveSidebarState };

function Harness({ mode, splitThreadId }: { mode: "bots" | "threads" | "settings" | "fleet"; splitThreadId: string | null }) {
  renders += 1;
  const sidebar = useResponsiveSidebar(true, () => {});
  const rightPanel = useResponsiveSidebar(true, () => {});
  useModeOverlays({ botsMode: mode === "bots", modeHasSidebar: mode !== "fleet", splitThreadId, panelOpen: true, rightPanel, sidebar });
  latest = { rightPanel, sidebar };
  return null;
}

function show(mode: "bots" | "threads" | "settings" | "fleet", splitThreadId: string | null = "t-split") {
  renders = 0;
  act(() => root!.render(createElement(Harness, { mode, splitThreadId })));
}

beforeEach(() => {
  // Every query matches: the window is narrow for the sidebar and the bot's right panel alike.
  Object.defineProperty(window, "matchMedia", {
    configurable: true,
    writable: true,
    value: vi.fn((query: string) => ({ matches: true, media: query, onchange: null, addEventListener: () => {}, removeEventListener: () => {}, addListener: () => {}, removeListener: () => {}, dispatchEvent: () => true })),
  });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(() => {
  const mounted = root;
  if (mounted) act(() => mounted.unmount());
  root = null;
  host?.remove();
  host = null;
  Object.defineProperty(window, "matchMedia", { configurable: true, writable: true, value: originalMatchMedia });
});

describe("useModeOverlays on a narrow window", () => {
  it("opens the split sheet in bots mode, closes it when another mode shows without reopening it, and restores it back in bots", () => {
    show("bots");
    expect(latest.rightPanel.overlayOpen).toBe(true);

    show("settings");
    expect(latest.rightPanel.overlayHeld).toBe(false);
    expect(renders).toBeLessThan(5);

    show("threads");
    expect(latest.rightPanel.overlayHeld).toBe(false);
    expect(renders).toBeLessThan(5);

    show("bots");
    expect(latest.rightPanel.overlayOpen).toBe(true);
  });

  it("never holds the bot sheet outside bots mode, even when its toggle opens it there", () => {
    show("settings", null);
    act(() => latest.rightPanel.toggle());
    expect(latest.rightPanel.overlayHeld).toBe(false);

    // Back in bots mode nothing was left open to reappear.
    show("bots", null);
    expect(latest.rightPanel.overlayOpen).toBe(false);
  });

  it("closes the sidebar drawer in a mode without a sidebar and leaves it closed on return", () => {
    show("threads", null);
    act(() => latest.sidebar.toggle());
    expect(latest.sidebar.overlayOpen).toBe(true);

    show("fleet", null);
    expect(latest.sidebar.overlayHeld).toBe(false);

    show("threads", null);
    expect(latest.sidebar.overlayOpen).toBe(false);
  });
});
