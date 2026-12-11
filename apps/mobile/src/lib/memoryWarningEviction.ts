import { trimDefaultGoat2ThreadCursorStore } from "@goat2/client-runtime/connection";
import { Image } from "expo-image";

import { plainCache } from "../features/conversation-find/conversationFindMatches";
import { evictWidgetWebViewsOnMemoryWarning } from "../features/threads/widgetWebViewLru";
import { readableChipAccents } from "./composerChipPresentation";
import { runMemoryWarningEvictions } from "./memoryWarningHooks";
import { clearCachedVideoThumbnails } from "./videoThumbnails";

export interface MemoryWarningEviction {
  /** Cached histories of threads no screen shows (GOAT 2 thread cursor store). */
  readonly threadHistories: number;
  readonly videoThumbnails: number;
  /** Dehydrated inline WebViews evicted down to the memory-warning cap (<= 1). */
  readonly webViews: number;
}

/**
 * Releases what the app can rebuild when the OS warns about memory (PERF-P1-06): the in-memory
 * history of every thread without a live subscription (a reopen resumes from the persisted
 * baseline or the host), video thumbnails, excess inline widget WebViews (capped to <= 1),
 * and expo-image's decoded image cache (images reload from disk). The open thread, the thread
 * list and queued sends stay.
 */
export function evictOnMemoryWarning(): MemoryWarningEviction {
  plainCache.clear();
  readableChipAccents.clear();
  runMemoryWarningEvictions();
  const threadHistories = trimDefaultGoat2ThreadCursorStore();
  const videoThumbnails = clearCachedVideoThumbnails();
  const webViews = evictWidgetWebViewsOnMemoryWarning();
  void Image.clearMemoryCache().catch(() => false);
  return { threadHistories, videoThumbnails, webViews };
}

