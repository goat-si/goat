// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../i18n/index.ts";
import {
  VoiceSettingsMain,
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

describe("VoiceSettingsMain", () => {
  it("shows honest offline state when no host is connected and persists dictation preferences", async () => {
    const host = render(createElement(VoiceSettingsMain));
    await flushMicrotasks();

    expect(host.querySelector('[data-settings-page="voice"]')).not.toBeNull();
    expect(host.textContent).toContain("Host offline");
    expect(host.querySelector("[data-voice-models-empty]")).not.toBeNull();
    expect(host.querySelectorAll("[title]").length).toBe(0);

    // Update language selector
    const langSelect = host.querySelector<HTMLSelectElement>("[data-voice-language-select]")!;
    expect(langSelect.value).toBe("auto");
    act(() => {
      langSelect.value = "ko";
      langSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });

    // Toggle push-to-talk and auto-transcribe switches
    const pttToggle = host.querySelector<HTMLButtonElement>('[data-voice-toggle="push-to-talk"]')!;
    const autoToggle = host.querySelector<HTMLButtonElement>('[data-voice-toggle="transcribe-after-stop"]')!;
    expect(pttToggle.getAttribute("aria-checked")).toBe("true");
    expect(autoToggle.getAttribute("aria-checked")).toBe("true");

    act(() => {
      pttToggle.click();
      autoToggle.click();
    });

    expect(readVoicePreferences()).toEqual({
      language: "ko",
      pushToTalkEnabled: false,
      transcribeAfterStop: false,
    });
  });

  it("renders honest unavailable status from GET /api/speech/status in EN and KO, and refreshes cleanly", async () => {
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
      modelsDir: "/tmp/goat2/speech/models",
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
      modelsDir: "/tmp/goat2/speech/models",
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

    // Switch to Korean and verify localized labels
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(host.textContent).toContain("로컬 음성 인식 엔진");
    expect(host.textContent).toContain("아직 설치된 로컬 음성 모델이 없어요");

    // Click Refresh -> loads ready payload with fallback badge & installed model row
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
  });
});
