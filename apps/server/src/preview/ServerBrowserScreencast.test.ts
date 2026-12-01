import { describe, expect, it, vi } from "vite-plus/test";
import {
  RECORDING_SCREENCAST,
  runWithScreencastsPaused,
  setRecordingScreencast,
  settleScreencasts,
} from "./ServerBrowserScreencast.ts";
import type { Recording, ServerTab, ViewerState } from "./ServerBrowserTab.ts";

describe("ServerBrowserScreencast", () => {
  it("settleScreencasts returns false when a screencast pause never settles", async () => {
    vi.useFakeTimers();
    try {
      const pending = settleScreencasts([new Promise<void>(() => {})], 2000);
      await vi.advanceTimersByTimeAsync(2000);
      expect(await pending).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("runWithScreencastsPaused proceeds past stalled viewer pause/resume and queues recording restart behind a stalled stop", async () => {
    vi.useFakeTimers();
    try {
      const calls: Array<{ method: string; params: unknown }> = [];
      let releaseStop!: () => void;
      const stopHeld = new Promise<void>((resolve) => {
        releaseStop = resolve;
      });
      const recording = {
        session: {
          send: vi.fn((method: string, params?: unknown) => {
            calls.push({ method, params });
            return method === "Page.stopScreencast" ? stopHeld : Promise.resolve();
          }),
        },
        screencastParams: Promise.resolve(),
      } as unknown as Recording;
      const stalledViewer = {
        pause: vi.fn(() => new Promise<void>(() => {})),
        resume: vi.fn(() => new Promise<void>(() => {})),
      } as unknown as ViewerState;
      const tab = {
        capturing: 0,
        viewers: new Set([stalledViewer]),
        recording,
      } as unknown as ServerTab;

      const capturePromise = runWithScreencastsPaused(tab, async () => "captured", 2000);
      await vi.advanceTimersByTimeAsync(4000);
      expect(await capturePromise).toBe("captured");
      expect(tab.capturing).toBe(0);
      expect(calls).toEqual([{ method: "Page.stopScreencast", params: undefined }]);

      // Releasing the stop lets the queued restart run once capture is over.
      releaseStop();
      await recording.screencastParams;
      expect(calls).toEqual([
        { method: "Page.stopScreencast", params: undefined },
        { method: "Page.startScreencast", params: RECORDING_SCREENCAST },
      ]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("does not restart a recording that was retired while stop was stalled", async () => {
    let releaseStop!: () => void;
    const stopHeld = new Promise<void>((resolve) => {
      releaseStop = resolve;
    });
    const send = vi.fn((method: string) =>
      method === "Page.stopScreencast" ? stopHeld : Promise.resolve(),
    );
    const recording = {
      session: { send },
      screencastParams: Promise.resolve(),
    } as unknown as Recording;
    const tab = {
      capturing: 0,
      viewers: new Set<ViewerState>(),
      recording,
    } as unknown as ServerTab;

    void setRecordingScreencast(tab, recording, true);
    await Promise.resolve();
    void setRecordingScreencast(tab, recording, false);
    tab.recording = null;
    releaseStop();
    await recording.screencastParams;
    expect(send).toHaveBeenCalledTimes(1);
    expect(send).toHaveBeenCalledWith("Page.stopScreencast", undefined);
  });
});
