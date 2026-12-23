// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { captureLocationAuthToken, resetCapturedHostAuthTokenForTest } from "../host/hostHttpBase.ts";
import { resetLiveVoiceByokConfigForTest } from "../voice/liveVoiceByokApi.ts";
import {
  VoiceSettingsMain,
  fetchSpeechStatus,
  readVoicePreferences,
  resetSpeechStatusForTest,
  type SpeechCapabilityStatusPayload,
} from "./VoiceSettingsPage.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

/** Unmounts the page a test rendered, so the same test can render it again for another host. */
function unmountRendered(): void {
  cleanup?.();
  cleanup = null;
}

async function flushMicrotasks(): Promise<void> {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
    await Promise.resolve();
  });
}

beforeEach(() => {
  localStorage.clear();
  document.body.innerHTML = "";
  setWebLocaleForTest("en");
  delete (window as { goat2Host?: unknown }).goat2Host;
  resetSpeechStatusForTest();
  resetLiveVoiceByokConfigForTest();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  localStorage.clear();
  setWebLocaleForTest(null);
  delete (window as { goat2Host?: unknown }).goat2Host;
  resetSpeechStatusForTest();
  vi.restoreAllMocks();
});

describe("fetchSpeechStatus host bearer (#5538)", () => {
  afterEach(() => {
    resetCapturedHostAuthTokenForTest();
    window.history.replaceState(null, "", "/");
  });

  it("sends the bearer captured from #token= after bootstrap scrubbed the URL", async () => {
    window.history.replaceState(null, "", "/?host=ws://127.0.0.1:3873/ws#token=frag-voice");
    expect(captureLocationAuthToken()).toBe("frag-voice");
    expect(window.location.hash).toBe("");
    const payload: SpeechCapabilityStatusPayload = {
      backendAttached: true,
      state: "ready",
      accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
      activeSessions: 0,
      modelsDir: "speech/models",
      models: [],
    };
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(JSON.stringify(payload), { status: 200, headers: { "Content-Type": "application/json" } }),
    );
    const result = await fetchSpeechStatus(fetchMock as unknown as typeof fetch);
    expect(result.kind).toBe("ok");
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:3873/api/speech/status");
    expect((init.headers as Record<string, string>)["Authorization"]).toBe("Bearer frag-voice");
  });
});

describe("VoiceSettingsMain", () => {
  it("shows honest offline state without fake-active dictation toggles or shortcut badges", async () => {
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector('[data-settings-page="voice"]')).not.toBeNull();
    expect(host.textContent).toContain("Host offline");
    expect(host.querySelector("[data-voice-models-empty]")).not.toBeNull();
    expect(host.querySelectorAll("[title]").length).toBe(0);

    // No active preference controls or fake "Push-to-talk On" badge when engine is not ready
    expect(host.querySelector("[data-voice-preferences-card]")).toBeNull();
    expect(host.querySelector("[data-voice-language-select]")).toBeNull();
    expect(host.querySelectorAll('[role="switch"]').length).toBe(0);
    expect(host.querySelector("[data-voice-ptt-shortcut]")).toBeNull();

    const notice = host.querySelector("[data-voice-unavailable-notice]");
    expect(notice).not.toBeNull();
    expect(notice?.textContent).toContain("Dictation controls are currently unavailable");
  });

  it("hides interactive controls when unavailable in EN/KO, and unlocks preferences & models when ready", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };

    const unavailablePayload: SpeechCapabilityStatusPayload = {
      backendAttached: false,
      state: "unavailable",
      reason: "No local speech transcription engine is attached yet.",
      accelerator: {
        gpuAvailable: false,
        activeBackend: { kind: "cpu" },
        fallbackActive: false,
        recentCrashCount: 0,
      },
      activeSessions: 0,
      modelsDir: "speech/models",
      models: [],
    };

    const readyPayload: SpeechCapabilityStatusPayload = {
      backendAttached: true,
      state: "ready",
      accelerator: {
        gpuAvailable: true,
        activeBackend: { kind: "cpu" },
        fallbackActive: true,
        fallbackReason: "GPU initialization failed",
        recentCrashCount: 1,
      },
      activeSessions: 2,
      modelsDir: "speech/models",
      models: [{ filename: "parakeet-en-0.6b.gguf", sizeBytes: 4_194_304 }],
    };

    let callCount = 0;
    const fetchMock = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      callCount += 1;
      expect(String(input)).toBe("http://127.0.0.1:3873/api/speech/status");
      const headers = init?.headers as Record<string, string> | undefined;
      expect(headers?.["Authorization"]).toBe("Bearer tok-voice");
      const body = callCount === 1 ? unavailablePayload : readyPayload;
      return new Response(JSON.stringify(body), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });

    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Unavailable");
    expect(host.textContent).toContain("No local speech transcription engine is attached yet.");
    expect(host.querySelector("[data-voice-models-empty]")).not.toBeNull();
    expect(host.querySelector("[data-voice-models-dir]")?.textContent).toBe("speech/models");
    expect(host.querySelector<HTMLElement>("[data-voice-models-empty]")?.style.border).toBe("");

    // Unavailable state MUST NOT present fake active toggles or "Push-to-talk On"
    expect(host.querySelector("[data-voice-preferences-card]")).toBeNull();
    expect(host.querySelectorAll('[role="switch"]').length).toBe(0);
    expect(host.querySelector("[data-voice-ptt-shortcut]")).toBeNull();
    expect(host.querySelector("[data-voice-unavailable-notice]")?.textContent).toContain(
      "Dictation controls are currently unavailable",
    );

    // Switch to Korean and verify localized labels + unavailable notice
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(host.textContent).toContain("로컬 음성 인식 엔진");
    expect(host.textContent).toContain("아직 설치된 로컬 음성 모델이 없어요");
    expect(host.querySelector("[data-voice-unavailable-notice]")?.textContent).toContain(
      "받아쓰기 설정을 아직 사용할 수 없어요",
    );

    // Click Refresh -> loads ready payload with fallback badge, installed model, & preferences card
    act(() => {
      setWebLocaleForTest("en");
    });
    const refreshBtn = host.querySelector<HTMLButtonElement>("[data-voice-refresh]")!;
    act(() => {
      refreshBtn.click();
    });
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain("Ready");
    expect(host.textContent).toContain("CPU fallback active");
    expect(host.textContent).toContain("1 installed model");
    const modelRow = host.querySelector('[data-voice-model-row="parakeet-en-0.6b.gguf"]');
    expect(modelRow).not.toBeNull();
    expect(modelRow?.textContent).toContain("4.0 MB");
    // Models share one borderless recessed tray inside the card: no bordered box per row (DESIGN.md NO 6).
    const modelsTray = host.querySelector<HTMLElement>("[data-voice-models-list]");
    expect(modelsTray?.contains(modelRow)).toBe(true);
    expect(modelsTray?.style.border).toBe("");
    expect((modelRow as HTMLElement).style.border).toBe("");
    expect((modelRow as HTMLElement).style.borderRadius).toBe("");

    // Preferences card is now rendered, push-to-talk defaults to false, and changes persist cleanly
    expect(host.querySelector("[data-voice-unavailable-notice]")).toBeNull();
    expect(host.querySelector("[data-voice-preferences-card]")).not.toBeNull();

    const langSelect = host.querySelector<HTMLSelectElement>("[data-voice-language-select]")!;
    expect(langSelect.value).toBe("auto");
    const pttToggle = host.querySelector<HTMLButtonElement>('[data-voice-toggle="push-to-talk"]')!;
    const autoToggle = host.querySelector<HTMLButtonElement>(
      '[data-voice-toggle="transcribe-after-stop"]',
    )!;
    expect(pttToggle.getAttribute("aria-checked")).toBe("false");
    expect(host.querySelector("[data-voice-ptt-shortcut]")).toBeNull();
    expect(autoToggle.getAttribute("aria-checked")).toBe("true");

    act(() => {
      langSelect.value = "ko";
      langSelect.dispatchEvent(new Event("change", { bubbles: true }));
      pttToggle.click();
      autoToggle.click();
    });

    expect(pttToggle.getAttribute("aria-checked")).toBe("true");
    expect(host.querySelector("[data-voice-ptt-shortcut]")).not.toBeNull();
    expect(readVoicePreferences()).toEqual({
      language: "ko",
      pushToTalkEnabled: true,
      transcribeAfterStop: false,
    });
  });

  it("follows a preference change made in another tab while the page is open", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      new Response(
        JSON.stringify({
          backendAttached: true,
          state: "ready",
          accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
          activeSessions: 0,
          models: [],
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    const langSelect = host.querySelector<HTMLSelectElement>("[data-voice-language-select]")!;
    expect(langSelect.value).toBe("auto");

    act(() => {
      localStorage.setItem(
        "goat2:voice-preferences:v1",
        JSON.stringify({ language: "ja", pushToTalkEnabled: false, transcribeAfterStop: false }),
      );
      window.dispatchEvent(new StorageEvent("storage", { key: "goat2:voice-preferences:v1" }));
    });
    expect(langSelect.value).toBe("ja");
    expect(
      host.querySelector('[data-voice-toggle="transcribe-after-stop"]')?.getAttribute("aria-checked"),
    ).toBe("false");
  });

  it("renders unified realtime live voice controls when liveVoice capabilities are available", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    vi.spyOn(globalThis, "fetch").mockImplementation(async () =>
      new Response(
        JSON.stringify({
          backendAttached: true,
          state: "ready",
          accelerator: {
            gpuAvailable: false,
            activeBackend: { kind: "cpu" },
            fallbackActive: false,
            recentCrashCount: 0,
          },
          activeSessions: 0,
          models: [],
          liveVoice: {
            consumerOauthProxyingAllowed: false,
            modes: ["thread_live", "bot_live"],
            transports: [
              {
                transport: "codex_webrtc_v3_byos",
                available: true,
                authPolicy: "official_app_server_only",
                byokProviders: [],
                voices: ["marin", "cedar"],
              },
              {
                transport: "byok_realtime",
                available: true,
                authPolicy: "explicit_api_key_only",
                byokProviders: ["openai"],
                voices: ["marin", "cedar"],
              },
              {
                transport: "composable_pipeline",
                available: true,
                authPolicy: "local_only",
                byokProviders: [],
                voices: ["marin"],
              },
            ],
            activeSessionCount: 0,
            maxConcurrentSessions: 4,
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector("[data-voice-live-card]")).not.toBeNull();
    expect(host.querySelector("[data-voice-live-oauth-guard]")).not.toBeNull();
    const transportSelect = host.querySelector<HTMLSelectElement>(
      "[data-voice-live-transport-select]",
    );
    expect(transportSelect?.value).toBe("auto");
    // The hidden clipboard copy exists only in the macOS desktop app; the browser shows no switch.
    expect(host.querySelector('[data-voice-toggle="stealth-paste-handoff"]')).toBeNull();
    expect(host.querySelector("[data-voice-live-byok-select]")).toBeNull();
  });

  it("offers the connection and voice controls on a host whose only usable Live connection is on the v2 wire", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    const unavailable = (transport: string) => ({ transport, available: false, authPolicy: "local_only", byokProviders: [], voices: [] });
    const liveVoice = {
      consumerOauthProxyingAllowed: false,
      modes: ["thread_live", "bot_live"],
      // No v1 connection can be used on this host.
      transports: ["codex_webrtc_v3_byos", "byok_realtime", "composable_pipeline"].map(unavailable),
      activeSessionCount: 0,
      maxConcurrentSessions: 4,
    };
    const status = {
      backendAttached: true,
      state: "ready",
      accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
      activeSessions: 0,
      models: [],
      liveVoice,
    };
    // The host as it answers: the v2 descriptor on its own route, beside the v1 capabilities and the status.
    const hostWith = (liveV2: unknown) => async (input: RequestInfo | URL) => {
      const url = String(input);
      const body = url.endsWith("/api/speech/live/v2/capabilities") ? liveV2 : url.endsWith("/api/speech/live/capabilities") ? liveVoice : status;
      return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
    };
    const descriptor = { transports: ["gemini_pcm"], providers: ["gemini"], canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [] };
    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(hostWith(descriptor));
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    const select = host.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]");
    expect(select).not.toBeNull();
    const option = (value: string) => select?.querySelector<HTMLOptionElement>('option[value="' + value + '"]');
    // Gemini is the one connection this host offers; the others are listed as unavailable.
    expect(option("gemini_live")).not.toBeNull();
    expect(option("gemini_live")?.disabled).toBe(false);
    expect(option("byok_realtime")?.disabled).toBe(true);
    expect(option("composable_pipeline")?.disabled).toBe(true);
    expect(host.querySelector("[data-voice-live-voice-select]")).not.toBeNull();
    act(() => {
      if (select) {
        select.value = "gemini_live";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      }
    });
    expect(JSON.stringify(localStorage)).toContain("gemini_live");
    unmountRendered();

    // The OpenAI route stays on v1 unless this browser opted in ("1"): a host whose only usable route is that v2 twin
    // offers no Live connection by default.
    resetSpeechStatusForTest();
    localStorage.clear();
    fetchSpy.mockImplementation(hostWith({ ...descriptor, transports: ["openai_webrtc"], providers: ["openai"] }));
    const held = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    expect(held.querySelector("[data-voice-live-transport-select]")).toBeNull();
    unmountRendered();

    // Opted in, a v2 descriptor that offers the OpenAI route enables that connection even without its v1 entry, and
    // a descriptor the host marked unavailable offers nothing.
    resetSpeechStatusForTest();
    localStorage.setItem("goat2:live-v2", "1");
    const second = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    const secondSelect = second.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]");
    expect(secondSelect?.querySelector<HTMLOptionElement>('option[value="byok_realtime"]')?.disabled).toBe(false);
    expect(secondSelect?.querySelector('option[value="gemini_live"]')).toBeNull();
    unmountRendered();

    resetSpeechStatusForTest();
    fetchSpy.mockImplementation(hostWith({ ...descriptor, transports: [], providers: [], unavailableReason: "transport_unavailable" }));
    const third = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    expect(third.querySelector("[data-voice-live-transport-select]")).toBeNull();
  });

  it("renders all 4 BYOK providers (ElevenLabs, OpenAI, Gemini, Grok) and scrubs key inputs on save", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    const byokConfig = {
      consumerOauthProxyingAllowed: false,
      providers: [
        {
          provider: "elevenlabs",
          label: "ElevenLabs",
          hasStoredKey: false,
          keySource: "none",
          ready: false,
          supportsRealtime: false,
          supportsStt: true,
          supportsTts: true,
          defaultVoice: "JBFqnCBsd6RMkjVDRZzb",
          voices: [
            { id: "JBFqnCBsd6RMkjVDRZzb", name: "George", category: "premade" },
            { id: "21m00Tcm4TlvDq8ikWAM", name: "Rachel", category: "premade" },
          ],
        },
        {
          provider: "openai",
          label: "OpenAI",
          hasStoredKey: true,
          keySource: "vault",
          ready: true,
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
          hasStoredKey: true,
          keySource: "vault",
          ready: true,
          supportsRealtime: true,
          supportsStt: true,
          supportsTts: true,
          defaultVoice: "eve",
          voices: [
            { id: "eve", name: "Eve", category: "realtime" },
            { id: "ara", name: "Ara", category: "realtime" },
          ],
        },
      ],
      settings: {
        hearingProvider: "local",
        speakingProvider: "auto",
        voices: {},
        models: {},
      },
    };
    const savedBodies: string[] = [];
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = String(input);
      if (url.endsWith("/api/speech/live/providers/elevenlabs/key") && init?.method === "PUT") {
        savedBodies.push(String(init.body));
        const next = {
          ...byokConfig,
          providers: byokConfig.providers.map((p) =>
            p.provider === "elevenlabs"
              ? { ...p, hasStoredKey: true, keySource: "vault", ready: true }
              : p,
          ),
          settings: {
            ...byokConfig.settings,
            hearingProvider: "elevenlabs",
            speakingProvider: "elevenlabs",
          },
        };
        return new Response(JSON.stringify(next), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.endsWith("/api/speech/live/providers")) {
        return new Response(JSON.stringify(byokConfig), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.endsWith("/api/speech/live/capabilities")) {
        return new Response(
          JSON.stringify({
            consumerOauthProxyingAllowed: false,
            modes: ["thread_live", "bot_live"],
            transports: [
              {
                transport: "codex_webrtc_v3_byos",
                available: false,
                authPolicy: "official_app_server_only",
                byokProviders: [],
                voices: [],
              },
              {
                transport: "byok_realtime",
                available: true,
                authPolicy: "explicit_api_key_only",
                byokProviders: ["openai"],
                voices: ["marin"],
              },
              {
                transport: "composable_pipeline",
                available: false,
                authPolicy: "local_only",
                byokProviders: [],
                voices: [],
              },
            ],
            activeSessionCount: 0,
            maxConcurrentSessions: 4,
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/api/speech/live/v2/capabilities")) {
        return new Response(
          JSON.stringify({
            transports: ["xai_pcm"],
            providers: ["xai"],
            canType: true,
            canSaveSummary: false,
            workScopes: ["thread"],
            playbackFeedback: false,
            observations: [],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(
        JSON.stringify({
          backendAttached: false,
          state: "unavailable",
          accelerator: {
            gpuAvailable: false,
            activeBackend: { kind: "cpu" },
            fallbackActive: false,
            recentCrashCount: 0,
          },
          activeSessions: 0,
          models: [],
          liveVoice: {
            consumerOauthProxyingAllowed: false,
            modes: ["thread_live", "bot_live"],
            transports: [
              {
                transport: "codex_webrtc_v3_byos",
                available: false,
                authPolicy: "official_app_server_only",
                byokProviders: [],
                voices: [],
              },
              {
                transport: "byok_realtime",
                available: true,
                authPolicy: "explicit_api_key_only",
                byokProviders: ["openai"],
                voices: ["marin"],
              },
              {
                transport: "composable_pipeline",
                available: false,
                authPolicy: "local_only",
                byokProviders: [],
                voices: [],
              },
            ],
            activeSessionCount: 0,
            maxConcurrentSessions: 4,
          },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector("[data-voice-live-byok-card]")).not.toBeNull();
    expect(host.querySelector('[data-voice-byok-provider="elevenlabs"]')).not.toBeNull();
    expect(host.querySelector('[data-voice-byok-provider="openai"]')).not.toBeNull();
    expect(host.querySelector('[data-voice-byok-provider="gemini"]')).not.toBeNull();
    expect(host.querySelector('[data-voice-byok-provider="xai"]')).not.toBeNull();
    expect(host.querySelector("[data-voice-live-grok]")).not.toBeNull();

    const addButton = host.querySelector<HTMLButtonElement>('[data-voice-byok-edit="elevenlabs"]');
    expect(addButton).not.toBeNull();
    act(() => {
      addButton?.click();
    });
    const input = host.querySelector<HTMLInputElement>('[data-voice-byok-input="elevenlabs"]');
    expect(input?.type).toBe("password");
    if (input) input.value = "sk_elevenlabs_ui_test_0123456789abcd";
    const form = input?.closest("form");
    expect(form).not.toBeNull();
    act(() => {
      form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    });
    await flushMicrotasks();

    expect(savedBodies).toEqual([JSON.stringify({ apiKey: "sk_elevenlabs_ui_test_0123456789abcd" })]);
    expect(host.querySelector('[data-voice-byok-input="elevenlabs"]')).toBeNull();
    expect(host.textContent).not.toContain("sk_elevenlabs_ui_test");
  });
});

describe("VoiceSettingsMain recovery", () => {
  const speech = (extra: Record<string, unknown> = {}) => ({
    backendAttached: false,
    state: "unavailable",
    accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
    activeSessions: 0,
    modelsDir: "/srv/goat/speech/models",
    models: [],
    ...extra,
  });
  const liveVoice = { consumerOauthProxyingAllowed: false, modes: [], transports: [], activeSessionCount: 0, maxConcurrentSessions: 4 };
  const byok = {
    consumerOauthProxyingAllowed: false,
    providers: [],
    settings: { hearingProvider: "local", speakingProvider: "auto", voices: {}, models: {} },
  };
  /** Answers by path; a number is an HTTP status with no body. */
  const serve = (routes: { status: unknown; providers?: unknown }) => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };
    return vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
      const url = String(input);
      const body = url.endsWith("/api/speech/status")
        ? routes.status
        : url.endsWith("/api/speech/live/providers")
          ? (routes.providers ?? 404)
          : 404;
      return typeof body === "number" ? new Response("{}", { status: body }) : new Response(JSON.stringify(body), { status: 200 });
    });
  };
  const settle = async () => {
    for (let i = 0; i < 4; i += 1) await flushMicrotasks();
  };
  const click = async (host: HTMLElement, selector: string) => {
    const target = host.querySelector<HTMLButtonElement>(selector);
    expect(target).not.toBeNull();
    act(() => target?.click());
    await settle();
  };

  it("shows a failed status check as an alert whose Retry reads the status again", async () => {
    const routes: { status: unknown } = { status: 503 };
    serve(routes);
    const host = render(createElement(VoiceSettingsMain));
    await settle();
    const alert = host.querySelector('[data-voice-engine-error] [role="alert"]');
    expect(alert?.textContent).toContain("Could not check the speech engine");
    expect(alert?.textContent).toContain("Speech status request failed (503)");
    // The button is beside the announced message, never part of it.
    expect(alert?.querySelector("button")).toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).toBeNull();

    routes.status = speech();
    await click(host, "[data-voice-engine-retry]");
    expect(host.querySelector("[data-voice-engine-error]")).toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).not.toBeNull();
    expect(document.activeElement).toBe(host.querySelector("[data-voice-engine-card]"));

    // A later failure is said too, beside the last known status.
    routes.status = 500;
    await click(host, "[data-voice-refresh]");
    expect(host.querySelector("[data-voice-engine-error]")).not.toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).not.toBeNull();
  });

  it("offers Refresh status in the empty state, and the provider key jump only while that card is on the page", async () => {
    const routes: { status: unknown; providers?: unknown } = { status: speech({ liveVoice }), providers: byok };
    serve(routes);
    const host = render(createElement(VoiceSettingsMain));
    await settle();
    const card = host.querySelector<HTMLElement>("[data-voice-live-byok-card]");
    expect(card).not.toBeNull();
    if (!card) return;
    card.scrollIntoView = vi.fn();
    await click(host, "[data-voice-models-provider-keys]");
    expect(card.scrollIntoView).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(card);

    routes.status = speech({ liveVoice, models: [{ filename: "a.gguf", sizeBytes: 1 }] });
    await click(host, "[data-voice-models-refresh]");
    expect(host.querySelector("[data-voice-models-empty]")).toBeNull();
    expect(host.querySelector('[data-voice-model-row="a.gguf"]')).not.toBeNull();
  });

  it("leaves the provider key jump out offline and when the key card could not load, then brings it back on refresh", async () => {
    const offline = render(createElement(VoiceSettingsMain));
    await settle();
    expect(offline.querySelector("[data-voice-models-refresh]")).not.toBeNull();
    expect(offline.querySelector("[data-voice-models-provider-keys]")).toBeNull();
    unmountRendered();

    resetSpeechStatusForTest();
    const routes: { status: unknown; providers?: unknown } = { status: speech({ liveVoice }), providers: 500 };
    serve(routes);
    const host = render(createElement(VoiceSettingsMain));
    await settle();
    expect(host.querySelector("[data-voice-live-byok-card]")).toBeNull();
    expect(host.querySelector("[data-voice-models-provider-keys]")).toBeNull();
    routes.providers = byok;
    await click(host, "[data-voice-refresh]");
    expect(host.querySelector("[data-voice-live-byok-card]")).not.toBeNull();
    expect(host.querySelector("[data-voice-models-provider-keys]")).not.toBeNull();
  });

  it("copies the models folder path and says when the clipboard refused or is missing", async () => {
    serve({ status: speech() });
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      const host = render(createElement(VoiceSettingsMain));
      await settle();
      const failed = () => host.querySelector('[data-voice-models-dir-copy-failed][role="alert"]');
      await click(host, "[data-voice-models-dir-copy]");
      expect(writeText).toHaveBeenCalledWith("/srv/goat/speech/models");
      expect(host.querySelector("[data-voice-models-dir-copy]")?.textContent).toBe("Copied");
      expect(failed()).toBeNull();
      await click(host, "[data-voice-models-dir-copy]");
      expect(failed()?.textContent).toBe("Could not copy. Select the path and copy it yourself.");
      expect(host.querySelector("[data-voice-models-dir-copy]")?.textContent).toBe("Copy path");
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: undefined });
      await click(host, "[data-voice-models-dir-copy]");
      expect(failed()).not.toBeNull();
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });
});
