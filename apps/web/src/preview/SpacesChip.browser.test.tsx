import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ThreadCard } from "@goat2/contracts-rs";
// The app's semantic tokens (--surface-popover) load before the v1 layer, as in main.tsx.
import "../app.css";
import { useRightPanelStore } from "../rightPanelStore";
import { V1Boundary } from "../V1Boundary";
import { openGoat2BrowserTab, removeGoat2BrowserTabs, useGoat2BrowserTabsStore } from "../previewStateStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { SpacesChip } from "./SpacesChip";
import { ThreadHoverPreviewCard } from "./ThreadHoverPreviewCard";
import type { ThreadSpacePreview } from "./spacePreviewModel";

const ref = rightPanelThreadRef("spaces-browser-regression");
const refB = rightPanelThreadRef("spaces-browser-regression-b");
const hosts: HTMLElement[] = [];
const roots: ReturnType<typeof createRoot>[] = [];
// The chip counts spaces across every thread, and both stores rehydrate from localStorage, which the browser project's
// parallel test files share: tabs another file left there showed up here as "Spaces · 5". Start from empty stores.
beforeEach(() => {
  useGoat2BrowserTabsStore.setState({ byThreadKey: {} });
  useRightPanelStore.setState({ byThreadKey: {} });
});
afterEach(() => {
  document.documentElement.classList.remove("dark");
  for (const root of roots.splice(0)) root.unmount();
  vi.useRealTimers();
  for (const host of hosts.splice(0)) host.remove();
  useRightPanelStore.getState().removeThread(ref);
  useRightPanelStore.getState().removeThread(refB);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, ["old", "a"]);
  removeGoat2BrowserTabs(`${refB.environmentId}:${refB.threadId}`, ["b"]);
});

function mountSpaces(status: "needs_you" | "idle", mode: "inline" | "sheet") {
  openGoat2BrowserTab(refB, "b", "https://docs.example.test/");
  useRightPanelStore.getState().openBrowser(refB, "b");
  const host = document.createElement("div");
  const viewport = document.createElement("div");
  if (mode === "sheet") viewport.dataset.slot = "sheet-viewport";
  const content = document.createElement("div");
  content.dataset.rightPanelSurfaceContent = "";
  content.style.height = "50vh";
  viewport.append(content);
  host.append(viewport);
  document.body.append(host);
  hosts.push(host);
  const root = createRoot(content);
  roots.push(root);
  const cards = {
    [refB.threadId]: { title: "Docs", status, updatedAt: "2020-01-01T00:00:00Z" },
  } as unknown as Record<string, ThreadCard>;
  return (kind: string) => flushSync(() => {
    root.render(<V1Boundary><SpacesChip currentThreadId={ref.threadId} activeSurfaceKind={kind} mode={mode} cards={cards} /></V1Boundary>);
  });
}

function expectNoSpaces() {
  expect(document.querySelector("[data-spaces-status-bar], [data-spaces-chip], [data-spaces-chip-lifted]")).toBeNull();
  expect(document.querySelector("[data-thread-hover-preview-card]")).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
}

it("hides waiting spaces in Side Chat and cancels pending hover on a lifted preview", () => {
  const show = mountSpaces("needs_you", "sheet");
  vi.useFakeTimers();
  show("side-chat");
  expectNoSpaces();
  show("files");
  expect(document.querySelector("[data-spaces-status-bar] [data-spaces-waiting-dot]")).not.toBeNull();
  show("preview");
  const lifted = '[data-spaces-chip-lifted] [data-spaces-presentation="floating"]';
  document.querySelector(lifted)!.dispatchEvent(new PointerEvent("pointerover", { bubbles: true }));
  expect(vi.getTimerCount()).toBeGreaterThan(0);
  show("side-chat");
  expectNoSpaces();
  show("preview");
  expect(document.querySelector(lifted)?.getAttribute("aria-expanded")).toBe("false");
  expect(document.querySelectorAll("[data-spaces-chip]")).toHaveLength(1);
});

it("hides idle management and close feedback in Side Chat without restoring expired feedback", () => {
  const show = mountSpaces("idle", "inline");
  vi.useFakeTimers();
  show("side-chat");
  expectNoSpaces();
  show("terminal");
  flushSync(() => document.querySelector<HTMLButtonElement>("[data-spaces-status-bar] [data-spaces-chip]")!.click());
  flushSync(() => document.querySelector<HTMLButtonElement>("[data-close-idle-tabs]")!.click());
  flushSync(() => removeGoat2BrowserTabs(`${refB.environmentId}:${refB.threadId}`, ["b"]));
  expect(document.querySelector("[data-thread-hover-preview-card]")?.textContent).toContain("1 closed");
  show("side-chat");
  expectNoSpaces();
  vi.advanceTimersByTime(5_000);
  show("files");
  expectNoSpaces();
});

it("opens a management-only card by keyboard within the v1 portal", async () => {
  openGoat2BrowserTab(ref, "old", "https://old.example.test/");
  useRightPanelStore.getState().openBrowser(ref, "old");
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:0;right:0;bottom:0";
  document.body.append(host);
  hosts.push(host);
  const root = createRoot(host);
  roots.push(root);
  const cards = { [ref.threadId]: { title: "Long ".repeat(100), status: "idle", updatedAt: "2020-01-01T00:00:00Z" } } as unknown as Record<string, ThreadCard>;
  root.render(<V1Boundary><SpacesChip currentThreadId="another-thread" activeSurfaceKind="terminal" cards={cards} /></V1Boundary>);
  await expect.poll(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")).not.toBeNull();
  const chip = host.querySelector<HTMLButtonElement>("[data-spaces-chip]")!;
  expect(chip.dataset.spacesPresentation).toBe("docked");
  expect(chip.classList.contains("h-6")).toBe(true);
  expect(chip.classList.contains("text-xs")).toBe(true);
  expect(chip.getBoundingClientRect().height).toBeGreaterThanOrEqual(24);
  expect(parseFloat(getComputedStyle(chip).fontSize)).toBeGreaterThanOrEqual(12);
  chip.focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")).not.toBeNull();
  const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")!;
  expect(card.closest("[data-v1-portal]")).not.toBeNull();
  expect(card.textContent).toContain("Close idle tabs");
  expect(card.textContent).toContain("unsaved page state");
  const rect = card.getBoundingClientRect();
  expect(rect.right).toBeLessThanOrEqual(window.innerWidth);
  expect(rect.top).toBeGreaterThanOrEqual(0);
  expect(rect.bottom).toBeLessThanOrEqual(window.innerHeight);
  expect(rect.width).toBeGreaterThan(200);
  expect(card.querySelector("[data-hover-preview-jump]")).toBeNull();
  const lightBackground = getComputedStyle(card).backgroundColor;
  expect(lightBackground).not.toBe("rgba(0, 0, 0, 0)");
  await page.screenshot({ path: "../../../.vitest/spaces-light.png" });
  document.documentElement.classList.add("dark");
  await expect.poll(() => getComputedStyle(card).backgroundColor).not.toBe(lightBackground);
  expect(getComputedStyle(card).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
  await page.screenshot({ path: "../../../.vitest/spaces-dark.png" });
});

it("keeps preview metadata at least 12px across thumbnail and private fallback states", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  hosts.push(host);
  const root = createRoot(host);
  roots.push(root);
  const space: ThreadSpacePreview = {
    environmentId: ref.environmentId, threadId: "preview-size", threadTitle: "Preview size",
    tabId: "tab", pageTitle: "Example page", url: "https://example.test/", hostname: "example.test",
    faviconUrl: null, thumbnailUrl: "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==",
    thumbnailCapturedAt: Date.now() - 180_000, isPrivatePage: false,
    lastActivityAt: Date.now() - 180_000, statusLabel: "Waiting", statusKind: "waiting",
    needsYou: true, agentLabel: "Agent label", isActiveThread: false,
  };
  const renderCard = (featured: ThreadSpacePreview) => root.render(
    <V1Boundary><ThreadHoverPreviewCard
      spaces={[featured, { ...featured, threadId: "second", threadTitle: "Second" }]}
      anchorRect={{ left: 20, right: 40, top: 100, bottom: 120, width: 20, height: 20 }}
      side="top" onPointerEnter={() => undefined} onPointerLeave={() => undefined} onJump={() => undefined}
    /></V1Boundary>,
  );
  const expectTextSize = (element: Element | null) => {
    expect(element).not.toBeNull();
    expect(element!.classList.contains("text-xs")).toBe(true);
    expect(parseFloat(getComputedStyle(element!).fontSize)).toBeGreaterThanOrEqual(12);
  };

  renderCard(space);
  await expect.poll(() => document.querySelector("[data-hover-preview-age]")).not.toBeNull();
  let card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")!;
  expectTextSize(card.querySelector("[data-hover-preview-age]"));
  expectTextSize(card.querySelector("[data-hover-preview-status]"));
  expectTextSize(card.querySelector("[data-hover-preview-space-row]")?.lastElementChild ?? null);
  const footerLabel = Array.from(card.querySelectorAll("span")).find((span) => span.textContent === "Agent label");
  expectTextSize(footerLabel?.parentElement ?? null);

  renderCard({ ...space, isPrivatePage: true });
  await expect.poll(() => document.querySelector("[data-hover-preview-private]")).not.toBeNull();
  card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")!;
  for (const selector of ["[data-hover-preview-domain]", "[data-hover-preview-private]", "[data-hover-preview-activity]"]) {
    expectTextSize(card.querySelector(selector));
  }
});

it("renders separated multi-space preview content and rows", async () => {
  openGoat2BrowserTab(ref, "a", "https://example.com/");
  openGoat2BrowserTab(refB, "b", "https://dashboard.example.test/");
  useRightPanelStore.getState().openBrowser(ref, "a");
  useRightPanelStore.getState().openBrowser(refB, "b");
  const host = document.createElement("div");
  host.style.cssText = "position:fixed;left:0;bottom:0;width:360px;height:180px";
  document.body.append(host);
  hosts.push(host);
  const root = createRoot(host);
  roots.push(root);
  const now = new Date().toISOString();
  const cards = {
    [ref.threadId]: { title: "Example Domain with a deliberately long thread title", status: "idle", updatedAt: now },
    [refB.threadId]: { title: "Dev Build Check", status: "needs_you", updatedAt: now },
  } as unknown as Record<string, ThreadCard>;
  root.render(<V1Boundary><SpacesChip currentThreadId="current-thread" activeSurfaceKind="preview" cards={cards} /></V1Boundary>);
  await expect.poll(() => host.querySelector<HTMLButtonElement>("[data-spaces-chip]")).not.toBeNull();
  const chip = host.querySelector<HTMLButtonElement>("[data-spaces-chip]")!;
  chip.focus();
  await userEvent.keyboard("{Enter}");
  await expect.poll(() => document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")).not.toBeNull();
  const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")!;
  expect(card.textContent).toContain("Spaces · 2");
  expect(card.textContent).toContain("Dev Build Check");
  expect(card.textContent).toContain("Waiting for you");
  expect(card.querySelectorAll("[data-hover-preview-space-row]")).toHaveLength(2);
  const rect = card.getBoundingClientRect();
  expect(rect.top).toBeGreaterThanOrEqual(0);
  expect(rect.bottom).toBeLessThanOrEqual(window.innerHeight);
  await page.screenshot({ path: "../../../.vitest/spaces-multi.png" });
});
