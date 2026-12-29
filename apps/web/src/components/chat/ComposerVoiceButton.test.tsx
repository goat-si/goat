// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { captureLocationAuthToken, resetCapturedHostAuthTokenForTest } from "../../host/hostHttpBase.ts";
import {
  ComposerVoiceButton,
  refreshComposerSpeechCapability,
  resetComposerSpeechCapabilityForTest,
  transcribeSpeechAudio,
} from "./ComposerVoiceButton.tsx";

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
  document.body.innerHTML = "";
  setWebLocaleForTest("en");
  delete (window as { goat2Host?: unknown }).goat2Host;
  resetComposerSpeechCapabilityForTest();
});

afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  delete (window as { goat2Host?: unknown }).goat2Host;
  resetComposerSpeechCapabilityForTest();
  vi.restoreAllMocks();
});

describe("host bearer captured from the #token= fragment (#5538)", () => {
  afterEach(() => {
    resetCapturedHostAuthTokenForTest();
    window.history.replaceState(null, "", "/");
  });

  function bootWithFragmentToken(): void {
    window.history.replaceState(null, "", "/?host=ws://127.0.0.1:3873/ws#token=frag-tok");
    // Bootstrap captures the credential and scrubs it from the address bar before the composer mounts.
    expect(captureLocationAuthToken()).toBe("frag-tok");
    expect(window.location.hash).toBe("");
    expect(window.location.search).not.toContain("token");
  }

  it("sends it on GET /api/speech/status after the URL was scrubbed", async () => {
    bootWithFragmentToken();
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(JSON.stringify({ backendAttached: true, state: "ready" }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );
    await refreshComposerSpeechCapability(fetchMock as unknown as typeof fetch);
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:3873/api/speech/status");
    expect((init.headers as Record<string, string>)["Authorization"]).toBe("Bearer frag-tok");
  });

  it("sends it on POST /api/speech/transcribe after the URL was scrubbed", async () => {
    bootWithFragmentToken();
    const fetchMock = vi.fn(async (_input: RequestInfo | URL, _init?: RequestInit) =>
      new Response(JSON.stringify({ ok: true, text: "hi", accelerator: "cpu", fallbackActive: false, totalBytes: 4 }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      }),
    );
    const res = await transcribeSpeechAudio({ audioBase64: "AAAA", sampleRateHz: 16_000 }, fetchMock as unknown as typeof fetch);
    expect(res.ok).toBe(true);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:3873/api/speech/transcribe");
    expect((init.headers as Record<string, string>)["Authorization"]).toBe("Bearer frag-tok");
  });
});

describe("ComposerVoiceButton", () => {
  it("renders honest unavailable state with accessible non-native tooltip in EN and KO and ignores clicks", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-btn" };
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          backendAttached: false,
          state: "unavailable",
          reason: "No local speech transcription engine is attached yet.",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );

    const onClick = vi.fn();
    const host = render(createElement(ComposerVoiceButton, { onClick }));
    await flushMicrotasks();

    const btn = host.querySelector<HTMLButtonElement>("[data-composer-voice-button]")!;
    expect(btn).not.toBeNull();
    expect(btn.getAttribute("data-voice-state")).toBe("unavailable");
    expect(btn.getAttribute("aria-disabled")).toBe("true");
    // Must never use native HTML title attribute
    expect(host.querySelectorAll("[title]").length).toBe(0);

    // Clicking an unavailable button opens the accessible tooltip without firing onClick
    act(() => {
      btn.click();
    });
    expect(onClick).not.toHaveBeenCalled();

    const tooltip = host.querySelector('[role="tooltip"]');
    expect(tooltip).not.toBeNull();
    expect(tooltip?.textContent).toContain("No local speech engine installed yet");
    expect(btn.getAttribute("aria-describedby")).toBe(tooltip?.id);

    // Korean localization
    act(() => {
      setWebLocaleForTest("ko");
    });
    expect(host.querySelector('[role="tooltip"]')?.textContent).toContain(
      "로컬 음성 인식 엔진이 아직 설치되지 않았어요",
    );
  });

  it("invokes onClick when local speech engine is ready and respects disabled prop", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-ready" };
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          backendAttached: true,
          state: "ready",
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );

    const onClick = vi.fn();
    const host = render(createElement(ComposerVoiceButton, { onClick }));
    await flushMicrotasks();

    const btn = host.querySelector<HTMLButtonElement>("[data-composer-voice-button]")!;
    expect(btn.getAttribute("data-voice-state")).toBe("ready");
    expect(btn.getAttribute("aria-disabled")).toBeNull();

    act(() => {
      btn.focus();
    });
    expect(host.querySelector('[role="tooltip"]')?.textContent).toBe("Start voice dictation");

    act(() => {
      btn.click();
    });
    expect(onClick).toHaveBeenCalledTimes(1);

    // When explicitly disabled, button does not fire onClick
    cleanup?.();
    const disabledClick = vi.fn();
    const disabledHost = render(
      createElement(ComposerVoiceButton, {
        disabled: true,
        onClick: disabledClick,
        speechStatusOverride: { backendAttached: true, state: "ready" },
      }),
    );
    const disabledBtn = disabledHost.querySelector<HTMLButtonElement>("[data-composer-voice-button]")!;
    expect(disabledBtn.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      disabledBtn.click();
    });
    expect(disabledClick).not.toHaveBeenCalled();
  });

  it("posts bounded audio to POST /api/speech/transcribe with Bearer auth and handles 200 and 503 cleanly", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-tx" };

    const okFetch = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      expect(String(input)).toBe("http://127.0.0.1:3873/api/speech/transcribe");
      expect(init?.method).toBe("POST");
      const headers = init?.headers as Record<string, string>;
      expect(headers["Authorization"]).toBe("Bearer tok-tx");
      return new Response(
        JSON.stringify({
          ok: true,
          text: "hello goat",
          accelerator: "cpu",
          fallbackActive: false,
          totalBytes: 3200,
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    const okRes = await transcribeSpeechAudio(
      { audioBase64: "AAAA", sampleRateHz: 16_000, locale: "en" },
      okFetch as unknown as typeof fetch,
    );
    expect(okRes).toEqual({
      ok: true,
      text: "hello goat",
      accelerator: "cpu",
      fallbackActive: false,
      totalBytes: 3200,
    });

    const unavailFetch = vi.fn(async () =>
      new Response(
        JSON.stringify({
          ok: false,
          code: "speech_unavailable",
          message: "No local speech transcription engine is attached yet.",
        }),
        { status: 503, headers: { "Content-Type": "application/json" } },
      ),
    );

    const errRes = await transcribeSpeechAudio(
      { audioBase64: "AAAA", sampleRateHz: 16_000 },
      unavailFetch as unknown as typeof fetch,
    );
    expect(errRes).toEqual({
      ok: false,
      code: "speech_unavailable",
      message: "No local speech transcription engine is attached yet.",
    });
  });

  it("P1-6: forwards AbortSignal to fetchImpl without serializing it into the JSON body", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-abort" };
    const controller = new AbortController();
    let seenSignal: AbortSignal | null | undefined;
    let seenBody = "";
    const abortableFetch = vi.fn(async (_input: RequestInfo | URL, init?: RequestInit) => {
      seenSignal = init?.signal;
      seenBody = typeof init?.body === "string" ? init.body : "";
      return new Response(
        JSON.stringify({ ok: true, text: "ok", accelerator: "cpu", fallbackActive: false, totalBytes: 8 }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    await transcribeSpeechAudio(
      { audioBase64: "AAAA", sampleRateHz: 16_000, locale: "en-US", signal: controller.signal },
      abortableFetch as unknown as typeof fetch,
    );
    expect(seenSignal).toBe(controller.signal);
    expect(JSON.parse(seenBody)).toEqual({
      audioBase64: "AAAA",
      sampleRateHz: 16_000,
      locale: "en-US",
    });
  });
});

describe("ComposerVoiceButton with a desktop window that loaded before the host (P4-A)", () => {
  it("probes again when the host endpoint arrives instead of staying unavailable", async () => {
    let current: { wsUrl: string | null; token: string | null } = { wsUrl: null, token: null };
    let push: ((endpoint: { wsUrl: string | null; token: string | null }) => void) | null = null;
    window.goat2Host = {
      wsUrl: null,
      token: null,
      getHostEndpoint: () => current,
      onHostEndpointChanged: (listener: (endpoint: { wsUrl: string | null; token: string | null }) => void) => {
        push = listener;
        return () => {
          push = null;
        };
      },
    } as never;
    const fetchMock = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({ backendAttached: true, state: "ready" }), { status: 200, headers: { "Content-Type": "application/json" } }),
    );
    const host = render(createElement(ComposerVoiceButton, { onClick: vi.fn() }));
    await flushMicrotasks();
    expect(fetchMock).not.toHaveBeenCalled();
    current = { wsUrl: "ws://127.0.0.1:3873/ws", token: "tok-late" };
    await act(async () => {
      push!(current);
    });
    await flushMicrotasks();
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe("http://127.0.0.1:3873/api/speech/status");
    expect((init.headers as Record<string, string>).Authorization).toBe("Bearer tok-late");
    expect(host.querySelector("[data-composer-voice-button]")).not.toBeNull();
  });
});
