# Devlog: P1 Terminal Binary Transport, OSC 52 Clipboard, IME/DPR & Decoupled TooltipProvider

- **Date:** 2026-12-20
- **Branch:** `feat/ade-terminal-binary-osc52-ime-tooltip`
- **Base:** `origin/goat2` (`a83b2e181`)

## Summary of Changes

### 1. Terminal WebSocket Binary `Uint8Array` Transport (`terminal_ws.binary/1` / `T1`)
- **Host framing & streaming:**
  - Added `crates/goat2-host-ports/src/terminal/ws/binary.rs` defining capability `terminal_ws.binary/1` and a 28-byte big-endian `T1` binary frame codec (`magic`, `version`, `flags`, `epoch`, `position`, `sub_id_len`, `terminal_id_len`, `data_len`, UTF-8 IDs, raw PTY payload) with checked bounds capped by `HOST_FRAME_MAX_BYTES`.
  - Updated `crates/goat2-host-ports/src/ws/mod.rs` (`TerminalOutFrame::{Output, Json}`, `TaggedTerminal`), `crates/goat2-host-ports/src/terminal/ws.rs`, and `crates/goat2-host-ports/src/terminal/ws/output.rs` so `Out::output` streams raw `Vec<u8>` PTY bytes instead of calling `String::from_utf8_lossy` on every chunk.
  - Updated `crates/goat2-host-ws/src/ws/transport_negotiation.rs`, `codec.rs`, `connection.rs`, and `peer/panel_stream.rs` to negotiate `terminal_ws.binary/1` independently of zstd (never alongside `SchemaBinary`), emit `Message::Binary(T1)` with C5-28 `over_cap_refusal` fallback, materialize JSON for peers/legacy clients via `into_json_value`, and reject inbound client `T1` frames fail-closed.
- **Client & Web zero-copy `Uint8Array` pipeline:**
  - Added Zone A ESNext module `packages/goat2-client/src/terminalBinaryFrame.ts` (`decodeTerminalBinaryFrame`, `isTerminalBinaryFrame`, `createStreamingUtf8Decoder`) and exported it from `packages/goat2-client/src/exports/terminal.ts`.
  - Unified `packages/client-runtime/src/state/terminalOutput.ts` on UTF-8 byte offsets and byte-backed chunks with byte-level ANSI sequence state tracking and UTF-8 boundary trimming (matching `crates/goat2-host-terminal/src/terminal/history.rs`), adding `readTerminalOutputBytesUpdate` alongside backward-compatible string APIs (`readTerminalOutputUpdate`, `terminalOutputReplay`, `terminalOutputText`).
  - Added `applyTerminalSnapshotBytes` and `applyTerminalOutputBytes` in `packages/client-runtime/src/state/terminalSession.ts`.
  - Updated `apps/web/src/host/transport.ts` to wait for lazy zstd codec loading to settle before sending a single combined `transport_negotiate` offer (`terminal_ws.binary/1` + optional zstd), demux `T1` frames before `parseInboundWireMessage`, and fail closed (`close(4007)`) on unnegotiated or malformed `T1` frames.
  - Updated `apps/web/src/state/terminal.ts`, `apps/web/src/components/ThreadTerminalDrawer.tsx`, `apps/web/src/terminal/ghostty/outputPacer.ts`, `core.ts`, and `surface.ts` so raw `Uint8Array` PTY chunks flow straight into libghostty-vt without double UTF-8 encoding, while preserving `terminal_clear` detection, streaming UTF-8 decode for `terminalRuntime` / `predictor`, and full JSON backward compatibility.

### 2. Viewer-Scoped OSC 52 Clipboard Copy
- Added `apps/web/src/terminal/osc52.ts` implementing a strict 7-bit-only (`ESC ]` / `BEL` / `ESC \`, never bare C1 `0x9D`/`0x9C` that collide with Korean/UTF-8 continuation bytes) incremental OSC 52 scanner that:
  - Aborts cleanly on `CAN` (`0x18`) and `SUB` (`0x1A`).
  - Enforces an exact `100 * 1024` decoded byte cap (`OSC52_MAX_BYTES`), strict target allowlist (`c`, `p`, `s`, `0`-`7`), canonical base64, and strict UTF-8 validation.
  - Refuses clipboard read queries (`?`) and clipboard clear sequences (fail-closed).
- Wired `Osc52Scanner` into `GhosttyTerminalSurface` (`apps/web/src/terminal/ghostty/surface.ts`), executing `navigator.clipboard.writeText` (or injected `onClipboardWrite`) ONLY when the terminal viewer is visible, focused, not during replay/reset (`!pacer.returning`), and swallowing rejected promises without focus-stealing fallbacks.

### 3. Korean IME `compositionend`-less Return, `1/dpr` Grid Snap & Mobile `Shift+Left` / `Shift+Tab`
- **Korean IME (`apps/web/src/terminal/ghostty/surfaceInput.ts`):** Handled Return keys sent while/immediately as Korean IME composition commits without a trailing `compositionend`, stripping trailing `\r?\n` before sending committed text plus `\r` and suppressing late duplicate `compositionend`/`input` events for 100 ms (cleared on `compositionstart`), while preserving exported `isTerminalCompositionKey`.
- **`1/dpr` grid snap (`apps/web/src/terminal/ghostty/surfaceGeometry.ts`, `renderer.ts`, `surface.ts`):** Snapped cell width, line height, baseline, and `terminalContentOriginY` to `1 / devicePixelRatio` (with `Math.floor` clamping on vertical slack to prevent bottom-row clipping) and tracked `metricsDevicePixelRatio` independently so DPR changes trigger re-measurement on `fit()`.
- **Mobile quick-key bar (`apps/mobile/src/features/terminal/terminalInput.ts`, `TerminalOverlayControls.tsx`, `apps/mobile/src/i18n/translations/*.json`):** Added `Shift+Tab` (`\x1b[Z`) and `Shift+Left` (`\x1b[1;2D`) accessory buttons with forwarded `accessibilityLabel` and sorted GT ICU catalog entries across all 9 locales (`en`, `ko`, `ja`, `zh`, `de`, `es`, `fr`, `pt-BR`, `ru`).

### 4. Decouple `TooltipProvider` from `apps/web/src/surfaces.shell.ts`
- Added `apps/web/src/components/ui/tooltipConfig.tsx` providing an immutable `TooltipDefaultsContext` (`DEFAULT_TOOLTIP_CONFIG = { delay: 120, closeDelay: 0, timeout: 400 }`) and `ShellTooltipProvider`.
- Updated `apps/web/src/surfaces.shell.ts` to export `ShellTooltipProvider` as `V1TooltipProvider`, removing Base UI's stateful root `FloatingDelayGroup` from the shell root so tooltip hover/delay state changes do not couple unrelated panes or trigger shell-wide re-renders.
- Updated `apps/web/src/components/ui/tooltip.tsx` so local `<TooltipProvider>` delay groups still work (inheriting defaults when props are omitted) while standalone tooltips outside any local group read `TooltipDefaultsContext`.

## Reviews
- **Pre-Build A-Gate Review:** Independent `antigravity/gemini-4-neon` (`thought_level: "high"`) review completed — Round 1 identified 2 P0 design blockers (UTF-16 vs UTF-8 offset-space unification and C1 `0x9D`/`0x9C` collision with Hangul UTF-8 bytes) plus 5 P1 constraints; Round 2 approved with all fixes and P1 constraints applied.
- **Post-Build C-Gate Review:** Independent `antigravity/gemini-4-neon` (`thought_level: "high"`) review Round 1 flagged 3 P1 blockers and 2 P2 observations:
  - Fixed P1-1: captured `returning = this.returningBytes > 0` before `OutputPacer.drain()` decrements `returningBytes` and passed `returning` to `applyOutput()` so single-burst and final-burst hidden-tab returns never fire stale OSC 52 copies (`outputPacer.ts`, `surface.ts`, `surface.test.ts`).
  - Fixed P1-2: updated `engine.test.ts` (3 tests) and `ThreadTerminalDrawer.test.ts` (1 test) for `Uint8Array` payloads from `OutputPacer` / `readTerminalOutputBytesUpdate`.
  - Fixed P1-3: fixed `OutputPacer.utf8SafeCut()` to defer a multi-byte UTF-8 character straddling the 16 KiB / 256 KiB pace budget to the next turn when earlier bytes were already buffered, plus added a 16 KiB Korean/emoji boundary regression test in `engine.test.ts`.
  - Fixed P2-1 & P2-2: reported full `T1` wire size in `over_cap_refusal` (`connection.rs`) and enforced non-empty `sub_id`/`terminal_id` symmetry in `encode_terminal_output` (`binary.rs`).
  - Round 2 verified and **APPROVED** (0 P0, 0 P1, 0 P2).

## Verification
- `cargo fmt --check` — PASS (exit 0)
- `cargo clippy --locked -p goat2-host-ports -p goat2-host-ws --all-targets -- -D warnings` — PASS (exit 0, 0 warnings)
- `cargo test --locked -p goat2-host-ports --lib terminal::ws` — PASS (25 passed, 0 failed)
- `cargo test --locked -p goat2-host-ws --lib ws::transport_tests` — PASS (5 passed, 0 failed)
- `cargo test --locked -p goat2-host-ws --lib ws::transport_negotiation` — PASS (4 passed, 0 failed)
- `cargo test --locked -p goat2-host-ws --lib ws::codec` — PASS (4 passed, 0 failed)
- `pnpm --filter @goat2/client exec vitest run src/terminalBinaryFrame.test.ts src/terminalOsc.test.ts` — PASS (2 files, 11 tests)
- `pnpm --filter @goat2/web exec vitest run src/host/transport.test.ts src/state/terminal.test.ts src/state/threadTerminals.test.ts src/terminal/osc52.test.ts src/terminal/terminalRuntime.test.ts src/terminal/ghostty/surface.test.ts src/terminal/ghostty/engine.test.ts src/terminal/ghostty/renderer.test.ts src/terminal/ghostty/surfaceSelection.test.ts src/terminal/ghostty/surfaceLinks.test.ts src/terminal/ghostty/core.test.ts src/terminal/ghostty/keyCodes.test.ts src/terminal/ghostty/runtimeAbi.test.ts src/components/ThreadTerminalDrawer.test.ts src/components/ui/tooltipConfig.test.tsx src/surfaces.shell.test.ts src/test/entryIsolation.test.ts src/shell/RailDestinationTooltip.test.tsx` — PASS (18 files, 224 tests)
- `pnpm --filter @goat2/client typecheck && pnpm --filter @goat2/client-runtime typecheck && pnpm --filter @goat2/web typecheck && pnpm --filter @goat/mobile typecheck` — PASS (exit 0)
- `node scripts/react-compiler-bailouts.ts -- apps/web/src/components/ui/tooltipConfig.tsx apps/web/src/components/ui/tooltip.tsx apps/web/src/components/ThreadTerminalDrawer.tsx` — PASS (`CLEAN`, 0 bailouts)
- Mobile GT i18n catalog verification (`apps/mobile/src/i18n/translations/*.json`, all 9 locales, 5,030 sorted keys + ICU hashes for `"Shift+Tab"` and `"Shift+Left"`) — PASS
- `pnpm check:ratchets` — PASS (exit 0, 0 regressions, `non-null-assertions` 0/0, `manual-memo-hooks` 25/25, `react-effect-hooks` 139/139, `recessed-precision-web-invariants` 0/0)
- `node scripts/check-discipline.ts origin/goat2 HEAD` — PASS (`0 finding(s)`)

### NOT RUN
- `NOT RUN: pnpm --filter @goat2/client-runtime test` / `pnpm --filter @goat/mobile test` — `vp test run` and `scripts/lib/node-runtime.ts` require Node.js 26.12.1 (`vp`), whereas this Linux environment has Node.js 22.24.0; verified via `tsc --noEmit`, `@goat2/web` tests exercising `terminalOutput.ts`/`terminalSession.ts` (`core.test.ts`, `terminal.test.ts`, `threadTerminals.test.ts`), and direct ICU hash/catalog parity verification across all 9 mobile locale JSONs.
- `NOT RUN: iOS Simulator Release Hermes screenshot (GOAT Dev iPhone)` — Linux host cannot run Xcode/iOS Simulator. Note: touching `apps/mobile/src/` requires macOS `GOAT Dev iPhone` Release Hermes evidence before merging a PR carrying mobile changes.
