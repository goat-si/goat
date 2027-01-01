// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio integration tests covering livePictureSource.ts, browserPictureFrame.tsx, and browserFramePainter.ts
import { act, Component, StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, PreviewFrameEvent } from "@goat2/contracts-rs";
import type { HostClient } from "../host/client.ts";
import {
  CURSOR_CLOCK_SKEW_TOLERANCE_MS,
  extractWindowIdFromTargetId,
  getLiveDeviceFrameBucketCountForTests,
  isCursorFreshForFrame,
  pairLiveFrameCursor,
  resetLiveDeviceFramesForTests,
  useLiveDesktopFrame,
  useLiveDeviceFrame,
  useObservedCursorTimestamp,
  type LiveDevicePreviewTarget,
} from "./livePictureSource.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const makeCursor = (
  targetId: string,
  fx = 0.3,
  fy = 0.4,
  phase: AgentCursorSnapshot["phase"] = "acting",
  sequence = 2,
): AgentCursorSnapshot => ({
  identity: {
    environmentId: "t-1",
    runId: "run-1",
    turnId: "turn-1",
    targetId,
    generation: 1,
    sequence,
  },
  phase,
  point: { fx, fy },
  label: "Notes",
});

type Frame = Extract<PreviewFrameEvent, { type: "frame" }>;
const frameAt = (seq: number, capturedAt: number): Frame => ({
  type: "frame",
  seq,
  width: 320,
  height: 200,
  mime: "image/jpeg",
  data: "/9j/4AAQ",
  capturedAt,
  windowId: 101,
});

function pair(frame: Frame, fallbackCursor: AgentCursorSnapshot | null, fallbackCursorAt?: number | null) {
  return pairLiveFrameCursor({
    threadId: "t-1",
    runId: "run-1",
    frame,
    fallbackCursor,
    ...(fallbackCursorAt === undefined ? {} : { fallbackCursorAt }),
  });
}

describe("useLiveDesktopFrame", () => {
  it("forwards frame options, resubscribes safely, avoids render-phase updates under StrictMode, and clears stale frames on restart", async () => {
    type PrivateFrame = { type: "no_picture"; reason: "private" };
    const callbacks: Array<(event: PrivateFrame) => void> = [];
    const unsubscribes: ReturnType<typeof vi.fn>[] = [];
    const subscribe = vi.fn((_options: unknown, callback: (event: PrivateFrame) => void) => {
      callbacks.push(callback);
      const off = vi.fn();
      unsubscribes.push(off);
      return off;
    });
    const sendPrivate = (callback: ((event: PrivateFrame) => void) | undefined) =>
      act(async () => callback?.({ type: "no_picture", reason: "private" }));
    const client = { subscribePreviewFrames: subscribe } as unknown as HostClient;
    const container = document.createElement("div");
    const root = createRoot(container);
    let renders = 0;
    function Probe({ width, watching = true }: { width?: number; watching?: boolean }) {
      renders++;
      const event = useLiveDesktopFrame(
        client,
        { threadId: "t" },
        watching,
        width === undefined ? {} : { maxWidth: width, frameIntervalMs: 900 },
      );
      return <span>{event?.type ?? "empty"}</span>;
    }
    try {
      await act(async () => root.render(<StrictMode><Probe /></StrictMode>));
      expect(renders).toBe(2);
      expect(subscribe).toHaveBeenLastCalledWith(
        expect.objectContaining({ maxWidth: 480, frameIntervalMs: 500 }),
        expect.any(Function),
        expect.any(Function),
      );
      const stale = callbacks.at(-1);
      const before = renders;
      await act(async () => root.render(<StrictMode><Probe width={240} /></StrictMode>));
      expect(renders - before).toBe(2);
      expect(subscribe).toHaveBeenLastCalledWith(
        expect.objectContaining({ maxWidth: 240, frameIntervalMs: 900 }),
        expect.any(Function),
        expect.any(Function),
      );
      expect(unsubscribes.some((off) => off.mock.calls.length > 0)).toBe(true);
      await sendPrivate(stale);
      expect(container.textContent).toBe("empty");
      await sendPrivate(callbacks.at(-1));
      expect(container.textContent).toBe("no_picture");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={false} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={true} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.unmount());
      await sendPrivate(callbacks.at(-1));
    } finally {
      await act(async () => root.unmount());
    }
  });

  it("pairs frame cursorState/cursor cleanly, tolerates minor negative clock skew, keeps stationary active cursors across consecutive frames, and matches windowId (DF-505)", () => {
    expect(extractWindowIdFromTargetId("window:42")).toBe(42);
    expect(extractWindowIdFromTargetId("win_77")).toBe(77);
    expect(extractWindowIdFromTargetId("tab:abc")).toBeNull();
    // Tolerates minor negative client-vs-host clock skew up to -250ms, rejects beyond -250ms without active phase.
    expect(CURSOR_CLOCK_SKEW_TOLERANCE_MS).toBe(250);
    expect(isCursorFreshForFrame(999, 1000)).toBe(true);
    expect(isCursorFreshForFrame(750, 1000)).toBe(true);
    expect(isCursorFreshForFrame(749, 1000)).toBe(false);
    expect(isCursorFreshForFrame(1000, 1000)).toBe(true);
    expect(isCursorFreshForFrame(1005, 1000)).toBe(true);
    // Stationary active cursor remains fresh across newer frames; hidden/yielded is rejected.
    expect(isCursorFreshForFrame(500, 3000, { phase: "acting" })).toBe(true);
    expect(isCursorFreshForFrame(500, 3000, { phase: "thinking" })).toBe(true);
    expect(isCursorFreshForFrame(500, 3000, { phase: "moving" })).toBe(true);
    expect(isCursorFreshForFrame(500, 3000, { phase: "resting" })).toBe(true);
    expect(isCursorFreshForFrame(3000, 3000, { phase: "hidden" })).toBe(false);
    expect(isCursorFreshForFrame(3000, 3000, { phase: "yielded" })).toBe(false);

    const baseFrame = frameAt(1, 2000);
    // 1. Host-paired cursorState wins over any fallback cursor.
    const pairedSnap = makeCursor("window:101", 0.8, 0.2);
    expect(pair({ ...baseFrame, cursorState: pairedSnap }, makeCursor("window:101", 0.1, 0.1), 2500)).toEqual(pairedSnap);

    // 2. Host-paired legacy cursor synthesizes a snapshot and verifies windowId match.
    const legacy = (windowId: number) =>
      pair({ ...baseFrame, cursor: { windowId, point: { fx: 0.5, fy: 0.5 }, phase: "acting" } }, null);
    const fromLegacy = legacy(101);
    expect(fromLegacy?.point).toEqual({ fx: 0.5, fy: 0.5 });
    expect(fromLegacy?.identity.targetId).toBe("window:101");
    expect(legacy(202)).toBeNull();

    // 3. Fallback cursor tolerates negative client-vs-host clock skew (-200ms) and stays visible
    //    when stationary across consecutive frames while phase is active, but drops on hidden/yielded or wrong window.
    const stationaryCursor = makeCursor("window:101", 0.3, 0.4, "acting");
    expect(pair(baseFrame, stationaryCursor, 1800)).toEqual(stationaryCursor);
    expect(pair(frameAt(2, 2500), stationaryCursor, 1800)).toEqual(stationaryCursor);
    expect(pair(frameAt(3, 4000), stationaryCursor, 1800)).toEqual(stationaryCursor);
    expect(pair(baseFrame, makeCursor("window:101", 0.3, 0.4, "hidden"), 2005)).toBeNull();
    expect(pair(baseFrame, makeCursor("window:101", 0.3, 0.4, "yielded"), 2005)).toBeNull();
    expect(pair(baseFrame, makeCursor("window:202"), 2005)).toBeNull();
    expect(
      pairLiveFrameCursor({
        frame: baseFrame,
        fallbackCursor: makeCursor("window:101"),
        fallbackCursorAt: 2000,
        threadId: "t-1",
        runId: "run-1",
        allowUnscopedFallback: false,
      })?.identity.targetId,
    ).toBe("window:101");
  });

  it("keeps stationary active cursor visible across consecutive frames via useObservedCursorTimestamp even with negative browser clock skew", async () => {
    const nowSpy = vi.spyOn(Date, "now").mockReturnValue(1800);
    const container = document.createElement("div");
    const root = createRoot(container);
    const stationary = makeCursor("window:101", 0.4, 0.6, "thinking", 1);
    const hidden: AgentCursorSnapshot = { ...stationary, phase: "hidden" };

    function Probe({ frame, cursor }: { frame: Frame; cursor: AgentCursorSnapshot | null }) {
      const observedAt = useObservedCursorTimestamp(cursor);
      const paired = pair(frame, cursor, observedAt);
      return <span data-paired={paired ? `${paired.phase}:${paired.identity.targetId}` : "none"} />;
    }

    try {
      // Frame 1: host capturedAt (2000) is 200ms ahead of browser Date.now() (1800).
      await act(async () => root.render(<Probe frame={frameAt(1, 2000)} cursor={stationary} />));
      expect(container.querySelector("span")?.getAttribute("data-paired")).toBe("thinking:window:101");

      // Frame 2 & Frame 3: consecutive frames arrive while cursor stays stationary (same reference).
      await act(async () => root.render(<Probe frame={frameAt(2, 2500)} cursor={stationary} />));
      expect(container.querySelector("span")?.getAttribute("data-paired")).toBe("thinking:window:101");
      await act(async () => root.render(<Probe frame={frameAt(3, 3500)} cursor={stationary} />));
      expect(container.querySelector("span")?.getAttribute("data-paired")).toBe("thinking:window:101");

      // Frame 4: cursor transitions to hidden -> immediately suppressed.
      await act(async () => root.render(<Probe frame={frameAt(4, 4000)} cursor={hidden} />));
      expect(container.querySelector("span")?.getAttribute("data-paired")).toBe("none");
    } finally {
      await act(async () => root.unmount());
      nowSpy.mockRestore();
    }
  });
});

class CatchBoundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  override render() {
    return this.state.failed ? <span>caught</span> : this.props.children;
  }
}

function installDeviceHost() {
  const prevHost = window.goat2Host;
  const prevFetch = globalThis.fetch;
  const prevCreateObjectURL = URL.createObjectURL;
  const prevRevokeObjectURL = URL.revokeObjectURL;
  window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "tok" };
  return () => {
    window.goat2Host = prevHost as typeof window.goat2Host & {};
    globalThis.fetch = prevFetch;
    URL.createObjectURL = prevCreateObjectURL;
    URL.revokeObjectURL = prevRevokeObjectURL;
  };
}

const pngResponse = () =>
  new Response(new Uint8Array([137, 80, 78, 71]), {
    status: 200,
    headers: { "content-type": "image/png" },
  });

const advance = (ms: number) => act(async () => {
  await vi.advanceTimersByTimeAsync(ms);
});

function PollProbe({ deviceId, physical, events }: { deviceId: string; physical: boolean; events?: string[] }) {
  const frame = useLiveDeviceFrame({ deviceId, platform: "ios", physical }, true);
  if (frame) events?.push(`render:${frame.src}`);
  return <span data-src={frame?.src ?? "empty"} />;
}

const deviceSrc = (container: HTMLElement) => container.querySelector("span")?.getAttribute("data-src");

describe("useLiveDeviceFrame render purity & pollDeviceOnce fetch timeout (W9 P2-6)", () => {
  afterEach(() => {
    resetLiveDeviceFramesForTests();
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it("never mutates module-level deviceFrameBuckets during SSR or aborted/throwing renders, and cleans up on last unsubscribe", async () => {
    function DeviceProbe({ target, watching = true }: { target: LiveDevicePreviewTarget; watching?: boolean }) {
      const frame = useLiveDeviceFrame(target, watching);
      return <span data-src={frame?.src ?? "empty"} />;
    }

    function ThrowingSibling(): ReactNode {
      throw new Error("abort render before commit");
    }

    // 1. SSR renderToString must be 100% pure (zero bucket insertion).
    expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
    const html = renderToString(<DeviceProbe target={{ deviceId: "ssr-dev-1", platform: "ios" }} watching />);
    expect(html).toContain('data-src="empty"');
    expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);

    // 2. Discarded/throwing render caught by ErrorBoundary must not leak a bucket.
    const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(
          <CatchBoundary>
            <DeviceProbe target={{ deviceId: "aborted-dev-1", platform: "android" }} watching />
            <ThrowingSibling />
          </CatchBoundary>,
        );
      });
      expect(container.textContent).toBe("caught");
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
    } finally {
      await act(async () => root.unmount());
      errSpy.mockRestore();
    }
  });

  it("keeps live device subscription stable across re-renders under StrictMode and shares/cleans up bucket across concurrent mounts", async () => {
    const restore = installDeviceHost();

    let fetchCount = 0;
    globalThis.fetch = vi.fn(async () => {
      fetchCount += 1;
      return pngResponse();
    }) as typeof fetch;
    let urlCounter = 0;
    URL.createObjectURL = vi.fn(() => `blob:dev-frame-${++urlCounter}`);
    const revokeObjectURL = vi.fn();
    URL.revokeObjectURL = revokeObjectURL;

    function DeviceProbe({ label, second = false }: { label: string; second?: boolean }) {
      const f1 = useLiveDeviceFrame({ deviceId: "SIM-STABLE", platform: "ios", physical: false }, true);
      return (
        <div>
          <span data-label={label} data-src={f1?.src ?? "empty"} />
          {second ? <SecondSubscriber /> : null}
        </div>
      );
    }
    function SecondSubscriber() {
      const f2 = useLiveDeviceFrame({ deviceId: "SIM-STABLE", platform: "ios", physical: false }, true);
      return <span data-second={f2?.src ?? "empty"} />;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    const renderStrict = (probe: ReactNode) => act(async () => root.render(<StrictMode>{probe}</StrictMode>));
    const switchSrc = () => container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src");
    try {
      await renderStrict(<DeviceProbe label="v1" second />);
      await vi.waitFor(() => {
        expect(container.querySelector("[data-label]")?.getAttribute("data-src")).toMatch(/^blob:dev-frame-/);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      const countAfterFirstFrame = fetchCount;
      const revokesAfterFirstFrame = revokeObjectURL.mock.calls.length;

      // Re-rendering with a new target object literal for the same device must NOT churn/revoke/refetch.
      await renderStrict(<DeviceProbe label="v2" second />);
      expect(fetchCount).toBe(countAfterFirstFrame);
      expect(revokeObjectURL.mock.calls.length).toBe(revokesAfterFirstFrame);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      // Removing one of two subscribers keeps the bucket alive.
      await renderStrict(<DeviceProbe label="v3" second={false} />);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      expect(revokeObjectURL.mock.calls.length).toBe(revokesAfterFirstFrame);

      // Switching target deviceId and watching on the same mounted component tears down old bucket and creates new one.
      function SwitchProbe({ deviceId, watching = true }: { deviceId: string; watching?: boolean }) {
        const frame = useLiveDeviceFrame({ deviceId, platform: "ios", physical: false }, watching);
        return <span data-switch-src={frame?.src ?? "empty"} />;
      }
      await renderStrict(<SwitchProbe deviceId="SIM-A" watching />);
      await vi.waitFor(() => {
        expect(switchSrc()).toMatch(/^blob:dev-frame-/);
      });
      const simASrc = switchSrc();
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      await renderStrict(<SwitchProbe deviceId="SIM-B" watching />);
      await vi.waitFor(() => {
        const nextSrc = switchSrc();
        expect(nextSrc).toMatch(/^blob:dev-frame-/);
        expect(nextSrc).not.toBe(simASrc);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      expect(revokeObjectURL).toHaveBeenCalledWith(simASrc);

      // Toggling watching=false tears down bucket immediately, and watching=true re-subscribes cleanly.
      await renderStrict(<SwitchProbe deviceId="SIM-B" watching={false} />);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
      expect(switchSrc()).toBe("empty");

      await renderStrict(<SwitchProbe deviceId="SIM-B" watching />);
      await vi.waitFor(() => {
        expect(switchSrc()).toMatch(/^blob:dev-frame-/);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      // Unmounting leaves zero active buckets.
      await act(async () => root.unmount());
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
      expect(revokeObjectURL.mock.calls.length).toBeGreaterThan(revokesAfterFirstFrame);
    } finally {
      restore();
    }
  });

  it("retains URLs through transient failures and publishes replacements before revoking", async () => {
    vi.useFakeTimers();
    const restore = installDeviceHost();
    let calls = 0;
    globalThis.fetch = vi.fn(async () => {
      calls++;
      return calls === 2 || (calls >= 4 && calls <= 6)
        ? new Response(null, { status: 503 })
        : new Response(new Uint8Array([1]), { status: 200 });
    }) as typeof fetch;
    let created = 0;
    URL.createObjectURL = vi.fn(() => `blob:frame-${++created}`);
    const events: string[] = [];
    URL.revokeObjectURL = vi.fn((url: string) => events.push(`revoke:${url}:${deviceSrc(container)}`));
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PollProbe deviceId="lifetime" physical events={events} />));
      expect(deviceSrc(container)).toBe("blob:frame-1");
      await advance(1_500);
      expect(URL.revokeObjectURL).not.toHaveBeenCalled();
      expect(deviceSrc(container)).toBe("blob:frame-1");
      await advance(1_500);
      expect(deviceSrc(container)).toBe("blob:frame-2");
      expect(events.indexOf("render:blob:frame-2")).toBeLessThan(events.findIndex((event) => event.startsWith("revoke:blob:frame-1:")));
      await advance(4_500);
      expect(deviceSrc(container)).toBe("empty");
      expect(URL.revokeObjectURL).toHaveBeenCalledTimes(2);
      expect(URL.revokeObjectURL).toHaveBeenLastCalledWith("blob:frame-2");
      expect(events).toContain("revoke:blob:frame-2:empty");
      await advance(1_500);
      expect(deviceSrc(container)).toBe("blob:frame-3");
      await act(async () => root.unmount());
      expect(URL.revokeObjectURL).toHaveBeenCalledTimes(3);
      expect(URL.revokeObjectURL).toHaveBeenLastCalledWith("blob:frame-3");
    } finally {
      await act(async () => root.unmount());
      restore();
    }
  });

  it("clears the last frame after three empty successful screenshot responses", async () => {
    vi.useFakeTimers();
    const restore = installDeviceHost();
    let calls = 0;
    globalThis.fetch = vi.fn(async () => new Response(++calls === 1 ? new Uint8Array([1]) : new Uint8Array(), { status: 200 })) as typeof fetch;
    URL.createObjectURL = vi.fn(() => "blob:old-frame");
    const atRevoke: string[] = [];
    URL.revokeObjectURL = vi.fn(() => atRevoke.push(deviceSrc(container) ?? "missing"));
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PollProbe deviceId="physical" physical />));
      expect(deviceSrc(container)).toBe("blob:old-frame");
      await advance(3_000);
      expect(deviceSrc(container)).toBe("blob:old-frame");
      await advance(1_500);
      expect(deviceSrc(container)).toBe("empty");
      expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:old-frame");
      expect(atRevoke).toEqual(["empty"]);
    } finally {
      await act(async () => root.unmount());
      restore();
    }
  });

  it("aborts hung pollDeviceOnce fetches after 10s, retries cleanly, and honors outer abort on unmount", async () => {
    vi.useFakeTimers();
    const restore = installDeviceHost();

    const signals: Array<AbortSignal | undefined> = [];
    let callNum = 0;
    globalThis.fetch = vi.fn((_input: RequestInfo | URL, init?: RequestInit) => {
      callNum += 1;
      const sig = init?.signal ?? undefined;
      signals.push(sig);
      if (callNum === 1 || callNum === 3) {
        return new Promise<Response>((_resolve, reject) => {
          const onAbort = () => reject(new Error("aborted"));
          if (sig?.aborted) {
            onAbort();
            return;
          }
          sig?.addEventListener("abort", onAbort, { once: true });
        });
      }
      return Promise.resolve(pngResponse());
    }) as typeof fetch;
    URL.createObjectURL = vi.fn(() => "blob:recovered-frame");
    URL.revokeObjectURL = vi.fn();

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<PollProbe deviceId="SIM-HANG" physical={false} />));
      expect(signals).toHaveLength(1);
      expect(signals[0]?.aborted).toBe(false);

      // Still pending at 9,999ms.
      await advance(9_999);
      expect(signals[0]?.aborted).toBe(false);
      expect(signals).toHaveLength(1);

      // Hits 10,000ms per-request timeout -> aborts hung fetch cleanly.
      await advance(1);
      expect(signals[0]?.aborted).toBe(true);

      // Retries after poll interval (1,500ms) and renders recovered frame.
      await advance(1_500);
      expect(signals).toHaveLength(2);
      expect(deviceSrc(container)).toBe("blob:recovered-frame");

      // Next poll starts and hangs (call #3); unmounting immediately aborts via outer signal with no further retries.
      await advance(1_500);
      expect(signals).toHaveLength(3);
      expect(signals[2]?.aborted).toBe(false);

      await act(async () => {
        root.unmount();
      });
      expect(signals[2]?.aborted).toBe(true);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);

      await advance(20_000);
      expect(signals).toHaveLength(3);
    } finally {
      restore();
    }
  });

  it("paints binary JPEG and WebP with the captured viewport and discards stale decodes", async () => {
    const restore = installDeviceHost();
    vi.useFakeTimers();
    const originalDecode = HTMLImageElement.prototype.decode;
    const sockets: EventTarget[] = [];
    class MediaSocket extends EventTarget {
      constructor() {
        super();
        sockets.push(this);
      }
      close() {}
    }
    const client = { subscribePreviewFrames: vi.fn(() => () => {}) } as unknown as HostClient;
    const points: unknown[] = [];
    function Probe({ epoch }: { epoch: string }) {
      const event = useLiveDesktopFrame(
        client,
        { threadId: "thr_bin_1", surface: "browser", tabId: "tab-1" },
        true,
        { browserEpoch: epoch, frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 262144, maxFps: 45 } },
      );
      if (event?.type !== "frame") return <span>{event?.reason}</span>;
      return (
        <div
          ref={(node) => event.mount(node, "", null)}
          onClick={() => points.push(event.point(400, 250, false))}
        />
      );
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    const render = (epoch: string) => act(async () => root.render(<StrictMode><Probe epoch={epoch} /></StrictMode>));
    const revoked: string[] = [];
    const blobs: Blob[] = [];
    const pending: Array<() => void> = [];
    const message = (data: unknown) => sockets.at(-1)!.dispatchEvent(new MessageEvent("message", { data }));
    const frame = (seq: number, codec = 0) => {
      const bytes = new Uint8Array(21);
      bytes.set([1, 1, codec, 1]);
      const view = new DataView(bytes.buffer);
      view.setUint32(4, seq);
      view.setUint16(8, 800);
      view.setUint16(10, 500);
      bytes.set([0xff, 0xd8, 0xff, seq], 17);
      message(bytes.buffer);
    };
    try {
      vi.stubGlobal("WebSocket", MediaSocket);
      globalThis.fetch = vi.fn(async () => Response.json({ ticket: "tkt_bin", sessionId: "cms_bin" }));
      HTMLImageElement.prototype.decode = () => new Promise((resolve) => pending.push(resolve));
      URL.createObjectURL = (blob) => `blob:picture-${blobs.push(blob as Blob)}`;
      URL.revokeObjectURL = (url) => revoked.push(url);
      await render("1:0");
      expect(client.subscribePreviewFrames).not.toHaveBeenCalled();
      const ticketRequest = vi.mocked(globalThis.fetch).mock.calls[0]?.[1];
      expect(JSON.parse(String(ticketRequest?.body))).toMatchObject({ frameCap: { dpr: 2, maxWidth: 1920, maxBytes: 262144, maxFps: 45 } });

      sockets[0]!.dispatchEvent(new Event("open"));
      message(JSON.stringify({ type: "viewport", viewportWidth: 1440, viewportHeight: 900 }));
      frame(1);
      message(JSON.stringify({ type: "viewport", viewportWidth: 800, viewportHeight: 500 }));
      await act(async () => pending.shift()!());
      const image = () => container.querySelector("img")!;
      expect(image().src).toBe("blob:picture-1");
      image().getBoundingClientRect = () => new DOMRect(0, 0, 800, 500);
      image().click();
      expect(points).toEqual([{ x: 720, y: 450 }]);
      frame(2, 2);
      await act(async () => pending.shift()!());
      expect(image().src).toBe("blob:picture-2");
      expect(blobs.map(({ type, size }) => [type, size])).toEqual([["image/jpeg", 4], ["image/webp", 4]]);
      expect(sockets).toHaveLength(1);
      expect(revoked).toEqual(["blob:picture-1"]);

      frame(3);
      await act(async () => { message(JSON.stringify({ type: "unavailable", reason: "paused" })); });
      await act(async () => pending.shift()!());
      expect(container.textContent).toBe("paused");
      expect(image()).toBeNull();
      expect(revoked.sort()).toEqual(["blob:picture-1", "blob:picture-2", "blob:picture-3"]);
      frame(4);
      await render("1:1");
      await act(async () => pending.shift()!());
      expect(sockets).toHaveLength(2);
      expect(image()).toBeNull();
      sockets[1]!.dispatchEvent(new Event("open"));
      frame(5);
      await act(async () => { sockets[1]!.dispatchEvent(new CloseEvent("close", { code: 1006 })); });
      await advance(750);
      expect(sockets).toHaveLength(3);
      frame(1, 2);
      await act(async () => pending.shift()!());
      expect(image()).toBeNull();
      await act(async () => pending.shift()!());
      expect(image().src).toBe("blob:picture-6");
      frame(2);
      await act(async () => { sockets[2]!.dispatchEvent(new CloseEvent("close", { code: 4401 })); });
      await act(async () => pending.shift()!());
      expect(container.textContent).toBe("stopped");
      expect(revoked.slice(-4).sort()).toEqual(["blob:picture-4", "blob:picture-5", "blob:picture-6", "blob:picture-7"]);
    } finally {
      await act(async () => root.unmount());
      HTMLImageElement.prototype.decode = originalDecode;
      vi.unstubAllGlobals();
      restore();
    }
  });

  it("keeps browser preview subscription open across cross-domain target changes and retains painted frame on transient captureFailed while wiping on private/windowGone/paused", async () => {
    const originalDecode = HTMLImageElement.prototype.decode;
    HTMLImageElement.prototype.decode = async () => {};
    let subCount = 0;
    let unsubCount = 0;
    let emit: ((ev: PreviewFrameEvent) => void) | null = null;
    const client = {
      subscribePreviewFrames: (_input: unknown, cb: (ev: PreviewFrameEvent) => void) => {
        subCount += 1;
        emit = cb;
        return () => {
          unsubCount += 1;
        };
      },
    } as unknown as HostClient;

    const container = document.createElement("div");
    const root = createRoot(container);
    function Harness({ targetLabel, cardId }: { readonly targetLabel: string; readonly cardId: string }) {
      const event = useLiveDesktopFrame(
        client,
        { cardId, threadId: "t-nav", surface: "browser", tabId: "chrome:p1:7", target: targetLabel },
        true,
        { browserEpoch: "1:0" },
      );
      if (event?.type === "frame") {
        return <div ref={(node) => event.mount(node, targetLabel, null)} />;
      }
      return <span>{event?.type === "unavailable" ? event.reason : "empty"}</span>;
    }

    try {
      await act(async () => root.render(<Harness targetLabel="alpha.example" cardId="card-a" />));
      expect(subCount).toBe(1);
      expect(unsubCount).toBe(0);

      await act(async () => {
        emit?.({ type: "frame", seq: 1, width: 640, height: 400, mime: "image/jpeg", data: "/9j/4AAQ" });
      });
      expect(container.querySelector("img[data-live-frame='true']")).not.toBeNull();

      // Cross-domain navigation changes `target` (and even cardId) — zero WS teardown or resubscribe.
      await act(async () => root.render(<Harness targetLabel="beta.example" cardId="card-b" />));
      expect(subCount).toBe(1);
      expect(unsubCount).toBe(0);
      expect(container.querySelector("img[data-live-frame='true']")).not.toBeNull();

      // Single transient captureFailed must NOT clear the painted browser image.
      await act(async () => {
        emit?.({ type: "unavailable", reason: "captureFailed" });
      });
      expect(container.querySelector("img[data-live-frame='true']")).not.toBeNull();

      // Private, paused, and windowGone wipe pixels immediately.
      for (const reason of ["private", "paused", "windowGone"] as const) {
        await act(async () => {
          emit?.({ type: "frame", seq: 2, width: 640, height: 400, mime: "image/jpeg", data: "/9j/4AAQ" });
        });
        expect(container.querySelector("img[data-live-frame='true']")).not.toBeNull();
        await act(async () => {
          emit?.({ type: "unavailable", reason });
        });
        expect(container.querySelector("img[data-live-frame='true']")).toBeNull();
        expect(container.textContent).toBe(reason);
      }
    } finally {
      await act(async () => root.unmount());
      HTMLImageElement.prototype.decode = originalDecode;
    }
  });
});
