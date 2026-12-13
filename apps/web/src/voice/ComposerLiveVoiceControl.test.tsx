// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ComposerLiveVoiceControl } from "./ComposerLiveVoiceControl.tsx";
import {
  resetLiveVoiceCapabilitiesForTest,
  stopLiveVoiceSession,
} from "./liveVoiceSession.ts";
import {
  DEFAULT_LIVE_VOICE_PREFERENCES,
  writeLiveVoicePreferences,
} from "./liveVoicePreferences.ts";
import { FakeSocket } from "./voiceTestFakes.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

let host: HTMLDivElement;
let root: Root;

async function tick(): Promise<void> {
  await act(async () => {
    // Drain the chained fetch/json promise callbacks the control awaits.
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
}

describe("ComposerLiveVoiceControl", () => {
  beforeEach(() => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    resetLiveVoiceCapabilitiesForTest();
    void stopLiveVoiceSession();
    localStorage.clear();
    writeLiveVoicePreferences({
      ...DEFAULT_LIVE_VOICE_PREFERENCES,
      liveTransport: "composable_pipeline",
    });
    (window as { goat2Host?: unknown }).goat2Host = {
      wsUrl: "ws://127.0.0.1:47123/ws",
      token: "ui-token",
    };
    vi.stubGlobal("WebSocket", FakeSocket);
  });

  afterEach(() => {
    act(() => root.unmount());
    host.remove();
    resetLiveVoiceCapabilitiesForTest();
    void stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    localStorage.clear();
  });

  it("distinguishes Thread Live vs Bot Live, starts a session, and advances turnId on barge-in", async () => {
    const fetchMock = vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/api/speech/live/capabilities")) {
        return new Response(
          JSON.stringify({
            consumerOauthProxyingAllowed: false,
            modes: ["thread_live", "bot_live"],
            transports: [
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
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/api/speech/live/sessions")) {
        const parsed = JSON.parse(String(init?.body ?? "{}")) as { mode?: string; botId?: string };
        return new Response(
          JSON.stringify({
            sessionId: "live-session-1",
            mode: parsed.mode ?? "bot_live",
            transport: "composable_pipeline",
            state: "listening",
            turnId: 1,
            voices: ["marin"],
            authPolicy: "local_only",
            consumerOauthProxyingAllowed: false,
          }),
          { status: 201, headers: { "Content-Type": "application/json" } },
        );
      }
      if (url.endsWith("/auth/ws-ticket")) {
        return new Response(JSON.stringify({ ticket: "ticket-live-1" }), {
          status: 200,
          headers: { "Content-Type": "application/json" },
        });
      }
      if (url.includes("/barge-in")) {
        return new Response(
          JSON.stringify({
            sessionId: "live-session-1",
            accepted: true,
            cancelledTurnId: 1,
            activeTurnId: 2,
            state: "interrupted",
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        );
      }
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });
    vi.stubGlobal("fetch", fetchMock);

    // 1. Render Thread Live mode and check distinct aria-label & data attribute.
    act(() =>
      root.render(
        createElement(ComposerLiveVoiceControl, {
          scopeKey: "thr-1",
          mode: "thread_live",
          threadId: "thr-1",
          onTranscript: vi.fn(),
        }),
      ),
    );
    const threadBtn = host.querySelector<HTMLButtonElement>("[data-composer-live-voice-button]");
    expect(threadBtn?.getAttribute("data-live-voice-mode")).toBe("thread_live");
    expect(threadBtn?.getAttribute("aria-label")).toBe("Start Thread Live voice session");

    // 2. Render Bot Live mode, start session, and trigger barge-in.
    act(() =>
      root.render(
        createElement(ComposerLiveVoiceControl, {
          scopeKey: "bot:main",
          mode: "bot_live",
          botId: "main",
          onTranscript: vi.fn(),
        }),
      ),
    );
    const botBtn = host.querySelector<HTMLButtonElement>("[data-composer-live-voice-button]");
    expect(botBtn?.getAttribute("data-live-voice-mode")).toBe("bot_live");
    expect(botBtn?.getAttribute("aria-label")).toBe("Start Bot Live voice session");

    act(() => botBtn?.click());
    await tick();
    await tick();

    const activePill = host.querySelector("[data-live-voice-active]");
    expect(activePill?.getAttribute("data-live-voice-mode")).toBe("bot_live");
    expect(activePill?.getAttribute("data-live-voice-turn-id")).toBe("1");
    expect(activePill?.textContent).toContain("Bot Live");

    const bargeBtn = host.querySelector<HTMLButtonElement>("[data-live-voice-barge-in]");
    act(() => bargeBtn?.click());
    await tick();

    expect(host.querySelector("[data-live-voice-active]")?.getAttribute("data-live-voice-turn-id")).toBe("2");

    const stopBtn = host.querySelector<HTMLButtonElement>("[data-live-voice-stop]");
    act(() => stopBtn?.click());
    await tick();
    expect(host.querySelector("[data-live-voice-active]")).toBeNull();
  });
});
