# 2026-12-19 — Wave 11F-Android: remote browser, device preview, voice input, find bar, thread board

## Goal

Native Android (`apps/mobile-android`, Jetpack Compose) ports of five RN surfaces, 1:1 with RN behavior and the
iOS Wave 11A/11B/11C views: the remote browser (normalized taps, scroll, address, tab switcher, control lease,
Emergency Stop, privacy curtain) with the computer-use strip, the device live preview (device picker, touch, swipe,
hardware keys, fail-closed curtain), voice input, in-thread find (Unicode/Hangul match counts, wrap-around), and the
multi-agent thread board (Needs you, stale items, resolve, Quick steer, overview).

## Baseline and scope

- Started stacked on `goat2_wave7b_android_design_sync` (#6474). #6474 merged into `goat2` by merge commit, so the
  branch merged `origin/goat2` `67b5a7b11ab` (includes #6522, the native Android trunk) cleanly.
- 2026-12-19 (coordinator): the Android trunk `goat2_native_android_trunk` moved to `5454b173fcd` (12F Settings and
  GOAT Bot, lane A1 navigator). The branch merged it cleanly (`de2eccc4a8f`); the diff against the trunk is only
  Wave 11F files plus two registration lines in `ui/workspace/WorkspaceDestinations.kt`. The PR targets the trunk.
- New files only, in `features/{remotebrowser,devicepreview,voiceinput,conversationfind,threadboard}/` and
  `src/test/.../Wave11FRemoteAndInteractiveTest.kt`, plus the navigator registration below.
  Two files beyond the original list keep files under 600 lines: `RemoteBrowserAutomationStrip.kt` and
  `ThreadBoardOverview.kt`.

## Decisions

- Behavior truth is RN (`apps/mobile/src/features/{browser,devices,voice-input,board}`); visual truth moved on
  2026-12-19 (owner) to the native iOS trunk (`goat2_native_ios_trunk`, `apps/mobile-ios/Sources/Features/*`,
  #6521/#6546): iOS shapes built in Compose (inset-grouped 24dp overview card, 16dp flat cards with hairline rows,
  capsule recipients, round primary send button, iOS type sizes 18/15/13/12 with the platform font), Android
  behavior kept (BackHandler/predictive back, insets, IME, TalkBack, ModalBottomSheet). No blur, no new dependency.
- Remote browser: control and target epochs fence late `takeControl`/`openAddress` answers after Stop, revocation,
  retarget, disconnect and disposal; late grants are released; releases retry in a lifecycle-independent owner
  (RN `useGoat2LiveView.ts:193-208,309,426-445,622-636`). The requested tab id is kept apart from the resolved one;
  OFF keeps its own curtain reason across tab updates.
- Device preview: stream generation per selection and mount; callbacks with a stale key or generation are dropped;
  disposal clears focus (RN `DevicePreviewRouteScreen.tsx:306-314`). Identity-free `onFrame` overloads remain for
  tests only; production stream wiring must use the identity-bearing ones.
- Voice: the process-wide owner is held until the recorder has stopped and released (RN `VoiceInputProvider.tsx:190-204`).
- Board Quick steer is a rule-for-rule port of `boardSteerDraft.ts` plus the `MobileBoardSteer.tsx` guards: sends
  go only to the selected active member (`to = [memberId]`), drafts belong to their member, a departed recipient is
  never silently replaced, Hold blocks sending and keeps the draft, a failed send keeps its request id for Try again.
- Board overview ports `MobileBoardOverview.tsx`: Goal, first three outcomes with Show all, status/channel/host
  meta and jump, Add outcome sending the whole plan at its revision, `plan_conflict` notice, Try again re-attaching
  the board (`ThreadBoardClient.reload`), read-only notice, Members.

- Navigator (coordinator 2026-12-19): `registerWorkspaceDestinations` registers `ThreadBrowserPreview` and
  `ThreadDevicePreview` (`RemoteBrowserDestination`, `DevicePreviewDestination`, view models in the stack entry's
  store) only when it is given a `RemoteBrowserSource` / `DevicePreviewSource`. `GoatCoreClient` carries no browser or
  device transport on Android yet, so the shell passes none and both routes stay closed (the navigator refuses them,
  entry points gated on `canOpen` stay hidden). A first cut bound them to unbound sources; review round 2 rejected
  that as a placeholder, and the device source's loaded empty list was invented data, so it was removed.
- Open dependency (not in this PR's scope): voice, find and the board have no RN route; they mount inside the thread
  screen (RN `ThreadScreenHost.tsx`, `ThreadDetailScreen.tsx`), which belongs to the thread lane (A3), and the
  original brief forbade editing existing files. Voice also needs an Android transcriber, and the browser/device
  routes need a host transport. Until then these surfaces are reachable from tests and renders only.
- Review round 1 (Gemini Neon xhigh, `0b79ff1ff9a`): FAIL with 4 P1s, all fixed red-first. Remote browser (worker on
  Gemini Neon high): a process-wide control queue per (thread, surface) with ownership tokens and a reconciler outside
  any view model; Stop clears control and enters the stopped state without waiting on the release; an opened tab's
  control waits until the tab is listed; takes queue behind releases and are fenced by the control epoch;
  session-closed errors end retries; OFF and stopped curtains win over stream reasons. Board (lead): a read-only or
  tombstoned board blocks resolve, clear, Quick steer and Try again; member titles are keyed by thread key.
- Review round 2 (Codex Terra xhigh, `e1398569d14`): FAIL with 3 P1s. (1) A stale `openAddress` or `takeControl`
  reply released with a token taken at reply time, so it could release a lease a newer viewer claimed meanwhile:
  fixed red-first (`t_RB_32`), the token is now taken when the request starts (RN `useGoat2LiveView.ts:523-537`).
  (2) Unbound route registration: fixed as above. (3) Board, voice and find unused by production code: the open
  dependency above, outside this lane's files. Round 2 is the last round (AGENTS.md), so the fixes have no round 3.
- P2 findings fix forward (not in this PR): device preview state reset across switches, SteerField keyed by
  recipient, voice prepare/transcribe cancellation and availability gate, find step clamping, Compose UI tests.

## Verification

- Code head `60e6b87650b` (after the trunk merge `de2eccc4a8f`), on lidge with JDK 17, `--no-daemon --max-workers=4`:
  `:app:testPreviewDebugUnitTest`, `:app:testDevDebugUnitTest`, `:app:testProductionDebugUnitTest` 394 tests each,
  0 failures, 0 errors, 0 skipped; `:app:assembleDebug` built the dev, preview and production APKs.
- Red-first: `t_TB_17` (read-only board), `t_RB_22`..`t_RB_29` (round 1 remote browser), `t_RB_32` (stale open
  reply) failed before their fixes and pass after.
- Evidence: headless Robolectric renders (Light and Dark) of the remote browser, computer-use strip, device preview,
  voice bar, find bar and board, captured from the PR head and uploaded with `scripts/pr-evidence-upload.sh`.

NOT RUN: Android emulator or device (lidge rule: no emulator); live host E2E (no Android transport for these surfaces yet).
