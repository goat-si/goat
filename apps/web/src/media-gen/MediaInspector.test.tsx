// @vitest-environment jsdom
// Media Studio inspector facts: the recorded request (resolution, quality, format, background), the delivered file
// (pixels, size), where the two clearly differ, the hosted web's primary action for files it cannot carry, the prompt's
// own copy button and the hints on the icon-only tools.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MediaLibraryItem } from "@goat2/client";
import { setHostedHttpSource } from "../hosted/hostedHttp.ts";
import { MediaInspector, type MediaInspectorActions } from "./MediaInspector.tsx";

const capsState: { models: Array<Record<string, unknown>> } = { models: [] };

vi.mock("./capabilitiesStore.ts", () => ({
  useMediaCapabilities: () => ({ status: "ready", data: { models: capsState.models, providers: [] }, error: null }),
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function capModel(extra: Record<string, unknown> = {}) {
  return {
    provider: "openai", modelId: "img-1", displayName: "Image One", kind: "image", aspectRatios: ["1:1", "16:9"],
    resolutions: ["1K", "2K"],
    outputSizes: [
      { aspectRatio: "1:1", resolution: "1K", width: 1024, height: 1024 },
      { aspectRatio: "1:1", resolution: "2K", width: 2048, height: 2048 },
      { aspectRatio: "16:9", resolution: "1K", width: 1024, height: 576 },
      { aspectRatio: "16:9", resolution: "2K", width: 2048, height: 1152 },
    ],
    ...extra,
  };
}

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
    rows: () => [...container.querySelectorAll(".ms-ins-meta dt")].map((dt) => dt.textContent),
    meta: (name: string) => container.querySelector(`[data-media-meta="${name}"]`),
    unmount: async () => {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

afterEach(() => {
  capsState.models = [];
  setHostedHttpSource(null);
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("MediaInspector facts", () => {
  it("lists the recorded request and the delivered file in order", async () => {
    capsState.models = [capModel()];
    const view = await mount(
      item({ resolution: "2K", quality: "high", outputFormat: "png", transparentBackground: true }),
    );
    expect(view.rows()).toEqual([
      "Model", "Ratio", "Pixels", "Resolution", "Quality", "Format", "Background", "File size", "Created",
    ]);
    expect(view.meta("model")?.textContent).toContain("Image One");
    expect(view.meta("ratio")?.textContent).toBe("1:1 · Square");
    expect(view.meta("pixels")?.textContent).toBe("2048 × 2048");
    expect(view.meta("resolution")?.textContent).toBe("2K");
    expect(view.meta("quality")?.textContent).toBe("High");
    expect(view.meta("format")?.textContent).toBe("PNG");
    expect(view.meta("background")?.textContent).toBe("Transparent");
    expect(view.meta("file-size")?.textContent).toBe("3.00 MB");
    expect(view.container.querySelector("[data-media-requested]")).toBeNull();
    await view.unmount();
  });

  it("shows no Resolution row and no requested note when the resolution was not recorded", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ width: 512, height: 512 }));
    expect(view.rows()).toEqual(["Model", "Ratio", "Pixels", "Format", "File size", "Created"]);
    expect(view.container.querySelector("[data-media-requested]")).toBeNull();
    await view.unmount();
  });

  it("says what was requested when the delivered shape and resolution clearly differ", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ aspectRatio: "1:1", width: 1792, height: 1024, resolution: "1K" }));
    const ratio = view.meta("ratio");
    expect(ratio?.textContent).toBe("16:9 · requested 1:1");
    expect(ratio?.hasAttribute("data-media-requested")).toBe(true);
    const resolution = view.meta("resolution");
    expect(resolution?.textContent).toBe("1792 × 1024 · requested 1K");
    expect(resolution?.hasAttribute("data-media-requested")).toBe(true);
    await view.unmount();
  });

  it("names an uncommon delivered shape by its reduced width and height", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ aspectRatio: "1:1", width: 1000, height: 700, resolution: "1K" }));
    expect(view.meta("ratio")?.textContent).toBe("10:7 · requested 1:1");
    await view.unmount();
  });

  it("says nothing about the request on an item that recorded no resolution, even when the shape differs", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ aspectRatio: "1:1", width: 1000, height: 700 }));
    expect(view.meta("ratio")?.textContent).toBe(view.meta("ratio")?.textContent?.replace(/ · requested.*/, ""));
    expect(view.container.querySelector("[data-media-requested]")).toBeNull();
    await view.unmount();
  });

  it("keeps a small shape gap quiet", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ aspectRatio: "16:9", width: 1820, height: 1024 }));
    expect(view.meta("ratio")?.textContent).toBe("16:9 · Widescreen");
    expect(view.meta("ratio")?.hasAttribute("data-media-requested")).toBe(false);
    await view.unmount();
  });

  it("for a model with approximate output sizes, still flags the shape but not the resolution", async () => {
    const wide = item({ aspectRatio: "16:9", width: 1024, height: 1024, resolution: "2K" });

    // The same item on an exact-size model: 1024 against the documented 2048 long edge is flagged.
    capsState.models = [capModel()];
    const exact = await mount(wide);
    expect(exact.meta("resolution")?.textContent).toBe("1024 × 1024 · requested 2K");
    expect(exact.meta("resolution")?.hasAttribute("data-media-requested")).toBe(true);
    await exact.unmount();

    capsState.models = [capModel({ outputSizesApproximate: true })];
    const view = await mount(wide);
    expect(view.meta("ratio")?.textContent).toBe("1:1 · requested 16:9");
    expect(view.meta("ratio")?.hasAttribute("data-media-requested")).toBe(true);
    expect(view.meta("resolution")?.textContent).toBe("2K");
    expect(view.meta("resolution")?.hasAttribute("data-media-requested")).toBe(false);
    await view.unmount();
  });

  it("keeps a small resolution gap quiet against the expected size", async () => {
    capsState.models = [capModel()];
    const view = await mount(item({ aspectRatio: "16:9", width: 1920, height: 1080, resolution: "2K" }));
    expect(view.meta("resolution")?.textContent).toBe("2K");
    expect(view.container.querySelector("[data-media-requested]")).toBeNull();
    await view.unmount();
  });

  it("folds a recorded pixel size into Pixels and names the request there only when it clearly differs", async () => {
    capsState.models = [capModel({ aspectRatios: ["1:1", "3:2"], resolutions: ["1024x1024", "1536x1024"], outputSizes: [] })];
    const view = await mount(item({ aspectRatio: "3:2", width: 768, height: 512, resolution: "1536x1024" }));
    expect(view.meta("resolution")).toBeNull();
    expect(view.meta("pixels")?.textContent).toBe("768 × 512 · requested 1536 × 1024");
    expect(view.meta("pixels")?.hasAttribute("data-media-requested")).toBe(true);
    await view.unmount();

    // The usual case (ledger N7): the same size once, as Pixels, with no Resolution row repeating it.
    const same = await mount(item({ aspectRatio: "3:2", width: 1536, height: 1024, resolution: "1536x1024" }));
    expect(same.meta("resolution")).toBeNull();
    expect(same.meta("pixels")?.textContent).toBe("1536 × 1024");
    expect(same.meta("pixels")?.hasAttribute("data-media-requested")).toBe(false);
    expect(same.rows()).not.toContain("Resolution");
    await same.unmount();
  });

  it("says nothing about the resolution when the expected size is unknown", async () => {
    // The model documents no size: it decides.
    capsState.models = [capModel({ outputSizes: [] })];
    const decides = await mount(item({ width: 512, height: 512, resolution: "2K" }));
    expect(decides.meta("resolution")?.textContent).toBe("2K");
    expect(decides.meta("resolution")?.hasAttribute("data-media-requested")).toBe(false);
    await decides.unmount();

    // The model no longer offers the recorded tier: its default tier's size says nothing about this item.
    capsState.models = [capModel()];
    const gone = await mount(item({ width: 512, height: 512, resolution: "4K" }));
    expect(gone.meta("resolution")?.textContent).toBe("4K");
    expect(gone.meta("resolution")?.hasAttribute("data-media-requested")).toBe(false);
    await gone.unmount();

    // No capabilities for the model at all.
    capsState.models = [];
    const unknown = await mount(item({ width: 512, height: 512, resolution: "2K" }));
    expect(unknown.meta("resolution")?.hasAttribute("data-media-requested")).toBe(false);
    await unknown.unmount();
  });

  it("reads the format from the file type when none was recorded, and flags a different delivered format", async () => {
    const fallback = await mount(item({ mimeType: "image/jpeg" }));
    expect(fallback.meta("format")?.textContent).toBe("JPEG");
    await fallback.unmount();

    const sameAsJpg = await mount(item({ mimeType: "image/jpeg", outputFormat: "jpg" }));
    expect(sameAsJpg.meta("format")?.textContent).toBe("JPEG");
    expect(sameAsJpg.meta("format")?.hasAttribute("data-media-requested")).toBe(false);
    await sameAsJpg.unmount();

    const differs = await mount(item({ mimeType: "image/png", outputFormat: "webp", resolution: "1K" }));
    expect(differs.meta("format")?.textContent).toBe("PNG · requested WebP");
    expect(differs.meta("format")?.hasAttribute("data-media-requested")).toBe(true);
    await differs.unmount();
  });

  it("shows Length for a video and no Background row unless the background was transparent", async () => {
    const view = await mount(item({ kind: "video", aspectRatio: "16:9", width: 1280, height: 720, mimeType: "video/mp4", durationMs: 6000, transparentBackground: false }));
    expect(view.rows()).toEqual(["Model", "Ratio", "Pixels", "Format", "File size", "Length", "Created"]);
    expect(view.meta("format")?.textContent).toBe("MP4");
    await view.unmount();
  });
});

describe("MediaInspector primary action", () => {
  it("offers Download by default", async () => {
    const view = await mount(item());
    const primary = view.container.querySelector(".ms-ins-primary");
    expect(primary?.querySelector('[data-media-action="download"]')).not.toBeNull();
    expect(primary?.querySelector('[data-media-action="copy-location"]')).toBeNull();
    await view.unmount();
  });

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
    const order = [...view.container.querySelectorAll("[data-media-action]")].map((b) => b.getAttribute("data-media-action"));
    expect(order).toEqual(["copy-location", "save", "edit", "reuse", "reference", "delete", "copy"]);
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

describe("MediaInspector prompt and tools", () => {
  it("puts a labelled Copy prompt button with the prompt, out of the tools row", async () => {
    const writeText = vi.fn(async () => undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    const view = await mount(item({ prompt: "a goat on a hill" }));
    const tools = [...view.container.querySelectorAll(".ms-ins-tools [data-media-action]")].map((b) => b.getAttribute("data-media-action"));
    expect(tools).toEqual(["save", "edit", "reuse", "reference", "delete"]);
    const prompt = view.container.querySelector("[data-media-prompt]");
    const copy = view.container.querySelector<HTMLButtonElement>('[data-media-action="copy"]');
    expect(copy?.className).toBe("ms-ins-copy");
    expect(copy?.textContent).toBe("Copy prompt");
    expect(copy?.parentElement).toBe(prompt?.parentElement);
    await act(async () => {
      copy?.click();
      await Promise.resolve();
    });
    expect(writeText).toHaveBeenCalledWith("a goat on a hill");
    expect(copy?.hasAttribute("data-copied")).toBe(true);
    await view.unmount();
  });

  it("shows no Copy prompt button when the item has no prompt", async () => {
    const view = await mount(item({ prompt: "" }));
    expect(view.container.querySelector('[data-media-action="copy"]')).toBeNull();
    await view.unmount();
  });

  it("gives every icon-only tool an aria-label that matches its hover hint", async () => {
    for (const value of [item(), item({ saved: true }), item({ kind: "video", operation: "generate_video", mimeType: "video/mp4" })]) {
      const view = await mount(value);
      const buttons = [...view.container.querySelectorAll<HTMLButtonElement>(".ms-ins-tools [data-media-action]")];
      expect(buttons.length).toBeGreaterThan(0);
      for (const button of buttons) {
        const label = button.getAttribute("aria-label") ?? "";
        expect(label.trim()).not.toBe("");
        // HintButton renders the button as the app tooltip's trigger (no native title).
        expect(button.getAttribute("data-slot")).toBe("tooltip-trigger");
        expect(button.hasAttribute("title")).toBe(false);
        await act(async () => {
          button.focus();
        });
        const popup = document.querySelector('[data-slot="tooltip-popup"]');
        expect(popup?.textContent).toBe(label);
        await act(async () => {
          button.blur();
        });
      }
      await view.unmount();
    }
  });
});
