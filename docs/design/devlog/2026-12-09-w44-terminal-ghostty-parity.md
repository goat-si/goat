# W4-4: libghostty terminal parity across web, desktop, iOS and Android (2026-12-09)

Branch `goat2_w44_terminal_ghostty_parity`, based on `origin/goat2` at `ab400a6e8d1`.

## Audit (Phase P)

Observed by reading code at `ab400a6e8d1` unless marked otherwise.

| Area | Finding | Status |
|---|---|---|
| Engine and pin | Web/Desktop run official `libghostty-vt` as WASM (`apps/web/src/v1/terminal/ghostty/`, pin in `native/libghostty-vt/VERSION` = `3ff6d08fad5`); Android runs the same revision through JNI (`apps/mobile/modules/goat-terminal/android/src/main/jniLibs`, `scripts/build-libghostty-android.sh`). iOS runs a forked full libghostty (`GhosttyKit.xcframework`, fork revision `cf8edc23f3a`, Metal renderer, custom I/O). | iOS divergence recorded, not changed (see Follow-ups) |
| xterm.js | No shipped terminal surface uses xterm.js; the only mentions are comments, escape-sequence names and test fixtures. | correct |
| OSC 7577 | The mission brief names "OSC 7577 recovery". No such sequence exists in the repository, the vendored `libghostty-vt` headers or the host; recovery is the host's cursor/epoch with `reset` and `gap` on `terminal_output` (`crates/goat2-contracts/src/terminal.rs`). | not applicable |
| Web IME | Composition text lived only in an opacity-0 textarea and nothing drew it: a Korean syllable stayed invisible until it committed (`surface.ts` `onCompositionStart`/`onCompositionEnd`). | fixed |
| iOS IME | `keyboardType = .asciiCapable` hides Korean, Japanese and Chinese keyboards, and the text field delegate rejected every edit, so a Korean keyboard never saw the jamo it had inserted and could not combine them (`GoatTerminalView.swift`). | fixed |
| Android IME | The input type used `TYPE_TEXT_VARIATION_VISIBLE_PASSWORD`, which makes Korean/CJK keyboards fall back to Latin, and the `TextWatcher` sent each change and cleared the field mid-composition (`GoatTerminalView.kt`). | fixed |
| Mobile recovery | `packages/v1/client-runtime/src/goat2/terminalMethods.ts` turned `terminal_output.reset` into `cleared` (an erase appended in place) plus the replay and ignored `gap`, so native views appended a full replay onto the old emulator state and continued after a hole; the web drawer treats both as a new attach (`apps/web/src/v1/seam/state/terminal.ts`). Reported by the A-Gate audit, confirmed by a failing test. | fixed |
| Replay safety | Web detaches its PTY writer while it replays a reset (`core.ts` `resetAndWrite`). Android answered device queries in the replay through the JNI feed, iOS through the surface write callback, typing replies into the live shell. Reported by the A-Gate audit, confirmed by reading code. | fixed |
| Resize | The host applies the last resize from any viewer and announces it (`terminal_resized`, devlog `2026-12-07-terminal-resized-multiviewer.md`); v1 used the smallest viewer (docs/parity/terminal.md R9). A mobile resize sent before its subscription attached was answered `not attached`; with the recovery fix the first reset opens a new output generation, and the client runtime replays the measured grid once per generation (`packages/v1/client-runtime/src/state/terminal.ts` `reportGridSize`). | race healed; policy unchanged by design |
| Scrollback bounds | Host history 8 MiB / 5,000 lines; client output state 512 KiB; Android/iOS replay buffers 512 KiB. A reattach replays at most 512 KiB. | recorded, unchanged |

## Decisions

- Web shows the composition in a DOM overlay over the cursor cell (terminal font, size, colors,
  underline) and still sends it once on `compositionend`, like a native Ghostty surface shows preedit.
- Mobile mirrors the hidden text field into the PTY: each edit becomes one DEL (0x7F) per removed
  Unicode scalar plus the new tail (`TerminalTextInputMirror` in Swift and Kotlin). Software keyboards
  compose in place, and mirroring keeps the shell line equal to what the keyboard believes it typed.
  iOS keeps the last character as context (the Korean keyboard combines with it) and all of a marked
  range; Android keeps the composing region and clears committed text after the keyboard's batch.
  Return, hardware keys, focus loss and a new terminal reset the context without sending anything.
- Mobile recovery: a `reset` or `gap` frame becomes a later `snapshot` carrying the latest shared grid,
  so the output writer calls `writeOutput(data, reset: true)` and the native view starts a fresh
  emulator, matching the web drawer.
- Replay replies: Android drops the JNI replies for a replay feed; iOS sets its write callback after
  the replay, which is ordered because the fork queues `ghostty_surface_feed_data` and
  `ghostty_surface_set_write_callback` on the surface's I/O thread (fork `src/apprt/embedded.zig`).

## Verification

- Red first: web `surface.test.ts` composition tests failed before the overlay existed; client-runtime
  `terminalMethods.test.ts` "makes native renderers reset on a host reset or gap" failed with the
  erase-and-append writes before the fix; Android `TerminalTextInputTest` found two real failures on
  its first run (the clear after `finishComposingText`), fixed in the next commit.
- See the PR for the final gate list with commands and counts.

## Follow-ups

- iOS engine parity: move iOS from the forked full libghostty (`cf8edc23f3a`) to the official
  `libghostty-vt` pin with a CoreGraphics or Metal renderer equivalent to Android's
  `TerminalCanvasView`; needs an iOS `libghostty-vt` xcframework build script and a renderer port.
- Mobile composition preview: the hidden fields mirror composition into the shell; an in-surface
  preedit like the web overlay would show kana/pinyin before conversion without sending it.
- Replay window: client and native replay buffers keep 512 KiB while the host keeps 8 MiB.

