# GOAT Mobile Terminal Native Module

This local Expo module owns the native terminal surface for the mobile app.

The JavaScript contract is intentionally small:

- input from the native surface is emitted as `{ data: string }`
- resize from the native surface is emitted as `{ cols: number, rows: number }`
- remote PTY output is delivered by the existing `WsRpcClient.terminal` RPC stream

The iOS implementation uses the vendored `GhosttyKit.xcframework` built from VVTerm's Ghostty
custom-I/O and live-padding branch. `GoatTerminalView` owns a `libghostty` surface and uses that
callback I/O model:

1. initialize libghostty once for the process
2. create one Ghostty app and surface per native view
3. feed remote output into the surface with `ghostty_surface_feed_data`
4. send user input back to JS with the write callback
5. emit Ghostty's measured terminal size through `onResize`

Android implements the same view contract with upstream `libghostty-vt` for terminal state, parsing,
reflow, and scrollback. An Android Canvas view renders compact snapshots produced by the JNI bridge,
so the React Native screen and RPC code stay platform-neutral.

Vendored Ghostty revision and license details are in `THIRD_PARTY_NOTICES.md`.

The two platforms do not yet share one Ghostty revision: Android pins upstream `libghostty-vt` at
`native/libghostty-vt/VERSION` (the same pin as the web terminal), while iOS embeds the forked full
libghostty below.

## Keyboard input and IME

Both platforms type into a hidden text field and mirror it to the PTY: every edit is sent as one
DEL (0x7F) per removed Unicode scalar, then the new text (`TerminalTextInputMirror` in
`ios/TerminalTextInputMirror.swift` and `android/.../TerminalTextInput.kt`). Korean, Japanese and
Chinese keyboards rewrite text they inserted (ㅎ, 하, 한), so the field keeps that text: iOS keeps the
last character and any marked range, Android keeps the composing region and clears committed text
after the keyboard's batch edit. Return, hardware keys and a new terminal clear the field without
sending anything. Neither field uses an ASCII-only or password input type, which would hide CJK keyboards.

Replayed output never answers device queries: Android drops the replies of a replay feed and iOS
sets its write callback after the replay.

Checks that run without Xcode or an emulator:

```bash
apps/mobile/modules/goat-terminal/scripts/test-ios-input-mirror.sh   # Swift mirror and surface visibility, Command Line Tools only
```

The Android watcher has Robolectric tests in `android/src/test` (run through `scripts/android-build.sh
:goat-mobile-terminal-native:testDebugUnitTest` on the Android build host).

## Rebuilding GhosttyKit

The checked-in `GhosttyKit.xcframework` is built from Yash Singh's Ghostty fork at revision
`cf8edc23f3a6a87a96e41a90013e89e987d34980`. Set `GHOSTTY_SOURCE_DIR` to a clone of
https://github.com/Yash-Singh1/ghostty checked out at that revision (the
`t3code/custom-io-ordered-feed` branch when vendored, based on VVTerm's
`vvterm/custom-io-padding` branch).

```bash
apps/mobile/modules/goat-terminal/scripts/build-libghostty-ios16.sh
```

The script builds Ghostty with Zig 0.16.0, strips the iOS archives, and replaces only the
`ios-arm64` and `ios-arm64-simulator` slices. Xcode's Metal toolchain must be installed; if `metal`
fails, run `xcodebuild -downloadComponent MetalToolchain`.

## Rebuilding libghostty-vt for Android

The checked-in Android shared libraries and headers are pinned to the revision recorded in
`native/libghostty-vt/VERSION` at the repository root. Set `ANDROID_NDK_HOME` and run:

```bash
apps/mobile/modules/goat-terminal/scripts/build-libghostty-android.sh
```

The script downloads Zig 0.15.2 when needed, checks out the pinned upstream Ghostty revision, and
rebuilds all four Android ABIs with 16 KB page-size support.
