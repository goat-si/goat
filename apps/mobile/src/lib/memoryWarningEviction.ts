import { trimDefaultGoat2ThreadCursorStore } from "@goat2/client-runtime/connection";
import { Image } from "expo-image";
import { Platform } from "react-native";

import { plainCache } from "../features/conversation-find/conversationFindMatches";
import { evictWidgetWebViewsOnMemoryWarning } from "../features/threads/widgetWebViewLru";
import { readableChipAccents } from "./composerChipPresentation";
import { runMemoryTrimHooks, runMemoryWarningEvictions, type MemoryTrimReason } from "./memoryWarningHooks";
import { clearCachedVideoThumbnails } from "./videoThumbnails";

export interface MemoryWarningEviction {
  /** Cached histories of threads no screen shows (GOAT 2 thread cursor store). */
  readonly threadHistories: number;
  readonly videoThumbnails: number;
  /** Dehydrated inline WebViews evicted down to the memory-warning cap (<= 1). */
  readonly webViews: number;
}

/**
 * expo-image's caches. On iOS SDImageCache ships with no memory or disk limit (0 means unbounded),
 * and a phone measured 74 MB of it on disk. Android's Glide sizes its memory cache from the screen
 * and keeps a 250 MiB disk LRU on its own, and expo-image has no configureCache there.
 */
export const IMAGE_CACHE_LIMITS = {
  maxMemoryCost: 32 * 1024 * 1024,
  maxDiskSize: 64 * 1024 * 1024,
} as const;

/** Applies IMAGE_CACHE_LIMITS where expo-image can apply them; true when they were applied. */
export function configureImageCacheLimits(): boolean {
  if (Platform.OS !== "ios") return false;
  try {
    Image.configureCache({
      maxMemoryCost: IMAGE_CACHE_LIMITS.maxMemoryCost,
      maxDiskSize: IMAGE_CACHE_LIMITS.maxDiskSize,
    });
    return true;
  } catch (error) {
    console.warn("[memory] could not cap the image cache", error);
    return false;
  }
}

/**
 * Releases what the app can rebuild when the OS warns about memory (PERF-P1-06) or the app goes to
 * the background, where iOS may end it within seconds: the in-memory history of every thread
 * without a live subscription (a reopen resumes from the persisted baseline or the host), video
 * thumbnails, expo-image's decoded image cache (images reload from disk), and every named trim hook
 * (the Pen media cache, native and storage owners). On a real warning, excess inline widget
 * WebViews too (capped to <= 1 until the warning clears); backgrounding leaves them to the WebView
 * pool's own background cap, which lifts again on resume. The open thread, the thread list and
 * queued sends stay.
 */
export function evictOnMemoryWarning(reason: MemoryTrimReason = "memory-warning"): MemoryWarningEviction {
  plainCache.clear();
  readableChipAccents.clear();
  runMemoryWarningEvictions();
  const threadHistories = trimDefaultGoat2ThreadCursorStore();
  const videoThumbnails = clearCachedVideoThumbnails();
  const webViews = reason === "memory-warning" ? evictWidgetWebViewsOnMemoryWarning() : 0;
  void Image.clearMemoryCache().catch(() => false);
  void runMemoryTrimHooks(reason);
  return { threadHistories, videoThumbnails, webViews };
}

export interface MobileCacheMaintenance {
  /** Pen media files removed for age, size or as orphans; null when the sweep failed. */
  readonly penMediaFilesDeleted: number | null;
  /** Stale picker and manipulator temp files removed; null when the sweep failed. */
  readonly composerTempFilesDeleted: number | null;
}

/** Long enough that the first thread and its images load before the sweeps read the disk. */
export const CACHE_MAINTENANCE_DELAY_MS = 15_000;

let maintenanceState: "idle" | "scheduled" | "done" = "idle";

/**
 * Caps expo-image's caches now, then once per launch, after startup settles, trims the Pen media
 * cache on disk and deletes stale picker temp files. Returns a cancel function for an unmount
 * before the sweep starts.
 */
export function scheduleMobileCacheMaintenance(options?: { readonly delayMs?: number }): () => void {
  configureImageCacheLimits();
  if (maintenanceState !== "idle") return () => undefined;
  maintenanceState = "scheduled";
  let idleHandle: number | null = null;
  const timer = setTimeout(() => {
    const run = () => {
      idleHandle = null;
      maintenanceState = "done";
      void runMobileCacheMaintenance();
    };
    if (typeof requestIdleCallback === "function") {
      idleHandle = requestIdleCallback(run, { timeout: 10_000 });
    } else {
      run();
    }
  }, options?.delayMs ?? CACHE_MAINTENANCE_DELAY_MS);
  return () => {
    if (maintenanceState !== "scheduled") return;
    clearTimeout(timer);
    if (idleHandle !== null && typeof cancelIdleCallback === "function") cancelIdleCallback(idleHandle);
    maintenanceState = "idle";
  };
}

/** Runs both disk sweeps; one failing does not stop the other. */
export async function runMobileCacheMaintenance(): Promise<MobileCacheMaintenance> {
  const [penMedia, composerTemp] = await Promise.allSettled([
    import("../connection/penHttpTunnel").then((module) => module.trimPenMediaDiskCache()),
    import("./composerImages").then((module) => module.sweepStaleComposerTempFiles()),
  ]);
  if (penMedia.status === "rejected") {
    console.warn("[memory] could not trim the media cache", penMedia.reason);
  }
  if (composerTemp.status === "rejected") {
    console.warn("[memory] could not sweep picker temp files", composerTemp.reason);
  }
  return {
    penMediaFilesDeleted: penMedia.status === "fulfilled" ? penMedia.value.deletedFiles : null,
    composerTempFilesDeleted:
      composerTemp.status === "fulfilled" ? composerTemp.value.deletedFiles : null,
  };
}

/** Lets a unit test schedule the launch sweep again. */
export function resetMobileCacheMaintenanceForTests(): void {
  maintenanceState = "idle";
}
