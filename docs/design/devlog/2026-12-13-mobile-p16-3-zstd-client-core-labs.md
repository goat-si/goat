# 2026-12-13 — Mobile P16-3: `client_ws.zstd/1`, `mobile.clientCore` Routing & Labs Graduation

## Summary

1. **`client_ws.zstd/1` codec & negotiation on mobile**:
   - Implemented `client_ws.zstd/1` (`Z1` framing + pinned 32 KiB dictionary `dict:09b78446ef28d6cc`) encode/decode and capability negotiation in `apps/mobile/modules/goat-pen-rs/src/zstd_wire.rs` and `apps/mobile/modules/goat-pen-rs/src/lib.rs` (`BridgeCodec`).
   - Enforces the same security and resource invariants as `crates/goat2-host-ws/src/ws/client_compression.rs`: 8 MiB declared-length cap (`1009`), zstd `window_log_max(23)`, bounded `declared + 1` decompression and strict UTF-8 checks (`1007`), unnegotiated/dict-in-raw refusal (`1003`), unknown binary magic (`1002` when zstd is active), fail-closed secret-frame allowlist and marker bypass, shrink-only threshold, and clean fallback to uncompressed JSON (`ClientWsZstdMode::Off`) when the host lacks zstd or reports a dictionary mismatch.
   - Extended `apps/mobile/src/connection/transportNegotiation.ts` and `apps/mobile/src/connection/penSocket.ts` with `clientWsZstdNative`, `localOffer`, `readGrant`, `looksLikeClientWsZstd`, and `decodeClientWsZstdFrame`. `PenSocket` only advertises `client_ws.zstd/1` when the native bridge explicitly exposes `offerClientWsZstd`, keeping existing text/SchemaBinary bridges cleanly on uncompressed JSON.
2. **`mobile.clientCore` JS -> Rust subscription routing**:
   - Added `apps/mobile/src/connection/client-core.ts` (`resolveClientCoreNative`, `clientCoreInBuild`, `parseRoutableOutboundFrame`, `createSocketClientCoreSession`, `attachMobileClientCoreIfEnabled`).
   - Wired `PenSocket` (`apps/mobile/src/connection/penSocket.ts`) and `createMobilePenSocket` (`apps/mobile/src/connection/platform.ts`) to attach `GoatPenRs` on socket open, route outgoing `subscribe_thread` frames (for both thread and GOAT Bot scopes) before writing to the socket, unroute on `unsubscribe`, detach on close, and fail open to JS passthrough (calling `detachSocket`) on `onCoreError` or runtime throws.
   - Active only when `part12Flags()["mobile.clientCore"] === "rust"` and `GoatPenRs` is linked; `"rn"` remains the safe default and the existing crash-loop guard is preserved.
3. **Labs graduation & retired Part 12 flags**:
   - Retired the 4 unconditional/readerless legacy flags (`mobile.fastWorkspaceNavigation`, `mobile.conversationPreparation`, `mobile.botStructuralTimeline`, `mobile.incrementalChildIndex`) from `apps/mobile/src/perf/part12Flags.ts` while keeping backward-compatible decoding that silently drops unknown stored keys.
   - Wired `clientCoreInBuild()` into `apps/mobile/src/features/settings/labs/labsAvailability.ts`, `labsFeatures.ts`, and `SettingsLabsRouteScreen.tsx` so `Rust client core` exposes an interactive toggle only when `GoatPenRs` is linked and remains read-only (`"Not included in this build."`) when unlinked, with all 9 i18n locales intact.

## Review & Hardening

Two independent pre-PR reviews identified and verified fixes for:
- Guarding `PenSocket.startNegotiation` behind `clientWsZstdNative(Pen)` so bridges without native binary `Z1` decoding never advertise `client_ws.zstd/1` and never risk a `1003` close loop.
- Calling `detach()` (including `native.detachSocket`) inside `onCoreError` in `apps/mobile/src/connection/client-core.ts` so native state never lingers after bridge errors.
- Host close-code parity in `apps/mobile/modules/goat-pen-rs/src/lib.rs` (`1002` for unknown binary magic while zstd is active) and `zstd_wire.rs` (returning `Ok(None)` immediately when `ClientWsZstdMode::Off`).

## Verification

Base: `origin/goat2` (`3981a027f9`). All checks below ran on the final tree with exit code `0`:
- `cargo fmt --check` — pass
- `cargo clippy -p goat2-pen-rs -p goat2-client-ffi --all-targets -- -D warnings` — pass (0 warnings)
- `cargo test -p goat2-pen-rs -p goat2-client-ffi` — pass (60 passed, 0 failed)
- `apps/mobile/modules/goat-pen-rs/scripts/build-goat-pen-rs.sh check-host` — pass (197 global UniFFI functions, SQLite local, Swift 6 smoke test OK)
- `pnpm --filter @goat/mobile test` — pass (1073/1073 test files, 9934 passed, 1 skipped, 0 failed)
- `pnpm -r typecheck` — pass (all 21 workspace packages)
- `pnpm check:ratchets` — pass (0 regressions)
- `pnpm check:i18n` — pass (9 languages, 10,448 keys, 0 missing)
- `pnpm check:frontend --changed origin/goat2` — pass (0 findings)
- `pnpm check:parity` — pass (0 findings)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — pass (0 findings)
- `pnpm --filter @goat/mobile exec expo export --platform ios` — pass (production Hermes `.hbc` bundle exported)

NOT RUN: Release Hermes iOS Simulator boot and paired UI screenshot capture with linked `goat-pen-rs` (handled separately by the local simulator lane).
