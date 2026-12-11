# Regression audit, wave 8 (2026-12-11)

Scope: the six PRs merged into `goat2` since wave 7, `c8f8ccf5d3f..4175e8f4f47`: #5176 (CUA Dev helper signing,
`--cua-driver` swap, bench harness), #5178 (Forge Track B Step 6A: native default-on for all 7 providers and the
connector-level DispatchFence), #5166 (Node Exit NE-3: `apps/browser-helper` deleted, `LEGACY_BROWSER_HELPER_ENTRIES`),
#5177 (Node Exit EH-1: Slack, Muse, OpenCode native by default, Cursor on the helper), #5118 (Cut 3B: client-runtime
utilities into `@goat2/client`) and #5181 (Bundle 3: host-ws zstd and weak ETag/304, secret capture guard, CUA idle
reclaim, streaming tail word reveal). Four read-only slices ran on Codex `gpt-6.1-terra` (high): A signing, updater
and NE-3; B Forge fence and EH-1 routing; C Bundle 3 runtime; D cross-OS traps, reverse states and Cut 3B. The
coordinator's Spot-Check #7 sent three more #5181 candidates. The lead traced every P0/P1 candidate on `4175e8f4f47`.

Result: **1 P1 fixed** (#5181 Android capture guard, native), plus a test-only break #5181 left in the mobile suite.

## P1 fixed

**Android cleared FLAG_SECURE before the masked value was on screen.** `useSecretReveal.ts` released the capture
guard in effect cleanup and `GoatNativeControlsModule.kt` `setSecureWindow(false)` cleared the flag at once: right
after React committed the masked value, before the native views were mounted and drawn. That happens on hide, on
auto-hide and, most important, when the app goes to the background while Android takes the Recents snapshot from
the last drawn frame. #5181 review round 2 rated the same pattern P1 on web and desktop and fixed it with a two-frame
wait (`afterMaskedFramePresented` in `apps/web/src/lib/useProtectedSecret.ts`); Android kept the immediate clear.

Fix, native: `SecureWindowFlag.kt` (goat-native-controls) sets the flag at once and clears it only while the
activity is resumed: two animation frames for the masked commit to mount, then the window's next draw
(`OnDrawListener`) and two more frames so that frame has been synced and its buffer queued. A pause at any step defers
the clear until the activity resumes (`OnActivityEntersForeground` restarts the wait), because React Native mounts
nothing while its host is paused although a visible paused window can still draw. A stopped window does not draw,
so the flag holds through the Recents snapshot. A new reveal cancels a pending clear (generation counter).

Review history (Codex `gpt-6.1-terra` high, two rounds). Round 1 rejected a JS two-`requestAnimationFrame` wait:
React Native 0.88's `requestAnimationFrame` is `setTimeout(0)` (`ReactCommon/react/runtime/TimerManager.cpp`) and
proves nothing about native mounting. Round 2 rejected a draw wait not tied to the lifecycle: Fabric's mounting frame
callback is removed on `onHostPause` while a paused, visible decor can still draw (for example under a translucent
activity), so an unrelated draw could clear the flag before the mask mounted; the lifecycle gate above is the fix.
Remaining gap the round 2 reviewer named: Android offers no general acknowledgement that a frame reached the
display. `registerFrameCommitCallback` never fires under software rendering or when no hardware frame is produced,
which would leave the flag set, so the wait ends two frames after the draw instead. Unproven on a device.
RED first: `SecureWindowFlagTest.kt` (Robolectric with the real activity lifecycle; the draw is injected because
Robolectric runs animation frames but never draws a window): 5 of 5 fail against the base's immediate clear, the two
pause cases fail against the round 2 version, and all pass with the fix.

**Mobile suite red on goat2 (test-only).** #5181 made `useSecretReveal` read `ReactNative.Platform.OS`, but
`SecretTextInput.android.test.tsx` (both mocks) and `SecretRequestCard.test.tsx` mock `react-native` without
`Platform`: 5 tests threw on the base. Fast CI does not run the mobile suite, so it landed; the manual full `Mobile`
job that releases require would fail. The mocks now define `Platform`.

## Candidates downgraded (traced, not P0/P1)

- **#5181, failed Android clear leaves FLAG_SECURE stuck** (slice C, P1). Not reachable as a stuck state:
  `setSecureWindow` rejects only when `appContext.currentActivity` is null, after the activity is destroyed; the flag
  lives on that activity's window and goes with it. The holder count returns to 0 either way.
- **#5181, rejected acquire latches `pending` under concurrent reveals** (Spot-Check #7, P1). Not a latch: a holder
  whose `ready` rejects masks its own reveal and releases, so the count drains to 0, `pending` resets and the next
  reveal calls `setSecureWindow(true)` again. A reveal overlapping the failure fails once with it (protection is
  unavailable then), and clearing a flag that was never set is a no-op. P3.
- **#5181, selection collapses when the streaming tail turns rich** (Spot-Check #7, P1). Not a regression: with a
  single text child react-markdown passes a string, so before #5181 a plain to rich change also replaced the
  paragraph's text node and dropped a selection in it. #5181's hold covers plain tails only. P2: keep
  `StreamingWordReveal` mounted while `selectionHeld` even when the tail turns rich.
- **#5178, fence not held through the first socket write** (slice B, suspected P1). The residual window
  `crates/goat2-host-forge/src/forge/native/http/fence.rs` documents (local HTTP/1 handshake and `tx.ready()` after
  the connector returns). At `c8f8ccf5d3f` providers already checked the fence right before `send`; #5178 added a
  second check after DNS, connect, proxy and TLS, so it narrowed the window. P3.

## Lead checks

- `crates/goat2-host-ws/src/http_wire.rs` is mounted only on `GET/HEAD /diagnostics` and `/help/docs`. The weak
  ETag covers the uncompressed body, `Vary: Accept-Encoding` is set on 200 and 304, zstd needs explicit or wildcard
  acceptance with q > 0, and non-200, SSE, unknown-size and media bodies pass through.
- `crates/goat2-host-cua/src/cua/engine/idle_reclaim.rs`: calls take a tokio read gate before the engine lock; the
  reclaim only `try_write`s while holding the engine lock and checks every idle condition again, so nested reads never
  queue behind a writer and an admitted call keeps its driver.
- `GOAT2_FORGE_NATIVE`: unset means all native; `0`/`off`/`false`/`helper`/`none` restores the helper.
- Slices A and D found no regression in the Dev-only local driver swap, legacy browser-helper archive entries for
  older updaters, DirectCDP discovery per OS, Cut 3B moves or mixed-version zstd/ETag negotiation.
- P3: OpenCode shares last-probed capabilities across instances; pre-existing in the helper factory.

## Verification

- `cd apps/mobile/android && ./gradlew :goat-native-controls:testDebugUnitTest :goat-native-controls:compileDebugKotlin` (JDK 21, after `expo prebuild --platform android --no-install`, `ANDROID_HOME` set for the command): BUILD SUCCESSFUL; `SecureWindowFlagTest` 5/5, `GoatKeyboardCommandsDispatcherTest` 2/2. Against the base's immediate clear: 5 of 5 fail.
- Secret surfaces: `pnpm exec vp test run src/components/ui src/features/threads/SecretRequestCard*.test.tsx src/freezeGuard.test.ts`: 17 files, 82 passed (base: 5 failed, the `Platform` mock break).
- Full mobile suite `pnpm run test` on the branch rebased onto `36b2e568630`: 927 files, 8643 passed, 1 skipped. (On `4175e8f4f47` two older failures, `thread-settings-sheet-state.test.ts` and `threadActivity.test.ts`, also failed at `c8f8ccf5d3f`; #5183 fixed them.) Without this branch's mock lines the 5 `Platform` failures still reproduce on `1df34f41d46`.
- `pnpm run typecheck` in `apps/mobile`: exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: live Android FLAG_SECURE and Recents-thumbnail check on a device or the `goat-dev` emulator (no AVD on this
host); `:app:assembleDebug`; GOAT Dev iPhone Hermes simulator evidence for the PR (this host is Linux; iOS code is
unchanged); live upgrade or rollback across the NE-3 archive change; mixed-version Pen 2 mesh run; GOAT 1 comparison.
