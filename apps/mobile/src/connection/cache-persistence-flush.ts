import {
  requestCachePersistenceFlush,
  setCachePersistenceIntervalMs,
} from "@goat2/client-runtime/state/cache-persistence";
import { registerAppBackgroundFlushHook } from "./cursor-persistence";

// Thread, shell and server-config caches write at most every 30 s, and at once when the app leaves the foreground.
setCachePersistenceIntervalMs(30_000);
registerAppBackgroundFlushHook(requestCachePersistenceFlush);
