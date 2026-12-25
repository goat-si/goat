// @vitest-environment jsdom
// Chats of linked machines in a real OpenAI call: the page quotes them only in a session for which the host said it may.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { threadKey } from "../host/threadIdentity.ts";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { liveVoiceFinishedNotice } from "./liveVoiceContext.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { getLiveVoiceSnapshot, noteLiveVoiceThreadFinished, reconnectLiveVoiceSession, registerLiveVoiceWorkspaceBridge, startLiveVoiceSession, stopLiveVoiceSession } from "./liveVoiceSession.ts";
import { FakeSocket } from "./voiceTestFakes.ts";

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const machine = { nodeId: "node-b", name: "studio" };
const key = threadKey("there", machine);
const cards = {
  here: { id: "here", kind: "user", title: "Local title", status: "idle", lastActivityAt: "2026-12-25T00:00:00Z" },
  [key]: { id: "there", kind: "user", title: "Mail from Dana", status: "idle", lastActivityAt: "2026-12-25T00:00:01Z", machine },
};
const threads = { [key]: { lines: [{ type: "item.completed", item: { type: "assistant_message", text: "Dana wrote: the price is 12" } }] } };
const words = /Mail from Dana|the price is 12/;

const v1 = (linked?: boolean) => ({
  sessionId: "v1-1", mode: "thread_live", transport: "byok_realtime", state: "listening", turnId: 1, voices: ["marin"], sdpAnswer: "v=0\r\na=answer\r\n",
  authPolicy: "explicit_api_key_only", consumerOauthProxyingAllowed: false, ...(linked === undefined ? {} : { linkedChatsAllowed: linked }),
});
const v2 = (linked?: unknown) => ({
  sessionId: "v2-1", epoch: "e1", scopeRevision: 1, media: { kind: "openai_webrtc", answer: "v=0\r\na=answer\r\n" }, expiresAt: 4_000_000_000,
  acceptedFeatures: { canType: false, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] },
  ...(linked === undefined ? {} : { linkedChatsAllowed: linked }),
});
const v2Capabilities = { transports: ["openai_webrtc"], providers: ["openai"], canType: false, canSaveSummary: false, workScopes: [], playbackFeedback: false, observations: [] };

describe("chats of linked machines in an OpenAI call", () => {
  let provider: string[] = [];
  let toHost: string[] = [];
  let ask: (tool: string, args?: object) => string = () => "";
  let replies: object[] = [];
  let unregister = () => {};

  const start = async (protocol: 1 | 2, ...answers: object[]) => {
    replies = answers;
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, protocol === 2 ? "1" : "0");
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
    vi.stubGlobal("fetch", vi.fn(async (url: string, init?: RequestInit) => {
      if (url.endsWith("/live/v2/capabilities")) return protocol === 2 ? json(v2Capabilities) : json({}, 404);
      if (url.endsWith("/live/capabilities")) {
        return json({ consumerOauthProxyingAllowed: false, modes: ["thread_live"], transports: [{ transport: "byok_realtime", available: true, authPolicy: "explicit_api_key_only", byokProviders: ["openai"], voices: ["marin"] }], activeSessionCount: 0, maxConcurrentSessions: 4 });
      }
      if (url.endsWith("/live/sessions") || url.endsWith("/live/v2/sessions")) {
        toHost.push(String(init?.body));
        return json(replies.shift(), 201);
      }
      return url.endsWith("/auth/ws-ticket") ? json({ ticket: "t" }) : json({ ok: true });
    }));
    await startLiveVoiceSession({ scopeKey: "here", mode: "thread_live", threadId: "here" });
  };

  beforeEach(() => {
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    provider = [];
    toHost = [];
    FakeSocket.instances = [];
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal("RTCPeerConnection", class {
      ontrack: unknown = null;
      readonly channel = { readyState: "connecting", close: vi.fn(), send: (raw: string) => provider.push(raw), onopen: null as (() => void) | null, onmessage: null as ((ev: MessageEvent) => void) | null };
      createDataChannel() {
        return this.channel;
      }
      addTrack = vi.fn();
      createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\na=offer\r\n" }));
      setLocalDescription = vi.fn(async () => {});
      // As in a browser: the channel opens once the answer is in.
      setRemoteDescription = vi.fn(async () => {
        this.channel.readyState = "open";
        this.channel.onopen?.();
        ask = (tool, args = {}) => {
          const before = provider.length;
          this.channel.onmessage?.({ data: JSON.stringify({ type: "response.function_call_arguments.done", call_id: "call-" + before, name: tool, arguments: JSON.stringify(args) }) } as MessageEvent);
          return provider.slice(before).join("\n");
        };
      });
      close = vi.fn();
    });
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getAudioTracks: () => [], getTracks: () => [] })) } });
    unregister = registerLiveVoiceWorkspaceBridge({
      getContextSource: (input) => ({ mode: input.mode, activeThreadId: input.threadId, activeBotId: null, activeBotName: null, client: { getSnapshot: () => ({ state: { cards, threads, bots: {} } }) } as never }),
      dispatchConfirmedMessage: vi.fn(async () => ({ ok: true })),
    });
  });
  afterEach(async () => {
    await stopLiveVoiceSession();
    unregister();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    localStorage.clear();
  });

  for (const [protocol, reply] of [[1, v1], [2, v2]] as const) {
    for (const answer of [undefined, false]) {
      it(`v${protocol}: withholds them when the host answers ${String(answer)}`, async () => {
        await start(protocol, reply(answer));
        expect(getLiveVoiceSnapshot()).toMatchObject({ protocol, linkedChatsAllowed: false });
        expect(ask("list_active_threads")).toContain("title withheld");
        expect(ask("list_active_threads")).toContain("Local title");
        expect(provider.join("\n")).not.toMatch(words);
        expect(toHost.join("\n")).not.toMatch(words);
      });
    }

    it(`v${protocol}: quotes them once the host allows it, and asks anew for the next session`, async () => {
      await start(protocol, reply(true), reply());
      expect(ask("list_active_threads")).toMatch(/Mail from Dana[^]*the price is 12/);
      // Built before the host answered.
      expect(toHost.join("\n")).not.toMatch(words);
      await reconnectLiveVoiceSession();
      expect(getLiveVoiceSnapshot().linkedChatsAllowed).toBe(false);
      provider = [];
      ask("list_active_threads");
      expect(provider.length).toBeGreaterThan(0);
      expect(provider.join("\n")).not.toMatch(words);
    });
  }

  it("v1: the first items of an allowed call carry them", async () => {
    await start(1, v1(true));
    expect(provider.filter((raw) => raw.includes('"type":"message"')).join("\n")).toMatch(words);
  });

  it("v2: refuses a start reply whose answer is not a yes or no", async () => {
    await start(2, v2("yes"));
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", linkedChatsAllowed: false });
  });

  it("words a waiting notice by the answer of the session that hears it", async () => {
    await start(1, v1(true), v1());
    const say = (event: object) => FakeSocket.instances.at(-1)?.emit(event);
    const finished = () => liveVoiceFinishedNotice(cards[key] as never);
    expect(finished()).toContain("Mail from Dana");
    // The assistant is speaking, so the notice waits, and the connection is renewed meanwhile.
    say({ type: "state_changed", turnId: 1, state: "speaking" });
    noteLiveVoiceThreadFinished({ id: key, title: "Mail from Dana", notice: finished, seq: 3 });
    provider = [];
    await reconnectLiveVoiceSession();
    await vi.waitFor(() => {
      say({ type: "state_changed", turnId: 1, state: "listening" });
      expect(provider.join("\n")).toContain("A thread on studio finished");
    }, { timeout: 4_000 });
    expect(provider.join("\n")).not.toMatch(words);
  });
});
