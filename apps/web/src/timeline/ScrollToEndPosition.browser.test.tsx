// Screen-level browser test for ScrollToEndButton horizontal centering and vertical clearance
// relative to the composer surface (GOAT 1 parity: ChatView.tsx:2356-2420, 3614; TimelineOverlays.tsx:23-44).
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { LogLine } from "../host/wire";
import { HostProvider } from "../host/HostProvider";
import { HostClient } from "../host/client";
import { memoryStorage } from "../host/outbox";
import { demoWorld } from "../host/demoWorld";
import { FakeHost, item, line } from "../host/fakeHost";
import { ThreadMode } from "../threads/ThreadMode";
import { DEFAULT_UI } from "../ui-state/uiState";
import { useRightPanelStore } from "../rightPanelStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { usePromptStashStore } from "../composer/promptStashStore";
import { V1I18n } from "../surfaces";

const BASE_THREAD_ID = "t-billing";
let threadSeq = 0;
const BASE_TIME = Date.parse("2026-12-04T10:00:00.000Z");
const at = (seconds: number) => new Date(BASE_TIME + seconds * 1000).toISOString();

function nextFrames(count = 1): Promise<void> {
  return new Promise((resolve) => {
    const step = (remaining: number) => {
      if (remaining <= 0) resolve();
      else requestAnimationFrame(() => step(remaining - 1));
    };
    step(count);
  });
}

function longThreadWorld(threadId: string) {
  const world = demoWorld();
  const baseEntry = world.threads[BASE_THREAD_ID]!;
  const lines: LogLine[] = [];
  let seq = 1;
  for (let turn = 1; turn <= 12; turn += 1) {
    const inputId = `in-${turn}`;
    const runId = `run-${turn}`;
    lines.push(
      line(seq++, at(turn * 30), {
        type: "input.accepted",
        inputId,
        from: { kind: "user" },
        mode: "followup",
        text:
          turn === 10
            ? "Check `<remote_reports>` alignment near the bottom of the timeline viewport."
            : `Turn ${turn}: check scroll-to-end alignment with the thread details panel open and closed.`,
        clientRequestId: `req-${turn}`,
      } as unknown as Parameters<typeof line>[2]),
      line(seq++, at(turn * 30 + 1), {
        type: "run.started",
        runId,
        inputIds: [inputId],
        generation: 1,
        engineRef: null,
      }),
      line(seq++, at(turn * 30 + 10), {
        type: "item.completed",
        runId,
        engineLocator: null,
        item: item(threadId, runId, `msg-${turn}`, at(turn * 30 + 10), {
          type: "assistant_message",
          messageId: `am-${turn}`,
          text: [
            `Response ${turn} verifying that the floating Scroll to end chip stays horizontally centered on the composer surface.`,
            "With enough content across turns, scrolling up leaves the bottom band and shows the pill cleanly above the composer.",
          ].join("\n\n"),
          streaming: false,
        } as never),
      }),
      line(seq++, at(turn * 30 + 12), {
        type: "run.finished",
        runId,
        outcome: "completed",
      }),
    );
  }
  world.threads[threadId] = {
    ...baseEntry,
    card: { ...baseEntry.card, id: threadId },
    lines,
  };
  if (threadId !== BASE_THREAD_ID) {
    delete world.threads[BASE_THREAD_ID];
  }
  return world;
}

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
  document.documentElement.style.colorScheme = "";
  for (const entry of usePromptStashStore.getState().entries) {
    usePromptStashStore.getState().deleteEntry(entry.id);
  }
});

interface MountedThread {
  readonly host: HTMLDivElement;
  readonly ref: ReturnType<typeof rightPanelThreadRef>;
  readonly getScrollNode: () => HTMLElement;
  readonly getComposerSurface: () => HTMLElement;
  readonly getScrollToEndButton: () => HTMLButtonElement | null;
  readonly scrollUpToRevealPill: () => Promise<HTMLButtonElement>;
}

async function mountThread(options: {
  readonly width: number;
  readonly height: number;
  readonly theme?: "light" | "dark";
  readonly detailsOpen?: boolean;
  readonly rightPanelOpen?: boolean;
  readonly withStashBadge?: boolean;
  readonly withBackgroundWork?: boolean;
}): Promise<MountedThread> {
  const {
    width,
    height,
    theme = "light",
    detailsOpen = false,
    rightPanelOpen = false,
    withStashBadge = false,
    withBackgroundWork = false,
  } = options;
  await page.viewport(width, height);
  document.documentElement.classList.toggle("dark", theme === "dark");
  document.documentElement.setAttribute("data-theme", theme);
  document.documentElement.style.colorScheme = theme;

  const threadId = `${BASE_THREAD_ID}-${++threadSeq}`;
  const ref = rightPanelThreadRef(threadId);
  useRightPanelStore.getState().removeThread(ref);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "inline", detailsOpen);
  useRightPanelStore.getState().setThreadPanelOpen(ref, "popover", false);
  if (rightPanelOpen) {
    useRightPanelStore.getState().openAgents(ref);
  }
  if (withStashBadge) {
    usePromptStashStore.getState().stashPrompt({ prompt: "Stashed follow-up prompt" });
  }

  const world = longThreadWorld(threadId);
  if (withBackgroundWork) {
    const parentEntry = world.threads[threadId]!;
    const childId = `${threadId}-child-bg`;
    world.threads[childId] = {
      card: {
        ...parentEntry.card,
        id: childId,
        title: "Background child task",
        parent: { threadId },
        status: "running",
        children: { running: 0, waiting: 0, total: 0 } as unknown as import("@goat2/contracts-rs").ChildCounts,
      } as unknown as import("@goat2/contracts-rs").ThreadCard,
      lines: [],
    };
    world.threads[threadId] = {
      ...parentEntry,
      card: {
        ...parentEntry.card,
        children: { running: 1, waiting: 0, total: 1 } as unknown as import("@goat2/contracts-rs").ChildCounts,
      },
    };
  }
  const client = new HostClient(new FakeHost(world), {
    outbox: memoryStorage(),
    cache: null,
    demo: "integration",
  });

  const host = document.createElement("div");
  host.style.cssText = `width:${width}px;height:${height}px;overflow:hidden`;
  document.body.append(host);
  const root = createRoot(host);
  cleanups.push(() => {
    root.unmount();
    client.close();
    host.remove();
    useRightPanelStore.getState().removeThread(ref);
  });

  root.render(
    <HostProvider value={{ client, now: () => new Date(BASE_TIME + 600_000), desktop: false, build: null }}>
      <V1I18n>
        <ThreadMode
          ui={{ ...DEFAULT_UI, mode: "threads", threadId }}
          setUi={() => {}}
          rail={null}
          lights={null}
          stamp={null}
          toggleSidebar={() => {}}
        />
      </V1I18n>
    </HostProvider>,
  );

  const getScrollNode = () => host.querySelector<HTMLElement>(".messages-timeline-scroll")!;
  const getComposerSurface = () => host.querySelector<HTMLElement>('[data-chat-composer-main-surface="true"]')!;
  const getScrollToEndButton = () => host.querySelector<HTMLButtonElement>("button[data-scroll-to-end]");

  await vi.waitFor(
    () => {
      const scroller = getScrollNode();
      expect(scroller).not.toBeNull();
      expect(getComposerSurface()).not.toBeNull();
      expect(scroller.scrollHeight).toBeGreaterThan(scroller.clientHeight + 120);
    },
    { timeout: 6000 },
  );

  if (detailsOpen && width >= 1100 && !rightPanelOpen) {
    await vi.waitFor(
      () => {
        const panel = host.querySelector<HTMLElement>('[data-thread-details-panel="inline"]');
        expect(panel).not.toBeNull();
        expect(panel!.getBoundingClientRect().width).toBeGreaterThan(200);
        const canvas = host.querySelector<HTMLElement>("[data-chat-canvas]");
        expect(canvas).not.toBeNull();
        expect(Number.parseFloat(getComputedStyle(canvas!).getPropertyValue("--chat-lane-inset-end"))).toBeGreaterThan(0);
      },
      { timeout: 6000 },
    );
  }
  // Wait for fonts, LegendList's initialScrollAtEnd bootstrap, and composer/panel
  // geometry to hold steady across two consecutive animation frames.
  await document.fonts?.ready;
  await vi.waitFor(
    async () => {
      const scroller = getScrollNode();
      const composer = getComposerSurface();
      const atEnd = () =>
        scroller.scrollTop > 0 &&
        scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop <= 2;
      const composerSig = () => {
        const r = composer.getBoundingClientRect();
        return `${r.left}:${r.top}:${r.width}:${r.height}`;
      };
      expect(scroller.dataset.timelineReady).toBe("true");
      expect(atEnd()).toBe(true);
      const height1 = scroller.scrollHeight;
      const composer1 = composerSig();
      await nextFrames(1);
      expect(scroller.dataset.timelineReady).toBe("true");
      expect(atEnd()).toBe(true);
      expect(scroller.scrollHeight).toBe(height1);
      expect(composerSig()).toBe(composer1);
      await nextFrames(1);
      expect(scroller.dataset.timelineReady).toBe("true");
      expect(atEnd()).toBe(true);
      expect(scroller.scrollHeight).toBe(height1);
      expect(composerSig()).toBe(composer1);
    },
    { timeout: 6000 },
  );

  const scrollUpToRevealPill = async () => {
    const scroller = getScrollNode();
    // Release follow first and yield two animation frames so React commits
    // maintainScrollAtEnd=false and any queued LegendList maintainScrollAtEnd rAF
    // drains before moving scrollTop away from the end band.
    scroller.dispatchEvent(new WheelEvent("wheel", { deltaY: -240, bubbles: true }));
    await nextFrames(2);

    const scrollBack = Math.max(360, Math.ceil(scroller.clientHeight) + 80);
    scroller.scrollTop = Math.max(0, scroller.scrollHeight - scroller.clientHeight - scrollBack);
    scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
    // LegendList 3.3.5 coalesces scroll events via rAF, clears preserveForFooterLayout
    // on the first flushed scroll away from end, and clears the preserved initialScroll
    // target on the second (react.mjs:2580-2588). Yield two frames so the first scroll
    // flushes before dispatching the second, mirroring multi-frame user scrolling so
    // later viewport resizes do not trigger schedulePreservedEndAnchorCorrection.
    await nextFrames(2);
    scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
    await nextFrames(2);

    await vi.waitFor(
      () => {
        const btn = getScrollToEndButton();
        expect(btn).not.toBeNull();
        expect(btn!.getBoundingClientRect().width).toBeGreaterThan(40);
      },
      { timeout: 3000 },
    );
    await nextFrames(2);
    return getScrollToEndButton()!;
  };

  return {
    host,
    ref,
    getScrollNode,
    getComposerSurface,
    getScrollToEndButton,
    scrollUpToRevealPill,
  };
}

function centerX(rect: DOMRect): number {
  return (rect.left + rect.right) / 2;
}

async function maybeShot(name: string, element: HTMLElement) {
  const tag = (import.meta.env as Record<string, string | undefined>).VITE_SCROLL_TO_END_SHOTS;
  if (!tag) return;
  await page.screenshot({ element, path: `../../.vitest/scroll-to-end-${tag}/${name}.png` });
}

for (const theme of ["light", "dark"] as const) {
  it(`${theme}: centers Scroll to end on composer with details panel open and closed, with zero composer layout shift`, async () => {
    const mounted = await mountThread({ width: 1440, height: 900, theme, detailsOpen: true });
    const composerBefore = mounted.getComposerSurface().getBoundingClientRect();
    const canvasRect = mounted.host.querySelector<HTMLElement>("[data-chat-canvas]")!.getBoundingClientRect();
    const detailsRect = mounted.host
      .querySelector<HTMLElement>('[data-thread-details-panel="inline"]')!
      .getBoundingClientRect();

    // Sanity check: details panel shifts the composer column noticeably left of the thread pane center.
    expect(centerX(canvasRect) - centerX(composerBefore)).toBeGreaterThan(20);

    const button = await mounted.scrollUpToRevealPill();
    const composerWithPill = mounted.getComposerSurface().getBoundingClientRect();
    const buttonRect = button.getBoundingClientRect();

    await maybeShot(`details-open-${theme}`, mounted.host.querySelector<HTMLElement>("[data-chat-column]")!);

    // Close details panel to measure and capture the closed state too.
    useRightPanelStore.getState().setThreadPanelOpen(mounted.ref, "inline", false);
    await vi.waitFor(() => {
      expect(mounted.host.querySelector('[data-thread-details-panel="inline"]')).toBeNull();
    });
    await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve(undefined))));
    const composerClosed = mounted.getComposerSurface().getBoundingClientRect();
    const buttonClosed = mounted.getScrollToEndButton()!.getBoundingClientRect();
    await maybeShot(`details-closed-${theme}`, mounted.host.querySelector<HTMLElement>("[data-chat-column]")!);

    // Zero layout shift of the composer when the pill mounts.
    expect(Math.abs(composerWithPill.left - composerBefore.left)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(composerWithPill.top - composerBefore.top)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(composerWithPill.width - composerBefore.width)).toBeLessThanOrEqual(0.5);
    expect(Math.abs(composerWithPill.height - composerBefore.height)).toBeLessThanOrEqual(0.5);

    // Horizontally centered on composer surface within 1px (details open & closed), vertically above composer top, and clear of details panel.
    expect(Math.abs(centerX(buttonRect) - centerX(composerWithPill))).toBeLessThanOrEqual(1);
    expect(buttonRect.bottom).toBeLessThan(composerWithPill.top);
    expect(composerWithPill.top - buttonRect.bottom).toBeGreaterThanOrEqual(8);
    expect(buttonRect.right).toBeLessThan(detailsRect.left);

    expect(Math.abs(centerX(buttonClosed) - centerX(composerClosed))).toBeLessThanOrEqual(1);
    expect(buttonClosed.bottom).toBeLessThan(composerClosed.top);
  });
}

it("stays centered on composer when right panel is open and at narrow viewport widths", async () => {
  const mounted = await mountThread({
    width: 1440,
    height: 900,
    detailsOpen: true,
    rightPanelOpen: true,
  });
  const button = await mounted.scrollUpToRevealPill();
  const composerRect = mounted.getComposerSurface().getBoundingClientRect();
  const buttonRect = button.getBoundingClientRect();
  expect(Math.abs(centerX(buttonRect) - centerX(composerRect))).toBeLessThanOrEqual(1);
  expect(buttonRect.bottom).toBeLessThan(composerRect.top);

  // Shrink to narrow width where inline details panel switches to popover.
  await page.viewport(720, 720);
  mounted.host.style.width = "720px";
  mounted.host.style.height = "720px";
  await vi.waitFor(() => {
    const c = mounted.getComposerSurface().getBoundingClientRect();
    const b = mounted.getScrollToEndButton()!.getBoundingClientRect();
    expect(Math.abs(centerX(b) - centerX(c))).toBeLessThanOrEqual(1);
    expect(b.bottom).toBeLessThan(c.top);
  });
});

it("clears full-width attached composer banners and drops beside non-overlapping side banners (resolveScrollToEndClearance)", async () => {
  // 1) Full-width attached banner (background child work): pill clears the banner top.
  const withFull = await mountThread({
    width: 1440,
    height: 900,
    detailsOpen: true,
    withBackgroundWork: true,
  });
  await vi.waitFor(() => {
    expect(withFull.host.querySelector('[data-composer-banner-surface="attached"]')).not.toBeNull();
  });
  const fullBtn = await withFull.scrollUpToRevealPill();
  const fullBannerRect = withFull.host
    .querySelector<HTMLElement>('[data-composer-banner-surface="attached"]')!
    .getBoundingClientRect();
  const fullComposerRect = withFull.getComposerSurface().getBoundingClientRect();
  const fullBtnRect = fullBtn.getBoundingClientRect();
  expect(Math.abs(centerX(fullBtnRect) - centerX(fullComposerRect))).toBeLessThanOrEqual(1);
  expect(fullBtnRect.bottom).toBeLessThan(fullBannerRect.top);

  // Tear down first mount before mounting second scenario.
  for (const cleanup of cleanups.splice(0)) cleanup();

  // 2) Narrow side-only attached banner (Stash badge on right): pill clears main surface without floating far above empty air.
  const withSide = await mountThread({
    width: 1440,
    height: 900,
    detailsOpen: true,
    withStashBadge: true,
  });
  await vi.waitFor(() => {
    expect(withSide.host.querySelector('[data-composer-banner-surface="attached"]')).not.toBeNull();
  });
  const sideBtn = await withSide.scrollUpToRevealPill();
  const sideBadgeRect = withSide.host
    .querySelector<HTMLElement>('[data-composer-banner-surface="attached"]')!
    .getBoundingClientRect();
  const sideComposerRect = withSide.getComposerSurface().getBoundingClientRect();
  const sideBtnRect = sideBtn.getBoundingClientRect();
  expect(Math.abs(centerX(sideBtnRect) - centerX(sideComposerRect))).toBeLessThanOrEqual(1);
  expect(sideBtnRect.bottom).toBeLessThan(sideComposerRect.top);
  // Stash badge is to the right of the centered pill; pill settles cleanly above mainSurface (~18px), not lifted above the side badge.
  expect(sideBadgeRect.left).toBeGreaterThan(sideBtnRect.right);
  expect(sideComposerRect.top - sideBtnRect.bottom).toBeLessThanOrEqual(24);
});

it("is keyboard reachable with a visible focus ring, respects reduced motion, and scrolls to end on activation", async () => {
  const mounted = await mountThread({ width: 1440, height: 900, detailsOpen: true });
  const button = await mounted.scrollUpToRevealPill();

  // Keyboard reachability: native button with non-negative tabIndex and reduced-motion class.
  expect(button.tagName).toBe("BUTTON");
  expect(button.tabIndex).toBeGreaterThanOrEqual(0);
  expect(button.className).toContain("motion-reduce:transition-none");

  // Focus via keyboard navigation and verify focus-visible ring renders.
  button.focus();
  await userEvent.keyboard("{Tab}");
  await userEvent.keyboard("{Shift>}{Tab}{/Shift}");
  await vi.waitFor(() => expect(document.activeElement).toBe(button));
  const focusedStyle = getComputedStyle(button);
  expect(focusedStyle.boxShadow).not.toBe("none");

  // Activate via keyboard Enter: scrolls back to end and hides pill.
  await userEvent.keyboard("{Enter}");
  await vi.waitFor(() => expect(mounted.getScrollToEndButton()).toBeNull(), { timeout: 3000 });
});
