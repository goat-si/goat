// Live user bug regression (v0.1.2): opening an .md file link in Bot Chat renders V1ThreadRightPanel inside
// SplitThreadLayout. Verifies:
// 1. Docked mode: opens at full usable width (>= 320px, ~540px default) and dragging its left edge resizes it.
// 2. Overlay sheet / sidebar-open widths (e.g. 1080px with sidebar open, and <= 980px): stays a single inline panel
//    inside Bot Chat's overlay (no double sheet) and dragging its left edge actively resizes it (not clamped at 320px).
// 3. Toggling Maximize expands the MD viewer to fill the workspace row (hiding data-split-main, never collapsing to a
//    ~20px sliver) in both docked and overlay-sheet widths, and Restore brings back both panes with a working handle.
// 4. Repeatedly toggling side tabs, sidebar, and bots never shrinks the MD viewer into a sliver.
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { App } from "../App.tsx";
import { preloadWorkspaceRoute } from "../app/workspaceRoutes.tsx";
import { HostClient } from "../host/client.ts";
import { demoWorld, withBotFileLinks } from "../host/demoWorld.ts";
import { FakeHost } from "../host/fakeHost.ts";
import { demoProviderEntries, FakeProviders } from "../host/fakeProviders.ts";
import { HostProvider } from "../host/HostProvider.tsx";
import type { OutboxEntry } from "../host/outbox.ts";
import { rightPanelThreadRef } from "../rightPanel/rightPanelControls.ts";
import { useRightPanelStore } from "../rightPanelStore.ts";
import { UiStore, type UiState } from "../ui-state/uiState.ts";
import { HARNESS_NOW, waitFor } from "./botHomeAppHarness.tsx";

vi.setConfig({ testTimeout: 60_000 });

const cleanups: Array<() => void> = [];

function memoryStorage() {
  let entries: OutboxEntry[] = [];
  return { load: () => entries, save: (next: OutboxEntry[]) => { entries = next; } };
}

async function mountRealBotHome(initial: Partial<UiState> = {}) {
  localStorage.clear();
  window.history.replaceState(null, "");
  const world = withBotFileLinks(demoWorld());
  const host = new FakeHost({
    ...world,
    providers: new FakeProviders(demoProviderEntries(HARNESS_NOW.toISOString()), undefined, {
      now: () => HARNESS_NOW.toISOString(),
      stepMs: 2,
    }),
  });
  const client = new HostClient(host, { outbox: memoryStorage(), cache: null, demo: null });
  const store = new UiStore({ mode: "bots", botId: "reviewer", sidebarOpen: true, panelOpen: true, ...initial }, null);
  await preloadWorkspaceRoute(store.get());
  const container = document.createElement("div");
  container.style.cssText = "position:fixed;inset:0;display:flex;";
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    host.close();
    container.remove();
    useRightPanelStore.getState().removeThread(rightPanelThreadRef("t-reviewer"));
    localStorage.clear();
  });
  await act(async () => {
    root.render(
      <HostProvider value={{ client, desktop: false, build: null, now: () => HARNESS_NOW }}>
        <App ui={store} scene={null} />
      </HostProvider>,
    );
  });
  await waitFor(() => container.querySelector('[data-bot-timeline="t-reviewer"]'), "reviewer bot timeline", 10_000);
  return { container, store, host, client };
}

function openReviewerMdFile() {
  const ref = rightPanelThreadRef("t-reviewer");
  useRightPanelStore.getState().openFile(ref, "/Users/jun/Docs/GEHI084/INDEX.md");
}

function panelShell(container: HTMLElement): HTMLElement | null {
  return container.querySelector<HTMLElement>('[data-preview-panel-mode="inline"]');
}

function resizeHandle(container: HTMLElement): HTMLElement | null {
  return container.querySelector<HTMLElement>('[data-preview-panel-mode="inline"] [role="separator"][aria-orientation="vertical"]');
}

function panelWidth(container: HTMLElement): number {
  const shell = panelShell(container);
  return shell ? Math.round(shell.getBoundingClientRect().width) : 0;
}

async function pointerDragHandle(handle: HTMLElement, deltaX: number) {
  const box = handle.getBoundingClientRect();
  const startX = Math.round(box.left + box.width / 2);
  const startY = Math.round(box.top + Math.min(200, Math.max(20, box.height / 2)));
  handle.dispatchEvent(new PointerEvent("pointerdown", {
    bubbles: true, cancelable: true, pointerId: 1, button: 0, clientX: startX, clientY: startY,
  }));
  // Step through multiple frames so rAF-throttled drag flush runs before pointerup.
  for (const frac of [0.5, 1]) {
    handle.dispatchEvent(new PointerEvent("pointermove", {
      bubbles: true, cancelable: true, pointerId: 1, button: 0, clientX: Math.round(startX + deltaX * frac), clientY: startY,
    }));
    await new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));
  }
  handle.dispatchEvent(new PointerEvent("pointerup", {
    bubbles: true, cancelable: true, pointerId: 1, button: 0, clientX: startX + deltaX, clientY: startY,
  }));
  await new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));
}

afterEach(async () => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  await page.viewport(1440, 900);
});

it("docked Bot Chat MD panel renders at usable width, drags cleanly, and expands to full row on Maximize (never a sliver)", async () => {
  await page.viewport(1440, 900);
  const { container } = await mountRealBotHome({ sidebarOpen: true, panelOpen: true });
  // Click the actual INDEX.md link rendered in Reviewer's chat bubble (exact user repro path).
  const mdLink = await waitFor(
    () => [...container.querySelectorAll<HTMLElement>('[data-bot-timeline="t-reviewer"] a, [data-bot-timeline="t-reviewer"] button')]
      .find((el) => el.textContent?.includes("INDEX.md")) ?? null,
    "INDEX.md link in Bot Chat message",
    10_000,
  );
  await act(async () => mdLink.click());
  await waitFor(() => panelShell(container), "docked inline MD right panel", 10_000);

  const row = container.querySelector<HTMLElement>("[data-split-layout]")!;
  const rowWidth = Math.round(row.getBoundingClientRect().width);
  const initialWidth = panelWidth(container);
  expect(initialWidth).toBeGreaterThanOrEqual(450);

  // Drag left edge to widen, then narrow.
  const handle = resizeHandle(container)!;
  expect(handle).not.toBeNull();
  await pointerDragHandle(handle, -80);
  const widened = panelWidth(container);
  expect(widened).toBeGreaterThan(initialWidth + 30);

  await pointerDragHandle(handle, 140);
  const narrowed = panelWidth(container);
  expect(narrowed).toBeLessThan(widened - 50);
  expect(narrowed).toBeGreaterThanOrEqual(320);

  // Maximize: must fill the workspace row (NOT shrink to a ~20px sliver!) and hide data-split-main.
  const maxBtn = container.querySelector<HTMLButtonElement>('[aria-label="Maximize panel"]')!;
  expect(maxBtn).not.toBeNull();
  await act(async () => maxBtn.click());
  await expect.poll(() => panelWidth(container)).toBeGreaterThanOrEqual(rowWidth - 8);
  const mainCol = container.querySelector<HTMLElement>("[data-split-main]")!;
  expect(Math.round(mainCol.getBoundingClientRect().width)).toBe(0);
  expect(mainCol.hasAttribute("inert")).toBe(true);

  // Restore: chat column and MD viewer both return at usable width with a working drag handle.
  const restoreBtn = container.querySelector<HTMLButtonElement>('[aria-label="Restore panel size"]')!;
  expect(restoreBtn).not.toBeNull();
  await act(async () => restoreBtn.click());
  await expect.poll(() => Math.round(mainCol.getBoundingClientRect().width)).toBeGreaterThanOrEqual(480);
  expect(panelWidth(container)).toBeGreaterThanOrEqual(320);
  expect(panelWidth(container)).toBeLessThan(rowWidth - 400);
  const restoredHandle = resizeHandle(container)!;
  expect(restoredHandle).not.toBeNull();
  const beforeRestoredDrag = panelWidth(container);
  await pointerDragHandle(restoredHandle, -60);
  expect(panelWidth(container)).toBeGreaterThan(beforeRestoredDrag + 20);
});

it("overlay-sheet Bot Chat MD panel (1080px with sidebar open and 900px narrow) stays draggable and maximizes cleanly", async () => {
  // 1080px with sidebar open triggers botPanelSheet === true while > 980px.
  await page.viewport(1080, 800);
  const { container } = await mountRealBotHome({ sidebarOpen: true, panelOpen: false });
  await act(async () => openReviewerMdFile());
  await waitFor(() => container.querySelector('[data-right-panel-overlay="true"]'), "overlay sheet container", 10_000);
  await waitFor(() => panelShell(container), "inline MD panel inside overlay sheet", 10_000);

  const row = container.querySelector<HTMLElement>("[data-split-layout]")!;
  const rowWidth = Math.round(row.getBoundingClientRect().width);
  expect(panelWidth(container)).toBeGreaterThanOrEqual(450);
  // Dragging in overlay-sheet mode must resize freely (previously clamped to min===max===320px).
  const handle = resizeHandle(container)!;
  expect(handle).not.toBeNull();
  const startW = panelWidth(container);
  await pointerDragHandle(handle, -90);
  const widerW = panelWidth(container);
  expect(widerW).toBeGreaterThan(startW + 40);
  await pointerDragHandle(handle, 160);
  const narrowerW = panelWidth(container);
  expect(narrowerW).toBeLessThan(widerW - 60);

  // Maximize inside overlay-sheet mode fills the full row instead of collapsing to a sliver.
  const maxBtn = container.querySelector<HTMLButtonElement>('[aria-label="Maximize panel"]')!;
  await act(async () => maxBtn.click());
  await expect.poll(() => panelWidth(container)).toBeGreaterThanOrEqual(rowWidth - 8);
  const restoreBtn = container.querySelector<HTMLButtonElement>('[aria-label="Restore panel size"]')!;
  await act(async () => restoreBtn.click());
  await expect.poll(() => panelWidth(container)).toBeLessThan(rowWidth - 50);
  expect(resizeHandle(container)).not.toBeNull();

  // Narrower still (<= 980px): must NOT portal a second RightPanelSheet; keeps single inline panel + resize handle.
  await page.viewport(900, 760);
  await expect.poll(() => window.innerWidth).toBe(900);
  await act(async () => openReviewerMdFile());
  await waitFor(() => panelShell(container), "inline MD panel at 900px", 10_000);
  expect(document.querySelector('[data-preview-panel-mode="sheet"]')).toBeNull();
  const narrowHandle = resizeHandle(container)!;
  expect(narrowHandle).not.toBeNull();
  const w900 = panelWidth(container);
  expect(w900).toBeGreaterThanOrEqual(320);
  await pointerDragHandle(narrowHandle, 80);
  expect(panelWidth(container)).toBeLessThan(w900 - 30);
});

it("repeatedly toggling side tabs, sidebar, and switching bots never collapses the MD panel to a sliver", async () => {
  await page.viewport(1440, 900);
  const { container, store } = await mountRealBotHome({ sidebarOpen: true, panelOpen: true });
  await act(async () => openReviewerMdFile());
  await waitFor(() => panelShell(container), "docked MD panel", 10_000);

  // Add a second surface tab (Diff) and click back and forth between tabs + toggle Maximize + toggle sidebar + switch bots.
  const ref = rightPanelThreadRef("t-reviewer");
  await act(async () => useRightPanelStore.getState().open(ref, "diff"));
  const tabButtons = () => [...container.querySelectorAll<HTMLElement>('[data-right-panel-tabbar] [role="tab"]')];
  await expect.poll(() => tabButtons().length).toBeGreaterThanOrEqual(2);

  for (let i = 0; i < 4; i++) {
    await act(async () => tabButtons()[i % tabButtons().length]!.click());
    expect(panelWidth(container)).toBeGreaterThanOrEqual(320);
  }

  // Toggle sidebar closed and open repeatedly while MD panel is open.
  const sidebarToggle = () => container.querySelector<HTMLButtonElement>('[aria-label="Toggle main sidebar"]')!;
  for (let i = 0; i < 2; i++) {
    await act(async () => sidebarToggle().click());
    await new Promise((resolve) => requestAnimationFrame(() => resolve(undefined)));
    expect(panelWidth(container)).toBeGreaterThanOrEqual(320);
  }

  // Maximize -> switch bot -> switch back -> panel is still full width (not a sliver) and chat is visible on the other bot.
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="Maximize panel"]')!.click());
  const rowWidth = Math.round(container.querySelector<HTMLElement>("[data-split-layout]")!.getBoundingClientRect().width);
  await expect.poll(() => panelWidth(container)).toBeGreaterThanOrEqual(rowWidth - 8);

  await act(async () => container.querySelector<HTMLElement>('[data-bot-row="standup"]')!.click());
  await waitFor(() => container.querySelector('[data-bot-timeline="t-standup"]'), "standup timeline", 10_000);
  expect(Math.round(container.querySelector<HTMLElement>("[data-split-main]")!.getBoundingClientRect().width)).toBeGreaterThanOrEqual(480);

  await act(async () => container.querySelector<HTMLElement>('[data-bot-row="reviewer"]')!.click());
  await waitFor(() => panelShell(container), "reviewer MD panel after return", 10_000);
  await expect.poll(() => panelWidth(container)).toBeGreaterThanOrEqual(rowWidth - 8);

  // Opening a worker thread (panelThreadId) while MD panel is maximized must yield chatAway and restore BotPanelDock resize.
  await act(async () => store.set({ panelThreadId: "t-standup", panelOpen: true }));
  await expect.poll(() => Math.round(container.querySelector<HTMLElement>("[data-split-main]")!.getBoundingClientRect().width)).toBeGreaterThanOrEqual(480);
  expect(container.querySelector<HTMLElement>("[data-split-main]")!.hasAttribute("inert")).toBe(false);
  expect(container.querySelector("[data-bot-panel-dock] [data-resize-handle='vertical']")).not.toBeNull();
  await act(async () => store.set({ panelThreadId: null }));
  await expect.poll(() => panelWidth(container)).toBeGreaterThanOrEqual(rowWidth - 8);

  // Narrowing across the docked->sheet breakpoint while maximized hides the docked panel and must restore data-split-main (never a blank screen).
  await page.viewport(1080, 800);
  await expect.poll(() => Math.round(container.querySelector<HTMLElement>("[data-split-main]")!.getBoundingClientRect().width)).toBeGreaterThanOrEqual(480);
  expect(container.querySelector<HTMLElement>("[data-split-main]")!.hasAttribute("inert")).toBe(false);
});
