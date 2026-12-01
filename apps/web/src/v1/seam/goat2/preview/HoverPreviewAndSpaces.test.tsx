// @vitest-environment jsdom
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../../host/client";
import { demoWorld } from "../../../../host/demoWorld";
import { FakeHost } from "../../../../host/fakeHost";
import { HostProvider } from "../../../../host/HostProvider";
import { memoryStorage } from "../../../../host/outbox";
import { selectThreadRightPanelState, useRightPanelStore } from "../../../rightPanelStore";
import { V1Boundary } from "../../V1Boundary";
import {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
} from "../../previewStateStore";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "../browser/agentCursorStore";
import { rightPanelThreadRef, V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { SidebarThreadHoverPreview } from "./SidebarThreadHoverPreview";
import {
  resetSpaceThumbnailsForTests,
  setSpacePreviewThumbnail,
} from "./spacePreviewModel";
import { DEFAULT_HOVER_CLOSE_DELAY_MS, DEFAULT_HOVER_OPEN_DELAY_MS } from "./useHoverPreviewIntent";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

if (typeof globalThis.ResizeObserver === "undefined") {
  globalThis.ResizeObserver = class {
    observe() {}
    unobserve() {}
    disconnect() {}
  };
}
if (typeof Element.prototype.getAnimations !== "function") {
  Element.prototype.getAnimations = () => [];
}
if (typeof window.matchMedia !== "function") {
  window.matchMedia = () =>
    ({
      matches: false,
      media: "",
      onchange: null,
      addEventListener: () => undefined,
      removeEventListener: () => undefined,
      addListener: () => undefined,
      removeListener: () => undefined,
      dispatchEvent: () => false,
    }) as MediaQueryList;
}

const makeCursor = (
  targetId: string,
  phase: AgentCursorSnapshot["phase"],
  extra: Partial<AgentCursorSnapshot> = {},
): AgentCursorSnapshot => ({
  identity: {
    environmentId: "goat2-local",
    runId: "run-1",
    turnId: "turn-1",
    targetId,
    generation: 1,
    sequence: 1,
  },
  phase,
  point: { fx: 0.5, fy: 0.5 },
  label: "Browser Agent",
  ...extra,
});

const THREAD_A = "hover-preview-a";
const THREAD_B = "hover-preview-b";
const refA = rightPanelThreadRef(THREAD_A);
const refB = rightPanelThreadRef(THREAD_B);
const cleanups: Array<() => void> = [];

beforeEach(() => {
  resetAgentCursorStoreForTests();
  resetSpaceThumbnailsForTests();
});

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  for (const ref of [refA, refB]) {
    useRightPanelStore.getState().removeThread(ref);
    const tabs = Object.keys(readGoat2ThreadBrowser(ref).tabs);
    removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, tabs);
  }
  resetAgentCursorStoreForTests();
  resetSpaceThumbnailsForTests();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

describe("SidebarThreadHoverPreview", () => {
  it("opens after hover-intent delay, keeps open across pointer-bridge into card, jumps on click, and closes on Escape", () => {
    vi.useFakeTimers();
    openGoat2BrowserTab(refB, "tab-b", "https://dashboard.example.test/");
    applyPreviewDesktopState(refB, "tab-b", {
      hasWebContents: true,
      navStatus: { _tag: "Success", url: "https://dashboard.example.test/", title: "Billing Dashboard" },
      canGoBack: false,
      canGoForward: false,
      loading: false,
      zoomFactor: 1,
      pictureInPicture: false,
      colorScheme: "system",
      audioMuted: false,
      audible: false,
      controller: "agent",
      favicon: { pageUrl: "https://dashboard.example.test/", dataUrl: "data:image/png;base64,AAA" },
    });
    useRightPanelStore.getState().openBrowser(refB, "tab-b");
    setSpacePreviewThumbnail(THREAD_B, "tab-b", "data:image/png;base64,THUMB");

    const onOpenThread = vi.fn();
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    act(() => {
      root.render(
        <SidebarThreadHoverPreview
          threadId={THREAD_B}
          threadTitle="Check billing"
          card={undefined}
          isActive={false}
          dragging={false}
          onOpenThread={onOpenThread}
        >
          <li data-mock-row="">Check billing</li>
        </SidebarThreadHoverPreview>,
      );
    });

    const hoverEnter = (el: Element) => {
      el.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
      el.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
    };
    const hoverLeave = (el: Element) => {
      el.dispatchEvent(new MouseEvent("mouseout", { bubbles: true }));
      el.dispatchEvent(new PointerEvent("pointerout", { bubbles: true }));
    };

    const trigger = host.querySelector<HTMLElement>(`[data-sidebar-hover-preview-trigger="${THREAD_B}"]`)!;
    expect(trigger).not.toBeNull();

    // Brief hover below open delay does not flicker open.
    act(() => {
      hoverEnter(trigger);
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS - 50);
      hoverLeave(trigger);
      vi.advanceTimersByTime(200);
    });
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();

    // Sustained hover opens the card with thumbnail, title, and Agent controlling pill.
    act(() => {
      hoverEnter(trigger);
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card).not.toBeNull();
    expect(card?.textContent).toContain("Billing Dashboard");
    expect(card?.textContent).toContain("Agent controlling");
    expect(card?.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,THUMB");

    // Moving pointer off trigger and onto card within bridge tolerance keeps card open.
    act(() => {
      hoverLeave(trigger);
      vi.advanceTimersByTime(Math.floor(DEFAULT_HOVER_CLOSE_DELAY_MS / 2));
      if (card) hoverEnter(card);
      vi.advanceTimersByTime(DEFAULT_HOVER_CLOSE_DELAY_MS + 50);
    });
    expect(document.querySelector("[data-thread-hover-preview-card]")).not.toBeNull();

    // Escape closes cleanly.
    act(() => {
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();

    // Reopen and click-to-jump navigates to thread and activates browser tab.
    act(() => {
      hoverEnter(trigger);
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const jumpBtn = document.querySelector<HTMLButtonElement>(`[data-hover-preview-jump="${THREAD_B}"]`);
    expect(jumpBtn).not.toBeNull();
    act(() => {
      jumpBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(THREAD_B);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refB).activeSurfaceId).toBe(
      "browser:tab-b",
    );
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
  });

  it("renders nothing extra when a thread has no active browser or cursor space", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    act(() => {
      root.render(
        <SidebarThreadHoverPreview
          threadId="plain-thread"
          threadTitle="Plain"
          card={undefined}
          isActive={false}
          dragging={false}
          onOpenThread={() => undefined}
        >
          <li data-plain-row="">Plain</li>
        </SidebarThreadHoverPreview>,
      );
    });

    expect(host.querySelector("[data-sidebar-hover-preview-trigger]")).toBeNull();
    expect(host.querySelector("[data-plain-row]")).not.toBeNull();
  });
});

describe("SpacesChip anchored at bottom-left of V1ThreadRightPanel", () => {
  it("renders at bottom-left (NOT top tab bar), shows #0169CC waiting dot when another thread needs attention, and opens hover preview card with jump", () => {
    vi.useFakeTimers();
    useRightPanelStore.getState().open(refA, "files");

    // Background thread B has an active browser tab and an agent waiting for user.
    openGoat2BrowserTab(refB, "tab-bg", "https://checkout.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "tab-bg");
    applyAgentCursorFrame(THREAD_B, makeCursor("tab-bg", "resting", { needsYou: true, label: "Checkout Bot" }));

    const fake = new FakeHost(demoWorld(), { connect: "open" });
    const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
    cleanups.push(() => client.close());

    const onOpenThread = vi.fn();
    const row = document.createElement("div");
    document.body.append(row);
    const root = createRoot(row);
    cleanups.push(() => {
      act(() => root.unmount());
      row.remove();
    });

    act(() => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1Boundary>
            <V1ThreadRightPanel
              threadId={THREAD_A}
              cwd="/tmp/spaces"
              container={row}
              onOpenThread={onOpenThread}
            />
          </V1Boundary>
        </HostProvider>,
      );
    });

    // Strict anti-scope: Spaces chip is inside right-panel surface content (bottom-left), NEVER in top tabbar!
    const tabbar = row.querySelector("[data-right-panel-tabbar]");
    expect(tabbar?.querySelector("[data-spaces-chip]")).toBeNull();

    const surfaceContent = row.querySelector("[data-right-panel-surface-content]");
    const chip = surfaceContent?.querySelector<HTMLButtonElement>("[data-spaces-chip]");
    expect(chip).not.toBeNull();

    // Waiting dot #0169CC is shown because background thread B needs attention.
    const dot = chip?.querySelector<HTMLElement>("[data-spaces-waiting-dot]");
    expect(dot).not.toBeNull();
    expect(dot?.style.backgroundColor).toBe("rgb(1, 105, 204)");

    // Hovering chip opens ThreadHoverPreviewCard above chip with Waiting for you status and click-to-jump.
    act(() => {
      chip?.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
      chip?.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card).not.toBeNull();
    expect(card?.getAttribute("data-hover-preview-side")).toBe("top");
    expect(card?.textContent).toContain("Waiting for you");
    expect(card?.textContent).toContain("Checkout Bot");

    const jumpBtn = card?.querySelector<HTMLButtonElement>(`[data-hover-preview-jump="${THREAD_B}"]`);
    act(() => {
      jumpBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(THREAD_B);
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
  });
});
