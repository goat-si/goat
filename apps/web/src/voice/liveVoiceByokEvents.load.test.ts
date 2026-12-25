// @vitest-environment jsdom
// The events code of the OpenAI Realtime channel is a chunk of its own, fetched while the microphone opens.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { getLiveVoiceSnapshot, startLiveVoiceSession, stopLiveVoiceSession } from "./liveVoiceSession.ts";
import { FakeSocket } from "./voiceTestFakes.ts";

const chunk = vi.hoisted(() => ({ gate: Promise.resolve() as Promise<void>, wired: 0 }));
vi.mock("./liveVoiceByokEvents.ts", async () => {
  await chunk.gate;
  return { wireByokDataChannel: () => { chunk.wired += 1; return { cancelCurrentReply: () => null, sendTypedInput: () => true }; } };
});

const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "Content-Type": "application/json" } });
const flush = async () => {
  for (let i = 0; i < 8; i += 1) await new Promise((resolve) => setImmediate(resolve));
};
const stopTrack = vi.fn();
const closePeer = vi.fn();
const order: string[] = [];

describe("the provider events chunk", () => {
  beforeEach(() => {
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    stopTrack.mockClear();
    closePeer.mockClear();
    order.length = 0;
    chunk.wired = 0;
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeSocket);
    vi.stubGlobal("RTCPeerConnection", class {
      createDataChannel() { return { readyState: "connecting", close: vi.fn(), send: vi.fn() }; }
      addTrack = vi.fn();
      createOffer = async () => ({ type: "offer", sdp: "v=0\r\n" });
      setLocalDescription = async () => {};
      setRemoteDescription = async () => { order.push("answer after " + chunk.wired + " wired"); };
      close = closePeer;
    });
    const track = { enabled: true, stop: stopTrack };
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: async () => ({ getAudioTracks: () => [track], getTracks: () => [track] }) } });
    vi.stubGlobal("fetch", vi.fn(async (url: string) => {
      if (url.endsWith("/api/speech/live/capabilities")) return json({ consumerOauthProxyingAllowed: false, modes: ["thread_live"], transports: [{ transport: "byok_realtime", available: true, authPolicy: "local_only", byokProviders: [], voices: ["marin"] }], activeSessionCount: 0, maxConcurrentSessions: 4 });
      if (url.endsWith("/api/speech/live/sessions")) return json({ sessionId: "live-1", mode: "thread_live", transport: "byok_realtime", state: "listening", turnId: 1, voices: ["marin"], authPolicy: "local_only", consumerOauthProxyingAllowed: false, sdpAnswer: "v=0\r\n" }, 201);
      if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" });
      return json({ ok: true });
    }));
    writeLiveVoicePreferences({ ...DEFAULT_LIVE_VOICE_PREFERENCES, liveTransport: "byok_realtime" });
  });
  afterEach(async () => {
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
  });

  const call = () => startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });

  it("releases the microphone when the chunk does not load, or the call ends while it loads, and wires the next call first", async () => {
    let fail = (_error: Error) => {};
    chunk.gate = new Promise((_, reject) => { fail = reject; });
    chunk.gate.catch(() => undefined);
    const failing = call().catch(() => undefined);
    await flush();
    expect(stopTrack).not.toHaveBeenCalled();
    fail(new Error("offline"));
    await failing;
    expect(stopTrack).toHaveBeenCalled();
    expect(closePeer).toHaveBeenCalledTimes(1);
    expect(getLiveVoiceSnapshot().state).toBe("error");

    stopTrack.mockClear();
    vi.resetModules();
    let open = () => {};
    chunk.gate = new Promise((resolve) => { open = resolve; });
    const ended = call().catch(() => undefined);
    await flush();
    expect(stopTrack).not.toHaveBeenCalled();
    closePeer.mockClear();
    await stopLiveVoiceSession();
    // At once: a chunk that stalls keeps neither the microphone nor the connection open.
    expect(stopTrack).toHaveBeenCalled();
    expect(closePeer).toHaveBeenCalledTimes(1);
    open();
    await ended;
    await flush();
    expect(chunk.wired).toBe(0);

    await call();
    expect(order).toEqual(["answer after 1 wired"]);
  });
});
