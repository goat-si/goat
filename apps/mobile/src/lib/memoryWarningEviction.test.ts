import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";

const mocks = vi.hoisted(() => ({
  platform: "ios",
  configureCache: vi.fn(),
  clearMemoryCache: vi.fn(async () => true),
  trimHistories: vi.fn(() => 3),
  trimPenMedia: vi.fn(async () => ({ deletedFiles: 5, trackedBytes: 0 })),
  sweepComposer: vi.fn(async () => ({ deletedFiles: 2, deletedBytes: 10 })),
  evictWidgetWebViews: vi.fn(() => 1),
}));

vi.mock("react-native", () => ({
  Platform: {
    get OS() {
      return mocks.platform;
    },
  },
}));
vi.mock("expo-image", () => ({
  Image: { configureCache: mocks.configureCache, clearMemoryCache: mocks.clearMemoryCache },
}));
vi.mock("@goat2/client-runtime/connection", () => ({
  trimDefaultGoat2ThreadCursorStore: mocks.trimHistories,
}));
vi.mock("../features/conversation-find/conversationFindMatches", () => ({ plainCache: new Map() }));
vi.mock("../features/threads/widgetWebViewLru", () => ({
  evictWidgetWebViewsOnMemoryWarning: mocks.evictWidgetWebViews,
}));
vi.mock("./composerChipPresentation", () => ({ readableChipAccents: new Map() }));
vi.mock("./videoThumbnails", () => ({ clearCachedVideoThumbnails: () => 0 }));
vi.mock("../connection/penHttpTunnel", () => ({ trimPenMediaDiskCache: mocks.trimPenMedia }));
vi.mock("./composerImages", () => ({ sweepStaleComposerTempFiles: mocks.sweepComposer }));

import {
  CACHE_MAINTENANCE_DELAY_MS,
  IMAGE_CACHE_LIMITS,
  configureImageCacheLimits,
  evictOnMemoryWarning,
  resetMobileCacheMaintenanceForTests,
  runMobileCacheMaintenance,
  scheduleMobileCacheMaintenance,
} from "./memoryWarningEviction";
import {
  registerMemoryTrimHook,
  resetMemoryTrimHooksForTests,
  runMemoryTrimHooks,
} from "./memoryWarningHooks";

beforeEach(() => {
  mocks.platform = "ios";
  resetMemoryTrimHooksForTests();
  resetMobileCacheMaintenanceForTests();
  for (const mock of [
    mocks.configureCache,
    mocks.clearMemoryCache,
    mocks.trimPenMedia,
    mocks.sweepComposer,
    mocks.evictWidgetWebViews,
  ]) {
    mock.mockClear();
  }
});

afterEach(() => {
  vi.useRealTimers();
});

describe("named memory trim hooks", () => {
  it("runs every registered hook with the reason, containing sync throws and async rejections", async () => {
    const calls: string[] = [];
    registerMemoryTrimHook("sqlite", (reason) => {
      calls.push(`sqlite:${reason}`);
    });
    registerMemoryTrimHook("native", async (reason) => {
      calls.push(`native:${reason}`);
      throw new Error("native trim failed");
    });
    registerMemoryTrimHook("throws", () => {
      throw new Error("sync failure");
    });
    registerMemoryTrimHook("after", (reason) => {
      calls.push(`after:${reason}`);
    });

    const result = await runMemoryTrimHooks("background");

    expect(calls).toEqual(["sqlite:background", "native:background", "after:background"]);
    expect(result.ran).toEqual(["sqlite", "native", "throws", "after"]);
    expect([...result.failed].sort()).toEqual(["native", "throws"]);
  });

  it("replaces a hook registered again under its name, and an old unregister leaves the new one", async () => {
    const first = vi.fn();
    const second = vi.fn();
    const unregisterFirst = registerMemoryTrimHook("pen-media-cache", first);
    const unregisterSecond = registerMemoryTrimHook("pen-media-cache", second);
    unregisterFirst();

    await runMemoryTrimHooks("memory-warning");
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledWith("memory-warning");

    unregisterSecond();
    expect((await runMemoryTrimHooks("memory-warning")).ran).toEqual([]);
  });

  it("evictOnMemoryWarning clears decoded images and runs the trim hooks with its reason", async () => {
    const hook = vi.fn(async () => undefined);
    registerMemoryTrimHook("storage", hook);

    expect(evictOnMemoryWarning("background")).toEqual({ threadHistories: 3, videoThumbnails: 0, webViews: 0 });
    // Backgrounding leaves widget WebViews to the pool's own background cap, which lifts on resume;
    // only a real warning latches the lower cap.
    expect(mocks.evictWidgetWebViews).not.toHaveBeenCalled();
    expect(evictOnMemoryWarning()).toEqual({ threadHistories: 3, videoThumbnails: 0, webViews: 1 });
    expect(mocks.evictWidgetWebViews).toHaveBeenCalledTimes(1);

    expect(mocks.clearMemoryCache).toHaveBeenCalledTimes(2);
    expect(hook.mock.calls).toEqual([["background"], ["memory-warning"]]);
  });
});

describe("image cache limits", () => {
  it("caps SDImageCache on iOS at 32 MiB of decoded images and 64 MiB on disk", () => {
    expect(configureImageCacheLimits()).toBe(true);
    expect(mocks.configureCache).toHaveBeenCalledWith({
      maxMemoryCost: 32 * 1024 * 1024,
      maxDiskSize: 64 * 1024 * 1024,
    });
    expect(IMAGE_CACHE_LIMITS).toEqual({ maxMemoryCost: 33_554_432, maxDiskSize: 67_108_864 });
  });

  it("leaves Android alone, where expo-image has no configureCache and Glide bounds itself", () => {
    mocks.platform = "android";
    expect(configureImageCacheLimits()).toBe(false);
    expect(mocks.configureCache).not.toHaveBeenCalled();
  });
});

describe("launch cache maintenance", () => {
  it("caps the image cache at once and sweeps both disk caches once, after launch settles", async () => {
    vi.useFakeTimers();
    scheduleMobileCacheMaintenance();
    scheduleMobileCacheMaintenance();
    expect(mocks.configureCache).toHaveBeenCalledTimes(2);

    await vi.advanceTimersByTimeAsync(CACHE_MAINTENANCE_DELAY_MS - 1);
    expect(mocks.trimPenMedia).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    await vi.waitFor(() => expect(mocks.sweepComposer).toHaveBeenCalledTimes(1));
    expect(mocks.trimPenMedia).toHaveBeenCalledTimes(1);

    scheduleMobileCacheMaintenance();
    await vi.advanceTimersByTimeAsync(CACHE_MAINTENANCE_DELAY_MS * 2);
    expect(mocks.trimPenMedia).toHaveBeenCalledTimes(1);
  });

  it("does not sweep after an unmount cancels it, and a remount schedules it again", async () => {
    vi.useFakeTimers();
    const cancel = scheduleMobileCacheMaintenance();
    cancel();
    await vi.advanceTimersByTimeAsync(CACHE_MAINTENANCE_DELAY_MS * 2);
    expect(mocks.trimPenMedia).not.toHaveBeenCalled();

    scheduleMobileCacheMaintenance();
    await vi.advanceTimersByTimeAsync(CACHE_MAINTENANCE_DELAY_MS);
    await vi.waitFor(() => expect(mocks.trimPenMedia).toHaveBeenCalledTimes(1));
  });

  it("cancels a sweep already waiting for an idle moment", async () => {
    vi.useFakeTimers();
    const idle = new Map<number, () => void>();
    const cancelled: number[] = [];
    vi.stubGlobal("requestIdleCallback", (run: () => void) => {
      idle.set(idle.size + 1, run);
      return idle.size;
    });
    vi.stubGlobal("cancelIdleCallback", (handle: number) => cancelled.push(handle));
    try {
      const cancel = scheduleMobileCacheMaintenance();
      await vi.advanceTimersByTimeAsync(CACHE_MAINTENANCE_DELAY_MS);
      expect(idle.size).toBe(1);
      cancel();
      expect(cancelled).toEqual([1]);
      expect(mocks.trimPenMedia).not.toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("reports each sweep, and one failing does not stop the other", async () => {
    expect(await runMobileCacheMaintenance()).toEqual({ penMediaFilesDeleted: 5, composerTempFilesDeleted: 2 });
    mocks.trimPenMedia.mockRejectedValueOnce(new Error("file system unavailable"));
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    expect(await runMobileCacheMaintenance()).toEqual({ penMediaFilesDeleted: null, composerTempFilesDeleted: 2 });
    warn.mockRestore();
  });
});
