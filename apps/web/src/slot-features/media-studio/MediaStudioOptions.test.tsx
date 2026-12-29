// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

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

const STD = ["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"];
function model(extra: Record<string, unknown>) {
  return {
    kind: "image", operations: ["generate_image", "edit_image"], configured: true, maxReferenceImages: 4, supportsTransparentBackground: false,
    supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false,
    supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: STD, resolutions: [], durationsSeconds: [], ...extra,
  };
}
const CAPS = {
  models: [
    model({ provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", routeKind: "byos_cli", supportsTransparentBackground: true, outputSizesApproximate: true,
      outputSizes: [{ aspectRatio: "1:1", width: 1024, height: 1024 }, { aspectRatio: "3:2", width: 1536, height: 1024 }] }),
    model({ provider: "antigravity_cli", modelId: "antigravity-cli-image", displayName: "Nano Banana (Antigravity)", routeKind: "byos_cli" }),
    model({ provider: "google", modelId: "nano", displayName: "Gemini Nano Banana 3", routeKind: "byok", resolutions: ["1K", "2K", "4K"], supportsTransparentBackground: true,
      outputFormats: ["png", "jpeg"], qualities: [],
      outputSizes: [{ aspectRatio: "1:1", resolution: "1K", width: 1024, height: 1024 }, { aspectRatio: "1:1", resolution: "4K", width: 4096, height: 4096 }] }),
    model({ provider: "openai", modelId: "gpt-image", displayName: "GPT Image 2.6", routeKind: "byok", supportsTransparentBackground: true, resolutions: ["auto", "1024x1024", "1536x1024", "1024x1536"], qualities: ["low", "medium", "high"], outputFormats: ["png", "jpeg", "webp"] }),
    model({ provider: "xai", modelId: "grok-img", displayName: "Grok Imagine Image", routeKind: "byok", aspectRatios: ["1:1", "16:9"], resolutions: ["1k", "2k"] }),
  ],
  providers: [],
};

function stub() {
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok" };
  const sent: unknown[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    const json = (value: unknown) => new Response(JSON.stringify(value), { status: 200, headers: { "Content-Type": "application/json" } });
    if (url.endsWith("/api/media-gen/capabilities")) return json(CAPS);
    if (url.includes("/api/media-gen/library")) return json({ items: [], total: 0 });
    if (url.endsWith("/api/media-gen/generate-image")) {
      sent.push(typeof init?.body === "string" ? JSON.parse(init.body) : null);
      return new Promise<Response>(() => undefined);
    }
    return json({});
  });
  return sent;
}

async function settle() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

async function mount() {
  const { MediaStudioMode } = await import("./MediaStudioMode.tsx");
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(createElement(MediaStudioMode, { top: null, rail: null, wrapSidebar: (c: React.ReactNode) => c, layout: { railWidth: 44, titlebarInsetLeft: 0 }, openSettings: () => undefined }));
  });
  await settle();
  return { container, unmount: () => act(async () => root.unmount()) };
}

const q = <E extends HTMLElement = HTMLElement>(root: ParentNode, selector: string) => root.querySelector<E>(selector);

async function pick(container: HTMLElement, modelId: string) {
  await act(async () => q(container, "[data-media-sidebar] [data-media-model-open]")!.click());
  await act(async () => q(container, '[data-media-sidebar] [data-media-model="' + modelId + '"]')!.click());
}

function sideSize(container: HTMLElement) {
  return q(container, '[data-media-side-section="size"]')!;
}

beforeEach(() => {
  vi.resetModules();
  (globalThis as Record<string, unknown>).ResizeObserver = NoopObserver;
  (globalThis as Record<string, unknown>).IntersectionObserver = NoopObserver;
});

afterEach(() => {
  delete window.goat2Host;
  localStorage.clear();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("Media Studio options", () => {
  it("starts on the cheaper tier, names 4K's cost, and sends what the controls show", async () => {
    const sent = stub();
    const view = await mount();
    await pick(view.container, "nano");
    const tiers = [...sideSize(view.container).querySelectorAll<HTMLElement>('[data-media-choice="resolution"] [role="radio"]')];
    expect(tiers.map((b) => b.textContent)).toEqual(["1K", "2K", "4K"]);
    expect(tiers[0]?.getAttribute("aria-checked")).toBe("true");
    expect(q(sideSize(view.container), "[data-media-size-result]")?.textContent).toBe("1024 × 1024");
    expect(q(view.container, "[data-media-large-note]")).toBeNull();
    await act(async () => tiers[2]!.click());
    expect(q(sideSize(view.container), "[data-media-size-result]")?.textContent).toContain("4096 × 4096");
    expect(q(view.container, "[data-media-large-note]")?.textContent).toBe("Larger output takes longer and may cost more");

    const input = q<HTMLTextAreaElement>(view.container, "[data-media-prompt-input]")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(input, "a fox");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => q(view.container, "[data-media-generate]")!.click());
    expect(sent[0]).toMatchObject({ model: "nano", aspectRatio: "1:1", resolution: "4K", outputFormat: "png" });
    await view.unmount();
  });

  it("keeps the Format and Transparent chips under More and never JPEG with a transparent background", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "gpt-image");
    await act(async () => q(view.container, "[data-media-more]")!.click());
    const formats = () => [...view.container.querySelectorAll<HTMLElement>('[data-media-choice="format"] [role="radio"]')].map((b) => b.textContent);
    expect(formats()).toEqual(["PNG", "JPEG", "WebP"]);
    await act(async () => q(view.container, '[data-media-choice="format"] [data-media-choice-value="jpeg"]')!.click());
    expect(q(view.container, "[data-media-more]")?.textContent).toContain("JPEG");
    await act(async () => q(view.container, "[data-media-transparent]")!.click());
    expect(q(view.container, "[data-media-transparent]")?.getAttribute("aria-pressed")).toBe("true");
    expect(formats()).toEqual(["PNG", "WebP"]);
    expect(q(view.container, '[data-media-choice="format"] [aria-checked="true"]')?.textContent).toBe("PNG");
    await pick(view.container, "grok-img");
    await act(async () => {
      if (q(view.container, "[data-media-more]")?.getAttribute("aria-expanded") !== "true") q(view.container, "[data-media-more]")!.click();
    });
    expect(q(view.container, "[data-media-transparent]")?.getAttribute("aria-disabled")).toBe("true");
    await view.unmount();
  });

  it("never shows or announces a reused file format the model does not offer", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "gpt-image");
    // The host records the real file format, so Reuse can bring back one this model does not list.
    const { setMediaStudioDraft, getMediaStudioDraft } = await import("../../media-gen/studio.ts");
    await act(async () => setMediaStudioDraft({ ...getMediaStudioDraft(), outputFormat: "gif" }));
    await act(async () => q(view.container, "[data-media-more]")!.click());
    const formats = [...view.container.querySelectorAll<HTMLElement>('[data-media-choice="format"] [role="radio"]')].map((b) => b.textContent);
    expect(formats).toEqual(["PNG", "JPEG", "WebP"]);
    expect(q(view.container, '[data-media-choice="format"] [aria-checked="true"]')?.textContent).toBe("PNG");
    expect(q(view.container, "[data-media-more]")?.textContent).not.toContain("GIF");
    await pick(view.container, "grok-img");
    expect(q(view.container, "[data-media-switch-notice]")).toBeNull();
    await view.unmount();
  });

  it("remembers each mode's options across a restart, never the prompt", async () => {
    stub();
    let view = await mount();
    await pick(view.container, "nano");
    await act(async () => [...sideSize(view.container).querySelectorAll<HTMLElement>('[data-media-choice="resolution"] [role="radio"]')][1]!.click());
    const input = q<HTMLTextAreaElement>(view.container, "[data-media-prompt-input]")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(input, "private idea");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const stored = localStorage.getItem("goat2.mediaStudio.options.v1") ?? "";
    expect(stored).toContain('"resolution":"2K"');
    expect(stored).not.toContain("private idea");
    await view.unmount();

    vi.resetModules();
    document.body.innerHTML = "";
    view = await mount();
    expect(q(view.container, "[data-media-sidebar] [data-media-model-open]")?.textContent).toContain("Gemini Nano Banana 3");
    expect(q(sideSize(view.container), '[data-media-choice="resolution"] [aria-checked="true"]')?.textContent).toBe("2K");
    expect(q<HTMLTextAreaElement>(view.container, "[data-media-prompt-input]")?.value).toBe("");
    await view.unmount();
  });
});
