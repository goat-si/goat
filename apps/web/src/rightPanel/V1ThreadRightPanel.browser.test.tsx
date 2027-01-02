// P3-W done criteria (docs/lanes/PART3.md P3-W; PRD part3/sidebar.md section 8, rows 1-2 and 5) on the lifted v1 tab frame,
// in Chromium: Chrome-style widths (v1 usePanelTabLayout.ts:5-7, 45-55), scroll arrows only on overflow, middle-click close,
// drag-free keyboard rule (arrows move focus, Enter opens; v1 RightPanelTab.tsx panelTabKeyAction), and a top row that holds
// only the tabs, "+", collapse and full view.
import "../app.css";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import { useRightPanelStore } from "../rightPanelStore";
import { V1Boundary } from "../V1Boundary";
import { rightPanelThreadRef, V1ThreadRightPanel, type V1ThreadRightPanelProps } from "./V1ThreadRightPanel";
import { resetSideChatUnread } from "./sideChatUnread";
import { OFFICIAL_APPS_CATALOG } from "../goat-apps/catalog.ts";
import { goatAppsStore } from "../goat-apps/GoatAppsStore.ts";
import { setAppsHttpTransportForTest } from "../goat-apps/appsApi.ts";
import { onOpenGoatAppsHub } from "../goat-apps/navigation.ts";
import type { InstalledGoatApp } from "../goat-apps/types.ts";
import { thread_card__example } from "../../../../packages/contracts-rs/test/fixtures.gen.ts";
import type { ThreadCard } from "@goat2/contracts-rs";

// A side chat's parent: the contract fixture card (an idle thread, so v1's sideChatParentStatus says "Idle").
const PARENT = thread_card__example as unknown as ThreadCard;

const THREAD = "p3w-tab-frame";
const ref = rightPanelThreadRef(THREAD);
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  useRightPanelStore.getState().removeThread(ref);
  goatAppsStore.reset();
  setAppsHttpTransportForTest(null);
  resetSideChatUnread();
});

function panelRow(rowWidth: number, flex = "1 1 0%") {
  const row = document.createElement("div");
  row.style.cssText = `display:flex;width:${rowWidth}px;height:600px`;
  document.body.append(row);
  const root = createRoot(row);
  cleanups.push(() => {
    root.unmount();
    row.remove();
  });
  function render(props: Omit<V1ThreadRightPanelProps, "container" | "cwd">) {
    root.render(
      <V1Boundary style={{ display: "flex", flex, height: "100%", minWidth: 0, ["--workspace-topbar-height" as string]: "40px" }}>
        <V1ThreadRightPanel cwd="/tmp/p3w" container={row} {...props} />
      </V1Boundary>,
    );
  }
  return { row, render };
}

async function mount(rowWidth: number, options: { readonly fullPane?: boolean } = {}) {
  const { row, render } = panelRow(rowWidth);
  render({ threadId: THREAD, fullPane: options.fullPane });
  await expect.poll(() => document.querySelector("[data-right-panel-tabbar]")).not.toBeNull();
  return row;
}

function openTerminals(count: number) {
  const store = useRightPanelStore.getState();
  for (let index = 1; index <= count; index += 1) store.openTerminal(ref, `term-${index}`);
  store.setMaximized(ref, true);
}

function openSidePanel() {
  openTerminals(1);
  useRightPanelStore.getState().setMaximized(ref, false);
}

function savedPanel() {
  const panels = useRightPanelStore.getState().byThreadKey;
  return panels[Object.keys(panels).find((key) => key.endsWith(THREAD))!];
}

const tabs = (row: HTMLElement) => [...row.querySelectorAll<HTMLElement>('[role="tab"]')];
// The visual tab is the wrapper that holds the tab and its audio / close buttons.
const widths = (row: HTMLElement) =>
  tabs(row).map((tab) => Math.round((tab.closest<HTMLElement>("[data-right-panel-tab]") ?? tab).getBoundingClientRect().width));
const barControls = (bar: HTMLElement) => [...bar.querySelectorAll("button")]
  .filter((button) => !button.closest("[data-right-panel-tab]"))
  .map((button) => button.getAttribute("aria-label"));
const arrows = (row: HTMLElement) => row.querySelector('[aria-label="Scroll panel tabs"]');

it("shrinks seven tabs to one equal width and shows arrows only once tabs reach the 96px floor", async () => {
  openTerminals(7);
  const row = await mount(1100);
  await expect.poll(() => tabs(row).length).toBe(7);
  await expect.poll(() => new Set(widths(row)).size).toBe(1);
  const width = widths(row)[0]!;
  expect(width).toBeGreaterThanOrEqual(96);
  expect(width).toBeLessThanOrEqual(192);
  expect(arrows(row)).toBeNull();
  for (let index = 8; index <= 14; index += 1) useRightPanelStore.getState().openTerminal(ref, `term-${index}`);
  await expect.poll(() => tabs(row).length).toBe(14);
  await expect.poll(() => arrows(row)).not.toBeNull();
  expect(new Set(widths(row))).toEqual(new Set([96]));
});

it("keeps tabs at 192px when there is room, and the top row holds only tabs, +, collapse and full view", async () => {
  openTerminals(2);
  const row = await mount(1100);
  await expect.poll(() => widths(row)).toEqual([192, 192]);
  const bar = row.querySelector<HTMLElement>("[data-right-panel-tabbar]")!;
  expect(barControls(bar)).toEqual([
    "Add panel surface",
    "Restore panel size",
    "Toggle right panel",
  ]);
});

it("keeps the panel toggle last when open and hides maximize when closed", async () => {
  await page.viewport(1280, 800);
  openSidePanel();
  const row = await mount(1100);
  const bar = row.querySelector<HTMLElement>("[data-right-panel-tabbar]")!;
  expect(barControls(bar).slice(-2)).toEqual(["Maximize panel", "Toggle right panel"]);
  await userEvent.click(bar.querySelector<HTMLButtonElement>('[aria-label="Toggle right panel"]')!);
  await expect.poll(() => row.querySelector('[aria-label="Maximize panel"]')).toBeNull();
  expect(row.querySelector('[data-right-panel-tabbar]')).toBeNull();
});

it("closes a tab on middle click and opens a tab only on Enter after arrow focus", async () => {
  openTerminals(3);
  const row = await mount(1100);
  await expect.poll(() => tabs(row).length).toBe(3);
  await userEvent.click(tabs(row)[0]!, { button: "middle" });
  await expect.poll(() => tabs(row).map((tab) => tab.getAttribute("aria-label"))).toEqual(["Terminal 2", "Terminal 3"]);
  const active = () => tabs(row).find((tab) => tab.getAttribute("aria-selected") === "true")?.getAttribute("aria-label");
  expect(active()).toBe("Terminal 3");
  tabs(row)[1]!.focus();
  await userEvent.keyboard("{ArrowRight}");
  expect(document.activeElement?.getAttribute("aria-label")).toBe("Terminal 2");
  expect(active()).toBe("Terminal 3");
  await userEvent.keyboard("{Enter}");
  await expect.poll(active).toBe("Terminal 2");
});

it("becomes a sheet below 980px (v1 rightPanelLayout.ts) and closes from the sheet", async () => {
  await page.viewport(900, 700);
  try {
    openSidePanel();
    const row = await mount(800);
    const sheet = () => document.querySelector<HTMLElement>('[data-preview-panel-mode="sheet"]');
    await expect.poll(sheet).not.toBeNull();
    expect(row.querySelector('[data-preview-panel-mode="inline"]')).toBeNull();
    await userEvent.click(document.querySelector<HTMLElement>('[aria-label="Toggle right panel"]')!);
    await expect.poll(() => savedPanel()?.isOpen).toBe(false);
  } finally {
    await page.viewport(1280, 800);
  }
});

// Owner 2026-12-09: the Artifacts page has no chat column, so its panel (fullPane) fills the whole row; a thread's panel
// stays a capped side panel with its resize handle and Maximize control.
const shell = (row: HTMLElement) => row.querySelector<HTMLElement>('[data-preview-panel-mode="inline"]');
const width = (row: HTMLElement) => Math.round(shell(row)!.getBoundingClientRect().width);
const controlLabels = (row: HTMLElement) => [...row.querySelectorAll<HTMLElement>("[data-right-panel-tabbar] button")]
  .filter((button) => !button.closest("[data-right-panel-tab]"))
  .map((button) => button.getAttribute("aria-label"));

it("fills its row as a full pane, with no resize handle or Maximize, where a side panel keeps its cap", async () => {
  await page.viewport(1280, 800);
  openSidePanel();
  const side = await mount(1100);
  await expect.poll(() => shell(side)).not.toBeNull();
  // The side panel: at most the row minus the chat column's 360px, with its handle and Maximize.
  expect(width(side)).toBeLessThanOrEqual(1100 - 360);
  expect(side.querySelector("[data-resize-handle]")).not.toBeNull();
  expect(controlLabels(side)).toContain("Maximize panel");
  for (const cleanup of cleanups.splice(0)) cleanup();

  const full = await mount(1100, { fullPane: true });
  await expect.poll(() => shell(full)).not.toBeNull();
  await expect.poll(() => width(full)).toBe(1100);
  expect(shell(full)!.dataset.previewPanelMaximized).toBe("true");
  expect(full.querySelector("[data-resize-handle]")).toBeNull();
  expect(controlLabels(full)).not.toContain("Maximize panel");
  expect(controlLabels(full)).not.toContain("Restore panel size");
  expect(controlLabels(full).at(-1)).toBe("Toggle right panel");
  // The saved Maximize state stays off: full pane is the page's layout, not a toggle it stores.
  expect(savedPanel()?.maximized).not.toBe(true);
});

it("stays inline and full width as a full pane below 980px, where a side panel becomes a sheet", async () => {
  await page.viewport(900, 700);
  try {
    openSidePanel();
    const row = await mount(700, { fullPane: true });
    await expect.poll(() => shell(row)).not.toBeNull();
    expect(document.querySelector('[data-preview-panel-mode="sheet"]')).toBeNull();
    await expect.poll(() => width(row)).toBe(700);
  } finally {
    await page.viewport(1280, 800);
  }
});

it("offers live launcher surfaces (including Device, excluding pull requests until forge is active)", async () => {
  useRightPanelStore.getState().toggleVisibility(ref);
  const row = await mount(1100);
  const launcher = () => row.querySelector<HTMLElement>('[aria-label="Open beside the chat"]');
  await expect.poll(launcher).not.toBeNull();
  const labels = [...launcher()!.querySelectorAll("span.truncate")].map((label) => label.textContent);
  expect(labels).toEqual(["Browser", "Terminal", "Files", "Diff", "Device"]);
});

it("leaves mod+t to a focused terminal and opens the + menu otherwise (v1 rightPanel.new when !terminalFocus)", async () => {
  openSidePanel();
  const row = await mount(1100);
  const drawer = document.createElement("div");
  drawer.dataset.terminalOwner = "drawer";
  const terminal = document.createElement("textarea");
  terminal.setAttribute("aria-label", "Terminal input");
  drawer.append(terminal);
  document.body.append(drawer);
  cleanups.push(() => drawer.remove());
  const menuOpen = () => document.querySelector('[role="menuitem"]') !== null;
  terminal.focus();
  await userEvent.keyboard("{ControlOrMeta>}t{/ControlOrMeta}");
  await new Promise((resolve) => setTimeout(resolve, 100));
  expect(menuOpen()).toBe(false);
  row.querySelector<HTMLElement>('[role="tab"]')!.focus();
  await userEvent.keyboard("{ControlOrMeta>}t{/ControlOrMeta}");
  await expect.poll(menuOpen).toBe(true);
});

it("drags the panel down to 320px (v1: 360) and keeps that width for every thread (PRD part3/side-chat.md section 3)", async () => {
  await page.viewport(1280, 800);
  localStorage.removeItem("goat:preview-panel-width");
  cleanups.push(() => localStorage.removeItem("goat:preview-panel-width"));
  openSidePanel();
  const first = await mount(1200);
  await expect.poll(() => width(first)).toBe(540);
  // A real pointer drag on v1's resize handle (left edge) far to the right: the width stops at the minimum.
  const handle = first.querySelector<HTMLElement>('[role="separator"][aria-orientation="vertical"]')!;
  const box = handle.getBoundingClientRect();
  const target = document.createElement("div");
  target.style.cssText = "position:fixed;left:" + Math.round(box.left + 500) + "px;top:" + Math.round(box.top + 200) + "px;width:4px;height:4px";
  document.body.append(target);
  cleanups.push(() => target.remove());
  await userEvent.dragAndDrop(handle, target);
  await expect.poll(() => width(first)).toBe(320);
  await expect.poll(() => localStorage.getItem("goat:preview-panel-width")).toBe("320");
  // Another thread opens at the same remembered width.
  const other = rightPanelThreadRef("p3w-other-thread");
  cleanups.push(() => useRightPanelStore.getState().removeThread(other));
  useRightPanelStore.getState().openTerminal(other, "term-1");
  const { row, render } = panelRow(1200, "none");
  render({ threadId: "p3w-other-thread" });
  await expect.poll(() => row.querySelector('[data-preview-panel-mode="inline"]') && width(row)).toBe(320);
});

type SideChatActions = Pick<V1ThreadRightPanelProps, "onOpenSideChatThread" | "onNewSideChat" | "onRestoreSideChat">;

function sideChatPanel(count: 1 | 2 | 3, activateSecond = false) {
  const store = useRightPanelStore.getState();
  store.openSideChat(ref, { threadId: "side-a", title: "Side 1" });
  if (count >= 2) store.openSideChat(ref, { threadId: "side-b", title: "Side 2" });
  if (count === 3) store.openSideChat(ref, { threadId: "side-c", title: "Side 3" });
  if (activateSecond) store.activateSurface(ref, "side-chat:side-b");
  store.setMaximized(ref, true);
  const panel = panelRow(1100);
  const render = (cards: Record<string, ThreadCard>, actions: SideChatActions = {}) => panel.render({
    threadId: THREAD,
    sideChat: (id) => <div data-side-body={id} />,
    sideChatParent: { card: PARENT, cards: { [PARENT.id]: PARENT, ...cards } },
    ...actions,
  });
  return { row: panel.row, render };
}

function answerPanel(count: 2 | 3) {
  const { row, render } = sideChatPanel(count, true);
  const side = (id: string, answer: string): ThreadCard => ({
    ...PARENT, id, sideChatOf: PARENT.id, latestAnswerExcerpt: answer,
  });
  return {
    row,
    render: (a: string, b = "") => render({ "side-a": side("side-a", a), "side-b": side("side-b", b) }),
    dots: () => tabs(row).map((tab) => tab.querySelector("[data-unread-dot]") !== null),
  };
}

it("shows side chat tabs as Side N with the parent in the tooltip, opens one as a full thread and adds one from + (PRD part3/side-chat.md)", async () => {
  await page.viewport(1280, 800);
  const { row, render } = sideChatPanel(2);
  const opened: string[] = [];
  let added = 0;
  render({}, {
    onOpenSideChatThread: (id) => opened.push(id),
    onNewSideChat: () => { added += 1; },
  });
  await expect.poll(() => tabs(row).map((tab) => tab.getAttribute("aria-label"))).toEqual(["Side 1", "Side 2"]);
  await userEvent.hover(tabs(row)[0]!.querySelector("span.truncate")!);
  await expect.poll(() => document.body.textContent?.includes("Side 1 · " + PARENT.title + " · Idle")).toBe(true);
  await userEvent.click(tabs(row)[1]!, { button: "right" });
  const item = () => [...document.querySelectorAll<HTMLButtonElement>("button")].find((button) => button.textContent?.trim() === "Open as a full thread");
  await expect.poll(item).toBeTruthy();
  await userEvent.click(item()!);
  await expect.poll(() => opened).toEqual(["side-b"]);
  await userEvent.click(row.querySelector<HTMLElement>('[aria-label="Add panel surface"]')!);
  const newSideChat = () => [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((entry) => entry.textContent?.includes("New side chat"));
  await expect.poll(newSideChat).toBeTruthy();
  await userEvent.click(newSideChat()!);
  await expect.poll(() => added).toBe(1);
});
it("puts the unread dot on a hidden Side tab when its answer lands, never on the shown one, and clears it when shown (PRD part3/side-chat.md section 3)", async () => {
  await page.viewport(1280, 800);
  const { row, render, dots } = answerPanel(2);
  // Answers a side chat already has when first seen are not news.
  render("old answer", "");
  await expect.poll(() => tabs(row).map((tab) => tab.getAttribute("aria-label"))).toEqual(["Side 1", "Side 2"]);
  await expect.poll(dots).toEqual([false, false]);
  // An answer in the hidden Side 1 brings its dot; one in the shown Side 2 does not.
  render("new answer", "answer on screen");
  await expect.poll(dots).toEqual([true, false]);
  const dot = tabs(row)[0]!.querySelector<HTMLElement>("[data-unread-dot]")!;
  // --signal-unread of app.css in light.
  expect(getComputedStyle(dot).backgroundColor).toBe("rgb(17, 94, 166)");
  expect(tabs(row)[0]!.getAttribute("aria-description")).toBe("New answer");
  // Showing Side 1 clears it, and it stays clear after going back to Side 2.
  await userEvent.click(tabs(row)[0]!);
  await expect.poll(dots).toEqual([false, false]);
  await userEvent.click(tabs(row)[1]!);
  await expect.poll(dots).toEqual([false, false]);
});
it("keeps an answer that lands while the panel is closed as a dot when it reopens, and shows none for a side chat without a card", async () => {
  await page.viewport(1280, 800);
  // side-c has no card (its card has not arrived): never a dot.
  const { row, render, dots } = answerPanel(3);
  render("old answer");
  await expect.poll(() => tabs(row).length).toBe(3);
  await expect.poll(dots).toEqual([false, false, false]);
  // The panel closes (it unmounts), the answer lands, the panel opens again: Side 1 has its dot.
  useRightPanelStore.getState().close(ref);
  await expect.poll(() => tabs(row).length).toBe(0);
  render("answer while closed");
  useRightPanelStore.getState().toggleVisibility(ref);
  await expect.poll(dots).toEqual([true, false, false]);
});

it("keeps permanent Side N tab labels with 40-char auto-summary in tooltip and archived side-chats drawer", async () => {
  await page.viewport(1280, 800);
  const { row, render } = sideChatPanel(1);
  const liveCard = {
    ...PARENT,
    id: "side-a",
    title: "Side 1",
    sideChatOf: PARENT.id,
    archivedAt: null,
    latestAnswerExcerpt: "Explain why token refresh runs twice after macOS wake from sleep",
  } as ThreadCard;
  const archivedCard = {
    ...PARENT,
    id: "side-b",
    title: "Side 2",
    sideChatOf: PARENT.id,
    archivedAt: "2026-12-01T12:00:00.000Z",
    latestAnswerExcerpt: "Check how virtual list overscan behaves with collapsed snoozed rows",
  } as ThreadCard;
  const restored: Array<{ threadId: string; label: string }> = [];
  render({ "side-a": liveCard, "side-b": archivedCard }, {
    onRestoreSideChat: (threadId, label) => restored.push({ threadId, label }),
  });
  await expect.poll(() => tabs(row).map((tab) => tab.getAttribute("aria-label"))).toEqual(["Side 1"]);
  await userEvent.hover(tabs(row)[0]!.querySelector("span.truncate")!);
  await expect.poll(() =>
    document.body.textContent?.includes("Side 1 · Explain why token refresh runs twice af… · " + PARENT.title + " · Idle"),
  ).toBe(true);

  expect(row.querySelector("[data-side-chat-archive-trigger]")).toBeNull();
  const overflowBtn = row.querySelector<HTMLElement>("[data-side-chat-overflow-trigger]")!;
  expect(overflowBtn).not.toBeNull();
  await userEvent.click(overflowBtn);
  const archivedToggle = () => document.querySelector<HTMLElement>("[data-side-chat-archived-toggle]");
  await expect.poll(archivedToggle).not.toBeNull();
  expect(archivedToggle()!.textContent).toContain("Archived · 1");
  await userEvent.click(archivedToggle()!);
  const drawerItem = () => document.querySelector<HTMLElement>('[data-archived-side-chat="side-b"]');
  await expect.poll(drawerItem).not.toBeNull();
  expect(drawerItem()!.textContent).toContain("Side 2");
  expect(drawerItem()!.textContent).toContain("Check how virtual list overscan behaves…");
  await userEvent.click(drawerItem()!);
  await expect.poll(() => restored).toEqual([{ threadId: "side-b", label: "Side 2" }]);
});

it("unifies active GOAT app controls into the right-panel overflow menu and tab right-click without altering non-app tabs", async () => {
  await page.viewport(1440, 900);
  const canvas = OFFICIAL_APPS_CATALOG[0]!, updateCalls: unknown[] = [], openedHub: Array<string | undefined> = [];
  const { tag, assetName, assetSha256 } = canvas.release, file = { tag, assetName, assetSha256, bundleId: "next" };
  let installedApp: InstalledGoatApp = { manifest: canvas.manifest, permissions: { ...canvas.manifest.permissions }, source: { kind: "catalog", repoUrl: canvas.repoUrl, commitSha: canvas.pinnedSha }, installedAtMs: 1, updatedAtMs: 1 };
  setAppsHttpTransportForTest({ base: location.origin, token: null, fetcher: async (input, init) => {
    const url = String(input);
    if (url.endsWith("/api/apps/rpc/list")) return Response.json({ apps: [installedApp] });
    if (url.endsWith("/api/apps/rpc/preview_release")) {
      const updateDiff = { id: "seen", fromVersion: "0.1.0", toVersion: "0.2.0", isDowngrade: false, sidecarChanged: false, revokesOwnerAgents: false,
        addedPermissions: [], addedTools: [], changedTools: [], removedTools: [], addedNetworkOrigins: [], pausedGrants: [] };
      return Response.json({ preview: { manifest: canvas.manifest, releaseTag: tag, ...file, updateDiff } });
    }
    if (url.endsWith("/api/apps/rpc/update_release")) {
      updateCalls.push(JSON.parse(String(init?.body ?? "{}")));
      installedApp = { ...installedApp, bundleId: "next", source: { kind: "github_release", repoUrl: canvas.repoUrl, releaseTag: tag, assetName, assetSha256 } };
      return Response.json({ app: installedApp });
    }
    return Response.json({ ok: true });
  } });
  await goatAppsStore.refresh();
  cleanups.push(onOpenGoatAppsHub((appId) => openedHub.push(appId)));
  const store = useRightPanelStore.getState();
  store.openTerminal(ref, "term-1");
  store.openGoatApp(ref, { appId: canvas.id, title: canvas.manifest.name });
  store.setMaximized(ref, false);
  const row = await mount(1440), bar = row.querySelector<HTMLElement>("[data-right-panel-tabbar]")!;
  expect([row.querySelector("header"), row.textContent?.includes("Level 1 · Sandbox")]).toEqual([null, false]);
  await expect.poll(() => barControls(bar)).toEqual(["Add panel surface", "More actions for GOAT Canvas", "Maximize panel", "Toggle right panel"]);
  const trigger = bar.querySelector<HTMLButtonElement>('[data-goat-app-overflow-trigger="goat-canvas"]')!;
  expect([Math.round(trigger.getBoundingClientRect().width), Math.round(trigger.getBoundingClientRect().height)]).toEqual([28, 28]);
  const appTab = () => tabs(row).find((t) => t.getAttribute("aria-label") === "GOAT Canvas")!;
  const menu = () => document.querySelector<HTMLElement>('[data-goat-app-overflow-menu="goat-canvas"]');
  const item = (a: string) => menu()!.querySelector<HTMLElement>(`[data-goat-app-menu-action="${a}"]`);
  expect(appTab().querySelector("span.rounded-full")).toBeNull();
  await userEvent.click(trigger);
  await expect.poll(menu).not.toBeNull();
  expect([["open-full-tab", "permissions", "reload"].every((a) => item(a) !== null), item("update"), menu()!.querySelector("[data-goat-app-menu-footer]")?.textContent?.includes(`v${canvas.manifest.version}`)]).toEqual([true, null, true]);
  await userEvent.click(item("permissions")!);
  await expect.poll(() => row.querySelector("[data-dock-permissions]")).not.toBeNull();
  installedApp = { ...installedApp, source: { ...installedApp.source, commitSha: canvas.formerShas[0] } };
  await goatAppsStore.refresh();
  await expect.poll(() => appTab().querySelector("span.rounded-full")).not.toBeNull();
  await userEvent.click(appTab(), { button: "right" });
  await expect.poll(menu).not.toBeNull();
  expect(["close", "close-others", "close-to-right", "close-all"].every((a) => item(a) !== null)).toBe(true);
  const asks = vi.spyOn(window, "confirm").mockReturnValue(true);
  await userEvent.click(item("update")!);
  await expect.poll(() => updateCalls).toEqual([{ appId: canvas.id, ...file, updateDiffId: "seen" }]);
  expect(asks.mock.calls.flat()).toEqual([expect.stringContaining("is open and has to load again")]);
  asks.mockRestore();
  await userEvent.click(trigger);
  await expect.poll(menu).not.toBeNull();
  await userEvent.click(item("open-full-tab")!);
  expect(openedHub).toEqual([canvas.id]);
  await userEvent.click(tabs(row).find((t) => t.getAttribute("aria-label") === "Terminal 1")!);
  await expect.poll(() => barControls(bar)).toEqual(["Add panel surface", "Maximize panel", "Toggle right panel"]);
  await userEvent.click(appTab(), { button: "right" });
  await expect.poll(menu).not.toBeNull();
  await userEvent.click(item("permissions")!);
  await expect.poll(() => row.querySelector("[data-dock-permissions]")).not.toBeNull();
  await userEvent.click(appTab(), { button: "right" });
  await expect.poll(menu).not.toBeNull();
  await userEvent.click(item("close")!);
  await expect.poll(() => tabs(row).map((t) => t.getAttribute("aria-label"))).toEqual(["Terminal 1"]);
  store.openGoatApp(ref, { appId: canvas.id, title: canvas.manifest.name });
  await expect.poll(() => tabs(row).map((t) => t.getAttribute("aria-label"))).toEqual(["Terminal 1", "GOAT Canvas"]);
  expect(row.querySelector("[data-dock-permissions]")).toBeNull();
});
