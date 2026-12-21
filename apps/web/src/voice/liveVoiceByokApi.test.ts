// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveVoiceByokConfigSnapshot } from "@goat2/contracts-rs";
import {
  fetchLiveVoiceByokConfig,
  fetchLiveVoiceProviderVoices,
  removeLiveVoiceProviderKey,
  resetLiveVoiceByokConfigForTest,
  saveLiveVoiceProviderKey,
  updateLiveVoiceHostSettings,
} from "./liveVoiceByokApi.ts";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { speakModularLiveTts, stopModularLiveTts } from "./liveVoiceTts.ts";

const sampleSnapshot = (
  overrides?: Partial<LiveVoiceByokConfigSnapshot>,
): LiveVoiceByokConfigSnapshot => ({
  consumerOauthProxyingAllowed: false,
  providers: [
    {
      provider: "elevenlabs",
      label: "ElevenLabs",
      hasStoredKey: true,
      keySource: "vault",
      ready: true,
      supportsRealtime: false,
      supportsStt: true,
      supportsTts: true,
      defaultVoice: "JBFqnCBsd6RMkjVDRZzb",
      voices: [{ id: "JBFqnCBsd6RMkjVDRZzb", name: "George", category: "premade" }],
    },
    {
      provider: "openai",
      label: "OpenAI",
      hasStoredKey: false,
      keySource: "none",
      ready: false,
      supportsRealtime: true,
      supportsStt: true,
      supportsTts: true,
      defaultVoice: "marin",
      voices: [{ id: "marin", name: "Marin", category: "realtime" }],
    },
    {
      provider: "gemini",
      label: "Gemini",
      hasStoredKey: false,
      keySource: "none",
      ready: false,
      supportsRealtime: true,
      supportsStt: true,
      supportsTts: true,
      defaultVoice: "Kore",
      voices: [{ id: "Kore", name: "Kore", category: "prebuilt" }],
    },
    {
      provider: "xai",
      label: "Grok (xAI)",
      hasStoredKey: false,
      keySource: "none",
      ready: false,
      supportsRealtime: true,
      supportsStt: true,
      supportsTts: true,
      defaultVoice: "eve",
      voices: [{ id: "eve", name: "Eve", category: "realtime" }],
    },
  ],
  settings: {
    hearingProvider: "elevenlabs",
    speakingProvider: "elevenlabs",
    voices: { elevenlabs: "JBFqnCBsd6RMkjVDRZzb" },
    models: {},
  },
  ...overrides,
});

describe("liveVoiceByokApi", () => {
  beforeEach(() => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-byok" };
    resetLiveVoiceByokConfigForTest();
    resetLiveVoiceCapabilitiesForTest();
  });

  afterEach(() => {
    stopModularLiveTts();
    vi.restoreAllMocks();
    delete window.goat2Host;
  });

  it("fetches, saves, updates, and removes BYOK keys with bearer auth", async () => {
    const calls: Array<{ url: string; method: string; auth: string | null; body?: string | undefined }> = [];
    const mockFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input);
      const headers = new Headers(init?.headers);
      calls.push({
        url,
        method: init?.method ?? "GET",
        auth: headers.get("Authorization"),
        body: typeof init?.body === "string" ? init.body : undefined,
      });
      if (url.endsWith("/voices")) {
        return new Response(
          JSON.stringify([{ id: "21m00Tcm4TlvDq8ikWAM", name: "Rachel", category: "premade" }]),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(JSON.stringify(sampleSnapshot()), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    }) as unknown as typeof fetch;

    const loaded = await fetchLiveVoiceByokConfig(mockFetch);
    expect(loaded.kind).toBe("ok");

    const saved = await saveLiveVoiceProviderKey(
      "elevenlabs",
      "el-fixture-key-not-real-12345678",
      mockFetch,
    );
    expect(saved.providers[0]?.hasStoredKey).toBe(true);
    expect(calls.some((c) => c.method === "PUT" && c.url.endsWith("/providers/elevenlabs/key"))).toBe(
      true,
    );
    expect(calls.every((c) => c.auth === "Bearer tok-byok")).toBe(true);

    const voices = await fetchLiveVoiceProviderVoices("elevenlabs", mockFetch);
    expect(voices).toHaveLength(1);
    expect(voices[0]?.name).toBe("Rachel");

    await updateLiveVoiceHostSettings(
      {
        hearingProvider: "xai",
        speakingProvider: "xai",
        voices: { xai: "ara" },
        models: {},
      },
      mockFetch,
    );
    expect(calls.some((c) => c.method === "PUT" && c.url.endsWith("/api/speech/live/settings"))).toBe(
      true,
    );

    await removeLiveVoiceProviderKey("elevenlabs", mockFetch);
    expect(
      calls.some((c) => c.method === "DELETE" && c.url.endsWith("/providers/elevenlabs/key")),
    ).toBe(true);
  });

  it("handles unavailable modular TTS cleanly without throwing", async () => {
    const mockFetch = vi.fn(async () => new Response("{}", { status: 503 })) as unknown as typeof fetch;
    const played = await speakModularLiveTts("Hello from GOAT", { fetchImpl: mockFetch });
    expect(played).toBe(false);
  });
});
