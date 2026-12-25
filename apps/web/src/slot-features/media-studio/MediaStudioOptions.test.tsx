// @vitest-environment jsdom
// Media Studio options (web): Size is one decision (shape + resolution + one result line), true Quality is its own
// control, a model without a choice dims in place and says why, a model switch names what it changed, the radio
// groups move with the arrow keys, Escape hands focus back, and each mode remembers its options (never the prompt).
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
  it("orders the sidebar Mode, Model, Size, Quality, Count, Reference, More and keeps the model list in a picker", async () => {
    stub();
    const view = await mount();
    const sections = [...view.container.querySelectorAll<HTMLElement>("[data-media-side-section]")].map((s) => s.dataset.mediaSideSection);
    expect(sections).toEqual(["model", "size", "quality", "count", "more"]);
    expect(view.container.querySelectorAll("[data-media-sidebar] [data-media-model]")).toHaveLength(0);
    expect(q(view.container, "[data-media-sidebar] [data-media-model-open]")?.textContent).toContain("Codex CLI Image");
    await view.unmount();
  });

  it("shows an approximate size for Codex and dims Resolution with its reason in the label", async () => {
    stub();
    const view = await mount();
    expect(q(sideSize(view.container), "[data-media-size-result]")?.textContent).toBe("About 1024 × 1024");
    const resolution = q(sideSize(view.container), '[data-media-size-part="resolution"] [aria-disabled="true"]');
    expect(resolution?.getAttribute("aria-label")).toBe("Resolution: Set by the model");
    expect(sideSize(view.container).textContent).not.toContain("Set by the model");
    await view.unmount();
  });

  it("says the model decides when no size is known", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "antigravity-cli-image");
    expect(q(sideSize(view.container), "[data-media-size-result]")?.textContent).toBe("The model decides the size");
    await view.unmount();
  });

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

  it("names what a model switch changed in one quiet line", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "nano");
    await act(async () => [...sideSize(view.container).querySelectorAll<HTMLElement>('[data-media-choice="resolution"] [role="radio"]')][2]!.click());
    await pick(view.container, "grok-img");
    expect(q(view.container, "[data-media-switch-notice]")?.textContent).toBe("Switched to Grok Imagine Image. Resolution 4K → 2k");
    await act(async () => q(sideSize(view.container), '[data-media-ratio="16:9"]')!.click());
    expect(q(view.container, "[data-media-switch-notice]")).toBeNull();
    // A model with no resolution choice: one whole sentence, no label glued to "set by the model" (N1).
    await pick(view.container, "nano");
    await act(async () => [...sideSize(view.container).querySelectorAll<HTMLElement>('[data-media-choice="resolution"] [role="radio"]')][2]!.click());
    await pick(view.container, "codex-cli-image");
    expect(q(view.container, "[data-media-switch-notice]")?.textContent).toBe("Switched to Codex CLI Image. The model sets the resolution");
    // It steps aside while a menu opens above the bar.
    await act(async () => q(view.container, '[data-media-chip="count"]')!.click());
    expect(q(view.container, "[data-media-switch-notice]")).toBeNull();
    await view.unmount();
  });

  it("says what each quality trades, on hover and focus and in its name", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "gpt-image");
    const names = [...view.container.querySelectorAll<HTMLElement>('[data-media-sidebar] [data-media-choice="quality"] [role="radio"]')].map((b) => b.getAttribute("aria-label"));
    expect(names).toEqual(["Low, Faster", "Medium, Balanced", "High, Finest"]);
    await view.unmount();
  });

  it("shows true Quality as its own control and only the shapes an older host can size", async () => {
    stub();
    const view = await mount();
    await pick(view.container, "gpt-image");
    expect([...sideSize(view.container).querySelectorAll<HTMLElement>("[data-media-ratio]")].map((b) => b.dataset.mediaRatio)).toEqual(["1:1", "3:2", "2:3"]);
    const quality = [...view.container.querySelectorAll<HTMLElement>('[data-media-side-section="quality"] [role="radio"]')];
    expect(quality.map((b) => b.textContent)).toEqual(["Low", "Medium", "High"]);
    expect(quality[1]?.getAttribute("aria-checked")).toBe("true");
    expect(q(view.container, '[data-media-chip="quality"]')?.textContent).toBe("Medium");
    await view.unmount();
  });

  it("moves through a radio group with the arrow keys and Escape returns focus to the chip", async () => {
    stub();
    const view = await mount();
    const chip = q(view.container, '[data-media-chip="size"]')!;
    await act(async () => chip.click());
    const menu = q(view.container, '[data-media-menu="size"]')!;
    const group = q(menu, "[data-media-ratio-picker]")!;
    expect(document.activeElement?.getAttribute("data-media-ratio")).toBe("1:1");
    await act(async () => {
      group.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true }));
    });
    // Studio order first: 1:1, 16:9, 9:16, 3:2, then the model's others.
    expect(q(menu, '[data-media-ratio="16:9"]')?.getAttribute("aria-checked")).toBe("true");
    expect(document.activeElement?.getAttribute("data-media-ratio")).toBe("16:9");
    await act(async () => {
      group.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true }));
    });
    expect(document.activeElement?.getAttribute("data-media-ratio")).toBe("2:3");
    expect(q(view.container, '[data-media-menu="size"]')).not.toBeNull();
    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(q(view.container, '[data-media-menu="size"]')).toBeNull();
    expect(document.activeElement).toBe(chip);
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


describe("Media Studio without a frame sidebar", () => {
  async function mountBare() {
    const { MediaStudioMode } = await import("./MediaStudioMode.tsx");
    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);
    await act(async () => {
      root.render(createElement(MediaStudioMode, { top: null, rail: null, wrapSidebar: null, layout: { railWidth: 44, titlebarInsetLeft: 0 }, openSettings: () => undefined }));
    });
    await settle();
    return { container, unmount: () => act(async () => root.unmount()) };
  }

  it("draws no sidebar and opens the same options in a sheet from the prompt bar", async () => {
    stub();
    const view = await mountBare();
    expect(q(view.container, "[data-media-sidebar]")).toBeNull();
    const chip = q(view.container, '[data-media-chip="options"]')!;
    expect(chip.getAttribute("aria-expanded")).toBe("false");
    // Pinned before the scrolling chip row, so it never scrolls out of sight.
    expect(chip.closest(".ms-capsule-chips")).toBeNull();
    await act(async () => chip.click());
    const sheet = q(view.container, "[data-media-options-sheet]")!;
    expect(sheet.getAttribute("role")).toBe("dialog");
    expect(sheet.getAttribute("aria-label")).toBe("Options");
    expect(q(sheet, "[data-media-filter]")).not.toBeNull();
    expect(q(sheet, '[data-media-side-section="size"]')).not.toBeNull();
    expect(sheet.contains(document.activeElement)).toBe(true);
    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(q(view.container, "[data-media-options-sheet]")).toBeNull();
    expect(document.activeElement).toBe(chip);
    await view.unmount();
  });

  it("closes the sheet's model picker before the sheet on Escape", async () => {
    stub();
    const view = await mountBare();
    await act(async () => q(view.container, '[data-media-chip="options"]')!.click());
    await act(async () => q(view.container, "[data-media-options-sheet] [data-media-model-open]")!.click());
    expect(q(view.container, "[data-media-options-sheet] .ms-picker-menu")).not.toBeNull();
    await act(async () => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    });
    expect(q(view.container, "[data-media-options-sheet] .ms-picker-menu")).toBeNull();
    expect(q(view.container, "[data-media-options-sheet]")).not.toBeNull();
    await view.unmount();
  });
});

describe("Media Studio Generate and failures", () => {
  it("says what Generate still needs while it is dimmed", async () => {
    stub();
    const view = await mount();
    const generate = q(view.container, "[data-media-generate]")!;
    expect(generate.getAttribute("aria-disabled")).toBe("true");
    expect(generate.getAttribute("aria-description")).toBe("Describe what to make first");
    const input = q<HTMLTextAreaElement>(view.container, "[data-media-prompt-input]")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set?.call(input, "a fox");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(generate.getAttribute("aria-disabled")).toBeNull();
    expect(generate.getAttribute("aria-description")).toBeNull();
    await view.unmount();
  });

  it("turns known failures into one plain sentence", async () => {
    const { sanitizeMediaErrorMessage, mediaErrorKindMessage } = await import("../../media-gen/studio.ts");
    const en = (await import("../../i18n/translations/en/mediaGen.json")).default as Record<string, string>;
    const t = (key: string) => en[key] ?? key;
    expect(sanitizeMediaErrorMessage("upstream returned HTTP 503 Service Unavailable", "Failed", t)).toBe("The provider had a problem. Try again in a moment.");
    expect(sanitizeMediaErrorMessage("GEMINI_API_KEY is missing", "Failed", t)).toBe("This model needs an API key. Add one under Providers.");
    expect(sanitizeMediaErrorMessage("Prompt too long", "Failed", t)).toBe("Prompt too long");
    expect(mediaErrorKindMessage("safety", t)).toBe(en["mediaGen.error.safety"]);
  });
});
