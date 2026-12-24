// @vitest-environment jsdom
// The lightbox and the chat panel on the hosted web never leave a dead view: a video whose blob the hosted cache
// evicted while the lightbox was closed loads again on reopen, and a video or original the element cannot load shows
// Retry.
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";
import { loadHostedAssetBlob } from "../hosted/hostedBlobCache.ts";
import { clearHostedAssetBlobs, setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { MediaLightbox } from "./MediaLightbox.tsx";
import type { MediaInspectorActions } from "./MediaInspector.tsx";
import { MediaPanelSurface } from "./MediaPanelSurface.tsx";

vi.mock("./capabilitiesStore.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./capabilitiesStore.ts")>()),
  useMediaCapabilities: () => ({ status: "ready", data: { models: [], providers: [] }, error: null }),
}));

const panelItem: { current: MediaLibraryItem | null } = { current: null };
vi.mock("./api.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./api.ts")>()),
  fetchMediaLibraryItemForAttachment: async () => panelItem.current,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const MIB = 1024 * 1024;

function mediaItem(id: string, kind: "image" | "video"): MediaLibraryItem {
  const video = kind === "video";
  return {
    id, kind, operation: video ? "generate_video" : "generate_image", origin: "studio", provider: "openai", model: "m-1",
    prompt: "prompt " + id, aspectRatio: video ? "16:9" : "1:1", width: video ? 1280 : 1024, height: video ? 720 : 1024,
    ...(video ? { durationMs: 6000 } : {}), mimeType: video ? "video/mp4" : "image/png", sizeBytes: 6 * MIB,
    sha256: "sha-" + id, createdAtMs: 1_700_000_000_000, saved: false, inputPath: "/data/" + id,
    fileName: id + (video ? ".mp4" : ".png"), url: "/api/media-gen/file/full-" + id,
    ...(video ? {} : { thumbUrl: "/api/media-gen/file/thumb-" + id }), urlsExpireAtMs: Date.now() + 3_600_000,
  } as MediaLibraryItem;
}

/** Small files answer with a few real bytes; "other-" paths report 60 MiB without allocating it (hostedHttp.test.ts). */
function respond(url: string): Response {
  if (url.includes("/other-")) {
    return {
      ok: true, status: 200, headers: new Headers({ "content-type": "video/mp4" }),
      arrayBuffer: async () => ({ byteLength: 60 * MIB }) as ArrayBuffer,
    } as unknown as Response;
  }
  const type = url.includes("/thumb-") ? "image/webp" : url.includes("-v") ? "video/mp4" : "image/png";
  return new Response(new Uint8Array([1, 2, 3, 4]), { status: 200, headers: { "content-type": type } });
}

let requests: string[] = [];
let revoked: string[] = [];
let seq = 0;
let root: Root | null = null;
let container: HTMLDivElement | null = null;

beforeEach(() => {
  requests = [];
  revoked = [];
  document.documentElement.setAttribute("data-reduced-motion", "true");
  vi.spyOn(URL, "createObjectURL").mockImplementation(() => "blob:lightbox-test/" + (seq += 1));
  vi.spyOn(URL, "revokeObjectURL").mockImplementation((url: string) => {
    revoked.push(url);
  });
  const assetFetch = (input: RequestInfo | URL) => {
    requests.push(String(input));
    return Promise.resolve(respond(String(input)));
  };
  setHostedHttpSource(() => assetFetch as unknown as typeof fetch, () => assetFetch as unknown as typeof fetch);
});

afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  root = null;
  container?.remove();
  container = null;
  setHostedHttpSource(null);
  clearHostedAssetBlobs();
  document.documentElement.removeAttribute("data-reduced-motion");
  vi.restoreAllMocks();
});

function actions(): MediaInspectorActions {
  return { onToggleSaved: vi.fn(), onDelete: vi.fn(), onEdit: vi.fn(), onReuse: vi.fn(), onReference: vi.fn() };
}

async function render(items: MediaLibraryItem[], activeId: string | null): Promise<void> {
  if (!container) {
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
  }
  const props = { items, activeId, onNavigate: vi.fn(), onClose: vi.fn(), findItem: (id: string) => items.find((i) => i.id === id), actions: actions() };
  await act(async () => root?.render(createElement(MediaLightbox, props)));
}

async function until<T>(read: () => T | null | undefined): Promise<T> {
  let value: T | null | undefined = null;
  await vi.waitFor(async () => {
    await act(async () => {
      // discipline-allow: test-fixed-sleep 0 ms: flushes queued macrotasks, no child process or deadline
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    value = read();
    expect(value).toBeTruthy();
  });
  return value as T;
}

const video = () => document.querySelector<HTMLVideoElement>(".ms-lightbox video[data-layer='video']");
const original = () => document.querySelector<HTMLImageElement>(".ms-lightbox img[data-layer='original']");
const retryButton = () => document.querySelector<HTMLButtonElement>(".ms-lightbox [data-media-action='retry-original']");

async function fire(element: Element, type: string): Promise<void> {
  await act(async () => {
    element.dispatchEvent(new Event(type));
  });
}

describe("hosted lightbox after evictions and element errors", () => {
  it("reopens a video evicted while closed with a new working blob, not the revoked one", async () => {
    const items = [mediaItem("ml-v1", "video")];
    await render(items, "ml-v1");
    const first = (await until(video)).getAttribute("src") ?? "";
    expect(first).toMatch(/^blob:/);

    await render(items, null);
    await until(() => (video() === null ? true : null));
    for (let i = 0; i < 7; i += 1) {
      await loadHostedAssetBlob("/api/media-gen/file/other-" + i, { cacheKey: "media:other-" + i + ":full:sha" });
    }
    expect(revoked).toContain(first);

    await render(items, "ml-v1");
    const second = await until(() => {
      const src = video()?.getAttribute("src");
      return src && src !== first ? src : null;
    });
    expect(revoked).not.toContain(second);
    expect(requests.filter((url) => url.endsWith("/full-ml-v1"))).toHaveLength(2);
  });

  it("shows Retry when the video element cannot play its file, and Retry plays it again", async () => {
    const items = [mediaItem("ml-v2", "video")];
    await render(items, "ml-v2");
    await fire(await until(video), "error");
    expect(video()).toBeNull();
    expect(document.querySelector(".ms-lightbox [data-media-lb-status='failed']")).not.toBeNull();

    await act(async () => retryButton()?.click());
    await until(video);
    expect(retryButton()).toBeNull();
  });

  it("shows Retry when the original image cannot load, keeps the preview, and Retry loads it again", async () => {
    const items = [mediaItem("ml-i3", "image")];
    await render(items, "ml-i3");
    await fire(await until(original), "error");
    expect(original()).toBeNull();
    expect(document.querySelector(".ms-lightbox [data-media-lb-original='failed']")).not.toBeNull();
    expect(document.querySelector(".ms-lightbox img[data-layer='preview']")).not.toBeNull();

    await act(async () => retryButton()?.click());
    await until(original);
    expect(document.querySelector(".ms-lightbox [data-media-lb-original='failed']")).toBeNull();
  });

  it("shows Retry in the chat panel when its video cannot play, and Retry plays it again", async () => {
    panelItem.current = mediaItem("ml-v4", "video");
    container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    await act(async () => root?.render(createElement(MediaPanelSurface, { threadId: "thr_1", attachmentId: "att_1" })));
    const panelVideo = () => container?.querySelector<HTMLVideoElement>(".ms-panel-media video") ?? null;
    const panelRetry = () => container?.querySelector<HTMLButtonElement>(".ms-panel-media [data-media-action='retry-original']") ?? null;

    const play = await until(() => container?.querySelector<HTMLButtonElement>(".ms-panel-media [data-media-action='play']"));
    await act(async () => play.click());
    await fire(await until(panelVideo), "error");
    expect(panelVideo()).toBeNull();
    expect(panelRetry()).not.toBeNull();

    await act(async () => panelRetry()?.click());
    await until(panelVideo);
    expect(panelRetry()).toBeNull();
  });
});
