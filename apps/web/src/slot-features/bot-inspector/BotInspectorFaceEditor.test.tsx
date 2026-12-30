// @vitest-environment jsdom
import { act } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MediaCapabilitiesResponse } from "@goat2/contracts-rs";

const mediaApi = vi.hoisted(() => ({
  fetchMediaCapabilities: vi.fn(),
  fetchMediaLibraryViaApi: vi.fn(),
  generateImageViaApi: vi.fn(),
}));
const avatarApi = vi.hoisted(() => ({ uploadBotAvatarImage: vi.fn() }));
vi.mock("../../media-gen/api.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../media-gen/api.ts")>()),
  ...mediaApi,
  isMediaGenApiAvailable: () => true,
}));
vi.mock("../../bot-home/botAvatarApi.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../bot-home/botAvatarApi.ts")>()),
  ...avatarApi,
  isBotAvatarApiAvailable: () => true,
}));

import { click, mountBotHome, setUpDom, tearDown, waitFor } from "../../bot-home/botHomeAppHarness.tsx";

// The whole App mounts per test; on a loaded machine that alone can take seconds.
vi.setConfig({ testTimeout: 30_000 });

const IMAGE_MODEL = { provider: "openai", modelId: "gpt-image-1.5", displayName: "GPT Image 1.5", kind: "image", operations: ["generate_image"], configured: true };

beforeEach(() => {
  setUpDom();
  mediaApi.fetchMediaCapabilities.mockReset().mockResolvedValue({ models: [IMAGE_MODEL] } as unknown as MediaCapabilitiesResponse);
  mediaApi.fetchMediaLibraryViaApi.mockReset();
  mediaApi.generateImageViaApi.mockReset();
  avatarApi.uploadBotAvatarImage.mockReset();
});
afterEach(tearDown);

const q = <T extends HTMLElement = HTMLElement>(root: ParentNode, sel: string) => root.querySelector<T>(sel);

function fire(el: Element, type: string) {
  return el.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, composed: true, detail: 1 }));
}

/** One press: its start and its click, which lands elsewhere after a drag. No mousedown: the composer needs layout for it. */
async function press(from: Element, to: Element = from) {
  await act(async () => {
    fire(from, "pointerdown");
    fire(to, "pointerup");
    fire(to, "click");
  });
}

async function openEditor() {
  const mounted = await mountBotHome({ botId: "standup" });
  const { container } = mounted;
  const button = await waitFor(() => q<HTMLButtonElement>(container, "[data-inspector-face-btn]"), "the face button");
  await press(button);
  expect(button.getAttribute("aria-expanded")).toBe("true");
  const editor = q(container, "[data-inspector-face-editor]")!;
  const isOpen = () => {
    const el = q(container, "[data-inspector-face-editor]");
    const open = el !== null && !el.hidden;
    expect(button.getAttribute("aria-expanded")).toBe(String(open));
    return open;
  };
  return { ...mounted, button, editor, isOpen };
}

it.each([
  ["the chat", "[data-bot-chat-column]"],
  ["the composer", '[data-bot-chat-column] [contenteditable="true"]'],
  ["the bot's name in the same panel", "[data-inspector-hero] h2"],
])("closes on a press on %s", async (_name, selector) => {
  const { container, isOpen } = await openEditor();
  await press(q(container, selector)!);
  expect(isOpen()).toBe(false);
});

it("a running generation and the typed prompt survive closing, and its picture waits in the reopened editor", async () => {
  let signal: AbortSignal | undefined;
  let finish: (value: unknown) => void = () => {};
  mediaApi.generateImageViaApi.mockImplementation((_t: unknown, _r: unknown, s: AbortSignal) => {
    signal = s;
    return new Promise((resolve) => { finish = resolve; });
  });
  mediaApi.fetchMediaLibraryViaApi.mockResolvedValue({ items: [{ id: "gen_1", kind: "image", url: "/api/media-gen/file/t1", thumbUrl: null }] });
  const { container, button, editor, isOpen } = await openEditor();
  await press(q(editor, '[data-face-tab="generate"]')!);
  const prompt = await waitFor(() => q<HTMLTextAreaElement>(editor, "[data-face-ai-prompt]"), "the prompt");
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")!.set!.call(prompt, "a red kite");
    prompt.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await press(q(editor, "[data-face-ai-generate]")!);
  await press(q(container, "[data-bot-chat-column]")!);
  expect(isOpen()).toBe(false);
  expect(signal?.aborted).toBe(false);
  await act(async () => { finish({ libraryItemId: "gen_1", provider: "openai", model: "gpt-image-1.5" }); });
  await press(button);
  expect(q<HTMLTextAreaElement>(container, "[data-face-ai-prompt]")?.value).toBe("a red kite");
  expect(q(container, "[data-face-ai-preview]")).not.toBeNull();
});

it("an upload in flight finishes and is saved after closing", async () => {
  let finish: (value: unknown) => void = () => {};
  avatarApi.uploadBotAvatarImage.mockImplementation(() => new Promise((resolve) => { finish = resolve; }));
  const { container, client, editor, isOpen } = await openEditor();
  const command = vi.spyOn(client, "command");
  await press(q(editor, '[data-face-tab="upload"]')!);
  const input = q<HTMLInputElement>(editor, "[data-face-upload-input]")!;
  Object.defineProperty(input, "files", { value: [new File([new Uint8Array([137])], "face.png", { type: "image/png" })], configurable: true });
  await act(async () => { input.dispatchEvent(new Event("change", { bubbles: true })); });
  await press(q(container, "[data-bot-chat-column]")!);
  expect(isOpen()).toBe(false);
  const avatarPath = "/api/bots/avatars/av_0123456789abcdef0123456789abcdef.png";
  await act(async () => { finish({ avatarPath, mimeType: "image/png", sizeBytes: 1 }); });
  expect(command).toHaveBeenCalledWith(expect.objectContaining({ type: "update_bot", botId: "standup", face: expect.objectContaining({ imageUrl: avatarPath }) }));
});

it("asks again for image models on reopening when none was set up before", async () => {
  mediaApi.fetchMediaCapabilities.mockResolvedValueOnce({ models: [] } as unknown as MediaCapabilitiesResponse);
  const { container, button, editor } = await openEditor();
  await press(q(editor, '[data-face-tab="generate"]')!);
  await waitFor(() => q(editor, "[data-face-ai-setup]"), "the setup hint");
  await press(button);
  await click(button, "the face button");
  await waitFor(() => q(container, "[data-face-ai-prompt]"), "the prompt once a model is set up");
});
