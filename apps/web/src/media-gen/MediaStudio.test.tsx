// @vitest-environment jsdom
// Media Studio (web), what a person sees: the library page (filters, tiles, prompt bar, lightbox), the empty and
// no-key states, the chat card and the composer's studio button.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MediaGenCardData, MediaLibraryItem } from "@goat2/client";

/** The frame insets the workspace hands its thread.stage slot. */
const STAGE_LAYOUT = { railWidth: 44, titlebarInsetLeft: 0 };

vi.mock("../surfaces.ts", () => ({
  useThreadSidebarWidth: () => ({ width: 236, minWidth: 168, maxWidth: 480, setWidth: () => undefined, resetWidth: () => undefined }),
  SidebarResizeHandle: () => null,
}));

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class NoopObserver {
  observe() {}
  disconnect() {}
  unobserve() {}
}

function model(extra: Record<string, unknown>) {
  return {
    provider: "openai", modelId: "img-1", displayName: "Image One", kind: "image", operations: ["generate_image", "edit_image"],
    configured: true, maxReferenceImages: 4, supportsTransparentBackground: false, supportsMask: true, supportsSvg: false,
    supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false,
    supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16"], resolutions: [], durationsSeconds: [], ...extra,
  };
}

// BYOK precedes CLI as in host byos/probe.rs. An unpinned draft would switch to paid BYOK after a key save.
function imageRoutes(openaiHasKey: boolean, codexEnabled: boolean) {
  return [
    model({
      provider: "openai", modelId: "gpt-image-2.6-sunburst", displayName: "GPT Image 2.6",
      routeKind: "byok", configured: openaiHasKey,
    }),
    model({
      provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image",
      routeKind: "byos_cli", configured: codexEnabled,
    }),
  ];
}

function item(id: string, extra: Partial<MediaLibraryItem> = {}): MediaLibraryItem {
  return {
    id, kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "img-1",
    prompt: `prompt ${id}`, aspectRatio: "1:1", width: 1024, height: 1024, mimeType: "image/png", sizeBytes: 10,
    sha256: "x", createdAtMs: 1_700_000_000_000, saved: false, inputPath: `/data/media-gen/library/blobs/${id}.png`,
    fileName: `goat-image-${id}.png`, url: `/api/media-gen/file/full-${id}`, thumbUrl: `/api/media-gen/file/thumb-${id}`,
    urlsExpireAtMs: Date.now() + 3_600_000, ...extra,
  };
}

interface Routes {
  configured?: boolean;
  items?: MediaLibraryItem[];
}

const json = (value: unknown) =>
  new Response(JSON.stringify(value), { status: 200, headers: { "Content-Type": "application/json" } });

type StudioRequest = { url: string; method: string; body: unknown };

function recordRequests(respond: (request: StudioRequest) => Response | Promise<Response>) {
  const calls: StudioRequest[] = [];
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    const method = init?.method ?? "GET";
    const body = typeof init?.body === "string" ? JSON.parse(init.body) : undefined;
    const request: StudioRequest = { url, method, body };
    calls.push(request);
    return respond(request);
  });
  return calls;
}

function stubHost(routes: Routes) {
  return recordRequests(({ url, method }) => {
    if (url.endsWith("/api/media-gen/capabilities")) {
      return json({ models: [model({ configured: routes.configured ?? true, requiredSecretName: "OPENAI_API_KEY" })] });
    }
    if (url.includes("/api/media-gen/library") && method === "GET") {
      const items = routes.items ?? [];
      return json({ items, total: items.length });
    }
    if (url.includes("/api/media-gen/library/") && method === "PATCH") {
      const id = url.split("/").pop() ?? "";
      return json({ ...item(id), saved: true });
    }
    if (url.endsWith("/api/media-gen/generate-image")) {
      return new Promise<Response>(() => undefined);
    }
    return json({});
  });
}

async function mountNode(node: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  await act(async () => {
    root.render(node);
  });
  return {
    container,
    unmount: async () => {
      await act(async () => root.unmount());
      container.remove();
    },
  };
}

async function settle() {
  for (let i = 0; i < 6; i += 1) {
    await act(async () => {
      await Promise.resolve();
    });
  }
}

/** The sidebar shows the chosen model; its grouped list opens in a popover. */
async function openSidebarModels(container: HTMLElement) {
  const trigger = container.querySelector<HTMLElement>("[data-media-sidebar] [data-media-model-open]");
  if (trigger && trigger.getAttribute("aria-expanded") !== "true") {
    await act(async () => trigger.click());
  }
}

async function loadStudio() {
  return (await import("../slot-features/media-studio/MediaStudioMode.tsx")).MediaStudioMode;
}

async function mountStudio(openSettings: (path: string) => void, mode?: Awaited<ReturnType<typeof loadStudio>>) {
  const Mode = mode ?? (await loadStudio());
  const view = await mountNode(createElement(Mode, {
    top: null, rail: null, wrapSidebar: (content: React.ReactNode) => content, layout: STAGE_LAYOUT, openSettings,
  }));
  await settle();
  const find = <T extends HTMLElement = HTMLElement,>(selector: string) => view.container.querySelector<T>(selector);
  const click = (selector: string) => act(async () => find(selector)!.click());
  return { ...view, find, click };
}

async function enterValue(input: HTMLTextAreaElement | HTMLInputElement, value: string) {
  await act(async () => {
    const prototype = input instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(prototype, "value")?.set?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function pressKey(key: string) {
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key }));
  });
}

beforeEach(() => {
  vi.resetModules();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok" };
  (globalThis as Record<string, unknown>).ResizeObserver = NoopObserver;
  (globalThis as Record<string, unknown>).IntersectionObserver = NoopObserver;
});

afterEach(() => {
  delete window.goat2Host;
  // The studio remembers each mode's options across restarts; every test starts without that memory.
  localStorage.clear();
  vi.restoreAllMocks();
  document.body.innerHTML = "";
});

describe("Media Studio page", () => {
  it("shows the library filters, one tile per item, the prompt bar, and opens the lightbox with arrow navigation", async () => {
    const calls = stubHost({ items: [item("ml_a", { saved: true }), item("ml_b", { kind: "video", aspectRatio: "16:9", durationMs: 6000 })] });
    const openSettings = vi.fn();
    const view = await mountStudio(openSettings);

    const filters = [...view.container.querySelectorAll("[data-media-filter]")].map((b) => b.textContent?.replace(/\d+$/, "").trim());
    expect(filters).toEqual(["All", "Images", "Videos", "Saved"]);
    expect(view.container.querySelectorAll("[data-media-tile]")).toHaveLength(2);
    expect(view.find('[data-media-tile="ml_b"]')?.getAttribute("data-media-kind")).toBe("video");
    expect(view.find("[data-media-generate]")?.textContent).toContain("Generate");
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Image One");
    expect(view.find("[data-media-connect-key]")).toBeNull();

    await view.click('[data-media-tile="ml_a"]');
    // The lightbox is its own chunk, loaded on the first hover, focus or open.
    await act(async () => { await vi.dynamicImportSettled(); });
    const lightbox = document.querySelector("[data-media-lightbox]");
    expect(lightbox?.getAttribute("data-media-lightbox")).toBe("ml_a");
    expect(document.querySelector("[data-media-prompt]")?.textContent).toBe("prompt ml_a");
    expect(document.querySelector(".ms-lb-count")?.textContent).toBe("1 / 2");
    await pressKey("ArrowRight");
    expect(document.querySelector("[data-media-lightbox]")?.getAttribute("data-media-lightbox")).toBe("ml_b");
    await pressKey("Escape");
    expect(document.querySelector("[data-media-lightbox]")).toBeNull();

    await view.click('[data-media-filter="saved"]');
    await settle();
    expect(calls.some((c) => c.url.endsWith("/api/media-gen/library?saved=true&limit=60"))).toBe(true);
    await view.unmount();
  });

  it("generates without a thread: the request has no threadId and a pending tile with Cancel appears", async () => {
    const calls = stubHost({ items: [item("ml_a")] });
    const view = await mountStudio(() => undefined);
    const input = view.find<HTMLTextAreaElement>("[data-media-prompt-input]")!;
    await enterValue(input, "a fox in snow");
    await view.click('[data-media-chip="count"]');
    await act(async () => {
      const two = [...document.querySelectorAll('.ms-menu [role="radio"]')].find((b) => b.textContent === "\u00d72") as HTMLElement;
      two.click();
    });
    await view.click("[data-media-generate]");
    const sent = calls.filter((c) => c.url.endsWith("/api/media-gen/generate-image"));
    expect(sent).toHaveLength(2);
    expect(sent[0]?.body).toMatchObject({ prompt: "a fox in snow", model: "img-1", aspectRatio: "1:1" });
    expect(sent[0]?.body).not.toHaveProperty("threadId");
    expect(view.container.querySelectorAll("[data-media-pending]")).toHaveLength(2);
    // The running cards are their own chunk; until it is here each job shows a same-shape placeholder.
    await act(async () => { await vi.dynamicImportSettled(); });
    expect(view.container.querySelectorAll("[data-media-pending-placeholder]")).toHaveLength(0);
    await view.click('[data-media-pending] [data-media-action="cancel"]');
    expect(view.container.querySelectorAll("[data-media-pending]")).toHaveLength(1);
    await view.unmount();
  });

  it("empty library shows one line and starter prompts that fill the prompt bar", async () => {
    stubHost({ items: [] });
    const view = await mountStudio(() => undefined);
    const empty = view.find("[data-media-empty]");
    expect(empty?.querySelector('[data-slot="empty-title"]')?.textContent).toBe("Your creations show up here");
    const starters = empty?.querySelectorAll("[data-media-starter]") ?? [];
    expect(starters).toHaveLength(3);
    await act(async () => {
      (starters[0] as HTMLElement).click();
    });
    expect(view.find<HTMLTextAreaElement>("[data-media-prompt-input]")!.value).toBe("Product shot on marble");
    await view.unmount();
  });

  it("without a key the prompt bar offers one Connect API key action", async () => {
    stubHost({ configured: false, items: [] });
    const openSettings = vi.fn();
    const view = await mountStudio(openSettings);
    const pill = view.find("[data-media-connect-key]");
    expect(pill?.textContent).toContain("Connect API key");
    expect(view.find('[data-media-chip="model"]')).toBeNull();
    expect(view.find("[data-media-generate]")?.getAttribute("aria-disabled")).toBe("true");
    await act(async () => pill?.click());
    expect(openSettings.mock.calls).toEqual([["/settings/secrets"]]);
    await view.unmount();
  });

  it("shows only configured models grouped by route and manages providers & keys in the right panel", async () => {
    let codexEnabled = true;
    let openaiHasKey = false;
    const buildCaps = () => ({
      models: [
        ...imageRoutes(openaiHasKey, codexEnabled),
        model({ provider: "antigravity_cli", modelId: "antigravity-cli-image", displayName: "Nano Banana (Antigravity)", routeKind: "byos_cli", configured: false }),
        model({ provider: "grok_cli", modelId: "grok-cli-image", displayName: "Grok CLI Image", routeKind: "byos_cli", configured: true }),
        model({
          provider: "grok_cli",
          modelId: "grok-cli-video",
          displayName: "Grok CLI Video",
          kind: "video",
          operations: ["generate_video"],
          routeKind: "byos_cli",
          configured: true,
          supportsFirstFrame: true,
          supportsLastFrame: true,
          maxReferenceImages: 14,
          maxKeyframes: 4,
          aspectRatios: ["16:9", "9:16", "1:1"],
          resolutions: ["480p", "720p", "1080p"],
          durationsSeconds: [6, 10],
          r2vMaxResolution: "720p",
        }),
      ],
      providers: [
        { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: codexEnabled, ready: codexEnabled, hasStoredKey: false, routeDetail: "codex CLI" },
        { provider: "grok_cli", displayName: "Grok", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "grok CLI" },
        { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: openaiHasKey, enabled: true, ready: openaiHasKey, secretName: "OPENAI_API_KEY", hasStoredKey: openaiHasKey, routeDetail: "OPENAI_API_KEY" },
        { provider: "google", displayName: "Google Gemini", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "GEMINI_API_KEY", hasStoredKey: false, routeDetail: "GEMINI_API_KEY" },
      ],
    });
    const calls = recordRequests(({ url, method, body }) => {
      if (url.endsWith("/api/media-gen/capabilities")) return json(buildCaps());
      if (url.includes("/api/media-gen/library")) return json({ items: [], total: 0 });
      if (url.endsWith("/api/media-gen/providers/codex_cli") && method === "PATCH") {
        codexEnabled = Boolean((body as { enabled?: boolean })?.enabled);
        return json(buildCaps());
      }
      if (url.endsWith("/api/media-gen/providers/openai/key") && (method === "PUT" || method === "DELETE")) {
        openaiHasKey = method === "PUT";
        return json(buildCaps());
      }
      return json({});
    });

    const openSettings = vi.fn();
    const view = await mountStudio(openSettings);

    // Unconfigured models (antigravity_cli, openai) are hidden from picker; configured BYOS CLIs are visible.
    await openSidebarModels(view.container);
    expect(view.find('[data-media-model="codex-cli-image"]')).not.toBeNull();
    expect(view.find('[data-media-model="grok-cli-image"]')).not.toBeNull();
    expect(view.find('[data-media-model="antigravity-cli-image"]')).toBeNull();
    expect(view.find('[data-media-model="gpt-image-2.6-sunburst"]')).toBeNull();
    expect(view.find('[data-media-route-group="byos_cli"]')).not.toBeNull();
    expect(view.find("[data-media-connect-key]")).toBeNull();

    // Open right-side Providers panel BEFORE clicking any model (implicit default = Codex CLI).
    // Saving a paid OpenAI key MUST pin Codex CLI and NOT silently jump to paid GPT Image 2.6!
    const promptInput = view.find<HTMLTextAreaElement>("[data-media-prompt-input]")!;
    await enterValue(promptInput, "minimal clock");
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Codex CLI Image");
    expect(view.find("[data-media-generate]")?.getAttribute("aria-disabled")).toBeNull();

    await view.click("[data-media-providers-toggle]");
    // The panel loads on demand (its own chunk).
    await vi.waitFor(() => expect(view.find("[data-media-providers-panel]")).not.toBeNull());
    // Env-provided BYOK key (detected=true, hasStoredKey=false) shows "From environment" and no Remove button.
    const googleRow = view.find('[data-media-provider-row="google"]');
    expect(googleRow?.textContent).toContain("From environment");
    expect(googleRow?.textContent).not.toContain("Key saved");
    expect(view.find('[data-media-key-remove="google"]')).toBeNull();

    // Save OpenAI key inline while implicitly on Codex CLI -> input clears, OpenAI appears under API key group,
    // Remove button appears, AND active prompt bar model STAYS on Codex CLI (zero silent paid switch!).
    const keyInput = view.find<HTMLInputElement>('[data-media-key-input="openai"]')!;
    await enterValue(keyInput, "sk-inline-test");
    await view.click('[data-media-key-save="openai"]');
    await settle();
    expect(calls.some((c) => c.url.endsWith("/api/media-gen/providers/openai/key") && c.method === "PUT")).toBe(true);
    expect(keyInput.value).toBe("");
    expect(view.find('[data-media-model="gpt-image-2.6-sunburst"]')).not.toBeNull();
    expect(view.find('[data-media-route-group="byok"]')).not.toBeNull();
    expect(view.find('[data-media-key-remove="openai"]')).not.toBeNull();
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Codex CLI Image");
    expect(view.find('[data-media-chip="model"]')?.textContent).not.toContain("GPT Image 2.6");

    // Now toggle Codex CLI OFF -> must NOT silently switch to paid OpenAI or Grok CLI: demands explicit Choose model.
    await view.click('[data-media-provider-toggle="codex_cli"]');
    await settle();
    expect(view.find('[data-media-model="codex-cli-image"]')).toBeNull();
    expect(view.find("[data-media-choose-model]")).not.toBeNull();
    expect(view.find("[data-media-generate]")?.getAttribute("aria-disabled")).toBe("true");

    // Explicitly selecting a remaining model restores Generate.
    await view.click('[data-media-model="grok-cli-image"]');
    expect(view.find("[data-media-choose-model]")).toBeNull();
    expect(view.find("[data-media-generate]")?.getAttribute("aria-disabled")).toBeNull();

    // Switching to Video mode exposes Grok CLI Video under Subscription CLI and selects it cleanly.
    await view.click('[data-media-mode="video"]');
    await openSidebarModels(view.container);
    expect(view.find('[data-media-model="grok-cli-video"]')).not.toBeNull();
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Grok CLI Video");
    expect(openSettings).not.toHaveBeenCalled();

    await view.unmount();
  });

  it("pins implicit default across a failed capabilities refresh (ready CLI -> error -> ready BYOK+CLI)", async () => {
    let phase: "cli_only" | "error" | "byok_and_cli" = "cli_only";
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = String(input);
      if (url.includes("/api/media-gen/library")) return json({ items: [], total: 0 });
      if (url.endsWith("/api/media-gen/capabilities")) {
        if (phase === "error") return new Response("host unavailable", { status: 503 });
        return json({
          models: imageRoutes(phase === "byok_and_cli", true),
          providers: [],
        });
      }
      return json({});
    });

    const MediaStudioMode = await loadStudio();
    const { ensureMediaCapabilitiesLoaded } = await import("./capabilitiesStore.ts");
    const refresh = async () => {
      await act(async () => {
        ensureMediaCapabilitiesLoaded(true);
      });
      await settle();
    };
    const view = await mountStudio(vi.fn(), MediaStudioMode);
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Codex CLI Image");

    // Forced refresh fails -> must pin Codex CLI before clearing cached snapshot.
    phase = "error";
    await refresh();

    // Subsequent refresh succeeds with higher-precedence paid OpenAI BYOK + Codex CLI -> stays on Codex CLI!
    phase = "byok_and_cli";
    await refresh();
    expect(view.find('[data-media-chip="model"]')?.textContent).toContain("Codex CLI Image");
    expect(view.find('[data-media-chip="model"]')?.textContent).not.toContain("GPT Image 2.6");
    await view.unmount();
  });
});

describe("chat card and composer button", () => {
  const card: MediaGenCardData = {
    jobId: "job-1", kind: "image", operation: "generate_image", status: "completed", provider: "openai", model: "img-1",
    attachmentId: "media-1", mimeType: "image/png", width: 1024, height: 1024, prompt: "Matte compass mark",
    aspectRatio: "1:1", referenceCount: 0, keyframeCount: 0,
  };

  it("shows the media with one quiet line and icon actions; Inspect opens the right panel", async () => {
    stubHost({});
    const { MediaGenCard } = await import("./MediaGenCard.tsx");
    const onInspect = vi.fn();
    const view = await mountNode(createElement(MediaGenCard, { threadId: "thr_1", data: card, mediaSrc: "data:image/png;base64,AA==", onInspect }));
    const article = view.container.querySelector("[data-media-gen-card]");
    expect(article?.querySelector("img")).not.toBeNull();
    expect(article?.textContent).toContain("Matte compass mark");
    expect(article?.textContent).toContain("img-1 \u00b7 1024x1024");
    expect(article?.textContent).not.toContain("blobs/");
    await act(async () => {
      (article?.querySelector("[data-media-gen-inspect]") as HTMLElement).click();
    });
    expect(onInspect).toHaveBeenCalledWith({ attachmentId: "media-1", title: "Matte compass mark" });
    await view.unmount();
  });

  it("running and failed cards stay short", async () => {
    stubHost({});
    const { MediaGenCard } = await import("./MediaGenCard.tsx");
    const running = await mountNode(createElement(MediaGenCard, { threadId: "thr_1", data: { ...card, status: "running" } }));
    expect(running.container.querySelector("[data-media-gen-loading]")?.textContent).toBe("Generating image\u2026");
    await running.unmount();
    const failed = await mountNode(createElement(MediaGenCard, { threadId: "thr_1", data: { ...card, status: "failed", errorMessage: "Quota exceeded" } }));
    expect(failed.container.querySelector('[role="alert"]')?.textContent).toBe("Quota exceeded");
    await failed.unmount();
    const rawJsonFailed = await mountNode(createElement(MediaGenCard, { threadId: "thr_1", data: { ...card, status: "failed", errorMessage: '{"error":"rate_limit_exceeded"}' } }));
    expect(rawJsonFailed.container.querySelector('[role="alert"]')?.textContent).toBe("Too many requests. Please wait a moment and try again.");
    await rawJsonFailed.unmount();
  });

  it("shows filtered empty recovery, friendly inspector metadata, clean provider placeholders, and smooth lightbox close", async () => {
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = String(input);
      if (url.endsWith("/api/media-gen/capabilities")) {
        return json({
          models: [model({ provider: "openai", modelId: "img-1", displayName: "Image One", routeKind: "byok", configured: true })],
          providers: [
            { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "codex CLI" },
            { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: false, enabled: true, ready: false, secretName: "OPENAI_API_KEY", hasStoredKey: false, routeDetail: "OPENAI_API_KEY" },
          ],
        });
      }
      if (url.includes("/api/media-gen/library")) {
        const items = url.includes("saved=true") ? [] : [item("ml_a", { aspectRatio: "16:9" })];
        return json({ items, total: items.length });
      }
      return json({});
    });

    const view = await mountStudio(vi.fn());

    // Open providers panel: no raw "codex CLI" or "OPENAI_API_KEY" placeholder.
    await view.click("[data-media-providers-toggle]");
    const panel = view.find("[data-media-providers-panel]");
    expect(panel?.textContent).toContain("Local subscription");
    expect(panel?.textContent).not.toContain("codex CLI");
    const keyInput = panel?.querySelector('[data-media-key-input="openai"]') as HTMLInputElement | null;
    expect(keyInput?.placeholder).toBe("Enter API key");

    // Open lightbox: friendly model name and ratio descriptor, then smooth close clears data-media-lightbox synchronously.
    await view.click('[data-media-tile="ml_a"]');
    const inspector = document.querySelector("[data-media-inspector]");
    expect(inspector?.textContent).toContain("OpenAI · Image One");
    expect(inspector?.textContent).toContain("16:9 · Widescreen");
    await pressKey("Escape");
    expect(document.querySelector("[data-media-lightbox]")).toBeNull();
    expect(document.querySelector("[data-media-lightbox-closing]")).not.toBeNull();

    // Switch to Saved filter (empty) -> offers Show all recovery button.
    await view.click('[data-media-filter="saved"]');
    await settle();
    const showAll = view.find("[data-media-show-all]");
    expect(showAll?.textContent).toBe("Show all");
    await act(async () => showAll?.click());
    await settle();
    expect(view.container.querySelectorAll("[data-media-tile]")).toHaveLength(1);
    await view.unmount();
  });

  it("restores focus to the navigated tile on reduced-motion Lightbox close and closes MediaMaskPainter on Escape", async () => {
    document.documentElement.dataset.reducedMotion = "true";
    try {
      stubHost({ items: [item("ml_a"), item("ml_b")] });
      const view = await mountStudio(vi.fn());

      await view.click('[data-media-tile="ml_a"]');
      await act(async () => { await vi.dynamicImportSettled(); });
      await pressKey("ArrowRight");
      await pressKey("Escape");
      expect(document.querySelector("[data-media-lightbox]")).toBeNull();
      expect(document.querySelector("[data-media-lightbox-closing]")).toBeNull();
      expect(document.activeElement?.getAttribute("data-media-tile")).toBe("ml_b");

      await view.click('[data-media-action="edit"]');
      const mask = view.find<HTMLButtonElement>("[data-media-mask]")!;
      expect(document.querySelector("[data-media-mask-painter]")).toBeNull();
      mask.focus();
      await act(async () => mask.click());
      await act(async () => { await vi.dynamicImportSettled(); });
      expect(document.activeElement).toBe(document.querySelector("[data-media-mask-painter]"));
      expect(document.querySelector('[aria-label="Small"]')).not.toBeNull();
      await pressKey("Escape");
      expect(document.querySelector("[data-media-mask-painter]")).toBeNull();
      expect(document.activeElement).toBe(mask);
      await view.unmount();
    } finally {
      delete document.documentElement.dataset.reducedMotion;
    }
  });
});
