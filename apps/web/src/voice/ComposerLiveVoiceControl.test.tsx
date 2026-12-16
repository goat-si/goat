// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveVoiceMode } from "@goat2/contracts-rs";
import { ComposerPrimaryActionButton } from "../composer/ComposerPrimaryActionButton.tsx";
import { useComposerLiveAction } from "./useComposerLiveAction.ts";
import { LiveVoiceOrbHost } from "./LiveVoiceOrbHost.tsx";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { getLiveVoiceSnapshot, startLiveVoiceSession, stopLiveVoiceSession } from "./liveVoiceSession.ts";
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
    FakeSocket.instances = [];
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

    const panel = host.querySelector("[data-live-voice-panel]");
    expect(panel).not.toBeNull();
    expect(panel?.getAttribute("data-live-voice-mode")).toBe("bot_live");
    // A side panel, not a dialog: nothing modal sits over the workspace.
    expect(panel?.tagName).toBe("ASIDE");
    expect(panel?.getAttribute("aria-modal")).toBeNull();
    expect(host.querySelector("[data-live-voice-stop]")?.textContent).toContain("End");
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

    // 4. Stop speaking is offered only while there is a reply to stop, and advances turnId monotonically
    const bargeBtn = host.querySelector<HTMLButtonElement>("[data-live-voice-barge-in]");
    expect(bargeBtn?.getAttribute("aria-disabled")).toBe("true");
    act(() => bargeBtn?.click());
    await tick();
    expect(getLiveVoiceSnapshot().turnId).toBe(1);
    act(() => FakeSocket.instances.at(-1)?.emit({ type: "state_changed", sessionId: "live-session-1", turnId: 1, state: "speaking" }));
    await tick();
    expect(bargeBtn?.getAttribute("aria-disabled")).toBe("false");
    act(() => bargeBtn?.click());
    await tick();
    expect(getLiveVoiceSnapshot().turnId).toBe(2);
  });
});


// Regressions reproduced on the base (6a01df57431) before the Live panel rewrite: BYOS deltas replaced the caption,
// a barge-in left the reply audio at volume 0, and a dropped socket removed the whole UI.
describe("Live captions, barge-in audio and a dropped socket", () => {
  const json = (body: unknown, status = 200) =>
    new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
  const audios: Array<{ volume: number; srcObject: unknown }> = [];
  let peers: Array<{ ontrack: ((event: { streams: unknown[] }) => void) | null }> = [];

  beforeEach(() => {
    host = document.createElement("div");
    document.body.appendChild(host);
    root = createRoot(host);
    resetLiveVoiceCapabilitiesForTest();
    localStorage.clear();
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "codex_webrtc_v3_byos" });
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    audios.length = 0;
    peers = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal(
      "Audio",
      class {
        volume = 1;
        autoplay = false;
        srcObject: unknown = null;
        pause = vi.fn();
        constructor() {
          audios.push(this);
        }
      },
    );
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        ontrack: ((event: { streams: unknown[] }) => void) | null = null;
        constructor() {
          peers.push(this);
        }
        createDataChannel() {
          return { readyState: "connecting", close: vi.fn(), send: vi.fn() };
        }
        addTrack = vi.fn();
        createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\na=offer\r\n" }));
        setLocalDescription = vi.fn(async () => {});
        setRemoteDescription = vi.fn(async () => {});
        close = vi.fn();
      },
    );
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: {
        getUserMedia: vi.fn(async () => {
          const track = { stop: vi.fn(), enabled: true };
          return { getAudioTracks: () => [track], getTracks: () => [track] };
        }),
      },
    });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (url.endsWith("/api/speech/live/capabilities")) {
          return json({
            consumerOauthProxyingAllowed: false,
            modes: ["thread_live", "bot_live"],
            transports: [{ transport: "codex_webrtc_v3_byos", available: true, authPolicy: "official_app_server_only", byokProviders: [], voices: ["marin"] }],
            activeSessionCount: 0,
            maxConcurrentSessions: 4,
          });
        }
        if (url.endsWith("/api/speech/live/sessions")) {
          return json({ sessionId: "live-byos-1", mode: "thread_live", transport: "codex_webrtc_v3_byos", state: "listening", turnId: 1, sdpAnswer: "v=0\r\na=answer\r\n", voices: ["marin"], authPolicy: "official_app_server_only", consumerOauthProxyingAllowed: false }, 201);
        }
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t-byos" });
        return json({ ok: true });
      }),
    );
  });

  afterEach(async () => {
    await stopLiveVoiceSession();
    act(() => root.unmount());
    host.remove();
    resetLiveVoiceCapabilitiesForTest();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    localStorage.clear();
  });

  async function startByos(): Promise<FakeSocket> {
    act(() => root.render(createElement(LiveVoiceOrbHost, null)));
    await act(async () => {
      await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    });
    await tick();
    const socket = FakeSocket.instances[0];
    if (!socket) throw new Error("the live event socket did not open");
    return socket;
  }
  const emit = async (socket: FakeSocket, event: object) => {
    act(() => socket.emit({ sessionId: "live-byos-1", ...event }));
    // The transcript commits to React at most every 50 ms.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 60));
    });
  };
  const captions = () => host.querySelector("[data-live-voice-captions]")?.textContent ?? "";

  it("appends Codex deltas into one caption and keeps every word", async () => {
    const socket = await startByos();
    for (const delta of ["one", " two", " three."]) {
      await emit(socket, { type: "transcript_delta", turnId: 1, role: "assistant", delta });
    }
    expect(captions()).toContain("one two three.");
    await emit(socket, { type: "transcript_done", turnId: 1, role: "assistant", text: "one two three." });
    expect(captions()).toContain("one two three.");
  });

  it("plays the next reply at full volume after a barge-in cut", async () => {
    const socket = await startByos();
    act(() => peers[0]?.ontrack?.({ streams: [{}] }));
    const audio = audios[0];
    if (!audio) throw new Error("no reply audio element was created");
    await emit(socket, { type: "transcript_delta", turnId: 1, role: "assistant", delta: "A long reply" });
    await emit(socket, { type: "barge_in_ack", cancelledTurnId: 1, activeTurnId: 2, reason: "user_interrupt" });
    expect(audio.volume).toBe(0);
    // The cancelled reply ends, then the next reply starts on the new turn.
    await emit(socket, { type: "transcript_done", turnId: 2, role: "assistant", text: "A long reply" });
    await emit(socket, { type: "transcript_delta", turnId: 2, role: "assistant", delta: "Sure." });
    expect(audio.volume).toBe(1);
  });

  it("keeps the conversation on screen when the event socket drops", async () => {
    const socket = await startByos();
    await emit(socket, { type: "transcript_done", turnId: 1, role: "user", text: "What failed in CI?" });
    act(() => socket.onclose?.());
    await tick();
    expect(captions()).toContain("What failed in CI?");
    // One automatic reconnect on the same target; the call was never idle in between.
    expect(getLiveVoiceSnapshot().state).not.toBe("idle");
    expect(FakeSocket.instances.length).toBe(2);
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 60));
    });
    expect(host.querySelector("[data-live-marker='reconnected']")).not.toBeNull();
  });
});

