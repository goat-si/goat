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
const HOST = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-voice" };

function render(node: ReturnType<typeof createElement>) {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => root.render(node));
  cleanup = () => { act(() => root.unmount()); host.remove(); };
  return host;
}

function unmountRendered(): void { cleanup?.(); cleanup = null; }

async function flushMicrotasks(rounds = 1): Promise<void> {
  for (let i = 0; i < rounds; i += 1) {
    await act(async () => { await Promise.resolve(); await Promise.resolve(); await Promise.resolve(); });
  }
}

const jsonRes = (body: unknown, status = 200) =>
  new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });

const makeSpeechStatus = (overrides: Omit<Partial<SpeechCapabilityStatusPayload>, "modelsDir"> & { modelsDir?: string | undefined } & Record<string, unknown> = {}): SpeechCapabilityStatusPayload => {
  const { modelsDir, ...rest } = overrides;
  const hasModelsDir = "modelsDir" in overrides;
  return {
    backendAttached: true,
    state: "ready",
    accelerator: { gpuAvailable: false, activeBackend: { kind: "cpu" }, fallbackActive: false, recentCrashCount: 0 },
    activeSessions: 0,
    ...(!hasModelsDir ? { modelsDir: "speech/models" } : modelsDir !== undefined ? { modelsDir } : {}),
    models: [],
    ...rest,
  };
};

const makeTransport = (
  transport: string,
  available: boolean,
  authPolicy = "local_only",
  byokProviders: string[] = [],
  voices: string[] = [],
) => ({ transport, available, authPolicy, byokProviders, voices });

const makeLiveVoice = (
  transports: unknown[] = [],
  modes: Array<"thread_live" | "bot_live"> = ["thread_live", "bot_live"],
): NonNullable<SpeechCapabilityStatusPayload["liveVoice"]> => ({
  consumerOauthProxyingAllowed: false,
  modes,
  transports: transports as NonNullable<SpeechCapabilityStatusPayload["liveVoice"]>["transports"],
  activeSessionCount: 0,
  maxConcurrentSessions: 4,
});

const makeByokProvider = (
  provider: string,
  label: string,
  defaultVoice: string,
  voices: Array<{ id: string; name: string; category: string }>,
  opts: { hasStoredKey?: boolean; supportsRealtime?: boolean } = {},
) => ({
  provider,
  label,
  hasStoredKey: opts.hasStoredKey ?? false,
  keySource: opts.hasStoredKey ? "vault" : "none",
  ready: opts.hasStoredKey ?? false,
  supportsRealtime: opts.supportsRealtime ?? true,
  supportsStt: true,
  supportsTts: true,
  defaultVoice,
  voices,
});

const serveRoutes = (routes: { status: unknown; providers?: unknown; live?: unknown; liveV2?: unknown }) => {
  window.goat2Host = HOST;
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = String(input);
    const body = url.endsWith("/api/speech/status") ? routes.status
      : url.endsWith("/api/speech/live/providers") ? (routes.providers ?? 404)
      : url.endsWith("/api/speech/live/v2/capabilities") ? (routes.liveV2 ?? 404)
      : url.endsWith("/api/speech/live/capabilities") ? (routes.live ?? 404)
      : 404;
    return typeof body === "number" ? new Response("{}", { status: body }) : jsonRes(body);
  });
};

const clickAndSettle = async (host: HTMLElement, selector: string) => {
  const target = host.querySelector<HTMLButtonElement>(selector);
  expect(target).not.toBeNull();
  act(() => target?.click());
  await flushMicrotasks(4);
};

beforeEach(() => {
  localStorage.clear();
  document.body.innerHTML = "";
  setWebLocaleForTest("en");
  delete (window as { goat2Host?: unknown }).goat2Host;
  resetSpeechStatusForTest();
  resetLiveVoiceByokConfigForTest();
});

afterEach(() => {
  unmountRendered();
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
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) => jsonRes(makeSpeechStatus()));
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
    expect(host.querySelectorAll("[title]")).toHaveLength(0);
    expect(host.querySelector("[data-voice-preferences-card]")).toBeNull();
    expect(host.querySelector("[data-voice-language-select]")).toBeNull();
    expect(host.querySelectorAll('[role="switch"]')).toHaveLength(0);
    expect(host.querySelector("[data-voice-ptt-shortcut]")).toBeNull();
    expect(host.querySelector("[data-voice-unavailable-notice]")?.textContent).toContain(
      "Dictation controls are currently unavailable",
    );
  });

  it("hides interactive controls when unavailable in EN/KO, and unlocks preferences & models when ready", async () => {
    window.goat2Host = HOST;
    const unavailablePayload = makeSpeechStatus({
      backendAttached: false, state: "unavailable", reason: "No local speech transcription engine is attached yet.",
    });
    const readyPayload = makeSpeechStatus({
      accelerator: { gpuAvailable: true, activeBackend: { kind: "cpu" }, fallbackActive: true, fallbackReason: "GPU initialization failed", recentCrashCount: 1 },
      activeSessions: 2,
      models: [{ filename: "parakeet-en-0.6b.gguf", sizeBytes: 4_194_304 }],
    });

    let callCount = 0;
    const fetchMock = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      callCount += 1;
      expect(String(input)).toBe("http://127.0.0.1:3873/api/speech/status");
      expect((init?.headers as Record<string, string> | undefined)?.["Authorization"]).toBe("Bearer tok-voice");
      return jsonRes(callCount === 1 ? unavailablePayload : readyPayload);
    });

    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(1);
    expect(host.textContent).toContain("Unavailable");
    expect(host.textContent).toContain("No local speech transcription engine is attached yet.");
    expect(host.querySelector("[data-voice-models-empty]")).not.toBeNull();
    expect(host.querySelector("[data-voice-models-dir]")?.textContent).toBe("speech/models");
    expect(host.querySelector("[data-voice-preferences-card]")).toBeNull();
    expect(host.querySelectorAll('[role="switch"]')).toHaveLength(0);
    expect(host.querySelector("[data-voice-ptt-shortcut]")).toBeNull();
    expect(host.querySelector("[data-voice-unavailable-notice]")?.textContent).toContain(
      "Dictation controls are currently unavailable",
    );

    act(() => setWebLocaleForTest("ko"));
    expect(host.textContent).toContain("로컬 음성 인식 엔진");
    expect(host.textContent).toContain("아직 설치된 로컬 음성 모델이 없어요");
    expect(host.querySelector("[data-voice-unavailable-notice]")?.textContent).toContain(
      "받아쓰기 설정을 아직 사용할 수 없어요",
    );

    act(() => setWebLocaleForTest("en"));
    act(() => host.querySelector<HTMLButtonElement>("[data-voice-refresh]")!.click());
    await flushMicrotasks();

    expect(fetchMock).toHaveBeenCalledTimes(2);
    for (const text of ["Ready", "CPU fallback active", "1 installed model"]) expect(host.textContent).toContain(text);
    const modelRow = host.querySelector('[data-voice-model-row="parakeet-en-0.6b.gguf"]');
    expect(modelRow?.textContent).toContain("4.0 MB");
    expect(host.querySelector("[data-voice-models-list]")?.contains(modelRow)).toBe(true);

    expect(host.querySelector("[data-voice-unavailable-notice]")).toBeNull();
    expect(host.querySelector("[data-voice-preferences-card]")).not.toBeNull();

    const langSelect = host.querySelector<HTMLSelectElement>("[data-voice-language-select]")!;
    const pttToggle = host.querySelector<HTMLButtonElement>('[data-voice-toggle="push-to-talk"]')!;
    const autoToggle = host.querySelector<HTMLButtonElement>('[data-voice-toggle="transcribe-after-stop"]')!;
    expect(langSelect.value).toBe("auto");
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
    expect(readVoicePreferences()).toEqual({ language: "ko", pushToTalkEnabled: true, transcribeAfterStop: false });
  });

  it("follows a preference change made in another tab while the page is open", async () => {
    serveRoutes({ status: makeSpeechStatus({ modelsDir: undefined }) });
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
    expect(host.querySelector('[data-voice-toggle="transcribe-after-stop"]')?.getAttribute("aria-checked")).toBe("false");
  });

  it("renders unified realtime live voice controls when liveVoice capabilities are available", async () => {
    const liveVoice = makeLiveVoice([
      makeTransport("codex_webrtc_v3_byos", true, "official_app_server_only", [], ["marin", "cedar"]),
      makeTransport("byok_realtime", true, "explicit_api_key_only", ["openai"], ["marin", "cedar"]),
      makeTransport("composable_pipeline", true, "local_only", [], ["marin"]),
    ]);
    serveRoutes({ status: makeSpeechStatus({ liveVoice }), live: liveVoice });
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector("[data-voice-live-card]")).not.toBeNull();
    expect(host.querySelector("[data-voice-live-oauth-guard]")).not.toBeNull();
    expect(host.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]")?.value).toBe("auto");
    expect(host.querySelector('[data-voice-toggle="stealth-paste-handoff"]')).toBeNull();
    expect(host.querySelector("[data-voice-live-byok-select]")).toBeNull();
  });

  it("offers the connection and voice controls on a host whose only usable Live connection is on the v2 wire", async () => {
    const liveVoice = makeLiveVoice(
      ["codex_webrtc_v3_byos", "byok_realtime", "composable_pipeline"].map((t) => makeTransport(t, false)),
    );
    const descriptor = {
      transports: ["gemini_pcm"], providers: ["gemini"], canType: true,
      canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [],
    };
    const routes: { status: unknown; live: unknown; liveV2: unknown } = {
      status: makeSpeechStatus({ liveVoice }), live: liveVoice, liveV2: descriptor,
    };
    serveRoutes(routes);

    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    const select = host.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]");
    expect(select).not.toBeNull();
    const option = (value: string) => select?.querySelector<HTMLOptionElement>(`option[value="${value}"]`);
    expect(option("gemini_live")?.disabled).toBe(false);
    expect(option("byok_realtime")?.disabled).toBe(true);
    expect(option("composable_pipeline")?.disabled).toBe(true);
    expect(host.querySelector("[data-voice-live-voice-select]")).not.toBeNull();
    act(() => {
      if (select) { select.value = "gemini_live"; select.dispatchEvent(new Event("change", { bubbles: true })); }
    });
    expect(JSON.stringify(localStorage)).toContain("gemini_live");
    unmountRendered();

    // Kill switch disables v2 descriptor
    resetSpeechStatusForTest();
    localStorage.setItem("goat2:live-v2", "0");
    routes.liveV2 = { ...descriptor, transports: ["openai_webrtc"], providers: ["openai"] };
    const off = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    expect(off.querySelector("[data-voice-live-transport-select]")).toBeNull();
    unmountRendered();

    // OpenAI v2 route enables byok_realtime without gemini_live
    resetSpeechStatusForTest();
    localStorage.clear();
    const second = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    const secondSelect = second.querySelector<HTMLSelectElement>("[data-voice-live-transport-select]");
    expect(secondSelect?.querySelector<HTMLOptionElement>('option[value="byok_realtime"]')?.disabled).toBe(false);
    expect(secondSelect?.querySelector('option[value="gemini_live"]')).toBeNull();
    unmountRendered();

    // Unavailable v2 descriptor hides transport selector
    resetSpeechStatusForTest();
    routes.liveV2 = { ...descriptor, transports: [], providers: [], unavailableReason: "transport_unavailable" };
    const third = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();
    expect(third.querySelector("[data-voice-live-transport-select]")).toBeNull();
  });

  it("renders all 4 BYOK providers (ElevenLabs, OpenAI, Gemini, Grok) and scrubs key inputs on save", async () => {
    window.goat2Host = HOST;
    const byokConfig = {
      consumerOauthProxyingAllowed: false,
      providers: [
        makeByokProvider("elevenlabs", "ElevenLabs", "JBFqnCBsd6RMkjVDRZzb", [
          { id: "JBFqnCBsd6RMkjVDRZzb", name: "George", category: "premade" },
        ], { supportsRealtime: false }),
        makeByokProvider("openai", "OpenAI", "marin", [{ id: "marin", name: "Marin", category: "realtime" }], { hasStoredKey: true }),
        makeByokProvider("gemini", "Gemini", "Kore", [{ id: "Kore", name: "Kore", category: "prebuilt" }]),
        makeByokProvider("xai", "Grok (xAI)", "eve", [
          { id: "eve", name: "Eve", category: "realtime" },
          { id: "ara", name: "Ara", category: "realtime" },
        ], { hasStoredKey: true }),
      ],
      settings: { hearingProvider: "local", speakingProvider: "auto", voices: {}, models: {} },
    };
    const liveVoice = makeLiveVoice([
      makeTransport("codex_webrtc_v3_byos", false, "official_app_server_only"),
      makeTransport("byok_realtime", true, "explicit_api_key_only", ["openai"], ["marin"]),
      makeTransport("composable_pipeline", false, "local_only"),
    ]);
    const savedBodies: string[] = [];
    vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url = String(input);
      if (url.endsWith("/api/speech/live/providers/elevenlabs/key") && init?.method === "PUT") {
        savedBodies.push(String(init.body));
        return jsonRes({
          ...byokConfig,
          providers: byokConfig.providers.map((p) =>
            p.provider === "elevenlabs" ? { ...p, hasStoredKey: true, keySource: "vault", ready: true } : p,
          ),
          settings: { ...byokConfig.settings, voices: { elevenlabs: "my_saved_id" } },
        });
      }
      if (url.endsWith("/live/tts")) return jsonRes({ code: "tts_voice_unavailable", message: "Select an account voice" }, 503);
      if (url.endsWith("/elevenlabs/voices")) return jsonRes([{ id: "new_id", name: "New voice" }]);
      if (url.endsWith("/api/speech/live/providers")) return jsonRes(byokConfig);
      if (url.endsWith("/api/speech/live/capabilities")) return jsonRes(liveVoice);
      if (url.endsWith("/api/speech/live/v2/capabilities")) {
        return jsonRes({
          transports: ["xai_pcm"], providers: ["xai"], canType: true,
          canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: [],
        });
      }
      return jsonRes(makeSpeechStatus({ backendAttached: false, state: "unavailable", liveVoice }));
    });

    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector("[data-voice-live-byok-card]")).not.toBeNull();
    for (const p of ["elevenlabs", "openai", "gemini", "xai"]) {
      expect(host.querySelector(`[data-voice-byok-provider="${p}"]`)).not.toBeNull();
    }
    expect(host.querySelector("[data-voice-live-grok]")).not.toBeNull();

    const voice = () => host.querySelector<HTMLInputElement>('[data-voice-byok-voice="elevenlabs"]')!;
    expect(voice().value).toBe("");
    const addButton = host.querySelector<HTMLButtonElement>('[data-voice-byok-edit="elevenlabs"]');
    expect(addButton).not.toBeNull();
    act(() => addButton?.click());
    const input = host.querySelector<HTMLInputElement>('[data-voice-byok-input="elevenlabs"]');
    expect(input?.type).toBe("password");
    if (input) input.value = "sk_elevenlabs_ui_test_0123456789abcd";
    const form = input?.closest("form");
    expect(form).not.toBeNull();
    act(() => { form?.dispatchEvent(new Event("submit", { bubbles: true, cancelable: true })); });
    await flushMicrotasks();

    expect(savedBodies).toEqual([JSON.stringify({ apiKey: "sk_elevenlabs_ui_test_0123456789abcd" })]);
    expect(host.querySelector('[data-voice-byok-input="elevenlabs"]')).toBeNull();
    expect(host.textContent).not.toContain("sk_elevenlabs_ui_test");
    expect(voice().value).toBe("my_saved_id");
    await clickAndSettle(host, '[data-voice-byok-refresh-voices="elevenlabs"]');
    expect(voice().value).toBe("my_saved_id");
    expect(host.querySelector('option[value="new_id"]')).not.toBeNull();
    await clickAndSettle(host, '[data-voice-byok-test="elevenlabs"]');
    expect(host.textContent).toContain("Select an account voice");
  });
});

describe("VoiceSettingsMain recovery", () => {
  const unavailableSpeech = (extra: Record<string, unknown> = {}) =>
    makeSpeechStatus({ backendAttached: false, state: "unavailable", modelsDir: "/srv/goat/speech/models", ...extra });
  const emptyLiveVoice = makeLiveVoice([], []);
  const emptyByok = {
    consumerOauthProxyingAllowed: false,
    providers: [],
    settings: { hearingProvider: "local", speakingProvider: "auto", voices: {}, models: {} },
  };

  it("shows a failed status check as an alert whose Retry reads the status again", async () => {
    const routes: { status: unknown } = { status: 503 };
    serveRoutes(routes);
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks(4);
    const alert = host.querySelector('[data-voice-engine-error] [role="alert"]');
    expect(alert?.textContent).toContain("Could not check the speech engine");
    expect(alert?.textContent).toContain("Speech status request failed (503)");
    expect(alert?.querySelector("button")).toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).toBeNull();

    routes.status = unavailableSpeech();
    await clickAndSettle(host, "[data-voice-engine-retry]");
    expect(host.querySelector("[data-voice-engine-error]")).toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).not.toBeNull();
    expect(document.activeElement).toBe(host.querySelector("[data-voice-engine-card]"));

    routes.status = 500;
    await clickAndSettle(host, "[data-voice-refresh]");
    expect(host.querySelector("[data-voice-engine-error]")).not.toBeNull();
    expect(host.querySelector("[data-voice-engine-detail]")).not.toBeNull();
  });

  it("offers Refresh status in the empty state, and the provider key jump only while that card is on the page", async () => {
    const routes: { status: unknown; providers?: unknown } = {
      status: unavailableSpeech({ liveVoice: emptyLiveVoice }), providers: emptyByok,
    };
    serveRoutes(routes);
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks(4);
    const card = host.querySelector<HTMLElement>("[data-voice-live-byok-card]");
    expect(card).not.toBeNull();
    if (!card) return;
    card.scrollIntoView = vi.fn();
    await clickAndSettle(host, "[data-voice-models-provider-keys]");
    expect(card.scrollIntoView).toHaveBeenCalledTimes(1);
    expect(document.activeElement).toBe(card);

    routes.status = unavailableSpeech({ liveVoice: emptyLiveVoice, models: [{ filename: "a.gguf", sizeBytes: 1 }] });
    await clickAndSettle(host, "[data-voice-models-refresh]");
    expect(host.querySelector("[data-voice-models-empty]")).toBeNull();
    expect(host.querySelector('[data-voice-model-row="a.gguf"]')).not.toBeNull();
  });

  it("leaves the provider key jump out offline and when the key card could not load, then brings it back on refresh", async () => {
    const offline = render(createElement(VoiceSettingsMain));
    await flushMicrotasks(4);
    expect(offline.querySelector("[data-voice-models-refresh]")).not.toBeNull();
    expect(offline.querySelector("[data-voice-models-provider-keys]")).toBeNull();
    unmountRendered();

    resetSpeechStatusForTest();
    const routes: { status: unknown; providers?: unknown } = {
      status: unavailableSpeech({ liveVoice: emptyLiveVoice }), providers: 500,
    };
    serveRoutes(routes);
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks(4);
    expect(host.querySelector("[data-voice-live-byok-card]")).toBeNull();
    expect(host.querySelector("[data-voice-models-provider-keys]")).toBeNull();
    routes.providers = emptyByok;
    await clickAndSettle(host, "[data-voice-refresh]");
    expect(host.querySelector("[data-voice-live-byok-card]")).not.toBeNull();
    expect(host.querySelector("[data-voice-models-provider-keys]")).not.toBeNull();
  });

  it("copies the models folder path and says when the clipboard refused or is missing", async () => {
    serveRoutes({ status: unavailableSpeech() });
    const writeText = vi.fn().mockResolvedValueOnce(undefined).mockRejectedValueOnce(new Error("denied"));
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    try {
      const host = render(createElement(VoiceSettingsMain));
      await flushMicrotasks(4);
      const failed = () => host.querySelector('[data-voice-models-dir-copy-failed][role="alert"]');
      await clickAndSettle(host, "[data-voice-models-dir-copy]");
      expect(writeText).toHaveBeenCalledWith("/srv/goat/speech/models");
      expect(host.querySelector("[data-voice-models-dir-copy]")?.textContent).toBe("Copied");
      expect(failed()).toBeNull();
      await clickAndSettle(host, "[data-voice-models-dir-copy]");
      expect(failed()?.textContent).toBe("Could not copy. Select the path and copy it yourself.");
      expect(host.querySelector("[data-voice-models-dir-copy]")?.textContent).toBe("Copy path");
      Object.defineProperty(navigator, "clipboard", { configurable: true, value: undefined });
      await clickAndSettle(host, "[data-voice-models-dir-copy]");
      expect(failed()).not.toBeNull();
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });
});
