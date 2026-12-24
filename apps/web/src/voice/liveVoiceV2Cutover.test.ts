// @vitest-environment jsdom
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LiveV2ServerFrame, LiveV2Work } from "@goat2/contracts-rs";
import { createLiveTimeline, reduceLiveTimeline } from "@goat2/client/live-transcript";
import { LiveActivityCard } from "./LiveActivityCard.tsx";
import { speakModularAssistantReply } from "./liveVoiceAudioMeter.ts";
import { resetLiveVoiceCapabilitiesForTest } from "./liveVoiceCapabilities.ts";
import { DEFAULT_LIVE_VOICE_PREFERENCES, LIVE_V2_SWITCH_STORAGE_KEY, writeLiveVoicePreferences } from "./liveVoicePreferences.ts";
import { approveLiveVoiceActivity, declineLiveVoiceActivity, getLiveVoiceSnapshot, startLiveVoiceSession, stopLiveVoiceSession } from "./liveVoiceSession.ts";
import { getLiveActivity } from "./liveVoiceTimeline.ts";
import { decodeLiveV2ServerFrame, encodeLiveV2ClientFrame } from "./liveVoiceV2.ts";
import { FakeSocket } from "./voiceTestFakes.ts";

/** Read by the contract, the Rust client core and this decoder, so the three cannot drift apart. */
const golden = JSON.parse(readFileSync(resolve(import.meta.dirname, "../../../../crates/goat2-client-core/tests/fixtures/live-v2-approval.json"), "utf8")) as {
  readonly withApproval: LiveV2ServerFrame & { readonly payload: LiveV2Work & { readonly kind: "work" } };
  readonly snapshotWithApproval: LiveV2ServerFrame;
  readonly withoutApproval: LiveV2ServerFrame;
  readonly decide: { readonly kind: "decide"; readonly args: { readonly requestId: string; readonly approve: boolean; readonly approvalDigest: string } };
};
const json = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const flush = async () => {
  for (let i = 0; i < 8; i += 1) await new Promise((resolve) => setImmediate(resolve));
};

describe("the approval payload of a host job", () => {
  it("is decoded whole or refused, in a work frame and in a snapshot", () => {
    for (const frame of [golden.withApproval, golden.snapshotWithApproval, golden.withoutApproval]) {
      expect(decodeLiveV2ServerFrame(JSON.stringify(frame))).toEqual(frame);
    }
    const approval = golden.withApproval.payload.approval;
    for (const bad of [{}, { ...approval, text: "" }, { ...approval, digest: undefined }, { ...approval, note: "x" }, "text"]) {
      expect(decodeLiveV2ServerFrame(JSON.stringify({ ...golden.withApproval, payload: { ...golden.withApproval.payload, approval: bad } }))).toBeNull();
    }
  });

  it("reaches the card uncut, however long, and leaves it once decided", () => {
    const long = "word ".repeat(400).trim();
    const work = { ...golden.withApproval.payload, summary: long, approval: { action: "thread.send:queue", text: long, digest: "d" } };
    const seen = reduceLiveTimeline(createLiveTimeline({ sessionId: "s1", epoch: "e1", scopeRevision: 1 }), { kind: "frame", atMs: 1, frame: { ...golden.withApproval, payload: work } });
    expect(seen.items[0]).toMatchObject({ approval: { text: long, digest: "d", action: "thread.send:queue" } });
    const { approval: _approval, requestId: _request, ...rest } = work;
    const done = reduceLiveTimeline(seen, { kind: "frame", atMs: 2, frame: { ...golden.withApproval, seq: 2, payload: { ...rest, revision: 3, state: "accepted", actions: ["open"] } } });
    expect(done.items[0]).toMatchObject({ state: "accepted" });
    expect(done.items[0]).not.toHaveProperty("approval");
  });
});

describe("a Codex call on v2 by default", () => {
  const features = { canType: true, canSaveSummary: false, workScopes: ["thread"], playbackFeedback: false, observations: ["thread"] };
  const liveV2 = { transports: ["codex_webrtc"], providers: ["codex"], ...features, canType: false, workScopes: [], observations: [] };
  const track = { stop: vi.fn(), enabled: true };
  const closePeer = vi.fn();
  /** The peers of the page, newest last, as the browser reports them. */
  const peers: { connectionState: string; onconnectionstatechange: (() => void) | null }[] = [];
  const failPeer = () => {
    const peer = peers.at(-1)!;
    peer.connectionState = "failed";
    peer.onconnectionstatechange?.();
  };
  /** refuse: the host no longer knows the first session. down: it cannot be reached at all. */
  const host = { refuse: false, down: false, starts: 0, stops: [] as string[], tickets: 0 };

  class HostSocket extends FakeSocket {
    constructor(url: string) {
      super(url);
      if (!host.refuse || !url.includes("/live-1?")) return;
      Object.defineProperty(this, "onopen", { get: () => null, set: () => {} });
      queueMicrotask(() => this.onclose?.());
    }
    /** A close by the page reaches its own close event, as in a browser. */
    override close(code?: number) {
      const open = this.readyState === 1;
      super.close();
      if (open && code === 4000) queueMicrotask(() => this.onclose?.());
    }
  }

  beforeEach(() => {
    Object.assign(host, { refuse: false, down: false, starts: 0, stops: [], tickets: 0 });
    closePeer.mockClear();
    peers.length = 0;
    localStorage.clear();
    resetLiveVoiceCapabilitiesForTest();
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    FakeSocket.instances = [];
    vi.stubGlobal("WebSocket", HostSocket);
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        ontrack: unknown = null;
        connectionState = "connected";
        onconnectionstatechange: (() => void) | null = null;
        constructor() {
          peers.push(this);
        }
        createDataChannel() {
          return { readyState: "connecting", close: vi.fn(), send: vi.fn(), onopen: null, onmessage: null };
        }
        addTrack = vi.fn();
        createOffer = vi.fn(async () => ({ type: "offer", sdp: "v=0\r\n" }));
        setLocalDescription = vi.fn(async () => {});
        setRemoteDescription = vi.fn(async () => {});
        close = closePeer;
      },
    );
    Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: vi.fn(async () => ({ getAudioTracks: () => [track], getTracks: () => [track] })) } });
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string) => {
        if (host.down) throw new TypeError("network");
        if (url.endsWith("/api/speech/live/v2/capabilities")) return json(liveV2);
        if (url.endsWith("/api/speech/live/capabilities")) return json({ consumerOauthProxyingAllowed: false, modes: ["thread_live"], transports: [], activeSessionCount: 0, maxConcurrentSessions: 4 });
        if (url.endsWith("/api/speech/live/v2/sessions")) {
          host.starts += 1;
          return json({ sessionId: "live-" + host.starts, epoch: "e1", scopeRevision: 1, acceptedFeatures: features, media: { kind: "codex_webrtc", answer: "v=0\r\n" }, expiresAt: 1_800_000_000_000 }, 201);
        }
        const stop = /\/v2\/sessions\/([^/]+)\/stop$/u.exec(url);
        if (stop?.[1]) host.stops.push(stop[1]);
        if (url.endsWith("/auth/ws-ticket")) return json({ ticket: "t" + (host.tickets += 1) });
        return json({ ok: true });
      }),
    );
    writeLiveVoicePreferences(DEFAULT_LIVE_VOICE_PREFERENCES);
  });
  afterEach(async () => {
    vi.useRealTimers();
    host.down = host.refuse = false;
    await stopLiveVoiceSession();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
    delete (navigator as { mediaDevices?: unknown }).mediaDevices;
    localStorage.clear();
  });

  async function call(): Promise<FakeSocket> {
    await startLiveVoiceSession({ scopeKey: "thr-1", mode: "thread_live", threadId: "thr-1" });
    expect(getLiveVoiceSnapshot()).toMatchObject({ protocol: 2, v2Transport: "codex_webrtc", state: "listening", sessionId: "live-1" });
    return FakeSocket.instances.at(-1)!;
  }
  const send = (socket: FakeSocket, frame: LiveV2ServerFrame, extra: object = {}) => socket.emit({ ...frame, sessionId: "live-1", ...extra });
  const decisions = (socket: FakeSocket) => (socket.controls() as unknown as { kind: string; args: unknown }[]).filter((control) => control.kind === "decide").map((control) => control.args);
  /** The socket breaks without the page asking for it. */
  const drop = (socket: FakeSocket) => {
    socket.readyState = 3;
    socket.onclose?.();
  };

  it("asks for the approval payload and for reattachment, in a way an older host ignores", async () => {
    const socket = await call();
    expect(new URL(socket.url).searchParams.get("caps")).toBe("approval,reattach");
    expect(new URL(socket.url).searchParams.get("ticket")).toBe("t1");
  });

  it("goes on after a sideband warning, and says so without ending the call", async () => {
    const socket = await call();
    send(socket, { ...golden.withApproval, payload: { kind: "error", code: "provider_error", recoverable: true } });
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "listening", errorCause: null, noticeCause: "provider_error" });
    expect(host.starts).toBe(1);
  });

  it("approves exactly the payload on the card, once, and only at its current revision", async () => {
    const socket = await call();
    send(socket, golden.withApproval);
    expect(getLiveActivity("job-1")).toMatchObject({ state: "needs_approval", approval: { text: golden.withApproval.payload.approval?.text } });
    await approveLiveVoiceActivity("job-1", 1);
    expect(decisions(socket)).toEqual([]);
    await approveLiveVoiceActivity("job-1", 2);
    await approveLiveVoiceActivity("job-1", 2);
    declineLiveVoiceActivity("job-1", 2);
    expect(decisions(socket)).toEqual([golden.decide.args]);
    expect(encodeLiveV2ClientFrame({ ...golden.decide } as never)).not.toBeNull();
  });

  it("offers no approval for a job without a payload (an older host), and can still decline it", async () => {
    const socket = await call();
    send(socket, golden.withoutApproval);
    await approveLiveVoiceActivity("job-1", 2);
    expect(decisions(socket)).toEqual([]);
    declineLiveVoiceActivity("job-1", 2);
    expect(decisions(socket)).toEqual([{ requestId: "req-1", approve: false }]);
  });

  it("shows the exact text, the action and where it goes, and approves from the button", async () => {
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const socket = await call();
    send(socket, golden.withApproval);
    const container = document.createElement("div");
    const root = createRoot(container);
    await act(async () => root.render(createElement(LiveActivityCard, { id: "job-1", spin: false, onPreviewThread: vi.fn() })));
    // The transcript commits in steps.
    await vi.waitFor(() => expect(container.querySelector("[data-live-voice-confirm-text]")?.textContent).toBe(golden.withApproval.payload.approval?.text));
    expect(container.querySelector(".goat2-live-act-title")?.textContent).toContain("Release checklist");
    expect(container.querySelector(".goat2-live-act-meta")?.textContent).toBe("Sent after its current work");
    await act(async () => container.querySelector<HTMLButtonElement>("[data-live-voice-confirm-approve]")?.click());
    expect(decisions(socket)).toEqual([golden.decide.args]);
    await act(async () => root.unmount());
  });

  it("takes the same session up again after a lost socket, with the audio untouched", async () => {
    const socket = await call();
    send(socket, golden.withApproval);
    await approveLiveVoiceActivity("job-1", 2);
    drop(socket);
    expect(getLiveVoiceSnapshot()).toMatchObject({ reconnecting: true, sessionId: "live-1", state: "listening" });
    await flush();
    const next = FakeSocket.instances.at(-1)!;
    expect(next).not.toBe(socket);
    expect(next.url).toContain("/ws/speech/live/v2/live-1?");
    expect(getLiveVoiceSnapshot()).toMatchObject({ reconnecting: false, sessionId: "live-1", state: "listening" });
    expect({ starts: host.starts, stops: host.stops, peerClosed: closePeer.mock.calls.length }).toEqual({ starts: 1, stops: [], peerClosed: 0 });
    // The decision may have been lost with the socket: the same card can be decided again on the new one.
    send(next, golden.snapshotWithApproval);
    await approveLiveVoiceActivity("job-1", 2);
    expect(decisions(next)).toEqual([golden.decide.args]);
    // Ending the call closes the socket that is in use now.
    await stopLiveVoiceSession();
    expect(next.readyState).toBe(3);
    expect(host.stops).toEqual(["live-1"]);
  });

  it("waits for a host it cannot reach, and starts anew only when the session is gone", async () => {
    const socket = await call();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    host.down = true;
    drop(socket);
    await vi.advanceTimersByTimeAsync(40_000);
    expect(getLiveVoiceSnapshot()).toMatchObject({ reconnecting: true, sessionId: "live-1", errorCause: null });
    expect(FakeSocket.instances).toHaveLength(1);
    host.down = false;
    host.refuse = true;
    await vi.advanceTimersByTimeAsync(5_000);
    // One refusal can be the network. The second right after a ticket means the session is gone.
    expect({ sockets: FakeSocket.instances.length, starts: host.starts }).toEqual({ sockets: 2, starts: 1 });
    await vi.advanceTimersByTimeAsync(5_000);
    vi.useRealTimers();
    await flush();
    expect(host.starts).toBe(2);
    expect(host.stops).toContain("live-1");
    expect(getLiveVoiceSnapshot()).toMatchObject({ sessionId: "live-2", state: "listening", reconnecting: false });
  });

  it("gives up the reattach when the person ends the call or sets the kill switch", async () => {
    let socket = await call();
    drop(socket);
    await stopLiveVoiceSession();
    await flush();
    expect(FakeSocket.instances.every((instance) => instance.readyState === 3)).toBe(true);
    expect(getLiveVoiceSnapshot().state).toBe("idle");

    FakeSocket.instances = [];
    host.starts = 0;
    socket = await call();
    drop(socket);
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    await flush();
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
  });

  it("closes a socket that opens after the kill switch was set", async () => {
    const socket = await call();
    const push = FakeSocket.instances.push.bind(FakeSocket.instances);
    // The switch goes off between the request for the new socket and its open event.
    FakeSocket.instances.push = (...added) => {
      localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
      return push(...added);
    };
    drop(socket);
    await flush();
    expect(FakeSocket.instances).toHaveLength(2);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    expect(FakeSocket.instances[1]?.readyState).toBe(3);
  });

  it("starts a new session when the audio connection fails, instead of listening to nothing", async () => {
    await call();
    failPeer();
    await flush();
    expect({ starts: host.starts, stops: host.stops, peers: peers.length }).toEqual({ starts: 2, stops: ["live-1"], peers: 2 });
    expect(getLiveVoiceSnapshot()).toMatchObject({ sessionId: "live-2", state: "listening", reconnecting: false });
  });

  it("does not take a session up again whose audio connection died with the socket", async () => {
    await call();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    host.down = true;
    drop(FakeSocket.instances.at(-1)!);
    failPeer();
    await waitsForTheHost();
  });

  it("waits for the host too when the audio fails before the page knows its socket is dead", async () => {
    await call();
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    host.down = true;
    failPeer();
    await waitsForTheHost();
  });

  async function waitsForTheHost() {
    await vi.advanceTimersByTimeAsync(20_000);
    // Nothing to do while the host is away: the call waits for it.
    expect({ starts: host.starts, snapshot: getLiveVoiceSnapshot().reconnecting }).toEqual({ starts: 1, snapshot: true });
    host.down = false;
    await vi.advanceTimersByTimeAsync(6_000);
    vi.useRealTimers();
    await flush();
    expect({ starts: host.starts, stops: host.stops }).toEqual({ starts: 2, stops: ["live-1"] });
    expect(getLiveVoiceSnapshot()).toMatchObject({ sessionId: "live-2", state: "listening", reconnecting: false });
  }

  it("obeys the kill switch while the host is away, even if a ticket request hangs", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "setInterval", "clearInterval", "Date"] });
    const socket = await call();
    vi.stubGlobal("fetch", vi.fn(() => new Promise(() => {})));
    drop(socket);
    localStorage.setItem(LIVE_V2_SWITCH_STORAGE_KEY, "0");
    await vi.advanceTimersByTimeAsync(2_100);
    expect(getLiveVoiceSnapshot()).toMatchObject({ state: "error", errorCause: "transport_unavailable" });
    expect(closePeer).toHaveBeenCalled();
  });
});

describe("speech of a reply", () => {
  it("names the call and the turn it belongs to, so the host can stop making it", async () => {
    (window as { goat2Host?: unknown }).goat2Host = { wsUrl: "ws://127.0.0.1:47123/ws", token: "ui-token" };
    const fetchMock = vi.fn(async (_url: string, _init?: RequestInit) => json({ code: "tts_cancelled" }, 409));
    vi.stubGlobal("fetch", fetchMock);
    try {
      speakModularAssistantReply({ transport: "composable_pipeline", speakerMuted: false, sessionId: "live-1", turnId: 4 }, "One. Two.");
      await flush();
      expect(JSON.parse(String(fetchMock.mock.calls[0]?.[1]?.body))).toEqual({ text: "One. Two.", sessionId: "live-1", turnId: 4 });
    } finally {
      vi.unstubAllGlobals();
      delete (window as { goat2Host?: unknown }).goat2Host;
    }
  });
});
