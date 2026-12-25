// What a person sees while a desktop window waits for its account again: the boot screen's own time, and the quiet line
// at the window's top edge, which moves the window and stays clear of the native window buttons.
import "../app.css";
import "../index.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import index from "../../index.html?raw";
import { syncDocumentPlatformAttribute } from "../lib/platform.ts";
import { HostClient } from "./client.ts";
import { HostProvider } from "./HostProvider.tsx";
import { memoryStorage } from "./outbox.ts";
import { OwnerPendingNotice } from "./OwnerPending.tsx";
import { OfflineTransport } from "./transport.ts";

const cleanups: Array<() => void> = [];
beforeEach(() => { (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true; });
afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  vi.restoreAllMocks();
  delete (window as { goat2Desktop?: unknown }).goat2Desktop;
  for (const name of ["data-platform", "data-desktop-client", "class", "style"]) document.documentElement.removeAttribute(name);
  await page.viewport(1280, 800);
});

function mount() {
  const container = document.createElement("div");
  document.body.style.margin = "0";
  document.body.append(container);
  const root = createRoot(container);
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  return { container, root };
}

it("offers to try again only after 15 seconds of this wait, in a window that has been open for long", async () => {
  const { BootScreen } = await import("../shell/BootScreen.tsx");
  const style = document.createElement("style");
  style.textContent = /<style>([\s\S]*?)<\/style>/.exec(index)![1]!;
  document.head.append(style);
  cleanups.push(() => style.remove());
  let now = 0;
  vi.spyOn(performance, "now").mockImplementation(() => now);
  const { container, root } = mount();
  const boot = () => act(() => root.render(<BootScreen phase="starting" />));
  const app = () => act(() => root.render(<p>the app</p>));
  const late = () => container.querySelector<HTMLElement>("[data-boot-stalled]")!;
  /** The screen as it looks after it has been shown for this long. */
  const at = (ms: number) => {
    for (const animation of container.getAnimations({ subtree: true })) { animation.pause(); animation.currentTime = ms; }
    return getComputedStyle(late()).visibility;
  };
  // The first start: the page's own time, as the HTML copy counted it.
  now = 2_000;
  boot();
  expect(at(12_900)).toBe("hidden");
  expect(at(13_500)).toBe("visible");
  app();
  // A restart much later.
  now = 90_000;
  boot();
  expect(at(0)).toBe("hidden");
  expect(at(1_500)).toBe("hidden");
  expect(at(14_900)).toBe("hidden");
  expect(at(15_500)).toBe("visible");
});

const RIGHT_BUTTONS = 138;
it.each<[string, { platform: string; zoom?: number; width: number; left?: number; right?: number; clearLeft: number; clearRight: number }]>([
  ["macOS", { platform: "darwin", width: 1280, clearLeft: 76, clearRight: 0 }],
  ["macOS, a narrow popout", { platform: "darwin", width: 420, clearLeft: 76, clearRight: 0 }],
  ["macOS, zoomed out to 50%", { platform: "darwin", zoom: 0.5, width: 640, clearLeft: 152, clearRight: 0 }],
  ["Windows, a narrow popout", { platform: "win32", width: 420, right: RIGHT_BUTTONS, clearLeft: 0, clearRight: RIGHT_BUTTONS }],
  ["Linux with its buttons on the left", { platform: "linux", width: 420, left: 120, clearLeft: 120, clearRight: 0 }],
])("moves the window by the quiet line and keeps its text clear of the window buttons on %s", async (_name, on) => {
  await page.viewport(on.width, 600);
  window.goat2Desktop = { platform: on.platform, revealWindow: async () => undefined, setNotificationBadge: async () => undefined, getWindowZoomFactor: () => on.zoom ?? 1 } as never;
  syncDocumentPlatformAttribute();
  if (on.left || on.right) {
    // As syncDocumentWindowControlsOverlayClass sets them from the window's own geometry.
    document.documentElement.classList.add("wco");
    document.documentElement.style.setProperty("--wco-left-inset-px", (on.left ?? 0) + "px");
    document.documentElement.style.setProperty("--wco-right-inset-px", (on.right ?? 0) + "px");
  }
  const { container, root } = mount();
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  cleanups.push(() => client.close());
  act(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: true, build: null, ownerPending: true }}>
    <div data-host-shell=""><OwnerPendingNotice /><div data-host-app=""><div data-desktop=""><div data-topbar="" /></div></div></div>
  </HostProvider>));
  const line = container.querySelector<HTMLElement>("[data-owner-pending]")!;
  const region = (node: Element) => getComputedStyle(node).getPropertyValue("-webkit-app-region");
  expect(region(line)).toBe(region(container.querySelector("[data-topbar]")!));
  expect(region(line)).toBe("drag");
  const text = document.createRange();
  text.selectNodeContents(line);
  for (const box of text.getClientRects()) {
    expect(box.left).toBeGreaterThanOrEqual(on.clearLeft + 4);
    expect(box.right).toBeLessThanOrEqual(on.width - on.clearRight - 4);
  }
  expect(line.scrollWidth).toBeLessThanOrEqual(on.width);
});

it("is an ordinary line in a browser", () => {
  syncDocumentPlatformAttribute();
  const { container, root } = mount();
  const client = new HostClient(new OfflineTransport(), { outbox: memoryStorage(), cache: null, demo: null });
  cleanups.push(() => client.close());
  act(() => root.render(<HostProvider value={{ client, now: () => new Date(), desktop: false, build: null, ownerPending: true }}><OwnerPendingNotice /></HostProvider>));
  expect(getComputedStyle(container.querySelector("[data-owner-pending]")!).getPropertyValue("-webkit-app-region")).not.toBe("drag");
});
