// @vitest-environment jsdom
// PR-059: Media Studio renews expiring file links every minute only while the window is visible; a hidden window renews
// them once when it shows again.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";

vi.mock("../../surfaces.ts", () => ({
  useThreadSidebarWidth: () => ({ width: 236, minWidth: 168, maxWidth: 480, setWidth: () => undefined, resetWidth: () => undefined }),
  SidebarResizeHandle: () => null,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class NoopObserver {
  observe() {}
  disconnect() {}
  unobserve() {}
}

let visibility: DocumentVisibilityState = "visible";
const setVisibility = (next: DocumentVisibilityState) => {
  visibility = next;
  document.dispatchEvent(new Event("visibilitychange"));
};

function expiredItem(id: string): MediaLibraryItem {
  return {
    id, kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "img-1",
    prompt: `prompt ${id}`, aspectRatio: "1:1", width: 1024, height: 1024, mimeType: "image/png", sizeBytes: 10,
    sha256: "x", createdAtMs: 1_700_000_000_000, saved: false, inputPath: `/data/media-gen/library/blobs/${id}.png`,
    fileName: `goat-image-${id}.png`, url: `/api/media-gen/file/full-${id}`, thumbUrl: `/api/media-gen/file/thumb-${id}`,
    // Links that already lapsed: every renewal tick reads the library again.
    urlsExpireAtMs: Date.now() - 1,
  };
}

async function settle() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

beforeEach(() => {
  vi.resetModules();
  visibility = "visible";
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => visibility });
  (globalThis as Record<string, unknown>).ResizeObserver = NoopObserver;
  (globalThis as Record<string, unknown>).IntersectionObserver = NoopObserver;
});

afterEach(() => {
  vi.useRealTimers();
  delete window.goat2Host;
  delete (document as { visibilityState?: DocumentVisibilityState }).visibilityState;
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

it("renews file links every minute only while the window is visible, and once when it shows again", async () => {
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok" };
  let libraryReads = 0;
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const json = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "Content-Type": "application/json" } });
    if (url.endsWith("/api/media-gen/capabilities")) return json({ models: [] });
    if (url.includes("/api/media-gen/library") && method === "GET") {
      libraryReads += 1;
      return json({ items: [expiredItem("ml_a")], total: 1 });
    }
    return json({});
  });
  vi.useFakeTimers({ toFake: ["setInterval", "clearInterval"] });
  const { MediaStudioMode } = await import("./MediaStudioMode.tsx");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(MediaStudioMode, { top: null, rail: null, wrapSidebar: (c: React.ReactNode) => c, layout: { railWidth: 44, titlebarInsetLeft: 0 }, openSettings: () => undefined }));
  });
  await settle();
  // The top bar shows the page's name; here it is a heading for screen readers only.
  const headings = [...container.querySelectorAll("h1")];
  expect(headings.map((h) => [h.textContent, h.className])).toEqual([["Media", "ms-sr-only"]]);
  const afterLoad = libraryReads;
  expect(afterLoad).toBeGreaterThan(0);

  setVisibility("hidden");
  await act(async () => { vi.advanceTimersByTime(180_000); });
  await settle();
  expect(libraryReads).toBe(afterLoad);

  setVisibility("visible");
  await settle();
  expect(libraryReads).toBe(afterLoad + 1);

  await act(async () => { vi.advanceTimersByTime(60_000); });
  await settle();
  expect(libraryReads).toBe(afterLoad + 2);
  await act(async () => root.unmount());
});

it("a failed model list says so, and Retry loads it", async () => {
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok" };
  let failing = true;
  let reads = 0;
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = String(input);
    if (!url.endsWith("/api/media-gen/capabilities")) return new Response(JSON.stringify({ items: [], total: 0 }), { status: 200, headers: { "Content-Type": "application/json" } });
    reads += 1;
    return failing ? new Response("{}", { status: 500 }) : new Response(JSON.stringify({ models: [] }), { status: 200, headers: { "Content-Type": "application/json" } });
  });
  const { MediaStudioMode } = await import("./MediaStudioMode.tsx");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(MediaStudioMode, { top: null, rail: null, wrapSidebar: (c: React.ReactNode) => c, layout: { railWidth: 44, titlebarInsetLeft: 0 }, openSettings: () => undefined }));
  });
  const failed = () => container.querySelector("[data-media-models-failed]");
  await vi.waitFor(async () => { await settle(); expect(failed()).not.toBeNull(); });
  expect(failed()!.textContent).toContain("The model list did not load.");
  failing = false;
  const before = reads;
  await act(async () => failed()!.querySelector("button")!.click());
  await vi.waitFor(async () => { await settle(); expect(container.querySelector("[data-media-no-models]")).not.toBeNull(); });
  expect(reads).toBe(before + 1);
  expect(failed()).toBeNull();
  await act(async () => root.unmount());
});
