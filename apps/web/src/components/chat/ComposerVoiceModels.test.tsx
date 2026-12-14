// @vitest-environment jsdom
// What a person sees when voice input has no local model yet: the microphone offers to download one, the dialog says
// what is downloaded, its size and that recordings stay on this device, the download shows its progress, and once the
// model is in place the microphone is ready (GOAT 1 apps/web/src/speech/VoiceModelDialog.tsx:146-313 @ 916b5ccc1b2).
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerVoiceButton, resetComposerSpeechCapabilityForTest } from "./ComposerVoiceButton.tsx";
import { V1I18n } from "../../i18n.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const PARAKEET = { id: "handy-computer/parakeet-unified-en-0.6b-gguf", name: "Parakeet Unified English 0.6B", description: "Best all-around choice for English dictation", size: 731_357_568, languages: ["en"], recommended: true, supportsStreaming: true };
const TINY = { id: "handy-computer/moonshine-tiny-gguf", name: "Moonshine Tiny", description: "Smallest English model", size: 35_466_912, languages: ["en"], recommended: false, supportsStreaming: false };

let status: Record<string, unknown>;
let catalog: Record<string, unknown>;
let posts: Array<{ path: string; body: unknown }>;
let host: HTMLDivElement;
let root: Root;

const json = (body: unknown, init: number = 200) => new Response(JSON.stringify(body), { status: init, headers: { "Content-Type": "application/json" } });
const tick = async () => { await act(async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); }); };
const mic = () => host.querySelector<HTMLButtonElement>("[data-composer-voice-button]")!;
async function clickMicrophone() {
  act(() => mic().click());
  await act(async () => { await vi.dynamicImportSettled(); });
  await tick();
}
const dialog = () => document.body.querySelector<HTMLElement>("[data-voice-model-dialog]");
const button = (label: string, within: ParentNode) => Array.from(within.querySelectorAll("button")).find((b) => b.textContent === label)!;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  host = document.createElement("div"); document.body.appendChild(host); root = createRoot(host);
  (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
  posts = [];
  status = { backendAttached: false, state: "unavailable", reason: "No voice model is downloaded yet.", catalog: true, helperAvailable: true, selectedModelId: PARAKEET.id, download: null, models: [] };
  catalog = { models: [{ ...PARAKEET, installed: false, selected: true }, { ...TINY, installed: false, selected: false }], selectedModelId: PARAKEET.id, download: null };
  vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
    const path = new URL(url).pathname;
    if (path === "/api/speech/status") return json(status);
    if (path === "/api/speech/catalog") return json(catalog);
    if (init?.method === "POST") { posts.push({ path, body: JSON.parse(String(init.body)) }); return json({ ok: true }, 202); }
    return json({ ok: false, code: "not_found", message: "missing" }, 404);
  }));
  resetComposerSpeechCapabilityForTest();
});
afterEach(() => {
  act(() => root.unmount()); host.remove(); document.body.innerHTML = "";
  vi.unstubAllGlobals(); vi.useRealTimers(); delete (window as { goat2Host?: unknown }).goat2Host;
});

describe("voice model download from the microphone", () => {
  it("offers the model with its size, downloads it with progress, then the microphone is ready", async () => {
    const start = vi.fn();
    act(() => root.render(createElement(V1I18n, null, createElement(ComposerVoiceButton, { onClick: start }))));
    await tick();
    expect(mic().dataset["voiceState"]).toBe("needs-model");
    expect(mic().style.backgroundColor).toBe("transparent");
    expect(mic().style.border).not.toContain("1px");

    await clickMicrophone();
    expect(start).not.toHaveBeenCalled();
    const open = dialog()!;
    expect(open.textContent).toContain("Voice models");
    expect(open.textContent).toContain("Voice input runs on this device");
    expect(open.textContent).toContain("recordings stay on this device");
    const row = open.querySelector<HTMLElement>('[data-voice-model="' + PARAKEET.id + '"]')!;
    expect(row.textContent).toContain("Parakeet Unified English 0.6B");
    expect(row.textContent).toContain("0.7 GB");
    expect(row.textContent).toContain("Recommended");
    // The recommended model is listed first.
    expect(open.querySelector("[data-voice-model]")).toBe(row);

    catalog = { ...catalog, download: { modelId: PARAKEET.id, state: "downloading", downloadedBytes: 365_678_784, totalBytes: 731_357_568 } };
    act(() => button("Download", row).click()); await tick();
    expect(posts).toEqual([{ path: "/api/speech/models/download", body: { modelId: PARAKEET.id } }]);
    expect(row.textContent).toContain("Downloading… 50% · 366 of 731 MB");
    expect(row.querySelector('[role="progressbar"]')?.getAttribute("aria-valuenow")).toBe("50");
    expect(button("Download", open.querySelector('[data-voice-model="' + TINY.id + '"]')!).disabled).toBe(true);

    catalog = { ...catalog, download: { modelId: PARAKEET.id, state: "verifying", downloadedBytes: 731_357_568, totalBytes: 731_357_568 } };
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); }); await tick();
    expect(row.textContent).toContain("Checking the download…");

    catalog = { models: [{ ...PARAKEET, installed: true, selected: true }, { ...TINY, installed: false, selected: false }], selectedModelId: PARAKEET.id, download: null };
    status = { ...status, backendAttached: true, state: "ready", reason: undefined };
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); }); await tick();
    expect(row.textContent).toContain("Parakeet Unified English 0.6B (selected)");
    expect(button("Select", row).disabled).toBe(true);
    expect(mic().dataset["voiceState"]).toBe("ready");
    expect(mic().style.backgroundColor).toBe("transparent");
    expect(mic().style.border).not.toContain("1px");

    // Closing the dialog and right-clicking the ready mic re-opens the model picker.
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))); await tick();
    expect(dialog()).toBeNull();
    act(() => {
      mic().dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    });
    await tick();
    expect(dialog()).not.toBeNull();
  });

  it("shows a failed download with its reason and lets the person retry", async () => {
    catalog = { ...catalog, download: { modelId: TINY.id, state: "failed", downloadedBytes: 0, totalBytes: TINY.size, error: "model download HTTP 503" } };
    act(() => root.render(createElement(V1I18n, null, createElement(ComposerVoiceButton, { onClick: vi.fn() }))));
    await tick();
    await clickMicrophone();
    const row = dialog()!.querySelector<HTMLElement>('[data-voice-model="' + TINY.id + '"]')!;
    expect(row.textContent).toContain("Download failed: model download HTTP 503");
    expect(button("Download", row).disabled).toBe(false);
  });

  it("an older host without the model catalog keeps the microphone unavailable", async () => {
    status = { backendAttached: false, state: "unavailable", reason: "No local speech transcription engine is attached yet." };
    act(() => root.render(createElement(V1I18n, null, createElement(ComposerVoiceButton, { onClick: vi.fn() }))));
    await tick();
    expect(mic().dataset["voiceState"]).toBe("unavailable");
    await clickMicrophone();
    expect(dialog()).toBeNull();
  });
});

describe("a download that finishes while the dialog is closed", () => {
  it("still turns the microphone ready", async () => {
    act(() => root.render(createElement(V1I18n, null, createElement(ComposerVoiceButton, { onClick: vi.fn() }))));
    await tick();
    await clickMicrophone();
    const row = dialog()!.querySelector<HTMLElement>('[data-voice-model="' + PARAKEET.id + '"]')!;
    const downloading = { modelId: PARAKEET.id, state: "downloading", downloadedBytes: 1_000_000, totalBytes: PARAKEET.size };
    catalog = { ...catalog, download: downloading };
    status = { ...status, download: downloading };
    act(() => button("Download", row).click()); await tick();
    // The person closes the dialog while the model downloads.
    act(() => document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }))); await tick();
    await act(async () => { await vi.advanceTimersByTimeAsync(1_000); }); await tick();
    expect(dialog()).toBeNull();
    expect(mic().dataset["voiceState"]).toBe("needs-model");

    status = { ...status, backendAttached: true, state: "ready", reason: undefined, download: null };
    catalog = { models: [{ ...PARAKEET, installed: true, selected: true }], selectedModelId: PARAKEET.id, download: null };
    await act(async () => { await vi.advanceTimersByTimeAsync(5_000); }); await tick();
    expect(mic().dataset["voiceState"]).toBe("ready");
  });
});
