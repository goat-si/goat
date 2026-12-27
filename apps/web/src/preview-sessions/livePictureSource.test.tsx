// @vitest-environment jsdom
import { act, Component, StrictMode, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { renderToString } from "react-dom/server";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, PreviewFrameEvent, PreviewFrameNoPicture } from "@goat2/contracts-rs";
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

describe("useLiveDesktopFrame", () => {
  it("forwards frame options, resubscribes safely, avoids render-phase updates under StrictMode, and clears stale frames on restart", async () => {
    const callbacks: Array<(event: PreviewFrameNoPicture) => void> = [];
    const unsubscribes: ReturnType<typeof vi.fn>[] = [];
    const subscribe = vi.fn((_options: unknown, callback: (event: PreviewFrameNoPicture) => void) => {
      callbacks.push(callback);
      const off = vi.fn();
      unsubscribes.push(off);
      return off;
    });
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
      await act(async () => stale?.({ type: "no_picture", reason: "private" } as unknown as PreviewFrameNoPicture));
      expect(container.textContent).toBe("empty");
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as unknown as PreviewFrameNoPicture));
      expect(container.textContent).toBe("no_picture");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={false} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={true} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.unmount());
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as unknown as PreviewFrameNoPicture));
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

    const makeCursor = (
      targetId: string,
      fx = 0.3,
      fy = 0.4,
      phase: AgentCursorSnapshot["phase"] = "acting",
    ): AgentCursorSnapshot => ({
      identity: {
        environmentId: "t-1",
        runId: "run-1",
        turnId: "turn-1",
        targetId,
        generation: 1,
        sequence: 2,
      },
      phase,
      point: { fx, fy },
      label: "Notes",
    });

    type Frame = Extract<PreviewFrameEvent, { type: "frame" }>;
    const baseFrame: Frame = {
      type: "frame",
      seq: 1,
      width: 320,
      height: 200,
      mime: "image/jpeg",
      data: "/9j/4AAQ",
      capturedAt: 2000,
      windowId: 101,
    };

    // 1. Host-paired cursorState wins over any fallback cursor.
    const pairedSnap = makeCursor("window:101", 0.8, 0.2);
    expect(
      pairLiveFrameCursor({
        frame: { ...baseFrame, cursorState: pairedSnap },
        fallbackCursor: makeCursor("window:101", 0.1, 0.1),
        fallbackCursorAt: 2500,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toEqual(pairedSnap);

    // 2. Host-paired legacy cursor synthesizes a snapshot and verifies windowId match.
    const fromLegacy = pairLiveFrameCursor({
      frame: { ...baseFrame, cursor: { windowId: 101, point: { fx: 0.5, fy: 0.5 }, phase: "acting" } },
      fallbackCursor: null,
      threadId: "t-1",
      runId: "run-1",
    });
    expect(fromLegacy?.point).toEqual({ fx: 0.5, fy: 0.5 });
    expect(fromLegacy?.identity.targetId).toBe("window:101");
    expect(
      pairLiveFrameCursor({
        frame: { ...baseFrame, cursor: { windowId: 202, point: { fx: 0.5, fy: 0.5 }, phase: "acting" } },
        fallbackCursor: null,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toBeNull();

    // 3. Fallback cursor tolerates negative client-vs-host clock skew (-200ms) and stays visible
    //    when stationary across consecutive frames while phase is active, but drops on hidden/yielded or wrong window.
    const stationaryCursor = makeCursor("window:101", 0.3, 0.4, "acting");
    expect(
      pairLiveFrameCursor({
        frame: baseFrame,
        fallbackCursor: stationaryCursor,
        fallbackCursorAt: 1800,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toEqual(stationaryCursor);
    expect(
      pairLiveFrameCursor({
        frame: { ...baseFrame, seq: 2, capturedAt: 2500 },
        fallbackCursor: stationaryCursor,
        fallbackCursorAt: 1800,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toEqual(stationaryCursor);
    expect(
      pairLiveFrameCursor({
        frame: { ...baseFrame, seq: 3, capturedAt: 4000 },
        fallbackCursor: stationaryCursor,
        fallbackCursorAt: 1800,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toEqual(stationaryCursor);
    expect(
      pairLiveFrameCursor({
        frame: baseFrame,
        fallbackCursor: makeCursor("window:101", 0.3, 0.4, "hidden"),
        fallbackCursorAt: 2005,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toBeNull();
    expect(
      pairLiveFrameCursor({
        frame: baseFrame,
        fallbackCursor: makeCursor("window:101", 0.3, 0.4, "yielded"),
        fallbackCursorAt: 2005,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toBeNull();
    expect(
      pairLiveFrameCursor({
        frame: baseFrame,
        fallbackCursor: makeCursor("window:202"),
        fallbackCursorAt: 2005,
        threadId: "t-1",
        runId: "run-1",
      }),
    ).toBeNull();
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
    const stationary: AgentCursorSnapshot = {
      identity: {
        environmentId: "t-1",
        runId: "run-1",
        turnId: "turn-1",
        targetId: "window:101",
        generation: 1,
        sequence: 1,
      },
      phase: "thinking",
      point: { fx: 0.4, fy: 0.6 },
      label: "Notes",
    };
    const hidden: AgentCursorSnapshot = { ...stationary, phase: "hidden" };
    type Frame = Extract<PreviewFrameEvent, { type: "frame" }>;

    function Probe({ frame, cursor }: { frame: Frame; cursor: AgentCursorSnapshot | null }) {
      const observedAt = useObservedCursorTimestamp(cursor);
      const paired = pairLiveFrameCursor({
        frame,
        fallbackCursor: cursor,
        fallbackCursorAt: observedAt,
        threadId: "t-1",
        runId: "run-1",
      });
      return <span data-paired={paired ? `${paired.phase}:${paired.identity.targetId}` : "none"} />;
    }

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
    const prevHost = window.goat2Host;
    const prevFetch = globalThis.fetch;
    const prevCreateObjectURL = URL.createObjectURL;
    const prevRevokeObjectURL = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "tok" };

    let fetchCount = 0;
    globalThis.fetch = vi.fn(async () => {
      fetchCount += 1;
      return new Response(new Uint8Array([137, 80, 78, 71]), {
        status: 200,
        headers: { "content-type": "image/png" },
      });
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
    try {
      await act(async () => {
        root.render(<StrictMode><DeviceProbe label="v1" second /></StrictMode>);
      });
      await vi.waitFor(() => {
        expect(container.querySelector("[data-label]")?.getAttribute("data-src")).toMatch(/^blob:dev-frame-/);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      const countAfterFirstFrame = fetchCount;
      const revokesAfterFirstFrame = revokeObjectURL.mock.calls.length;

      // Re-rendering with a new target object literal for the same device must NOT churn/revoke/refetch.
      await act(async () => {
        root.render(<StrictMode><DeviceProbe label="v2" second /></StrictMode>);
      });
      expect(fetchCount).toBe(countAfterFirstFrame);
      expect(revokeObjectURL.mock.calls.length).toBe(revokesAfterFirstFrame);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      // Removing one of two subscribers keeps the bucket alive.
      await act(async () => {
        root.render(<StrictMode><DeviceProbe label="v3" second={false} /></StrictMode>);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      expect(revokeObjectURL.mock.calls.length).toBe(revokesAfterFirstFrame);

      // Switching target deviceId and watching on the same mounted component tears down old bucket and creates new one.
      function SwitchProbe({ deviceId, watching = true }: { deviceId: string; watching?: boolean }) {
        const frame = useLiveDeviceFrame({ deviceId, platform: "ios", physical: false }, watching);
        return <span data-switch-src={frame?.src ?? "empty"} />;
      }
      await act(async () => {
        root.render(<StrictMode><SwitchProbe deviceId="SIM-A" watching /></StrictMode>);
      });
      await vi.waitFor(() => {
        expect(container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src")).toMatch(/^blob:dev-frame-/);
      });
      const simASrc = container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src");
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      await act(async () => {
        root.render(<StrictMode><SwitchProbe deviceId="SIM-B" watching /></StrictMode>);
      });
      await vi.waitFor(() => {
        const nextSrc = container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src");
        expect(nextSrc).toMatch(/^blob:dev-frame-/);
        expect(nextSrc).not.toBe(simASrc);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);
      expect(revokeObjectURL).toHaveBeenCalledWith(simASrc);

      // Toggling watching=false tears down bucket immediately, and watching=true re-subscribes cleanly.
      await act(async () => {
        root.render(<StrictMode><SwitchProbe deviceId="SIM-B" watching={false} /></StrictMode>);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
      expect(container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src")).toBe("empty");

      await act(async () => {
        root.render(<StrictMode><SwitchProbe deviceId="SIM-B" watching /></StrictMode>);
      });
      await vi.waitFor(() => {
        expect(container.querySelector("[data-switch-src]")?.getAttribute("data-switch-src")).toMatch(/^blob:dev-frame-/);
      });
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(1);

      // Unmounting leaves zero active buckets.
      await act(async () => root.unmount());
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);
      expect(revokeObjectURL.mock.calls.length).toBeGreaterThan(revokesAfterFirstFrame);
    } finally {
      window.goat2Host = prevHost as typeof window.goat2Host & {};
      globalThis.fetch = prevFetch;
      URL.createObjectURL = prevCreateObjectURL;
      URL.revokeObjectURL = prevRevokeObjectURL;
    }
  });

  it("retains URLs through transient failures and publishes replacements before revoking", async () => {
    vi.useFakeTimers();
    const previousHost = window.goat2Host;
    const previousFetch = globalThis.fetch;
    const previousCreate = URL.createObjectURL;
    const previousRevoke = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "tok" };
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
    URL.revokeObjectURL = vi.fn((url: string) => events.push(`revoke:${url}:${container.querySelector("span")?.getAttribute("data-src")}`));
    function Probe() {
      const frame = useLiveDeviceFrame({ deviceId: "lifetime", platform: "ios", physical: true }, true);
      if (frame) events.push(`render:${frame.src}`);
      return <span data-src={frame?.src ?? "empty"} />;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<Probe />));
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:frame-1");
      await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      expect(URL.revokeObjectURL).not.toHaveBeenCalled();
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:frame-1");
      await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:frame-2");
      expect(events.indexOf("render:blob:frame-2")).toBeLessThan(events.findIndex((event) => event.startsWith("revoke:blob:frame-1:")));
      await act(async () => { await vi.advanceTimersByTimeAsync(4_500); });
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("empty");
      expect(URL.revokeObjectURL).toHaveBeenCalledTimes(2);
      expect(URL.revokeObjectURL).toHaveBeenLastCalledWith("blob:frame-2");
      expect(events).toContain("revoke:blob:frame-2:empty");
      await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:frame-3");
      await act(async () => root.unmount());
      expect(URL.revokeObjectURL).toHaveBeenCalledTimes(3);
      expect(URL.revokeObjectURL).toHaveBeenLastCalledWith("blob:frame-3");
    } finally {
      await act(async () => root.unmount());
      window.goat2Host = previousHost as typeof window.goat2Host & {};
      globalThis.fetch = previousFetch;
      URL.createObjectURL = previousCreate;
      URL.revokeObjectURL = previousRevoke;
    }
  });

  it("clears the last frame after three empty successful screenshot responses", async () => {
    vi.useFakeTimers();
    const previousHost = window.goat2Host;
    const previousFetch = globalThis.fetch;
    const previousCreate = URL.createObjectURL;
    const previousRevoke = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "tok" };
    let calls = 0;
    globalThis.fetch = vi.fn(async () => new Response(++calls === 1 ? new Uint8Array([1]) : new Uint8Array(), { status: 200 })) as typeof fetch;
    URL.createObjectURL = vi.fn(() => "blob:old-frame");
    const atRevoke: string[] = [];
    URL.revokeObjectURL = vi.fn(() => atRevoke.push(container.querySelector("span")?.getAttribute("data-src") ?? "missing"));
    function Probe() {
      const frame = useLiveDeviceFrame({ deviceId: "physical", platform: "ios", physical: true }, true);
      return <span data-src={frame?.src ?? "empty"} />;
    }
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(<Probe />));
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:old-frame");
      await act(async () => { await vi.advanceTimersByTimeAsync(3_000); });
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:old-frame");
      await act(async () => { await vi.advanceTimersByTimeAsync(1_500); });
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("empty");
      expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:old-frame");
      expect(atRevoke).toEqual(["empty"]);
    } finally {
      await act(async () => root.unmount());
      window.goat2Host = previousHost as typeof window.goat2Host & {};
      globalThis.fetch = previousFetch;
      URL.createObjectURL = previousCreate;
      URL.revokeObjectURL = previousRevoke;
    }
  });

  it("aborts hung pollDeviceOnce fetches after 10s, retries cleanly, and honors outer abort on unmount", async () => {
    vi.useFakeTimers();
    const prevHost = window.goat2Host;
    const prevFetch = globalThis.fetch;
    const prevCreateObjectURL = URL.createObjectURL;
    const prevRevokeObjectURL = URL.revokeObjectURL;
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "tok" };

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
      return Promise.resolve(
        new Response(new Uint8Array([137, 80, 78, 71]), {
          status: 200,
          headers: { "content-type": "image/png" },
        }),
      );
    }) as typeof fetch;
    URL.createObjectURL = vi.fn(() => "blob:recovered-frame");
    URL.revokeObjectURL = vi.fn();

    function Probe() {
      const frame = useLiveDeviceFrame({ deviceId: "SIM-HANG", platform: "ios", physical: false }, true);
      return <span data-src={frame?.src ?? "empty"} />;
    }

    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => {
        root.render(<Probe />);
      });
      expect(signals).toHaveLength(1);
      expect(signals[0]?.aborted).toBe(false);

      // Still pending at 9,999ms.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(9_999);
      });
      expect(signals[0]?.aborted).toBe(false);
      expect(signals).toHaveLength(1);

      // Hits 10,000ms per-request timeout -> aborts hung fetch cleanly.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(signals[0]?.aborted).toBe(true);

      // Retries after poll interval (1,500ms) and renders recovered frame.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_500);
      });
      expect(signals).toHaveLength(2);
      expect(container.querySelector("span")?.getAttribute("data-src")).toBe("blob:recovered-frame");

      // Next poll starts and hangs (call #3); unmounting immediately aborts via outer signal with no further retries.
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1_500);
      });
      expect(signals).toHaveLength(3);
      expect(signals[2]?.aborted).toBe(false);

      await act(async () => {
        root.unmount();
      });
      expect(signals[2]?.aborted).toBe(true);
      expect(getLiveDeviceFrameBucketCountForTests()).toBe(0);

      await act(async () => {
        await vi.advanceTimersByTimeAsync(20_000);
      });
      expect(signals).toHaveLength(3);
    } finally {
      window.goat2Host = prevHost as typeof window.goat2Host & {};
      globalThis.fetch = prevFetch;
      URL.createObjectURL = prevCreateObjectURL;
      URL.revokeObjectURL = prevRevokeObjectURL;
    }
  });

  it("streams binary /ws/control/media frames with viewport dimensions and replaces frame on unavailable reason", async () => {
    const prevHost = window.goat2Host;
    const prevFetch = globalThis.fetch;
    const prevWs = globalThis.WebSocket;

    const sockets: Array<{ emit: (type: string, ev: unknown) => void }> = [];
    class MockBinaryWs {
      binaryType = "blob";
      readyState = 0;
      private listeners = new Map<string, Array<(ev: unknown) => void>>();
      constructor(_url: string) {
        sockets.push(this);
      }
      addEventListener(type: string, fn: (ev: unknown) => void) {
        const list = this.listeners.get(type) ?? [];
        list.push(fn);
        this.listeners.set(type, list);
      }
      send(_data: string) {}
      close() {
        this.readyState = 3;
      }
      emit(type: string, ev: unknown) {
        if (type === "open") this.readyState = 1;
        if (type === "close") this.readyState = 3;
        for (const fn of this.listeners.get(type) ?? []) fn(ev);
      }
    }

    const fakeClient = {
      subscribePreviewFrames: vi.fn(() => () => {}),
    } as unknown as HostClient;

    function Probe() {
      const ev = useLiveDesktopFrame(
        fakeClient,
        { threadId: "thr_bin_1", surface: "browser", tabId: "tab-1" },
        true,
        // A new object per render: the stream must not be opened again for it.
        { useBinaryMedia: true, frameCap: { dpr: 2, maxWidth: 1920 } },
      );
      if (!ev) return <div data-state="connecting" />;
      if (ev.type === "frame") {
        return (
          <div
            data-state="live"
            data-seq={String(ev.seq)}
            data-vp={`${ev.viewportWidth ?? 0}x${ev.viewportHeight ?? 0}`}
          />
        );
      }
      return <div data-state="unavailable" data-reason={ev.reason} />;
    }

    const container = document.createElement("div");
    document.body.appendChild(container);
    const root = createRoot(container);

    try {
      window.goat2Host = { wsUrl: "ws://127.0.0.1:4123/ws", token: "tok_bin" };
      globalThis.fetch = vi.fn(
        async () =>
          new Response(
            JSON.stringify({
              ticket: "tkt_bin",
              sessionId: "cms_bin",
              expiresInSecs: 30,
              expiresAtMs: 999999,
              wsPath: "/ws/control/media",
            }),
            { status: 200, headers: { "content-type": "application/json" } },
          ),
      ) as unknown as typeof fetch;
      globalThis.WebSocket = MockBinaryWs as unknown as typeof WebSocket;

      await act(async () => {
        root.render(<Probe />);
        await Promise.resolve();
        await Promise.resolve();
      });

      expect(sockets).toHaveLength(1);
      expect(fakeClient.subscribePreviewFrames).not.toHaveBeenCalled();
      const ticketRequest = vi.mocked(globalThis.fetch).mock.calls[0]?.[1];
      expect(JSON.parse(String(ticketRequest?.body))).toMatchObject({ frameCap: { dpr: 2, maxWidth: 1920 } });

      // Emit open + viewport metadata + 17-byte binary JPEG frame.
      const binFrame = new Uint8Array(17 + 4);
      const view = new DataView(binFrame.buffer);
      view.setUint8(0, 1); // version
      view.setUint8(1, 1); // browser
      view.setUint8(2, 0); // jpeg
      view.setUint8(3, 1); // KEYFRAME
      view.setUint32(4, 1, false); // seq
      view.setUint16(8, 800, false);
      view.setUint16(10, 500, false);
      view.setUint32(12, 40, false);
      view.setUint8(16, 0);
      binFrame.set([0xff, 0xd8, 0xff, 0xd9], 17);

      act(() => {
        sockets[0]?.emit("open", {});
        sockets[0]?.emit("message", {
          data: JSON.stringify({ type: "viewport", viewportWidth: 1440, viewportHeight: 900 }),
        });
        sockets[0]?.emit("message", { data: binFrame.buffer });
      });

      expect(container.querySelector("[data-state]")?.getAttribute("data-state")).toBe("live");
      expect(container.querySelector("[data-state]")?.getAttribute("data-vp")).toBe("1440x900");

      // Emit non-private unavailable (`paused`): immediately replaces live frame!
      act(() => {
        sockets[0]?.emit("message", {
          data: JSON.stringify({ type: "unavailable", reason: "paused", seq: 2 }),
        });
      });

      expect(container.querySelector("[data-state]")?.getAttribute("data-state")).toBe("unavailable");
      expect(container.querySelector("[data-state]")?.getAttribute("data-reason")).toBe("paused");

      act(() => {
        root.unmount();
      });
    } finally {
      container.remove();
      window.goat2Host = prevHost as typeof window.goat2Host & {};
      globalThis.fetch = prevFetch;
      globalThis.WebSocket = prevWs;
    }
  });
});
