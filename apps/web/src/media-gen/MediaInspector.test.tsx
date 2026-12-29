// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { MediaInspector, type MediaInspectorActions } from "./MediaInspector.tsx";

vi.mock("./capabilitiesStore.ts", () => ({
  useMediaCapabilities: () => ({ status: "ready", data: { models: [], providers: [] }, error: null }),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function item(extra: Partial<MediaLibraryItem> = {}): MediaLibraryItem {
  return {
    id: "ml_a", kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "img-1",
    prompt: "a goat", aspectRatio: "1:1", width: 2048, height: 2048, mimeType: "image/png", sizeBytes: 3 * 1024 * 1024,
    sha256: "x", createdAtMs: 1_700_000_000_000, saved: false, inputPath: "/data/media-gen/library/blobs/ml_a.png",
    fileName: "goat-image-ml_a.png", url: "/api/media-gen/file/full-ml_a", thumbUrl: "/api/media-gen/file/thumb-ml_a",
    urlsExpireAtMs: Date.now() + 3_600_000, ...extra,
  } as MediaLibraryItem;
}

function stubActions(): MediaInspectorActions {
  return { onToggleSaved: vi.fn(), onDelete: vi.fn(), onEdit: vi.fn(), onReuse: vi.fn(), onReference: vi.fn() };
}

async function mount(value: MediaLibraryItem) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(MediaInspector, { item: value, actions: stubActions() }));
  });
  return {
    container,
    unmount: async () => {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

afterEach(() => {
  setHostedHttpSource(null);
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("MediaInspector primary action", () => {
  it("on the hosted web, swaps Download for Copy file location when the file is too large to carry", async () => {
    setHostedHttpSource(() => fetch);
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const big = item({ sizeBytes: 65 * 1024 * 1024 });
    const view = await mount(big);
    const primary = view.container.querySelector(".ms-ins-primary");
    expect(view.container.querySelector('[data-media-action="download"]')).toBeNull();
    const copy = primary?.querySelector('[data-media-action="copy-location"]') as HTMLButtonElement | null;
    expect(copy?.textContent).toBe("Copy file location");
    await act(async () => {
      copy?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith(big.inputPath);
    await view.unmount();
  });

  it("on the hosted web, keeps Download for a file within the limit", async () => {
    setHostedHttpSource(() => fetch);
    const view = await mount(item());
    expect(view.container.querySelector('[data-media-action="download"]')).not.toBeNull();
    expect(view.container.querySelector('[data-media-action="copy-location"]')).toBeNull();
    await view.unmount();
  });
});
