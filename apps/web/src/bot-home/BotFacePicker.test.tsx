// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { BotFace, MediaCapabilitiesResponse } from "@goat2/contracts-rs";

const mediaApi = vi.hoisted(() => ({
  fetchMediaCapabilities: vi.fn(),
  fetchMediaLibraryViaApi: vi.fn(),
  generateImageViaApi: vi.fn(),
  isMediaGenApiAvailable: vi.fn(() => true),
  resolveMediaFileUrl: vi.fn((url: string | null | undefined) => (url ? `http://localhost:4242${url}` : null)),
  withMachineQuery: vi.fn((path: string, machineId?: string | null) => {
    const trimmed = machineId?.trim();
    if (!trimmed) return path;
    const sep = path.includes("?") ? "&" : "?";
    return `${path}${sep}machine=${encodeURIComponent(trimmed)}`;
  }),
}));

const avatarApi = vi.hoisted(() => ({
  adoptMediaItemAsBotAvatar: vi.fn(),
  isBotAvatarApiAvailable: vi.fn(() => true),
  uploadBotAvatarImage: vi.fn(),
  resolveBotAvatarUrl: vi.fn((path: string | null | undefined) => (path ? `http://localhost:4242${path}` : null)),
  useBotAvatarSrc: vi.fn((path: string | null | undefined) => (path ? `http://localhost:4242${path}` : null)),
}));

const studioApi = vi.hoisted(() => ({
  openMediaStudio: vi.fn(),
}));

vi.mock("../media-gen/api.ts", () => mediaApi);
vi.mock("../media-gen/studio.ts", () => studioApi);
vi.mock("../media-gen/useMediaFileSrc.ts", () => ({
  useMediaFileSrc: (relative: string | null | undefined) => (relative ? `http://localhost:4242${relative}` : null),
}));
vi.mock("./botAvatarApi.ts", () => ({
  ...avatarApi,
  BOT_AVATAR_MAX_BYTES: 5 * 1024 * 1024,
  BOT_AVATAR_ALLOWED_TYPES: ["image/png", "image/jpeg", "image/webp", "image/gif"],
}));

import { BotFacePicker, type BotFacePickerProps } from "./BotFacePicker.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const teardown = new Set<() => void>();

beforeEach(() => {
  setWebLocaleForTest("en");
  mediaApi.isMediaGenApiAvailable.mockReturnValue(true);
  avatarApi.isBotAvatarApiAvailable.mockReturnValue(true);
  mediaApi.fetchMediaCapabilities.mockReset();
  mediaApi.fetchMediaLibraryViaApi.mockReset();
  mediaApi.generateImageViaApi.mockReset();
  avatarApi.adoptMediaItemAsBotAvatar.mockReset();
  avatarApi.uploadBotAvatarImage.mockReset();
  studioApi.openMediaStudio.mockReset();
});

afterEach(() => {
  for (const fn of [...teardown].reverse()) fn();
  setWebLocaleForTest(null);
});

function renderPicker(props: Partial<Omit<BotFacePickerProps, "onChange">> = {}) {
  const onChange = vi.fn<BotFacePickerProps["onChange"]>();
  const face: BotFace = { shape: "goat", color: "zinc", goat: false };
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(
    <BotFacePicker face={face} isMain={false} botName="Scout" {...props} onChange={onChange} />,
  ));
  const unmount = () => {
    teardown.delete(unmount);
    act(() => root.unmount());
    host.remove();
  };
  teardown.add(unmount);
  return { host, onChange, unmount };
}

type ImageModel = Pick<
  MediaCapabilitiesResponse["models"][number],
  "provider" | "modelId" | "displayName" | "kind" | "operations" | "configured"
>;

function imageModel(provider: string, modelId: string, displayName: string): ImageModel {
  return { provider, modelId, displayName, kind: "image", operations: ["generate_image"], configured: true };
}

function mockGeneration(
  models: [ImageModel, ...ImageModel[]],
  id: string,
  url: string,
  avatarPath: string,
  sizeBytes: number,
) {
  mediaApi.fetchMediaCapabilities.mockResolvedValue({ models });
  const { provider, modelId } = models[0];
  mediaApi.generateImageViaApi.mockResolvedValue({ libraryItemId: id, provider, model: modelId });
  mediaApi.fetchMediaLibraryViaApi.mockResolvedValue({ items: [{ id, kind: "image", url, thumbUrl: url }] });
  avatarApi.adoptMediaItemAsBotAvatar.mockResolvedValue({ avatarPath, mimeType: "image/png", sizeBytes });
}

async function clickAndFlush(host: HTMLElement, selector: string) {
  await act(async () => {
    host.querySelector<HTMLButtonElement>(selector)!.click();
  });
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

describe("BotFacePicker", () => {
  it("renders all 16 shapes plus classic goat for the main bot and lets users preview animation states", () => {
    const { host, onChange } = renderPicker({ isMain: true, botName: "GOAT" });
    const shapes = [...host.querySelectorAll<HTMLButtonElement>("button[data-shape]")].map(
      (b) => b.dataset.shape,
    );
    expect(shapes).toContain("goat");
    expect(shapes).toContain("cat");
    expect(shapes).toContain("star");
    expect(shapes).toContain("clover");
    expect(shapes).toContain("ghost");
    expect(shapes.length).toBe(17);

    // Switch preview state chip to "Working"
    const workingBtn = host.querySelector<HTMLButtonElement>('button[data-face-preview-state="working"]');
    expect(workingBtn).not.toBeNull();
    act(() => workingBtn!.click());
    expect(workingBtn?.getAttribute("aria-pressed")).toBe("true");
    // The shared segmented control draws the states; the group keeps its name.
    expect(workingBtn?.className).toBe("goat2-segment");
    expect(workingBtn?.closest('.goat2-segmented[role="group"]')?.getAttribute("aria-label")).toBeTruthy();

    // Pick new character shape
    const catBtn = host.querySelector<HTMLButtonElement>('button[data-shape="cat"]');
    act(() => catBtn!.click());
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({ shape: "cat", goat: false }),
    );
  });

  it("supports AI avatar generation with BYOS (local_cli) and BYOK models and adopts generated image on Apply", async () => {
    mockGeneration(
      [imageModel("local_cli", "nano-banana", "Nano Banana"), imageModel("openai", "gpt-image-1.5", "GPT Image 1.5")],
      "gen_item_42",
      "/api/media-gen/files/gen_item_42.png",
      "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
      2048,
    );
    const { host, onChange } = renderPicker();
    await clickAndFlush(host, 'button[data-face-tab="generate"]');
    expect(mediaApi.fetchMediaCapabilities).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Nano Banana (BYOS)");
    expect(host.textContent).toContain("GPT Image 1.5");

    // Generate preview
    await clickAndFlush(host, "[data-face-ai-generate]");
    expect(mediaApi.generateImageViaApi).toHaveBeenCalledWith(
      null,
      expect.objectContaining({
        aspectRatio: "1:1",
        provider: "local_cli",
        model: "nano-banana",
      }),
      expect.any(AbortSignal),
      null,
    );
    expect(host.querySelector<HTMLImageElement>("[data-face-ai-preview] img")?.src).toContain(
      "/api/media-gen/files/gen_item_42.png",
    );

    // Apply as bot face
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-face-ai-apply]")!.click();
    });
    expect(avatarApi.adoptMediaItemAsBotAvatar).toHaveBeenCalledWith("gen_item_42", expect.any(AbortSignal), null);
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({
        imageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
        imageCrop: "circle",
      }),
    );
  });

  it("shows a non-dead-end setup hint when no image generator is configured", async () => {
    mediaApi.fetchMediaCapabilities.mockResolvedValue({ models: [] });
    const onOpenMediaSettings = vi.fn();
    const { host } = renderPicker({ isMain: true, botName: "GOAT", onOpenMediaSettings });
    await clickAndFlush(host, 'button[data-face-tab="generate"]');
    expect(host.textContent).toContain("No image generator is configured yet");
    const setupBtn = host.querySelector<HTMLButtonElement>("[data-face-ai-open-settings]");
    expect(setupBtn).not.toBeNull();
    act(() => setupBtn!.click());
    expect(onOpenMediaSettings).toHaveBeenCalledTimes(1);
  });

  it("switches crop frame and resets back to animated face", () => {
    const withPhoto: BotFace = {
      shape: "cat",
      color: "sage",
      goat: false,
      imageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
      imageCrop: "circle",
    };
    const { host, onChange } = renderPicker({ face: withPhoto });
    // Opens on Upload tab when a custom image is already active
    expect(host.querySelector<HTMLButtonElement>('button[data-face-tab="upload"]')?.getAttribute("aria-selected")).toBe("true");

    // Change crop to rounded
    const roundedBtn = host.querySelector<HTMLButtonElement>('button[data-face-crop="rounded"]');
    act(() => roundedBtn!.click());
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({
        imageUrl: withPhoto.imageUrl,
        imageCrop: "rounded",
      }),
    );

    // Reset to animated face
    const resetBtn = host.querySelector<HTMLButtonElement>("[data-face-reset-animated]");
    act(() => resetBtn!.click());
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({
        shape: "cat",
        color: "sage",
        goat: false,
      }),
    );
    expect(onChange.mock.calls.at(-1)?.[0]?.imageUrl).toBeUndefined();
  });

  it("opens Media Studio by default when no image model is configured and no custom handler is passed", async () => {
    mediaApi.fetchMediaCapabilities.mockResolvedValue({ models: [] });
    const { host } = renderPicker();
    await clickAndFlush(host, 'button[data-face-tab="generate"]');
    const setupBtn = host.querySelector<HTMLButtonElement>("[data-face-ai-open-settings]");
    expect(setupBtn).not.toBeNull();
    act(() => setupBtn!.click());
    expect(studioApi.openMediaStudio).toHaveBeenCalledTimes(1);
  });

  it("routes upload and AI avatar generation through the owning remote machineId", async () => {
    mockGeneration(
      [imageModel("openai", "gpt-image-1.5", "GPT Image 1.5")],
      "remote_gen_9",
      "/api/media-gen/file/tok9",
      "/api/bots/avatars/av_abcdef0123456789abcdef0123456789.png",
      512,
    );
    const { host, onChange } = renderPicker({ botName: "RemoteScout", machineId: "peer-studio" });

    // Generate tab queries capabilities, generates, reads library, previews, and adopts on "peer-studio"
    await clickAndFlush(host, 'button[data-face-tab="generate"]');
    expect(mediaApi.fetchMediaCapabilities).toHaveBeenCalledWith(expect.any(AbortSignal), "peer-studio");

    await clickAndFlush(host, "[data-face-ai-generate]");
    expect(mediaApi.generateImageViaApi).toHaveBeenCalledWith(
      null,
      expect.objectContaining({ model: "gpt-image-1.5" }),
      expect.any(AbortSignal),
      "peer-studio",
    );
    expect(mediaApi.fetchMediaLibraryViaApi).toHaveBeenCalledWith(
      "?kind=image&limit=10",
      expect.any(AbortSignal),
      "peer-studio",
    );
    expect(host.querySelector<HTMLImageElement>("[data-face-ai-preview] img")?.src).toContain(
      "/api/media-gen/file/tok9?machine=peer-studio",
    );

    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-face-ai-apply]")!.click();
    });
    expect(avatarApi.adoptMediaItemAsBotAvatar).toHaveBeenCalledWith(
      "remote_gen_9",
      expect.any(AbortSignal),
      "peer-studio",
    );
    expect(onChange).toHaveBeenCalledWith(
      expect.objectContaining({
        imageUrl: "/api/bots/avatars/av_abcdef0123456789abcdef0123456789.png",
      }),
    );
  });

  it("aborts in-flight upload and does not call onChange if the picker unmounts before completion", async () => {
    let resolveUpload: ((value: { avatarPath: string; mimeType: string; sizeBytes: number }) => void) | null = null;
    let capturedSignal: AbortSignal | undefined;
    avatarApi.uploadBotAvatarImage.mockImplementation((_file: Blob, signal?: AbortSignal) => {
      capturedSignal = signal;
      return new Promise((resolve) => {
        resolveUpload = resolve;
      });
    });

    const { host, onChange, unmount } = renderPicker();
    act(() => host.querySelector<HTMLButtonElement>('button[data-face-tab="upload"]')!.click());

    const input = host.querySelector<HTMLInputElement>("[data-face-upload-input]")!;
    const file = new File([new Uint8Array([137, 80, 78, 71])], "face.png", { type: "image/png" });
    Object.defineProperty(input, "files", { value: [file], configurable: true });
    act(() => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(avatarApi.uploadBotAvatarImage).toHaveBeenCalledTimes(1);
    expect(capturedSignal?.aborted).toBe(false);

    // Close / unmount picker while upload is still in flight
    unmount();
    expect(capturedSignal?.aborted).toBe(true);

    // Late resolution must not mutate the bot
    await act(async () => {
      resolveUpload?.({
        avatarPath: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
        mimeType: "image/png",
        sizeBytes: 128,
      });
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(onChange).not.toHaveBeenCalled();
  });
});
