// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { describe, expect, it, vi } from "vitest";
import type { AgentCursorSnapshot, PreviewFrameEvent, PreviewFrameNoPicture } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";
import {
  CURSOR_CLOCK_SKEW_TOLERANCE_MS,
  extractWindowIdFromTargetId,
  isCursorFreshForFrame,
  pairLiveFrameCursor,
  useLiveDesktopFrame,
  useObservedCursorTimestamp,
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
      await act(async () => stale?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
      expect(container.textContent).toBe("empty");
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
      expect(container.textContent).toBe("no_picture");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={false} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.render(<StrictMode><Probe width={240} watching={true} /></StrictMode>));
      expect(container.textContent).toBe("empty");
      await act(async () => root.unmount());
      await act(async () => callbacks.at(-1)?.({ type: "no_picture", reason: "private" } as PreviewFrameNoPicture));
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
