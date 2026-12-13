# 2026-12-13 — Mobile P16-3: `client_ws.zstd/1`, `mobile.clientCore` Routing & Labs Graduation

## Scope

1. **`client_ws.zstd/1` wire compression on mobile**:
   - Add `client_ws.zstd/1` + pinned dictionary (`dict:09b78446ef28d6cc`) negotiation and bounded `Z1` frame encode/decode in `apps/mobile/modules/goat-pen-rs/src/lib.rs` (`goat2-pen-rs`), matching the host's `crates/goat2-host-ws/src/ws/client_compression.rs` security invariants (8 MiB cap, window log max 23, fail-closed secret-frame bypass, shrink-only threshold, exact UTF-8 validation, graceful fallback to uncompressed JSON).
   - Extend `apps/mobile/src/connection/transportNegotiation.ts` and `apps/mobile/src/connection/penSocket.ts` to negotiate `client_ws.zstd/1` (`dict:09b78446ef28d6cc`) with clean fallback to uncompressed JSON when the host or build lacks zstd support.
2. **`mobile.clientCore` JS -> Rust subscription routing**:
   - Add `apps/mobile/src/connection/client-core.ts` (`clientCoreInBuild`, `resolveClientCoreNative`, `createMobileClientCoreController`) backed by the linked `GoatPenRs` native module.
   - Wire `PenSocket` and `createMobilePenSocket` (`apps/mobile/src/connection/platform.ts`) to attach sockets, route `subscribe_thread` subscriptions before sending, unroute on `unsubscribe`, detach on close, and fail open to JS passthrough on runtime errors — active only when `part12Flags()["mobile.clientCore"] === "rust"` and `GoatPenRs` is linked (`"rn"` remains the safe default with the existing crash-loop guard intact).
3. **Labs graduation & dead flag cleanup**:
   - Retire the 4 unconditional/readerless legacy Part 12 flags (`mobile.fastWorkspaceNavigation`, `mobile.conversationPreparation`, `mobile.botStructuralTimeline`, `mobile.incrementalChildIndex`) from `apps/mobile/src/perf/part12Flags.ts` while preserving backward-compatible decoding of persisted records.
   - Expose an interactive `Rust client core` switch in `Settings -> App -> Labs` only when `GoatPenRs` is linked (keeping `"Not included in this build."` when unlinked), preserving all 9 locales (`pnpm check:i18n`).

## Status

- Plan: complete.
- Build: in progress.
- Check: pending.
- Review: pending.
