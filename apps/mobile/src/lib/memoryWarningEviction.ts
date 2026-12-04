import { trimDefaultGoat2ThreadCursorStore } from "@goat/client-runtime/connection";
import { Image } from "expo-image";

import { clearCachedVideoThumbnails } from "./videoThumbnails";

export interface MemoryWarningEviction {
  /** Cached histories of threads no screen shows (GOAT 2 thread cursor store). */
  readonly threadHistories: number;
  readonly videoThumbnails: number;
}

/**
 * Releases what the app can rebuild when the OS warns about memory (PERF-P1-06): the in-memory
 * history of every thread without a live subscription (a reopen resumes from the persisted
 * baseline or the host), video thumbnails, and expo-image's decoded image cache (images reload
 * from disk). The open thread, the thread list and queued sends stay.
 */
export function evictOnMemoryWarning(): MemoryWarningEviction {
  const threadHistories = trimDefaultGoat2ThreadCursorStore();
  const videoThumbnails = clearCachedVideoThumbnails();
  void Image.clearMemoryCache().catch(() => false);
  return { threadHistories, videoThumbnails };
}

