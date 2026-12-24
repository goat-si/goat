// @vitest-environment jsdom
import { act, type ReactNode } from "react";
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

import { BotFacePicker } from "./BotFacePicker.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let teardown: Array<() => void> = [];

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
  for (const fn of teardown.reverse()) fn();
  teardown = [];
  setWebLocaleForTest(null);
});

function render(node: ReactNode) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  teardown.push(() => {
    act(() => root.unmount());
    host.remove();
  });
  return host;
}

const DEFAULT_FACE: BotFace = {
  shape: "goat",
  color: "zinc",
  goat: false,
};

describe("BotFacePicker", () => {
  it("renders all 16 shapes plus classic goat for the main bot and lets users preview animation states", () => {
    const onChange = vi.fn();
    const host = render(
      <BotFacePicker face={DEFAULT_FACE} isMain botName="GOAT" onChange={onChange} />,
    );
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
    const caps = {
      models: [
        {
          provider: "local_cli",
          modelId: "nano-banana",
          displayName: "Nano Banana",
          kind: "image",
          operations: ["generate_image"],
          configured: true,
        },
        {
          provider: "openai",
          modelId: "gpt-image-1.5",
          displayName: "GPT Image 1.5",
          kind: "image",
          operations: ["generate_image"],
          configured: true,
        },
      ],
    } as unknown as MediaCapabilitiesResponse;
    mediaApi.fetchMediaCapabilities.mockResolvedValue(caps);
    mediaApi.generateImageViaApi.mockResolvedValue({
      libraryItemId: "gen_item_42",
      provider: "local_cli",
      model: "nano-banana",
    });
    mediaApi.fetchMediaLibraryViaApi.mockResolvedValue({
      items: [
        {
          id: "gen_item_42",
          kind: "image",
          url: "/api/media-gen/files/gen_item_42.png",
          thumbUrl: "/api/media-gen/files/gen_item_42.png",
        },
      ],
    });
    avatarApi.adoptMediaItemAsBotAvatar.mockResolvedValue({
      avatarPath: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
      mimeType: "image/png",
      sizeBytes: 2048,
    });

    const onChange = vi.fn();
    const host = render(
      <BotFacePicker face={DEFAULT_FACE} isMain={false} botName="Scout" onChange={onChange} />,
    );

    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-face-tab="generate"]')!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mediaApi.fetchMediaCapabilities).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Nano Banana (BYOS)");
    expect(host.textContent).toContain("GPT Image 1.5");

    // Generate preview
    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-face-ai-generate]")!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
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
    mediaApi.fetchMediaCapabilities.mockResolvedValue({
      models: [],
    } as unknown as MediaCapabilitiesResponse);
    const onOpenMediaSettings = vi.fn();
    const host = render(
      <BotFacePicker
        face={DEFAULT_FACE}
        isMain
        botName="GOAT"
        onChange={vi.fn()}
        onOpenMediaSettings={onOpenMediaSettings}
      />,
    );

    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-face-tab="generate"]')!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(host.textContent).toContain("No image generator is configured yet");
    const setupBtn = host.querySelector<HTMLButtonElement>("[data-face-ai-open-settings]");
    expect(setupBtn).not.toBeNull();
    act(() => setupBtn!.click());
    expect(onOpenMediaSettings).toHaveBeenCalledTimes(1);
  });

  it("switches crop frame and resets back to animated face", () => {
    const onChange = vi.fn();
    const withPhoto: BotFace = {
      shape: "cat",
      color: "sage",
      goat: false,
      imageUrl: "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png",
      imageCrop: "circle",
    };
    const host = render(
      <BotFacePicker face={withPhoto} isMain={false} botName="Scout" onChange={onChange} />,
    );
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
    mediaApi.fetchMediaCapabilities.mockResolvedValue({
      models: [],
    } as unknown as MediaCapabilitiesResponse);
    const host = render(
      <BotFacePicker face={DEFAULT_FACE} isMain={false} botName="Scout" onChange={vi.fn()} />,
    );
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-face-tab="generate"]')!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    const setupBtn = host.querySelector<HTMLButtonElement>("[data-face-ai-open-settings]");
    expect(setupBtn).not.toBeNull();
    act(() => setupBtn!.click());
    expect(studioApi.openMediaStudio).toHaveBeenCalledTimes(1);
  });

  it("routes upload and AI avatar generation through the owning remote machineId", async () => {
    mediaApi.fetchMediaCapabilities.mockResolvedValue({
      models: [
        {
          provider: "openai",
          modelId: "gpt-image-1.5",
          displayName: "GPT Image 1.5",
          kind: "image",
          operations: ["generate_image"],
          configured: true,
        },
      ],
    } as unknown as MediaCapabilitiesResponse);
    mediaApi.generateImageViaApi.mockResolvedValue({
      libraryItemId: "remote_gen_9",
      provider: "openai",
      model: "gpt-image-1.5",
    });
    mediaApi.fetchMediaLibraryViaApi.mockResolvedValue({
      items: [
        {
          id: "remote_gen_9",
          kind: "image",
          url: "/api/media-gen/file/tok9",
          thumbUrl: "/api/media-gen/file/tok9",
        },
      ],
    });
    avatarApi.adoptMediaItemAsBotAvatar.mockResolvedValue({
      avatarPath: "/api/bots/avatars/av_abcdef0123456789abcdef0123456789.png",
      mimeType: "image/png",
      sizeBytes: 512,
    });

    const onChange = vi.fn();
    const host = render(
      <BotFacePicker
        face={DEFAULT_FACE}
        isMain={false}
        botName="RemoteScout"
        machineId="peer-studio"
        onChange={onChange}
      />,
    );

    // Generate tab queries capabilities, generates, reads library, previews, and adopts on "peer-studio"
    await act(async () => {
      host.querySelector<HTMLButtonElement>('button[data-face-tab="generate"]')!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(mediaApi.fetchMediaCapabilities).toHaveBeenCalledWith(expect.any(AbortSignal), "peer-studio");

    await act(async () => {
      host.querySelector<HTMLButtonElement>("[data-face-ai-generate]")!.click();
    });
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
    });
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

    const onChange = vi.fn();
    const host = document.createElement("div");
    document.body.appendChild(host);
    const root = createRoot(host);
    act(() => root.render(<BotFacePicker face={DEFAULT_FACE} isMain={false} botName="Scout" onChange={onChange} />));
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
    act(() => root.unmount());
    host.remove();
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
