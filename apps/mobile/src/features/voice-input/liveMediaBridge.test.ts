import { expect, it, vi } from "vite-plus/test";
import {
  decodeMediaEvent,
  encodeMediaCommand,
  LIVE_MEDIA_HTML,
  LIVE_MEDIA_SCRIPT,
} from "./liveMediaBridge";

it("encodes known media fields only", () => {
  const leaked = { mute: true, token: "secret", threadId: "t", context: ["chat"] };
  expect(encodeMediaCommand(leaked)).toBe('{"mute":true}');
  expect(encodeMediaCommand({ answer: "v=0", speaker: false, cut: true })).toBe(
    '{"answer":"v=0","speaker":false,"cut":true}',
  );
  expect(encodeMediaCommand({ answer: "x".repeat(96_000) })).toBe("{}");
  expect(encodeMediaCommand({ stop: true })).toBe('{"stop":true}');
});

it("decodes bounded media events and rejects everything else", () => {
  expect(decodeMediaEvent('{"offer":"v=0"}')).toEqual({ kind: "offer", sdp: "v=0" });
  expect(decodeMediaEvent(JSON.stringify({ offer: "x".repeat(96_000) }))).toBeNull();
  expect(decodeMediaEvent('{"connected":true}')).toEqual({ kind: "connected" });
  expect(decodeMediaEvent('{"rms":7}')).toEqual({ kind: "level", rms: 1 });
  expect(decodeMediaEvent('{"rms":null}')).toBeNull();
  expect(decodeMediaEvent('{"unsupported":true}')).toEqual({ kind: "unsupported" });
  expect(decodeMediaEvent('{"failed":true,"reason":"NotAllowedError"}')).toEqual({
    kind: "failed",
    reason: "mic_denied",
  });
  expect(decodeMediaEvent('{"failed":true,"reason":"NotReadableError"}')).toEqual({
    kind: "failed",
    reason: "mic_busy",
  });
  expect(decodeMediaEvent('{"failed":true,"reason":"<script>"}')).toEqual({ kind: "failed" });
  expect(decodeMediaEvent("not json")).toBeNull();
  expect(decodeMediaEvent('{"eval":"alert(1)"}')).toBeNull();
  expect(decodeMediaEvent("x".repeat(100_001))).toBeNull();
});

// Runs the real media document script against a fake browser.
async function document(deny?: string) {
  const posted: Record<string, unknown>[] = [];
  const track = { enabled: true, stop: vi.fn(), onended: null as null | (() => void) };
  const stream = { getAudioTracks: () => [track], getTracks: () => [track] };
  const peer = {
    connectionState: "new",
    createDataChannel: vi.fn(),
    addTrack: vi.fn(),
    close: vi.fn(),
    createOffer: vi.fn(async () => ({ sdp: "offer-sdp" })),
    setLocalDescription: vi.fn(async () => {}),
    setRemoteDescription: vi.fn(async () => {}),
  };
  const audio = { muted: false, srcObject: null as unknown, play: vi.fn(async () => {}) };
  const listeners: Record<string, (event: { data: string }) => void> = {};
  const offered = Promise.withResolvers<void>();
  const win = {
    ReactNativeWebView: {
      postMessage: (raw: string) => {
        const message = JSON.parse(raw);
        posted.push(message);
        if (message.offer || message.failed) offered.resolve();
      },
    },
    addEventListener: (name: string, fn: (event: { data: string }) => void) => {
      listeners[name] = fn;
    },
  };
  const doc = { querySelector: () => audio, addEventListener: () => {} };
  const nav = {
    mediaDevices: {
      getUserMedia: vi.fn(async () => {
        if (deny) throw Object.assign(new Error(deny), { name: deny });
        return stream;
      }),
    },
  };
  class Peer {
    constructor() {
      return peer;
    }
  }
  class Context {
    createAnalyser = () => ({ getFloatTimeDomainData: () => {} });
    createMediaStreamSource = () => ({ connect: () => {} });
    close = vi.fn();
  }
  // oxlint-disable-next-line no-new-func -- The document is a static string; this runs it as the WebView would.
  new Function(
    "window",
    "document",
    "navigator",
    "RTCPeerConnection",
    "AudioContext",
    "MediaStream",
    "setInterval",
    "clearInterval",
    LIVE_MEDIA_SCRIPT,
  )(win, doc, nav, Peer, Context, class {}, () => 1, () => {});
  await offered.promise;
  return { posted, track, peer, audio, send: (m: object) => listeners.message!({ data: JSON.stringify(m) }) };
}

it("keeps the microphone track disabled until the answer arrives with the mute state", async () => {
  const d = await document();
  expect(d.track.enabled).toBe(false);
  expect(d.posted).toContainEqual({ offer: "offer-sdp" });
  d.send({ answer: "answer-sdp", speaker: true, mute: false });
  expect(d.track.enabled).toBe(true);
  expect(d.peer.setRemoteDescription).toHaveBeenCalledWith({ type: "answer", sdp: "answer-sdp" });
});

it("mutes and unmutes the track without stopping it or closing the peer", async () => {
  const d = await document();
  d.send({ answer: "answer-sdp", speaker: true, mute: false });
  d.send({ mute: true });
  expect(d.track.enabled).toBe(false);
  d.send({ mute: false });
  expect(d.track.enabled).toBe(true);
  expect(d.track.stop).not.toHaveBeenCalled();
  expect(d.peer.close).not.toHaveBeenCalled();
  d.send({ cut: true });
  expect(d.audio.muted).toBe(true);
  d.send({ cut: false });
  expect(d.audio.muted).toBe(false);
  d.send({ speaker: false });
  expect(d.audio.muted).toBe(true);
  d.send({ stop: true });
  expect(d.track.stop).toHaveBeenCalledOnce();
  expect(d.peer.close).toHaveBeenCalledOnce();
});

it("names a denied microphone and carries no credentials or chat in the document", async () => {
  const d = await document("NotAllowedError");
  expect(d.posted).toEqual([{ failed: true, reason: "NotAllowedError" }]);
  expect(LIVE_MEDIA_HTML).toContain("default-src 'none'");
  expect(LIVE_MEDIA_HTML).not.toMatch(/fetch\(|XMLHttpRequest|localStorage|cookie|Authorization/);
});

it("pauses the 10Hz audio level meter when muted or document is hidden and resumes when unmuted and visible", async () => {
  const posted: unknown[] = [];
  const listeners: Record<string, (e: { data?: string }) => void> = {};
  const offered = Promise.withResolvers<void>();
  const track = { enabled: true, stop: vi.fn(), onended: null as null | (() => void) };
  const audio = { muted: false, srcObject: null as unknown, play: () => Promise.resolve() };
  const win = {
    ReactNativeWebView: {
      postMessage: (raw: string) => {
        const parsed = JSON.parse(raw) as Record<string, unknown>;
        posted.push(parsed);
        if (parsed.offer) offered.resolve();
      },
    },
    addEventListener: (name: string, fn: (e: { data?: string }) => void) => {
      listeners[name] = fn;
    },
  };
  let visibilityState: "visible" | "hidden" = "visible";
  const doc = {
    get visibilityState() {
      return visibilityState;
    },
    querySelector: () => audio,
    addEventListener: (name: string, fn: (e: { data?: string }) => void) => {
      listeners[name] = fn;
    },
    removeEventListener: (name: string) => {
      delete listeners[name];
    },
  };
  const peer = {
    connectionState: "new",
    onconnectionstatechange: null as null | (() => void),
    ontrack: null as null | ((e: unknown) => void),
    createDataChannel: vi.fn(),
    addTrack: vi.fn(),
    createOffer: vi.fn(async () => ({ sdp: "offer-sdp" })),
    setLocalDescription: vi.fn(async () => {}),
    setRemoteDescription: vi.fn(async () => {}),
    close: vi.fn(),
  };
  const nav = {
    mediaDevices: {
      getUserMedia: vi.fn(async () => ({
        getAudioTracks: () => [track],
        getTracks: () => [track],
      })),
    },
  };
  class Peer {
    constructor() {
      return peer;
    }
  }
  const analyserSamples = vi.fn((arr: Float32Array) => {
    arr.fill(0.5);
  });
  class Context {
    createAnalyser = () => ({ getFloatTimeDomainData: analyserSamples });
    createMediaStreamSource = () => ({ connect: () => {} });
    close = vi.fn();
  }
  let nextTimerId = 1;
  const activeIntervals = new Map<number, () => void>();
  const fakeSetInterval = vi.fn((cb: () => void) => {
    const id = nextTimerId++;
    activeIntervals.set(id, cb);
    return id;
  });
  const fakeClearInterval = vi.fn((id: number) => {
    activeIntervals.delete(id);
  });
  // oxlint-disable-next-line no-new-func -- static WebView script exercised in isolation
  new Function(
    "window",
    "document",
    "navigator",
    "RTCPeerConnection",
    "AudioContext",
    "MediaStream",
    "setInterval",
    "clearInterval",
    LIVE_MEDIA_SCRIPT,
  )(win, doc, nav, Peer, Context, class {}, fakeSetInterval, fakeClearInterval);
  await offered.promise;
  await Promise.resolve();

  // Starts muted: meter interval must NOT be armed yet.
  expect(activeIntervals.size).toBe(0);
  expect(fakeSetInterval).not.toHaveBeenCalled();

  // Unmute while visible -> arms 100ms meter.
  listeners.message!({ data: JSON.stringify({ mute: false }) });
  expect(activeIntervals.size).toBe(1);
  for (const cb of activeIntervals.values()) cb();
  expect(analyserSamples).toHaveBeenCalledTimes(1);

  // Backgrounding (visibilityState -> hidden) pauses meter and posts { rms: 0 } once.
  visibilityState = "hidden";
  listeners.visibilitychange!({});
  expect(activeIntervals.size).toBe(0);
  expect(posted.at(-1)).toEqual({ rms: 0 });

  // Returning visible while unmuted resumes meter.
  visibilityState = "visible";
  listeners.visibilitychange!({});
  expect(activeIntervals.size).toBe(1);

  // Muting pauses meter again.
  listeners.message!({ data: JSON.stringify({ mute: true }) });
  expect(activeIntervals.size).toBe(0);
  expect(posted.at(-1)).toEqual({ rms: 0 });

  // Stopping cleans up without throwing.
  listeners.message!({ data: JSON.stringify({ stop: true }) });
  expect(activeIntervals.size).toBe(0);
});
