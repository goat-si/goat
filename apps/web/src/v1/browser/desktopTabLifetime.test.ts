import {
  DEFAULT_PREVIEW_APPEARANCE,
  DEFAULT_PREVIEW_ZOOM_FACTOR,
  DEFAULT_CLIENT_SETTINGS,
  EnvironmentId,
  ThreadId,
} from "@goat/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const { closeTab, createTab, stopBrowserRecording, reserve, begin, finish, requestCancel, cancel } = vi.hoisted(() => ({
  closeTab: vi.fn<(tabId: string) => Promise<void>>(async () => undefined),
  createTab: vi.fn<() => Promise<void>>(),
  stopBrowserRecording: vi.fn(async () => null),
  reserve: vi.fn(async () => "reservation"),
  begin: vi.fn(async () => true),
  finish: vi.fn(async () => true),
  requestCancel: vi.fn(async () => undefined),
  cancel: vi.fn(async () => undefined),
}));

vi.mock("~/components/preview/previewBridge", () => ({
  previewBridge: { closeTab, createTab, reserveIdleTabClose: reserve, beginIdleTabCleanup: begin, finishIdleTabClose: finish, requestIdleTabCloseCancel: requestCancel, cancelIdleTabClose: cancel },
}));

vi.mock("./browserRecording", () => ({
  stopBrowserRecording,
}));

import { acquireDesktopTab, forgetHibernatedTabDefaults } from "./desktopTabLifetime";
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
    reserve.mockClear(); begin.mockClear(); finish.mockClear(); requestCancel.mockClear(); cancel.mockClear();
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
