import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page, userEvent } from "vitest/browser";
import type { ThreadCard } from "@goat2/contracts-rs";
import { useRightPanelStore } from "../../../rightPanelStore";
import { V1Boundary } from "../../V1Boundary";
import { openGoat2BrowserTab, removeGoat2BrowserTabs } from "../../previewStateStore";
import { rightPanelThreadRef } from "../rightPanel/V1ThreadRightPanel";
import { SpacesChip } from "./SpacesChip";

const ref = rightPanelThreadRef("spaces-browser-regression");
const refB = rightPanelThreadRef("spaces-browser-regression-b");
const hosts: HTMLElement[] = [];
const roots: ReturnType<typeof createRoot>[] = [];
afterEach(() => {
  document.documentElement.classList.remove("dark");
  for (const root of roots.splice(0)) root.unmount();
  for (const host of hosts.splice(0)) host.remove();
  useRightPanelStore.getState().removeThread(ref);
  useRightPanelStore.getState().removeThread(refB);
  removeGoat2BrowserTabs(`${ref.environmentId}:${ref.threadId}`, ["old", "a"]);
  removeGoat2BrowserTabs(`${refB.environmentId}:${refB.threadId}`, ["b"]);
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
  await page.screenshot({ path: "../../../../../../.vitest/spaces-light.png" });
  document.documentElement.classList.add("dark");
  await expect.poll(() => getComputedStyle(card).backgroundColor).not.toBe(lightBackground);
  await page.screenshot({ path: "../../../../../../.vitest/spaces-dark.png" });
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
  await page.screenshot({ path: "../../../../../../.vitest/spaces-multi.png" });
});
