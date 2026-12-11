import {
  DEFAULT_PREVIEW_APPEARANCE,
  DEFAULT_PREVIEW_ZOOM_FACTOR,
  DEFAULT_CLIENT_SETTINGS,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { closeTab, createTab, stopBrowserRecording, reserve, begin, finish, requestCancel, cancel, capturePoster } = vi.hoisted(() => ({
  closeTab: vi.fn<(tabId: string) => Promise<void>>(async () => undefined),
  createTab: vi.fn<(tabId: string, options: unknown) => Promise<void>>(),
  stopBrowserRecording: vi.fn(async () => null),
  reserve: vi.fn(async () => "reservation"),
  begin: vi.fn(async () => true),
  finish: vi.fn(async () => true),
  requestCancel: vi.fn(async () => undefined),
  cancel: vi.fn(async () => undefined),
  capturePoster: vi.fn(async (): Promise<{ dataUrl: string; width: number; height: number } | null> => null),
}));

vi.mock("~/components/preview/previewBridge", () => ({
  previewBridge: { closeTab, createTab, reserveIdleTabClose: reserve, beginIdleTabCleanup: begin, finishIdleTabClose: finish, requestIdleTabCloseCancel: requestCancel, cancelIdleTabClose: cancel, captureIdleTabPoster: capturePoster },
}));

vi.mock("./browserRecording", () => ({
  stopBrowserRecording,
}));

import { acquireDesktopTab, forgetHibernatedTabDefaults } from "./desktopTabLifetime";
import { forgetBrowserTabPoster, readBrowserTabPoster } from "./browserTabPosters";
import { __setClientSettingsForTests } from "~/hooks/useSettings";

const DEFAULT_TAB_STATE = {
  zoomFactor: DEFAULT_PREVIEW_ZOOM_FACTOR,
  colorScheme: DEFAULT_PREVIEW_APPEARANCE,
};
import { previewRuntimeTabId } from "./previewRuntimeTabId";

describe("desktopTabLifetime", () => {
  it("forgets hibernated defaults when the tab is permanently closed", async () => {
    createTab.mockResolvedValue(undefined);
    const first = acquireDesktopTab("tab_defaults_cleanup");
    await first.ready;
    expect(await first.hibernate(42, undefined, undefined, undefined, { zoomFactor: 2, audioMuted: true, colorScheme: "dark" })).toBe(true);
    first.release();
    await vi.advanceTimersByTimeAsync(0);
    forgetHibernatedTabDefaults("tab_defaults_cleanup");
    const second = acquireDesktopTab("tab_defaults_cleanup");
    await second.ready;
    expect(createTab).toHaveBeenLastCalledWith("tab_defaults_cleanup", DEFAULT_TAB_STATE);
    second.release();
  });
  it("takes the poster inside the begun close while the guest paints, and keeps it only when the tab sleeps", async () => {
    createTab.mockResolvedValue(undefined);
    const order: string[] = [];
    const poster = { dataUrl: "data:image/jpeg;base64,AAAA", width: 640, height: 400 };
    capturePoster.mockImplementationOnce(async () => { order.push("capture"); return poster; });
    const lease = acquireDesktopTab("tab_poster");
    await lease.ready;
    const paint = vi.fn(async () => { order.push("paint"); return () => order.push("stop"); });
    expect(await lease.hibernate(42, undefined, undefined, undefined, undefined, { paint })).toBe(true);
    expect(order).toEqual(["paint", "capture", "stop"]);
    expect(begin).toHaveBeenCalledBefore(capturePoster);
    expect(capturePoster).toHaveBeenCalledBefore(finish);
    expect(capturePoster).toHaveBeenCalledWith("tab_poster", "reservation", 1);
    expect(readBrowserTabPoster("tab_poster")).toBe(poster);
    // (e) Focusing the tab wakes it: the desktop tab is created again; the poster waits for the woken guest's paint.
    lease.requestWarmth();
    expect(lease.isHibernated()).toBe(false);
    await vi.waitFor(() => expect(createTab.mock.calls.filter(([id]) => id === "tab_poster")).toHaveLength(2));
    forgetBrowserTabPoster("tab_poster");
    lease.release();
  });
  it("sleeps without a poster when the desktop skips it or answers something that is not a small JPEG", async () => {
    createTab.mockResolvedValue(undefined);
    for (const answer of [null, { dataUrl: "data:image/png;base64,AAAA", width: 1, height: 1 }, { dataUrl: "javascript:alert(1)", width: 1, height: 1 }, { dataUrl: "data:image/jpeg;base64,AAAA", width: 0, height: 1 }]) {
      capturePoster.mockResolvedValueOnce(answer as never);
      const lease = acquireDesktopTab("tab_poster_skipped");
      await lease.ready;
      expect(await lease.hibernate(42, undefined, undefined, undefined, undefined, { paint: async () => () => undefined })).toBe(true);
      expect(readBrowserTabPoster("tab_poster_skipped")).toBeNull();
      lease.requestWarmth();
      await lease.ready;
      lease.release();
      await vi.advanceTimersByTimeAsync(0);
    }
    capturePoster.mockRejectedValueOnce(new Error("ipc gone"));
    const lease = acquireDesktopTab("tab_poster_failed");
    await lease.ready;
    expect(await lease.hibernate(42, undefined, undefined, undefined, undefined, { paint: async () => () => undefined })).toBe(true);
    expect(readBrowserTabPoster("tab_poster_failed")).toBeNull();
    lease.release();
  });
  it("drops the poster when protection returns during its capture and never finishes the close", async () => {
    createTab.mockResolvedValue(undefined);
    let eligible = true;
    capturePoster.mockImplementationOnce(async () => { eligible = false; return { dataUrl: "data:image/jpeg;base64,AAAA", width: 2, height: 2 }; });
    const lease = acquireDesktopTab("tab_poster_protected");
    await lease.ready;
    expect(await lease.hibernate(42, () => eligible, undefined, undefined, undefined, { paint: async () => () => undefined })).toBe(false);
    expect(finish).not.toHaveBeenCalled();
    expect(cancel).toHaveBeenCalled();
    expect(readBrowserTabPoster("tab_poster_protected")).toBeNull();
    lease.release();
  });
  it("sleeps without a poster, and without holding its reservation, when the window does not paint", async () => {
    createTab.mockResolvedValue(undefined);
    const lease = acquireDesktopTab("tab_poster_no_paint");
    await lease.ready;
    expect(await lease.hibernate(42, undefined, undefined, undefined, undefined, { paint: async () => null })).toBe(true);
    expect(capturePoster).not.toHaveBeenCalled();
    expect(finish).toHaveBeenCalledWith("tab_poster_no_paint", "reservation", 1);
    expect(readBrowserTabPoster("tab_poster_no_paint")).toBeNull();
    lease.release();
  });
  it("rechecks protection after cleanup and cancels without finishing", async () => {
    createTab.mockResolvedValue(undefined);
    let settle!: () => void;
    stopBrowserRecording.mockReturnValueOnce(new Promise<null>((resolve) => { settle = () => resolve(null); }));
    let protectedNow = false;
    const lease = acquireDesktopTab("tab_new_protection");
    await lease.ready;
    const result = lease.hibernate(42, () => !protectedNow);
    await vi.waitFor(() => expect(stopBrowserRecording).toHaveBeenCalledWith("tab_new_protection"));
    protectedNow = true;
    settle();
    expect(await result).toBe(false);
    expect(finish).not.toHaveBeenCalled();
    expect(cancel).toHaveBeenCalled();
    lease.release();
  });
  it("does not start cleanup when a warmth request precedes delayed reservation", async () => {
    createTab.mockResolvedValue(undefined);
    let settle!: (value: string) => void;
    reserve.mockReturnValueOnce(new Promise<string>((resolve) => { settle = resolve; }));
    const lease = acquireDesktopTab("tab_delayed_reserve");
    await lease.ready;
    const result = lease.hibernate(42);
    await vi.waitFor(() => expect(reserve).toHaveBeenCalled());
    lease.requestWarmth();
    settle("late");
    expect(await result).toBe(false);
    expect(begin).not.toHaveBeenCalled();
    expect(stopBrowserRecording).not.toHaveBeenCalled();
    expect(cancel).toHaveBeenCalledWith("tab_delayed_reserve", "late", 1);
    lease.release();
  });
  it("does not mark a stale finish as hibernated when warmth arrives during finish", async () => {
    vi.useFakeTimers();
    createTab.mockResolvedValue(undefined);
    let settle!: (value: boolean) => void;
    finish.mockReturnValueOnce(new Promise<boolean>((resolve) => { settle = resolve; }));
    const lease = acquireDesktopTab("tab_stale_finish");
    await lease.ready;
    const result = lease.hibernate(42);
    await vi.waitFor(() => expect(finish).toHaveBeenCalled());
    lease.requestWarmth();
    settle(true);
    expect(await result).toBe(false);
    lease.release();
    await vi.advanceTimersByTimeAsync(0);
    expect(closeTab).toHaveBeenCalledWith("tab_stale_finish");
  });
  it("recreates the desktop tab when a stale finish succeeds", async () => {
    createTab.mockResolvedValue(undefined);
    let settle!: (value: boolean) => void;
    finish.mockReturnValueOnce(new Promise<boolean>((resolve) => { settle = resolve; }));
    const lease = acquireDesktopTab("tab_stale_recreate");
    await lease.ready;
    const result = lease.hibernate(42);
    await vi.waitFor(() => expect(finish).toHaveBeenCalled());
    lease.requestWarmth();
    settle(true);
    expect(await result).toBe(false);
    expect(createTab.mock.calls.filter(([id]) => id === "tab_stale_recreate")).toHaveLength(2);
    lease.release();
  });
  it("recreates after finish if protection changed during the finish IPC", async () => {
    createTab.mockResolvedValue(undefined);
    let settle!: (value: boolean) => void;
    finish.mockReturnValueOnce(new Promise<boolean>((resolve) => { settle = resolve; }));
    const remount = vi.fn();
    let eligible = true;
    const lease = acquireDesktopTab("tab_finish_protection");
    await lease.ready;
    const result = lease.hibernate(42, () => eligible, remount);
    await vi.waitFor(() => expect(finish).toHaveBeenCalled());
    eligible = false;
    settle(true);
    expect(await result).toBe(false);
    expect(remount).toHaveBeenCalledOnce();
    expect(createTab.mock.calls.filter(([id]) => id === "tab_finish_protection")).toHaveLength(2);
    lease.release();
  });
  it("reserves and acknowledges cleanup before stopping, and cancels when warmth is renewed", async () => {
    createTab.mockResolvedValue(undefined);
    let settle!: () => void;
    stopBrowserRecording.mockReturnValueOnce(new Promise<null>((resolve) => { settle = () => resolve(null); }));
    const lease = acquireDesktopTab("tab_hibernate_race");
    await lease.ready;
    const result = lease.hibernate(42);
    await vi.waitFor(() => expect(stopBrowserRecording).toHaveBeenCalledWith("tab_hibernate_race"));
    expect(reserve).toHaveBeenCalledBefore(begin);
    expect(begin).toHaveBeenCalledBefore(stopBrowserRecording);
    lease.requestWarmth();
    await vi.waitFor(() => expect(requestCancel).toHaveBeenCalled());
    expect(finish).not.toHaveBeenCalled();
    settle();
    expect(await result).toBe(false);
    expect(cancel).toHaveBeenCalled();
    lease.release();
  });
  beforeEach(() => {
    vi.useFakeTimers();
    __setClientSettingsForTests(DEFAULT_CLIENT_SETTINGS);
    closeTab.mockClear();
    createTab.mockClear();
    stopBrowserRecording.mockClear();
    reserve.mockClear(); begin.mockClear(); finish.mockClear(); requestCancel.mockClear(); cancel.mockClear(); capturePoster.mockClear();
    vi.stubGlobal("window", globalThis);
  });

  afterEach(async () => {
    await vi.runAllTimersAsync();
    vi.useRealTimers();
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("keeps identical server tab ids from two environments in separate desktop slots", async () => {
    vi.useFakeTimers();
    createTab.mockResolvedValue(undefined);
    const tabA = previewRuntimeTabId(
      {
        environmentId: EnvironmentId.make("environment-a"),
        threadId: ThreadId.make("thread-a"),
      },
      "epoch-a",
      "tab_1",
    );
    const tabB = previewRuntimeTabId(
      {
        environmentId: EnvironmentId.make("environment-b"),
        threadId: ThreadId.make("thread-b"),
      },
      "epoch-b",
      "tab_1",
    );

    const first = acquireDesktopTab(tabA);
    const second = acquireDesktopTab(tabB);
    await Promise.all([first.ready, second.ready]);

    expect(createTab).toHaveBeenCalledWith(tabA, DEFAULT_TAB_STATE);
    expect(createTab).toHaveBeenCalledWith(tabB, DEFAULT_TAB_STATE);
    expect(createTab).toHaveBeenCalledTimes(2);

    first.release();
    second.release();
    await vi.advanceTimersByTimeAsync(0);
  });

  it("stops recording before closing the final desktop tab lease", async () => {
    vi.useFakeTimers();
    let resolveStop: (() => void) | undefined;
    stopBrowserRecording.mockReturnValueOnce(
      new Promise<null>((resolve) => {
        resolveStop = () => resolve(null);
      }),
    );
    createTab.mockResolvedValueOnce(undefined);

    const lease = acquireDesktopTab("tab_recording_cleanup");
    await lease.ready;
    lease.release();
    await vi.advanceTimersByTimeAsync(0);

    expect(stopBrowserRecording).toHaveBeenCalledWith("tab_recording_cleanup");
    expect(closeTab).not.toHaveBeenCalled();

    resolveStop?.();
    await Promise.resolve();
    await Promise.resolve();
    expect(closeTab).toHaveBeenCalledWith("tab_recording_cleanup");
  });

  it("waits for an in-flight close before recreating a reacquired tab", async () => {
    vi.useFakeTimers();
    let resolveClose: (() => void) | undefined;
    createTab.mockResolvedValue(undefined);
    closeTab.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        resolveClose = resolve;
      }),
    );

    const initial = acquireDesktopTab("tab_close_reacquire");
    await initial.ready;
    initial.release();
    await vi.advanceTimersByTimeAsync(0);

    expect(closeTab).toHaveBeenCalledWith("tab_close_reacquire");

    const reacquired = acquireDesktopTab("tab_close_reacquire");
    expect(createTab).toHaveBeenCalledTimes(1);

    resolveClose?.();
    await reacquired.ready;
    expect(createTab).toHaveBeenCalledTimes(2);
    reacquired.release();
  });
});
