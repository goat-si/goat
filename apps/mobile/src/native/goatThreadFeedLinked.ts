import { requireOptionalNativeModule } from "expo";

import { GOAT_THREAD_FEED, goatThreadFeedViewRegistered } from "./goatThreadFeedView";

interface NativeThreadFeedModule {
  isBackendAvailable?(): boolean;
}

let linked: boolean | null = null;

/**
 * The native thread feed is linked and usable in this build (checked once per process): its Expo
 * module, its view config, and (on Rust-SSOT binaries exposing `isBackendAvailable`) its Rust
 * reducer backend. When `GOAT_MOBILE_LINK_PEN_RS=0` excludes `goat-pen-rs`, `isBackendAvailable()`
 * returns false so Thread and GOAT Bot fall back to RN on frame 0 with zero retries.
 */
export function goatThreadFeedLinked(): boolean {
  if (linked !== null) return linked;
  const mod = requireOptionalNativeModule<NativeThreadFeedModule>(GOAT_THREAD_FEED);
  if (mod === null || !goatThreadFeedViewRegistered()) {
    linked = false;
    return linked;
  }
  linked = typeof mod.isBackendAvailable === "function" ? mod.isBackendAvailable() : true;
  return linked;
}
