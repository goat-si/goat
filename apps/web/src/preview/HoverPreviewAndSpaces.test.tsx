// @vitest-environment jsdom
import { scopeThreadRef, scopedThreadKey } from "@goat2/client/scoped-refs";
import { EnvironmentId, ThreadId } from "@goat2/contracts";
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act, useRef } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../host/client";
import { demoWorld } from "../host/demoWorld";
import { FakeHost } from "../host/fakeHost";
import { HostProvider } from "../host/HostProvider";
import { memoryStorage } from "../host/outbox";
import { threadKey } from "../host/threadIdentity";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { selectThreadRightPanelState, useRightPanelStore } from "../rightPanelStore";
import { V1Boundary } from "../V1Boundary";
import {
  applyPreviewDesktopState,
  openGoat2BrowserTab,
  readGoat2ThreadBrowser,
  removeGoat2BrowserTabs,
  useGoat2BrowserTabsStore,
} from "../previewStateStore";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "../browser/agentCursorStore";
import { rightPanelThreadRef, V1ThreadRightPanel } from "../rightPanel/V1ThreadRightPanel";
import { SidebarThreadHoverPreview } from "./SidebarThreadHoverPreview";
import { SpacesChip } from "./SpacesChip";
import {
  collectActiveSpaces,
  collectManageableSpaces,
  DEFAULT_SPACE_IDLE_TTL_MS,
  isIdleSpaceCloseEligible,
  isSensitivePreviewUrl,
  resetSpaceThumbnailsForTests,
  setSpacePreviewPrivate,
  setSpacePreviewThumbnail,
  spaceThumbnailKey,
  useSpaceThumbnailStore,
} from "./spacePreviewModel";
import { captureSpacePreviewThumbnail } from "./spaceThumbnailCapture";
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
  setWebLocaleForTest(null);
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
      favicon: { pageUrl: "https://dashboard.example.test/", dataUrl: "data:image/png;base64,AAA" } as NonNullable<Parameters<typeof applyPreviewDesktopState>[2]>["favicon"],
    } as Parameters<typeof applyPreviewDesktopState>[2]);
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
    expect(card?.closest("[data-v1-portal]")).not.toBeNull();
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

    // Reopen and simulate real pointerDown -> click on the portaled jump button (P1-1 regression).
    act(() => {
      hoverEnter(trigger);
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const jumpBtn = document.querySelector<HTMLButtonElement>(`[data-hover-preview-jump="${THREAD_B}"]`);
    expect(jumpBtn).not.toBeNull();
    act(() => {
      jumpBtn?.dispatchEvent(new MouseEvent("pointerdown", { bubbles: true, cancelable: true }));
    });
    // Card must remain mounted through pointerDown so click fires and jumps.
    expect(document.querySelector(`[data-hover-preview-jump="${THREAD_B}"]`)).not.toBeNull();
    act(() => {
      jumpBtn?.click();
    });
    expect(onOpenThread).toHaveBeenCalledWith(THREAD_B);
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refB).activeSurfaceId).toBe(
      "browser:tab-b",
    );
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
  });

  it("keeps child row mounted across space appearance/disappearance and skips re-renders on cursor coordinate frames", () => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    let childRenderCount = 0;
    function StableRow() {
      childRenderCount += 1;
      return <li data-plain-row="">Plain</li>;
    }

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
          <StableRow />
        </SidebarThreadHoverPreview>,
      );
    });

    expect(host.querySelector("[data-sidebar-hover-preview-trigger]")).toBeNull();
    const initialRowNode = host.querySelector("[data-plain-row]");
    expect(initialRowNode).not.toBeNull();

    // Cursor appears on this thread -> wrapper gains trigger attribute WITHOUT remounting child row.
    act(() => {
      applyAgentCursorFrame("plain-thread", makeCursor("tab-p", "moving", { label: "Scout" }));
    });
    expect(host.querySelector(`[data-sidebar-hover-preview-trigger="plain-thread"]`)).not.toBeNull();
    expect(host.querySelector("[data-plain-row]")).toBe(initialRowNode);

    // 60fps cursor coordinate frames on this thread or another thread must not re-render StableRow.
    const rendersBeforeMotion = childRenderCount;
    act(() => {
      applyAgentCursorFrame("plain-thread", {
        ...makeCursor("tab-p", "moving", { label: "Scout" }),
        identity: {
          environmentId: "goat2-local",
          runId: "run-1",
          turnId: "turn-1",
          targetId: "tab-p",
          generation: 1,
          sequence: 2,
        },
        point: { fx: 0.72, fy: 0.44 },
      });
      applyAgentCursorFrame("other-thread", makeCursor("tab-o", "moving", { label: "Other" }));
    });
    expect(childRenderCount).toBe(rendersBeforeMotion);
    expect(host.querySelector("[data-plain-row]")).toBe(initialRowNode);
  });
});

describe("SpacesChip anchored at bottom-left of V1ThreadRightPanel", () => {
  // P2 "Spaces chip compares the current thread by raw id": a local and a remote space with the same raw thread id are
  // told apart by machine in the active state, in idle cleanup protection and in click navigation.
  describe("a local and a remote space sharing a raw thread id", () => {
    const peerRef = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make(THREAD_B));
    const remoteKey = threadKey(THREAD_B, { nodeId: "peer" });
    const openBoth = () => {
      openGoat2BrowserTab(refB, "local-tab", "https://local.example.test/");
      openGoat2BrowserTab(peerRef, "remote-tab", "https://remote.example.test/");
      cleanups.push(() => removeGoat2BrowserTabs(scopedThreadKey(peerRef), ["remote-tab"]));
    };
    it("marks only the current machine's space active and keeps only it from idle cleanup", () => {
      openBoth();
      const nowMs = Date.parse("2026-12-02T12:00:00Z");
      const old = "2026-01-01T00:00:00Z";
      const base = {
        browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
        panelByThreadKey: useRightPanelStore.getState().byThreadKey,
        thumbnailsByKey: {},
        cards: { [THREAD_B]: { title: "Local", status: "idle" as const, updatedAt: old }, [remoteKey]: { title: "Remote", status: "idle" as const, updatedAt: old } },
        nowMs,
      };
      for (const [current, active, idle] of [[THREAD_B, "goat2-local", "peer"], [remoteKey, "peer", "goat2-local"]] as const) {
        const spaces = collectManageableSpaces({ ...base, currentThreadId: current });
        expect(spaces.filter((space) => space.isActiveThread).map((space) => space.environmentId)).toEqual([active]);
        expect(spaces.filter((space) => isIdleSpaceCloseEligible(space, nowMs)).map((space) => space.environmentId)).toEqual([idle]);
        expect(collectActiveSpaces({ ...base, currentThreadId: current }).map((space) => space.environmentId)).toEqual([active]);
      }
    });
    it("opens the clicked space's own machine thread", () => {
      openBoth();
      const now = new Date().toISOString();
      const cards = {
        [THREAD_B]: { title: "Local", status: "running", updatedAt: now },
        [remoteKey]: { title: "Remote", status: "running", updatedAt: now },
      } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
      const jump = (currentThreadId: string, title: string) => {
        const onOpenThread = vi.fn();
        const host = document.createElement("div");
        document.body.append(host);
        const root = createRoot(host);
        try {
          act(() => root.render(<SpacesChip currentThreadId={currentThreadId} activeSurfaceKind="preview" cards={cards} onOpenThread={onOpenThread} />));
          act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
          const row = [...document.querySelectorAll<HTMLButtonElement>("[data-hover-preview-space-row]")].find((button) => button.textContent?.includes(title));
          expect(row).toBeDefined();
          act(() => row?.click());
          return onOpenThread.mock.calls;
        } finally { act(() => root.unmount()); host.remove(); }
      };
      expect(jump(THREAD_B, "Remote")).toEqual([[remoteKey]]);
      expect(jump(THREAD_A, "Remote")).toEqual([[remoteKey]]);
      expect(jump(remoteKey, "Local")).toEqual([[THREAD_B]]);
      expect(jump(remoteKey, "Remote")).toEqual([]);
    });
  });
  it("keeps spaces from different environments with the same thread id distinct", () => {
    const remote = scopeThreadRef(EnvironmentId.make("peer"), ThreadId.make(THREAD_B));
    openGoat2BrowserTab(refB, "local-tab", "https://local.example.test/");
    openGoat2BrowserTab(remote, "remote-tab", "https://remote.example.test/");
    cleanups.push(() => removeGoat2BrowserTabs(scopedThreadKey(remote), ["remote-tab"]));
    const input = {
      currentThreadId: THREAD_A,
      browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
      panelByThreadKey: useRightPanelStore.getState().byThreadKey,
      thumbnailsByKey: {},
      cards: {
        [THREAD_B]: { title: "Local", status: "running" as const },
        [threadKey(THREAD_B, { nodeId: "peer" })]: { title: "Remote", status: "running" as const },
      },
    };
    const pairs = (spaces: ReturnType<typeof collectActiveSpaces>) => spaces.map((s) => [s.environmentId, s.threadTitle]).sort();
    const expected = [["goat2-local", "Local"], ["peer", "Remote"]];
    expect(pairs(collectManageableSpaces(input))).toEqual(expected);
    expect(pairs(collectActiveSpaces(input))).toEqual(expected);
  });
  it("expires inactive spaces at the idle deadline without closing their tabs", () => {
    const nowMs = Date.parse("2026-12-02T12:00:00Z");
    openGoat2BrowserTab(refB, "tab-expired", "https://docs.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "tab-expired");
    const input = {
      currentThreadId: THREAD_A,
      browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
      panelByThreadKey: useRightPanelStore.getState().byThreadKey,
      thumbnailsByKey: {},
      cards: { [THREAD_B]: { title: "Old", status: "idle" as const, updatedAt: new Date(nowMs - 58 * 60 * 60 * 1000).toISOString() } },
      nowMs,
    };
    expect(collectActiveSpaces(input)).toHaveLength(0);
    expect(readGoat2ThreadBrowser(refB).tabs["tab-expired"]).toBeDefined();
    expect(collectActiveSpaces({ ...input, cards: { [THREAD_B]: { ...input.cards[THREAD_B], activeRunId: "run-live" } } })).toHaveLength(1);
    expect(collectActiveSpaces({ ...input, cards: { [THREAD_B]: { title: "Unknown", status: "idle" as const, archivedAt: "2026-12-01T00:00:00Z" } } })).toHaveLength(1);
  });
  it("enumerates each open tab for management even when display has expired", () => {
    openGoat2BrowserTab(refB, "tab-old-1", "https://one.example.test/");
    openGoat2BrowserTab(refB, "tab-old-2", "https://two.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "tab-old-1");
    useRightPanelStore.getState().openBrowser(refB, "tab-old-2");
    const input = {
      currentThreadId: THREAD_A,
      browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
      panelByThreadKey: useRightPanelStore.getState().byThreadKey,
      thumbnailsByKey: {},
      cards: { [THREAD_B]: { title: "Old", status: "idle" as const, updatedAt: "2026-01-01T00:00:00Z" } },
      nowMs: Date.parse("2026-12-02T12:00:00Z"),
    };
    expect(collectActiveSpaces(input)).toHaveLength(0);
    expect(collectManageableSpaces(input).map((space) => space.tabId).sort()).toEqual(["tab-old-1", "tab-old-2"]);
    applyPreviewDesktopState(refB, "tab-old-1", {
      hasWebContents: true, navStatus: { _tag: "Idle" }, canGoBack: false, canGoForward: false,
      loading: true, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
      audioMuted: false, audible: false, controller: "none", favicon: null,
    } as Parameters<typeof applyPreviewDesktopState>[2]);
    const latest = collectManageableSpaces({ ...input, browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey });
    expect(isIdleSpaceCloseEligible(latest.find((space) => space.tabId === "tab-old-1")!, input.nowMs)).toBe(false);
    expect(isIdleSpaceCloseEligible(latest.find((space) => space.tabId === "tab-old-2")!, input.nowMs)).toBe(true);
  });
  describe("Side Chat", () => {
    function mountSpace(ageMs: number) {
      vi.useFakeTimers();
      const now = Date.parse("2026-12-02T12:00:00Z");
      vi.setSystemTime(now);
      openGoat2BrowserTab(refB, "docs", "https://docs.example.test/");
      useRightPanelStore.getState().openBrowser(refB, "docs");
      const host = document.createElement("div");
      document.body.append(host);
      const root = createRoot(host);
      cleanups.push(() => {
        act(() => root.unmount());
        host.remove();
        expect(vi.getTimerCount()).toBe(0);
      });
      const cards = {
        [THREAD_B]: { title: "Docs", status: "idle", updatedAt: new Date(now - ageMs).toISOString() },
      } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
      const show = (kind: string) => act(() => {
        root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind={kind} cards={cards} />);
      });
      return { host, show };
    }

    function expectSuppressed() {
      expect(document.querySelector("[data-spaces-status-bar]")).toBeNull();
      expect(document.querySelector("[data-spaces-chip]")).toBeNull();
      expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
      expect(vi.getTimerCount()).toBe(0);
    }

    it("hides waiting spaces and restores the current presentation on other tabs", () => {
      const { host, show } = mountSpace(0);
      applyAgentCursorFrame(THREAD_B, makeCursor("docs", "resting", { needsYou: true }));
      show("side-chat");
      expectSuppressed();
      show("files");
      expect(host.querySelector("[data-spaces-status-bar] [data-spaces-waiting-dot]")).not.toBeNull();
      show("side-chat");
      expectSuppressed();
      show("preview");
      expect(host.querySelector('[data-spaces-presentation="floating"] [data-spaces-waiting-dot]')).not.toBeNull();
    });

    it("suspends deadlines and picks up an idle candidate when leaving Side Chat", () => {
      const { host, show } = mountSpace(DEFAULT_SPACE_IDLE_TTL_MS - 1_000);
      show("terminal");
      expect(vi.getTimerCount()).toBe(1);
      show("side-chat");
      expectSuppressed();
      act(() => vi.advanceTimersByTime(1_000));
      show("terminal");
      expect(host.querySelector("[data-spaces-status-bar]")).not.toBeNull();
      show("side-chat");
      expectSuppressed();
    });

    it("dismisses open feedback and never revives an expired close result", () => {
      const { host, show } = mountSpace(DEFAULT_SPACE_IDLE_TTL_MS);
      show("terminal");
      act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
      act(() => document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")?.click());
      act(() => removeGoat2BrowserTabs(scopedThreadKey(refB), ["docs"]));
      expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).toContain("1 closed");
      show("side-chat");
      expectSuppressed();
      act(() => vi.advanceTimersByTime(5_000));
      show("files");
      expectSuppressed();
    });
  });

  it("offers idle management from a terminal when expired spaces are hidden", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-02T12:00:00Z"));
    openGoat2BrowserTab(refB, "old-tab", "https://old.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "old-tab");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = { [THREAD_B]: { title: "Old", status: "idle", updatedAt: "2026-01-01T00:00:00Z" } } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="terminal" cards={cards} />));
    const chip = host.querySelector<HTMLButtonElement>("[data-spaces-chip]");
    expect(chip).not.toBeNull();
    act(() => chip?.click());
    const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card?.textContent).toContain("Close idle tabs");
    expect(card?.textContent).toContain("unsaved page state");
    act(() => card?.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")?.click());
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refB).surfaces).toHaveLength(0);
    expect(card?.textContent).toContain("1 closed");
    // Goat2BrowserHost normally removes registry metadata after the surface-close event.
    act(() => removeGoat2BrowserTabs(scopedThreadKey(refB), ["old-tab"]));
    act(() => vi.advanceTimersByTime(5_000));
    expect(host.querySelector("[data-spaces-chip]")).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  });
  it("expires close-result feedback after an earlier space deadline and clears its timer on unmount", () => {
    vi.useFakeTimers();
    const now = Date.parse("2026-12-02T12:00:00Z");
    vi.setSystemTime(now);
    const refC = rightPanelThreadRef("hover-preview-c");
    cleanups.push(() => {
      useRightPanelStore.getState().removeThread(refC);
      removeGoat2BrowserTabs(scopedThreadKey(refC), Object.keys(readGoat2ThreadBrowser(refC).tabs));
    });
    openGoat2BrowserTab(refB, "old-tab", "https://old.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "old-tab");
    openGoat2BrowserTab(refC, "soon-tab", "https://soon.example.test/");
    useRightPanelStore.getState().openBrowser(refC, "soon-tab");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = {
      [THREAD_B]: { title: "Old", status: "idle", updatedAt: "2026-01-01T00:00:00Z" },
      "hover-preview-c": { title: "Soon", status: "idle", updatedAt: new Date(now - 86_400_000 + 2_000).toISOString() },
    } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="terminal" cards={cards} />));
    act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
    act(() => document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")?.click());
    act(() => removeGoat2BrowserTabs(scopedThreadKey(refB), ["old-tab"]));
    expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).toContain("1 closed");

    // Earlier space deadline fires at +2s without discarding the remaining 3s of closeResult feedback.
    act(() => vi.advanceTimersByTime(2_000));
    expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).toContain("1 closed");
    expect(document.querySelector("[data-close-idle-tabs]")).not.toBeNull();

    // At +5s total, closeResult feedback expires cleanly while the newly expired space remains manageable.
    act(() => vi.advanceTimersByTime(3_000));
    expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).not.toContain("1 closed");

    // Clicking close again and unmounting mid-TTL leaves zero pending timers.
    act(() => document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")?.click());
    expect(vi.getTimerCount()).toBeGreaterThan(0);
    act(() => root.unmount());
    expect(vi.getTimerCount()).toBe(0);
  });
  it("closes an expired registry-only tab and protects live tabs with unknown capture state", () => {
    vi.useFakeTimers();
    const now = Date.parse("2026-12-02T12:00:00Z");
    vi.setSystemTime(now);
    openGoat2BrowserTab(refB, "registry-only", "https://old.example.test/");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = { [THREAD_B]: { title: "Old", status: "idle", updatedAt: "2026-01-01T00:00:00Z" } } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="terminal" cards={cards} />));
    act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
    act(() => document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")?.click());
    expect(readGoat2ThreadBrowser(refB).tabs["registry-only"]).toBeUndefined();

    openGoat2BrowserTab(refB, "unknown-live", "https://live.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "unknown-live");
    applyPreviewDesktopState(refB, "unknown-live", {
      unresponsive: false, responsivenessKnown: false, capturing: false, captureKnown: false,
      updatedAt: "2026-01-01T00:00:00Z", hasWebContents: true,
      navStatus: { _tag: "Idle" }, canGoBack: false, canGoForward: false,
      loading: false, zoomFactor: 1, pictureInPicture: false, colorScheme: "system",
      audioMuted: false, audible: false, controller: "none", favicon: null,
    });
    const input = {
      currentThreadId: THREAD_A,
      browserByThreadKey: useGoat2BrowserTabsStore.getState().byThreadKey,
      panelByThreadKey: useRightPanelStore.getState().byThreadKey,
      thumbnailsByKey: {}, cards, nowMs: now,
    };
    const live = collectManageableSpaces(input as Parameters<typeof collectManageableSpaces>[0]).find((space) => space.tabId === "unknown-live");
    expect(live && isIdleSpaceCloseEligible(live, now)).toBe(false);
  });
  it("updates the idle management count at the deadline without a store update", () => {
    vi.useFakeTimers();
    const now = Date.parse("2026-12-02T12:00:00Z");
    vi.setSystemTime(now);
    openGoat2BrowserTab(refB, "deadline", "https://deadline.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "deadline");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = { [THREAD_B]: { title: "Deadline", status: "idle", updatedAt: new Date(now - 86_400_000 + 1000).toISOString() } } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="terminal" cards={cards} />));
    expect(host.querySelector("[data-spaces-chip]")).toBeNull();
    act(() => vi.advanceTimersByTime(1000));
    expect(host.querySelector("[data-spaces-chip]")).not.toBeNull();
    act(() => root.unmount());
    expect(vi.getTimerCount()).toBe(0);
  });
  it("keeps recent spaces visible through the TTL boundary then hides them without closing", () => {
    vi.useFakeTimers();
    const now = Date.parse("2026-12-02T12:00:00Z");
    vi.setSystemTime(now);
    openGoat2BrowserTab(refB, "expiry", "https://deadline.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "expiry");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = { [THREAD_B]: { title: "Deadline", status: "idle", updatedAt: new Date(now - 86_400_000 + 1000).toISOString() } } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="preview" cards={cards} />));
    act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
    expect(document.querySelector("[data-hover-preview-jump]")).not.toBeNull();
    act(() => vi.advanceTimersByTime(1000));
    expect(document.querySelector("[data-hover-preview-jump]")).toBeNull();
    expect(document.querySelector("[data-close-idle-tabs]")).not.toBeNull();
    expect(readGoat2ThreadBrowser(refB).tabs.expiry).toBeDefined();
  });
  it("rechecks protection after the card opens before closing tabs", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2026-12-02T12:00:00Z"));
    openGoat2BrowserTab(refB, "race", "https://race.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "race");
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => { act(() => root.unmount()); host.remove(); });
    const cards = { [THREAD_B]: { title: "Old", status: "idle", updatedAt: "2026-01-01T00:00:00Z" } } as unknown as React.ComponentProps<typeof SpacesChip>["cards"];
    act(() => root.render(<SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="terminal" cards={cards} />));
    act(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")?.click());
    const button = document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")!;
    act(() => {
      applyAgentCursorFrame(THREAD_B, makeCursor("race", "acting"));
      button.click();
    });
    expect(selectThreadRightPanelState(useRightPanelStore.getState().byThreadKey, refB).surfaces).toHaveLength(1);
    expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).toContain("1 skipped");
  });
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
    expect(dot?.style.backgroundColor).toBe("var(--goat2-accent-blue, #0169CC)");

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

  it("enforces SpacesChip visibility on browser vs non-browser tabs, docks a 24px bar on non-browser attention, lifts in sheet mode, and skips 60fps coordinate re-renders", () => {
    // 1. Browser tab with only the active thread's own space -> hidden.
    openGoat2BrowserTab(refA, "tab-a", "https://docs.example.test/");
    useRightPanelStore.getState().openBrowser(refA, "tab-a");

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    let chipRenders = 0;
    function CountingSpacesChip(props: { readonly activeSurfaceKind: string | null; readonly mode?: "inline" | "sheet" }) {
      const countRef = useRef(0);
      countRef.current += 1;
      chipRenders = countRef.current;
      return (
        <SpacesChip
          currentThreadId={THREAD_A}
          activeSurfaceKind={props.activeSurfaceKind}
          mode={props.mode}
          cards={{}}
        />
      );
    }

    act(() => {
      root.render(<CountingSpacesChip activeSurfaceKind="preview" />);
    });
    expect(host.querySelector("[data-spaces-chip]")).toBeNull();

    // 2. Second space appears -> floating chip shows on browser tab.
    openGoat2BrowserTab(refB, "tab-b", "https://status.example.test/");
    useRightPanelStore.getState().openBrowser(refB, "tab-b");
    act(() => {
      root.render(<CountingSpacesChip activeSurfaceKind="preview" />);
    });
    const floatingChip = host.querySelector<HTMLElement>("[data-spaces-chip]");
    expect(floatingChip).not.toBeNull();
    expect(floatingChip?.getAttribute("data-spaces-presentation")).toBe("floating");

    // 3. On non-browser tab (terminal) with NO waiting attention -> hidden (never floats over terminal!).
    act(() => {
      root.render(<CountingSpacesChip activeSurfaceKind="terminal" />);
    });
    expect(host.querySelector("[data-spaces-chip]")).toBeNull();

    // 4. When background space needs attention on terminal -> docked 24px status bar with dot + localized count text.
    act(() => {
      applyAgentCursorFrame(THREAD_B, makeCursor("tab-b", "resting", { needsYou: true, label: "Bot" }));
    });
    const dockedBar = host.querySelector<HTMLElement>("[data-spaces-status-bar]");
    expect(dockedBar).not.toBeNull();
    expect(dockedBar?.className).toContain("h-6");
    expect(dockedBar?.querySelector("[data-spaces-chip]")?.getAttribute("data-spaces-presentation")).toBe("docked");
    expect(dockedBar?.querySelector("[data-spaces-waiting-label]")?.textContent).toBe("1 waiting");

    // 5. Perf: 60fps pointer coordinate updates on same phase/needsYou must NOT re-render SpacesChip.
    act(() => {
      applyAgentCursorFrame(THREAD_B, {
        ...makeCursor("tab-b", "moving", { needsYou: false, label: "Bot" }),
        identity: {
          environmentId: "goat2-local",
          runId: "run-1",
          turnId: "turn-1",
          targetId: "tab-b",
          generation: 1,
          sequence: 2,
        },
        point: { fx: 0.2, fy: 0.3 },
      });
    });
    act(() => {
      root.render(<CountingSpacesChip activeSurfaceKind="preview" />);
    });
    const rendersBeforeFrames = chipRenders;
    act(() => {
      for (let seq = 3; seq <= 20; seq += 1) {
        applyAgentCursorFrame(THREAD_B, {
          ...makeCursor("tab-b", "moving", { needsYou: false, label: "Bot" }),
          identity: {
            environmentId: "goat2-local",
            runId: "run-1",
            turnId: "turn-1",
            targetId: "tab-b",
            generation: 1,
            sequence: seq,
          },
          point: { fx: seq / 25, fy: 0.5 },
        });
      }
    });
    expect(chipRenders).toBe(rendersBeforeFrames);

    // 6. Sheet mode lifts floating browser chip above sheet stacking context.
    const sheetParent = document.createElement("div");
    const sheetViewport = document.createElement("div");
    sheetViewport.setAttribute("data-slot", "sheet-viewport");
    sheetViewport.style.zIndex = "50";
    const surfaceContent = document.createElement("div");
    surfaceContent.setAttribute("data-right-panel-surface-content", "");
    surfaceContent.getBoundingClientRect = () =>
      ({ left: 100, top: 40, right: 500, bottom: 640, width: 400, height: 600, x: 100, y: 40, toJSON: () => ({}) }) as DOMRect;
    sheetViewport.append(surfaceContent);
    sheetParent.append(sheetViewport);
    document.body.append(sheetParent);
    const sheetRoot = createRoot(surfaceContent);
    cleanups.push(() => {
      act(() => sheetRoot.unmount());
      sheetParent.remove();
    });
    act(() => {
      sheetRoot.render(
        <SpacesChip currentThreadId={THREAD_A} activeSurfaceKind="preview" mode="sheet" cards={{}} />,
      );
    });
    const liftedEl = sheetParent.querySelector<HTMLElement>("[data-spaces-chip-lifted]");
    expect(liftedEl).not.toBeNull();
    expect(Number(liftedEl?.style.zIndex)).toBeGreaterThan(51);
  });
});

describe("Thumbnail privacy, retention, age badge, and sidebar a11y polish", () => {
  it("skips sensitive URLs and password-bearing pages, retains only newest thumbnail per space, and shows age only after 60s without fake chrome", async () => {
    expect(isSensitivePreviewUrl("about:blank")).toBe(true);
    expect(isSensitivePreviewUrl("chrome://settings")).toBe(true);
    expect(isSensitivePreviewUrl("file:///etc/passwd")).toBe(true);
    expect(isSensitivePreviewUrl("https://accounts.example.test/login")).toBe(true);
    expect(isSensitivePreviewUrl("https://bank.example.test/dashboard")).toBe(true);
    expect(isSensitivePreviewUrl("https://docs.example.test/guide")).toBe(false);

    // Password-bearing page triggers private fallback and clears cached thumbnail.
    setSpacePreviewThumbnail(THREAD_A, "tab-1", "data:image/jpeg;base64,OLD");
    setSpacePreviewThumbnail(THREAD_A, "tab-2", "data:image/jpeg;base64,NEW");
    // Only the newest thumbnail for THREAD_A is retained.
    expect(Object.keys(useSpaceThumbnailStore.getState().byKey)).toEqual([
      spaceThumbnailKey(THREAD_A, "tab-2"),
    ]);

    const webview = document.createElement("webview") as HTMLElement & {
      executeJavaScript?: (code: string) => Promise<unknown>;
      capturePage?: () => Promise<{ toDataURL: () => string }>;
    };
    webview.setAttribute("data-preview-tab", "rt-pw");
    webview.executeJavaScript = vi.fn().mockResolvedValue(true);
    webview.capturePage = vi.fn().mockResolvedValue({ toDataURL: () => "data:image/jpeg;base64,SHOULD_NOT_CAPTURE" });
    document.body.append(webview);
    cleanups.push(() => webview.remove());

    const captured = await captureSpacePreviewThumbnail({
      threadId: THREAD_A,
      tabId: "tab-2",
      runtimeTabId: "rt-pw",
      url: "https://docs.example.test/settings",
      isPrivate: false,
    });
    expect(captured).toBeNull();
    expect(webview.capturePage).not.toHaveBeenCalled();
    expect(useSpaceThumbnailStore.getState().byKey[spaceThumbnailKey(THREAD_A, "tab-2")]).toBeUndefined();

    // Fail closed when executeJavaScript is missing or throws (must NOT capture unverified page).
    setSpacePreviewThumbnail(THREAD_A, "tab-2", "data:image/jpeg;base64,STALE");
    webview.executeJavaScript = vi.fn().mockRejectedValue(new Error("detached"));
    const onThrow = await captureSpacePreviewThumbnail({
      threadId: THREAD_A,
      tabId: "tab-2",
      runtimeTabId: "rt-pw",
      url: "https://docs.example.test/settings",
      isPrivate: false,
    });
    expect(onThrow).toBeNull();
    expect(webview.capturePage).not.toHaveBeenCalled();
    expect(useSpaceThumbnailStore.getState().byKey[spaceThumbnailKey(THREAD_A, "tab-2")]).toBeUndefined();

    delete webview.executeJavaScript;
    const onMissing = await captureSpacePreviewThumbnail({
      threadId: THREAD_A,
      tabId: "tab-2",
      runtimeTabId: "rt-pw",
      url: "https://docs.example.test/settings",
      isPrivate: false,
    });
    expect(onMissing).toBeNull();
    expect(webview.capturePage).not.toHaveBeenCalled();

    // Render card with stale thumbnail (> 60s old) vs clean private fallback (zero fake macOS dots).
    vi.useFakeTimers();
    const baseNow = new Date("2026-12-02T12:00:00Z").getTime();
    vi.setSystemTime(baseNow);
    openGoat2BrowserTab(refB, "tab-age", "https://docs.example.test/overview");
    useRightPanelStore.getState().openBrowser(refB, "tab-age");
    setSpacePreviewThumbnail(THREAD_B, "tab-age", "data:image/jpeg;base64,FRESH", baseNow - 30_000);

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
          threadTitle="Overview"
          card={undefined}
          isActive={false}
          dragging={false}
          onOpenThread={() => undefined}
        >
          <li tabIndex={0} data-mock-row="">
            Overview
          </li>
        </SidebarThreadHoverPreview>,
      );
    });

    const rowEl = host.querySelector<HTMLElement>("[data-mock-row]")!;
    // Keyboard focus opens preview card cleanly.
    act(() => {
      rowEl.focus();
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    let card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card).not.toBeNull();
    // <= 60s old -> no age badge shown.
    expect(card?.querySelector("[data-hover-preview-age]")).toBeNull();

    // > 60s old (3 minutes) -> shows muted "3m ago" badge.
    act(() => {
      setSpacePreviewThumbnail(THREAD_B, "tab-age", "data:image/jpeg;base64,STALE", baseNow - 180_000);
    });
    card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card?.querySelector("[data-hover-preview-age]")?.textContent).toBe("3m ago");

    // Marking private clears thumbnail and shows plain metadata fallback with zero fake traffic-light dots.
    act(() => {
      setSpacePreviewPrivate(THREAD_B, "tab-age", true);
    });
    card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
    expect(card?.querySelector("[data-hover-preview-fallback]")).not.toBeNull();
    expect(card?.querySelector("[data-hover-preview-private]")?.textContent).toBe("Private preview hidden");
    expect(card?.querySelectorAll(".size-1\\.5.rounded-full.bg-border")).toHaveLength(0);

    // Blur away from trigger and card closes cleanly.
    act(() => {
      rowEl.blur();
    });
    expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
  });

  it("preserves valid <ul> > <li> HTML, prevents double hover cards on nested launch-group rows, and resolves remote environmentId", () => {
    vi.useFakeTimers();
    const remoteEnv = EnvironmentId.make("remote-mac-studio");
    const remoteRef = scopeThreadRef(remoteEnv, ThreadId.make("remote-child"));
    const remoteKey = scopedThreadKey(remoteRef);
    const parentKey = scopedThreadKey(refA);

    openGoat2BrowserTab(refA, "tab-parent", "https://parent.example.test/");
    useRightPanelStore.getState().openBrowser(refA, "tab-parent");
    openGoat2BrowserTab(remoteRef, "tab-remote", "https://remote.example.test/");
    useRightPanelStore.getState().openBrowser(remoteRef, "tab-remote");
    cleanups.push(() => {
      useRightPanelStore.getState().removeThread(remoteRef);
      removeGoat2BrowserTabs(remoteKey, ["tab-remote"]);
    });

    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    cleanups.push(() => {
      act(() => root.unmount());
      host.remove();
    });

    act(() => {
      root.render(
        <ul data-test-list="">
          <SidebarThreadHoverPreview
            threadId={THREAD_A}
            threadKey={parentKey}
            threadTitle="Parent"
            card={undefined}
            isActive={false}
            dragging={false}
            onOpenThread={() => undefined}
          >
            <li data-thread-item={parentKey}>
              <div data-sidebar-row={parentKey} tabIndex={0}>
                Parent
              </div>
              <ul role="group">
                <SidebarThreadHoverPreview
                  threadId="remote-child"
                  environmentId={remoteEnv}
                  threadKey={remoteKey}
                  threadTitle="Remote child"
                  card={undefined}
                  isActive={false}
                  dragging={false}
                  onOpenThread={() => undefined}
                >
                  <li data-thread-item={remoteKey}>
                    <div data-sidebar-row={remoteKey} tabIndex={0}>
                      Remote child
                    </div>
                  </li>
                </SidebarThreadHoverPreview>
              </ul>
            </li>
          </SidebarThreadHoverPreview>
        </ul>,
      );
    });

    // Strict HTML check: every direct child of every <ul> is <li> (zero <div> wrappers!).
    for (const list of host.querySelectorAll("ul")) {
      for (const child of list.children) {
        expect(child.tagName).toBe("LI");
      }
    }

    const parentRow = host.querySelector<HTMLElement>(`[data-sidebar-row="${CSS.escape(parentKey)}"]`)!;
    const childRow = host.querySelector<HTMLElement>(`[data-sidebar-row="${CSS.escape(remoteKey)}"]`)!;
    expect(childRow.getAttribute("data-sidebar-hover-preview-trigger")).toBe("remote-child");

    // Hover parent then immediately hover child -> strictly one hover card exists, showing Remote child's remote tab.
    act(() => {
      parentRow.dispatchEvent(new PointerEvent("pointerenter", { bubbles: false }));
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    expect(document.querySelectorAll("[data-thread-hover-preview-card]")).toHaveLength(1);

    act(() => {
      childRow.dispatchEvent(new PointerEvent("pointerenter", { bubbles: false }));
      vi.advanceTimersByTime(DEFAULT_HOVER_OPEN_DELAY_MS + 10);
    });
    const cards = document.querySelectorAll("[data-thread-hover-preview-card]");
    expect(cards).toHaveLength(1);
    expect(cards[0]?.textContent).toContain("remote.example.test");
  });
});
