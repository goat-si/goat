# Native mobile: terminal pinch and key bar, Live Activity actions, R8 rules of the feed module (P2-01)

## Goal
- Two fingers change the terminal's text size on iPhone and Android, and both apps show the same keys in the same order.
- The Live Activity can approve, deny and stop, and never approves something it does not show.
- Each shared Android module brings its own R8 rules.

## Baseline & Audit Evidence
Baseline `origin/goat2` at aa43d2b51b, 2026-12-25. Observed by reading that commit unless marked otherwise.

| Roadmap item | State at the baseline |
|---|---|
| `goat-thread-feed` without `consumerProguardFiles` | `apps/mobile` was removed. The module is now `native/android/libs/goat-thread-feed-core` and has no consumer rules. Its rules stand in `apps/mobile-android/app/proguard-rules.pro`. |
| `build-goat-pen-rs.sh` omits `GoatPenFramePipeline` | Shipped. The script lists it and `smoke-sources.test.ts` keeps both source lists equal. |
| No `LiveActivityIntent` | Open. |
| Two-finger gestures | Open. No pinch in either terminal. |
| Swipe key bar | Both bars swipe sideways. Only Android has Ctrl+C, only iOS has Browse. |
| `CutoverGatedGoatCoreClient` | Still needed, see Decisions. |

APK size (reported, `2026-12-24-android-beta26-ship.md`): the arm64-v8a APK of Beta .26 is 55.4 MB, and 35.3 MB of it is the Rust library.
Everything else is about 20.1 MB. 30 MiB is 31.5 MB, so the Rust library would have to fit in about 11.4 MB while it is stored uncompressed.
R8 rules cannot reach that.

## Wiring
| Layer | Terminal | Live Activity | R8 |
|---|---|---|---|
| Rust core | `domains/terminal/ergonomics.rs`: key order, key bytes, pinch size | none, no wire change | none |
| FFI | `terminal_key_bar`, `terminal_pinch_font_size` | none | none |
| App core | Swift and Kotlin stand-ins held to one vector file, size saved in Settings | `LiveActivityApprovalPolicy`, `BootstrapAgentActivityRuntime+Actions` | `consumer-rules.pro` |
| Screen | iOS `UIPinchGestureRecognizer`, Android pointer input in `TerminalSurface` | buttons in the widget extension, intents compiled into app and extension | none |

## Decisions
1. **A pinch previews by scaling and applies once.** iOS rebuilds the terminal for a new size and each size resizes the shared PTY, so the size changes when the fingers lift. A- and A+ stay for people who cannot pinch.
2. **Size rule.** start x scale, rounded to 0.5 pt, held to 6-14 pt. A scale that is not a positive finite number keeps the start.
3. **Two fingers that move together scroll** on both platforms, as one finger does.
4. **One key order.** Ctrl+C after Tab, Browse last, on both.
5. **Approve and Deny show together or not at all.** One row of the card can have actions. Its thread has exactly one open
   request, which belongs to the person, may be answered here, is not paused, needs no biometric check and offers "allow once"
   and "decline". The phone shows full alert previews (the default is generic, and then the card never carries request text).
   Every other case offers Open alone.
6. **The card shows everything the computer sent about the request**: title, detail, app and the warning about sending out. A
   request without a prompt gets no buttons. A line break is drawn as ⏎. If a field has that sign itself, a control character or
   an invisible or direction-changing character, or all of them together pass 160 characters, there are no buttons. The reason
   an engine gives is not in the Inbox contract (`DecisionPendingApproval`), so no client shows it, this card included. The extension draws the buttons only in a layout where the whole text fits, and
   falls back to Open. A test holds the encoded card under 4 KB with Korean text.
7. **A tap is checked against the computer, not against the phone's memory.** The app dials the request's own computer even in
   the background, asks for its Inbox again, waits for that list for a limited time, and builds the text once more. Another
   text, a closed request or no answer sends nothing. After a tap whose computer cannot be reached, the card stays, says that it
   is out of date and has no buttons, because a card that goes away looks like success. The answer goes out only on a connection: this path never uses the
   offline outbox. One answer per request, one Stop per run.
   Stop has its own rule: the row runs, nothing waits for the person, and the card names the run. It compares on the card with the run the computer reports after the tap. `stop_thread` names no run, so a turn that starts between
   that check and the command can still be stopped. Closing that gap needs a change on the host.
   All three actions need an unlocked phone (`requiresAuthentication`), as the notification actions do. There is no Pause: the
   host has no request for it.
8. **The widget extension stays out of the app.** `project.yml` waits for App IDs, the App Group and profiles, which only the owner can create. The buttons are built and tested and reach nobody until then.
9. **The cutover gate stays.** It blocks SQLite, dialing and secret reads until the data of the retired React Native app is moved (`CutoverGatedGoatCoreClient.kt:138-146`, `GoatNativeApplication.kt:298-476`, and `CutoverGatedGoatCoreClient.swift` on iOS). The React Native app was retired on 2026-12-23 and the roadmap removes the gate after a soak. No soak result is in the repository.
10. **No library compression.** `useLegacyPackaging = false` stays. Compressed libraries make a smaller download and a larger installation, which is the owner's choice.

## File map
- `crates/goat2-client-core/src/domains/terminal/{ergonomics.rs,mod.rs}`, `crates/goat2-client-ffi/tests/fixtures/terminal-ergonomics.json`, `crates/goat2-client-ffi/src/domains_mvp_ffi.rs` and a new small file below it
- iOS: `Core/FFI/TerminalErgonomicsStandIn.swift`, `Terminal/GoatTerminalCoreView+Pinch.swift`, `Terminal/TerminalViewModel+TextSize.swift`, `TerminalParity.swift`, `TerminalControls.swift`, `TerminalGhosttySurface.swift`, `TerminalView.swift`
- Android: contract, `uniffiDirect`, `uniffiStub`, export list in `app/build.gradle.kts`, `TerminalPinch.kt`, `TerminalSurface.kt`, `TerminalQuickKeyBar.kt`, and `TerminalScreen.kt` split so that it ends under 600 lines
- Live Activity: `Extensions/LiveActivityIntents/`, widget views and models, `Adaptive/LiveActivityActions.swift`, row fields from `LocalDecisionPending` through `AgentActivityRow` to the widget copy, the bridge signature and urgent key, `WorkspaceAgentActivityProjector.swift` (split out), the live check in the client, the launch hook, `project.yml`, the string catalog
- R8: `goat-thread-feed-core/{consumer-rules.pro,build.gradle.kts}`, the app rules it replaces

## Checks and how each path is reached
| Path | Proof |
|---|---|
| Size rule, limits, bad scale | the vector file in Rust, Swift and Kotlin |
| Pinch cancelled | platform tests: no size saved, scale back to 1 |
| Approve hidden | one test for each condition in decision 5 |
| Request changed or closed after the card was drawn | runner test with a second snapshot: nothing is sent |
| Same tap twice | runner test: one request |
| Live check | the request's computer is dialed in the background, also through a hub; no list in time, an incomplete list or no route sends nothing |
| Text rules | line break, invisible character, too long, generic previews, warning included |
| Stop | another run on the computer sends nothing, a second tap sends nothing |
| Watch answer | a `pending:` item leads to the host's own `requestId` |
| R8 rules | `:app:minifyPreviewReleaseWithR8 -PgoatIncludeSharedNativeLibs=true` if it runs without the NDK, otherwise NOT RUN |

Commands: `cargo test` and Clippy for `goat2-client-core` and `goat2-client-ffi`, `cargo fmt --check`, `:app:testPreviewDebugUnitTest`, `swift build --build-tests -warnings-as-errors` and `swift test`, `xcodebuild` for the app and `GOAT2NativeWidgets`, `pnpm check:ratchets`, `pnpm check:parity`, `check-discipline.ts`.

NOT RUN: arm64-v8a release APK size (no Android NDK and no Android Rust targets on the build Mac), a physical phone.

## Plan audit
Independent audit (claude-opus-5-6, high, reading only): four P1, all in the Live Activity part, and eleven lower findings. All P1 are in
the plan above: the live check (7), the wrong id (below), one rule for both buttons (5), and the full text (6).

- **Existing defect, fixed here.** The host names a waiting request `pending:{thread}:{request}`. The Watch path passed that item id as a
  request id, so an answer from the Watch named a request the host does not have. Both paths now build the reference from the item.
- Old running activities decode: every new field is optional. A stale card loses its actions. A new request in the same thread counts as
  urgent. The app group snapshot has no writer and gets no request text.
- The extension cannot import the core. The shared intent calls a handler the app installs at launch. That handler follows the
  notification path: it waits for the cutover, has a time limit and closes SQLite in the background.
- Android looks at touches in the Initial pass and takes them only after the finger distance changes by more than the touch slop, until all
  fingers lift. A selection drag blocks the pinch. The touch area lies outside the scaled layer.
- iOS lets the pan take two fingers, a pinch ends the pan, a selection blocks the pinch, and the scale returns to 1 on end, cancel, failure
  and removal. Only `terminalViewport` is scaled.
- Files over 600 lines that need an edit are split first: the projector leaves `LiveActivityAndWatchBridge.swift`, the text size leaves
  `TerminalViewModel.swift`, and the input area leaves `TerminalScreen.kt`. `app/build.gradle.kts` is a build script and only gets the export names.
- R8: the feed module gets the RaTeX JNI rule and the bridge rule for web views. The keeps of plain feed classes go only if a minify run with
  `-PgoatIncludeSharedNativeLibs=true` passes. Otherwise they stay and the run is listed under NOT RUN.

Second round, same auditor: the four P1 are closed, no P0 or P1. Taken into the build: an explicit direct dial of the computer that carries the
request, one `subId` for each tap that only its own complete list settles, an answer that throws without a connection, a time limit that is
checked again right before sending, no buttons while the thread has requests this phone cannot list, and a height limit of 160 points.

## Code review
Independent review (claude-opus-5-6, high, reading only), two rounds.
- Round 1 found two P1. The card offered Approve for a request whose computer sent no prompt, and Stop did nothing in a run with
  more than about 100 lines, because it looked for the start of the run in one page. Both are fixed. The test for each fails
  without its fix.
- Its P2 are fixed too: a line break no longer takes the buttons away, and a card whose computer is away stays.
- Round 2 found no P0 or P1. Its two P2 are fixed: a page that names two runs is read back to a start or an end, and a tap no longer
  holds back the updates of other computers. There was no third round for these two fixes.
- Left as they are: a second tap can start the background shutdown of the store while the first is still working, and Android
  ignores a pinch when the first finger rested for longer than a long press.

## Proof
Run on macOS with `origin/goat2` 039284051d merged in.
| Check | Result |
|---|---|
| `cargo test -p goat2-client-core -p goat2-client-ffi` | 1578 passed, 0 failed |
| `cargo clippy` for both, all targets, warnings as errors, and `cargo fmt --check` | clean |
| `generate-bindings.sh --check` | passed, both new functions in the Swift and Kotlin bindings |
| `:app:testPreviewDebugUnitTest` | 5421 tests, 24 skipped, 0 failed |
| `:app:minifyPreviewReleaseWithR8` with the feed module | passed |
| `xcodebuild` for `GOAT2Native` and `GOAT2NativeWidgets` | built before the last merge and the two round 2 fixes |
| Live Activity, terminal and Inbox rule tests on the iOS Simulator | 45 passed, with the real terminal library, before the last merge |
| `swift test` without `Build26NewTaskListInboxTests` | not fully green, see below |
| `check:ratchets`, `check:parity`, `check-discipline.ts` | 0 findings |

`swift test` ran 6966 XCTest and 904 Swift Testing cases twice on a busy Mac. Each run had failures, and not the same ones.
| Test | Full run 1 | Full run 2 | Alone, this branch | Alone, origin/goat2 |
|---|---|---|---|---|
| `Build16SoakMemoryLeakKillerTests`, P0-3 | failed | passed | 0 of 20 failed | 0 of 20 failed |
| `Build20ComposerQueueOutboxTests`, S2 P0-2 | passed | failed | 0 of 20 failed | 0 of 20 failed |
| `Build23StorageMediaCacheTests`, storage sizes | passed | failed | 0 of 20 failed | 1 of 20 failed |

One of three earlier rounds with all three tests together also failed. Its test was not noted.

`Build26NewTaskListInboxTests` was skipped: its simulated click on a text waits forever for the button to go up. The same
happens on origin/goat2 without this change.

NOT RUN:
- the size of the arm64-v8a release APK, and any APK that contains the Rust library (no Android NDK, no Android Rust targets)
- the app on a simulator or emulator paired with a Dev host (no iOS Rust target, so the app cannot pair). The pictures in the PR are headless.
- a physical phone, a pinch with real fingers, VoiceOver and TalkBack
- a real Live Activity: the extension is not part of the app yet, and ActivityKit does not run in tests
