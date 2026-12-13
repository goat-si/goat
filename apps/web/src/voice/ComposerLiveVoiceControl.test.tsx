// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveVoiceMode } from "@goat2/contracts-rs";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { useComposerLiveAction } from "./useComposerLiveAction.ts";
import { LiveVoiceOrbHost } from "./LiveVoiceOrbHost.tsx";
import {
  getLiveVoiceSnapshot,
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
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
}

function UnifiedLiveHarness({
  scopeKey,
  mode,
  threadId,
  botId,
  hasDraft = false,
}: {
  readonly scopeKey: string;
  readonly mode: LiveVoiceMode;
  readonly threadId?: string;
  readonly botId?: string;
  readonly hasDraft?: boolean;
}) {
  const liveAction = useComposerLiveAction({
    scopeKey,
    mode,
    threadId,
    botId,
    hasAnyDraftOrAttachment: hasDraft,
    showStop: false,
  });
  return createElement(
    "div",
    null,
    createElement(ComposerPrimaryActionButton, {
      mode: liveAction.mode,
      canSend: hasDraft,
      sendAriaLabel: "Send",
      sendTitle: "Send",
      onSend: () => {},
      liveMode: liveAction.liveMode,
      liveAriaLabel: liveAction.liveAriaLabel,
      liveTitle: liveAction.liveTitle,
      onLivePrepare: liveAction.onLivePrepare,
      onLiveAction: liveAction.onLiveAction,
    }),
    createElement(LiveVoiceOrbHost, null),
  );
}

describe("Unified Live Voice composer action & persistent Orb", () => {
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

  it("distinguishes Thread Live vs Bot Live, starts a session in the Orb, and advances turnId on barge-in", async () => {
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
        const parsed = JSON.parse(String(init?.body ?? "{}")) as { mode?: string };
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

    // 1. Thread Live idle action
    act(() =>
      root.render(
        createElement(UnifiedLiveHarness, {
          scopeKey: "thr-1",
          mode: "thread_live",
          threadId: "thr-1",
        }),
      ),
    );
    const threadBtn = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]");
    expect(threadBtn?.getAttribute("data-action-state")).toBe("live");
    expect(threadBtn?.getAttribute("data-live-voice-mode")).toBe("thread_live");
    expect(threadBtn?.getAttribute("aria-label")).toBe("Start Thread Live voice session");

    // 2. Bot Live action starts session and renders in the Orb Stage
    act(() =>
      root.render(
        createElement(UnifiedLiveHarness, {
          scopeKey: "bot:main",
          mode: "bot_live",
          botId: "main",
        }),
      ),
    );
    const botBtn = host.querySelector<HTMLButtonElement>("[data-composer-primary-action]");
    expect(botBtn?.getAttribute("data-live-voice-mode")).toBe("bot_live");
    expect(botBtn?.getAttribute("aria-label")).toBe("Start Bot Live voice session");

    act(() => botBtn?.click());
    await tick();
    await tick();

    const orbStage = host.querySelector("[data-live-voice-orb-stage]");
    expect(orbStage).not.toBeNull();
    expect(orbStage?.getAttribute("data-live-voice-mode")).toBe("bot_live");
    expect(orbStage?.textContent).toContain("Bot Live");
    expect(getLiveVoiceSnapshot().turnId).toBe(1);

    // 3. Switching to another thread/draft keeps the Live session alive and morphs primary button to Send
    act(() =>
      root.render(
        createElement(UnifiedLiveHarness, {
          scopeKey: "thr-2",
          mode: "thread_live",
          threadId: "thr-2",
          hasDraft: true,
        }),
      ),
    );
    expect(getLiveVoiceSnapshot().sessionId).toBe("live-session-1");
    expect(host.querySelector("[data-composer-primary-action]")?.getAttribute("data-action-state")).toBe("send-ready");

    // 4. Barge-in advances turnId monotonically
    const bargeBtn = host.querySelector<HTMLButtonElement>("[data-live-voice-barge-in]");
    act(() => bargeBtn?.click());
    await tick();
    expect(getLiveVoiceSnapshot().turnId).toBe(2);
  });
});
