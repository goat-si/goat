// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import "../i18n/groups/settings.ts";
import type { LiveVoiceByokConfigSnapshot, LiveVoiceProviderStatus } from "@goat2/contracts-rs";
import { refreshLiveVoiceByokConfig, resetLiveVoiceByokConfigForTest } from "../voice/liveVoiceByokApi.ts";
import { resetLiveVoiceCapabilitiesForTest } from "../voice/liveVoiceCapabilities.ts";
import { LiveVoiceByokCard, isLiveVoiceByokCardVisible } from "./LiveVoiceByokCard.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const provider = (slug: "openai" | "xai", label: string, stored: boolean): LiveVoiceProviderStatus => ({
  provider: slug,
  label,
  hasStoredKey: stored,
  keySource: stored ? "vault" : "none",
  ready: stored,
  supportsRealtime: true,
  supportsStt: true,
  supportsTts: true,
  defaultVoice: "one",
  voices: [{ id: "one", name: "One", category: "realtime" }],
});

const config = (openaiStored: boolean): LiveVoiceByokConfigSnapshot => ({
  consumerOauthProxyingAllowed: false,
  providers: [provider("openai", "OpenAI", openaiStored), provider("xai", "Grok (xAI)", true)],
  settings: { hearingProvider: "local", speakingProvider: "auto", voices: {}, models: {} },
});

let cleanup: (() => void) | null = null;
let deletes: string[] = [];
let failDelete = false;

const json = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

async function settle() {
  await act(async () => {
    for (let i = 0; i < 12; i += 1) await Promise.resolve();
  });
}

async function mount() {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(createElement(LiveVoiceByokCard)));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  await act(async () => {
    await refreshLiveVoiceByokConfig();
  });
  return host;
}

beforeEach(() => {
  deletes = [];
  failDelete = false;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
    const url = String(input);
    if (init?.method === "DELETE") {
      deletes.push(url);
      return failDelete ? json({ message: "Vault is locked" }, 500) : json(config(false));
    }
    return url.endsWith("/api/speech/live/providers") ? json(config(true)) : json({}, 404);
  });
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  delete (window as { goat2Host?: unknown }).goat2Host;
  vi.restoreAllMocks();
  resetLiveVoiceByokConfigForTest();
  resetLiveVoiceCapabilitiesForTest();
});

const click = (target: HTMLElement | null) => {
  expect(target).not.toBeNull();
  act(() => target?.click());
};
const removeButton = (host: HTMLElement, slug: string) =>
  host.querySelector<HTMLButtonElement>('[data-voice-byok-remove="' + slug + '"]');
const bars = (host: HTMLElement) => [...host.querySelectorAll<HTMLElement>("[data-inline-confirm]")];
const accept = (host: HTMLElement) => host.querySelector<HTMLButtonElement>("[data-inline-confirm-accept]");

describe("LiveVoiceByokCard key removal", () => {
  it("removes a stored key only after the inline confirmation", async () => {
    const host = await mount();
    expect(removeButton(host, "openai")?.getAttribute("style")).not.toContain("danger");
    click(removeButton(host, "openai"));
    expect(deletes).toEqual([]);
    expect(bars(host)[0]?.textContent).toContain("Remove the stored OpenAI API key?");
    expect(bars(host)[0]?.getAttribute("style")).not.toContain("danger");
    expect(accept(host)?.getAttribute("style")).toContain("danger");

    click(accept(host));
    await settle();
    expect(deletes).toEqual(["http://127.0.0.1:3873/api/speech/live/providers/openai/key"]);
    expect(bars(host)).toHaveLength(0);
    expect(removeButton(host, "openai")).toBeNull();
    expect(document.activeElement?.textContent).toBe("OpenAI");
  });

  it("keeps the key on Cancel and Escape, with one bar for the whole card", async () => {
    const host = await mount();
    click(removeButton(host, "openai"));
    click(removeButton(host, "xai"));
    expect(bars(host)).toHaveLength(1);
    expect(bars(host)[0]?.textContent).toContain("Grok (xAI)");
    click(host.querySelector<HTMLElement>("[data-inline-confirm-cancel]"));
    expect(bars(host)).toHaveLength(0);
    expect(document.activeElement).toBe(removeButton(host, "xai"));

    click(removeButton(host, "openai"));
    act(() => {
      document.activeElement?.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(bars(host)).toHaveLength(0);
    expect(deletes).toEqual([]);
  });

  it("leaves Escape in another provider's key field to that field, which clears the key", async () => {
    const host = await mount();
    click(host.querySelector<HTMLElement>('[data-voice-byok-edit="xai"]'));
    click(removeButton(host, "openai"));
    const input = host.querySelector<HTMLInputElement>('[data-voice-byok-input="xai"]');
    if (!input) throw new Error("key field missing");
    input.value = "typed-key";
    input.focus();
    act(() => {
      input.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
    });
    expect(input.value).toBe("");
    expect(host.querySelector('[data-voice-byok-input="xai"]')).toBeNull();
    expect(bars(host)).toHaveLength(1);
  });

  it("never carries an open confirmation over to another host", async () => {
    let endpoint = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    let changed: (next: typeof endpoint) => void = () => {};
    window.goat2Host = {
      ...endpoint,
      getHostEndpoint: () => endpoint,
      onHostEndpointChanged: (listener: typeof changed) => {
        changed = listener;
        return () => {};
      },
    };
    const host = await mount();
    click(removeButton(host, "openai"));
    expect(bars(host)).toHaveLength(1);
    // The desktop app switches hosts: the store starts over while the card stays on the page.
    endpoint = { wsUrl: "ws://127.0.0.1:3874/ws", token: "tok-other" };
    act(() => changed(endpoint));
    await settle();
    expect(removeButton(host, "openai")).not.toBeNull();
    expect(bars(host)).toHaveLength(0);
    expect(deletes).toEqual([]);
  });

  it("leaves the focus where the person went while the key was being removed", async () => {
    const host = await mount();
    const elsewhere = document.createElement("input");
    document.body.appendChild(elsewhere);
    click(removeButton(host, "openai"));
    click(accept(host));
    elsewhere.focus();
    await settle();
    expect(removeButton(host, "openai")).toBeNull();
    expect(document.activeElement).toBe(elsewhere);
    elsewhere.remove();
  });

  it("keeps the bar open with the host's reason when the removal fails", async () => {
    failDelete = true;
    const host = await mount();
    click(removeButton(host, "openai"));
    click(accept(host));
    await settle();
    expect(bars(host)[0]?.querySelector('[role="alert"]')?.textContent).toBe("Vault is locked");
    expect(removeButton(host, "openai")).not.toBeNull();
  });
});

describe("isLiveVoiceByokCardVisible", () => {
  it("matches the states the card renders in", () => {
    expect(isLiveVoiceByokCardVisible({ phase: "idle" })).toBe(false);
    expect(isLiveVoiceByokCardVisible({ phase: "offline" })).toBe(false);
    expect(isLiveVoiceByokCardVisible({ phase: "error", message: "x", previous: null })).toBe(false);
    expect(isLiveVoiceByokCardVisible({ phase: "error", message: "x", previous: config(true) })).toBe(true);
    expect(isLiveVoiceByokCardVisible({ phase: "loading", previous: null })).toBe(true);
    expect(isLiveVoiceByokCardVisible({ phase: "loaded", config: config(true) })).toBe(true);
  });
});
