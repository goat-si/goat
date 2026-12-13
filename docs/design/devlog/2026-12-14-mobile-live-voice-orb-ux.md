# Mobile Live Voice and bot calls

## Plan and audit, 2026-12-14

Base `3d207004354c61500655ca3f7f38ad836afaf75c`, branch `goat/0cba6cae`. C4 for microphone access and paired voice. Mobile and this entry only. Coordinator owns Release Hermes proof and merge.

- GOAT 1 `bd37d35b333b` at `apps/mobile/src/features/threads/ThreadComposer.tsx:359` and GOAT 2 at `apps/mobile/src/features/threads/ThreadComposer.tsx:375` wire explicit dictation. The bot equivalent is `apps/mobile/src/features/goat-bot/useGoatBotDictation.ts`. No mobile Live path exists there. Preserve dictation and never give Live a draft, selection, outbox recovery or editor callback. Make both compact primary slots choose Stop, Resume where applicable, Send for content or attachments, otherwise Live. Keep the existing send and queue rules.
- Mount one lazy call surface beside the portal in `apps/mobile/src/App.tsx:337`. Allow chat during calls. Feed it the focused scoped thread or bot, snapshot bounded recent projected messages on start and change, and never send context across machines. Clearly identify the destination and disclose direct speech dispatch before enabling capture. Discard uncommitted audio on switch, mute, end, background or permission loss. Pin bot calls to the chosen recipient when browsing. Recheck operate scope and connection. Label and allow retry on failure.
- Use paired Pen only. Probe the composable Live transport by POST to `/api/speech/live/sessions` with remoteAudio, mode, thread or bot identity and initialItems. Attach its Live socket, consume captions and final speech, stop even after a late start. Older paired routers at `crates/goat2-host-ws/src/ws/phone.rs:513` expose the speech socket and voice endpoints. Fall back on missing support only, use PCM and end-of-speech commits on the paired speech path, never bypass a refusal. Reuse authenticated mobile thread startTurn and bot ingest, correlate the reply, read it aloud via native TTS. No desktop credentials or new dependencies.
- Add iOS and Android PCM capture, RMS and speech playback under the existing Expo native controls module. Keep samples out of React state. UI-thread pan, safe-area/keyboard clamping and corner snap, a single expanded or docked orb, captions, mute, speaker, end, reduced motion and resume-safe cancellation. No idle recorder, subscriptions to thread history, loops or timers. Nine locales.
- Prove the old empty slot and missing persistent call behavior red first. Test typed sends, caption isolation, late events, context changes, motion suspension, teardown, older paired hosts and denied calls. Run mobile typecheck, four mobile guards, i18n, oxlint, ratchets, and discipline. Independent Grok and Astra plan and implementation reviews. Ready PR without CI labels, Fast CI and exact head to origin. No merge.

### A-gate revisions

Astra identified the missing raw PCM writer and competing microphone owners. Add a capped speech-only raw binary write to the Pen Go FIFO and Swift, Kotlin and TS wrappers. Test a duplex binary peer, repeated utterances, late replies and backpressure. Dictation and Live exclude each other synchronously. Stop capture before dispatch or TTS, reopen only after playback and close on interruption. Disable automatic resend. Tie voice replies to the accepted input and run within the selected projection. Composable hosts use the existing RPC conversation for context, since only Codex WebRTC consumes initialItems on this base. Owner explicitly requires zero CI labels and coordinator-run simulator proof.

## Implementation and checks

The rendered bot composer, thread composer and presence cases at `2c1c394da4` failed on the original behavior. Each suite had one failure. The bot displayed a disabled Send, the thread had no Live action and presence always returned false. There was no pre-existing mobile Live transcript path to reproduce. New tests exercise the added transcript path, including partial and duplicate events.

`16c76a8c62` adds the shared primary action and a deferred call surface under the root that already surrounds navigation at `apps/mobile/src/App.tsx:297`. Explicit dictation can finish into the draft or finish and send. Live uses neither callback. The expanded view discloses direct chat delivery and recent context sharing. A bot stays pinned. A thread call follows eligible focused threads on its paired computer. Switching computers requires a new confirmation. The active destination supplies up to eight recent text entries, each capped at 600 characters. Only the call surface sees captions and microphone levels.

Both A reviews flagged the missing paired routes and raw PCM writer. The coordinator assigned the paired Live endpoints to a separate host lane. On this base only the existing paired speech route can serve voice. New hosts can advertise official WebRTC, with an isolated media document handling SDP. Composable Live uses the same chat RPC and speech synthesis path as the legacy relay. A missing sessions route (404) selects the legacy path with a prewarm check. Denial, busy and unavailable responses fail closed. Only the existing Pen connection handles host authorization.

Astra C review of `16c76a8c62` found a race on end-of-speech. The trailing-frame regression failed before the fix (1 failed, 10 passed). `d25b914bd7` stops capture on VAD end, accepts only the expected session_ending race while waiting for the final, rejects interrupted iOS playback and fixes the compiler bailout on a mutated media prop. The same-computer continuation regression also failed before that fix (1 failed, 2 passed). `37ef53540a` keeps accepted input correlation in the mobile command layer. Even when identical typed and spoken messages are in flight, the reply follows the accepted input and run. `8490829c3f` covers four-corner drag, keyboard movement and one-shot dictation submission.

Astra C follow-up at `8490829c3fc119f2708008817e03bb80e50508a7` found no in-scope P0 or P1. The newer paired host routes remain separately owned.

### Local evidence at `8490829c3f`

- `pnpm --filter @goat/mobile test reactCompilerCoverage colorClassCoverage startupModuleGraph hermesRuntimeSafety voice-input GoatBotScreen. GoatBotComposer.test.tsx thread-settings-sheet-state.test.ts mobilePresence.test.ts catalogs.test.ts native-queue.test.ts modules/goat-pen/index.test.ts penSocket.test.ts --maxWorkers=3` passed 2,436 tests in 50 files. The guard run covers both the lazy graph and the compiler after a previous one-file failure. Gesture callbacks and keyboard height were exercised with a component harness. Peer and native media responses were mocked.
- `pnpm --filter @goat/mobile typecheck`, `pnpm lint:oxlint`, `pnpm check:i18n` and `pnpm check:ratchets` exited 0. The root i18n script checks web. Mobile catalog tests ran in the targeted suite. The nine mobile catalog additions have no em dashes.
- `node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings. `git diff --check origin/goat2...HEAD` was clean.
- `GOTOOLCHAIN=local go test -count=1 ./...` passed in `apps/mobile/modules/goat-pen/go`. The local duplex peer received raw binary PCM. `gobind -lang=objc .` and `gobind -lang=java .` both generated sendSpeech. Swift frontend parsing passed for both changed Swift files. The capture callback was typechecked separately with the iOS simulator SDK.

NOT RUN: Release Hermes boot, paired device screenshots, Android app build, device frame timing, microphone and speaker loopback, or a real WebRTC call. The coordinator owns the iOS build and evidence. Rebuild the Pen bindings before the native app. No device performance claim follows from the unit checks.
NOT RUN: Full mobile and workspace suites, opt-in CI and merge. The requested handoff is fast CI on a Ready PR without labels.

### Additional coverage

`34c0b157ce` exercises the transcription render between an explicit Stop and send and the eventual draft commit. The busy guard keeps the request armed. The regular Finish action never sends. `75377d3336` verifies paired routing and the abort-before-dial-completes case. The five files selected by `pnpm --filter @goat/mobile test penHttpTunnel.test.ts useGoatBotDictation.test.tsx voiceTranscription. VoiceEnvironmentSettings.test.tsx --maxWorkers=2` passed 61 tests. `GOTOOLCHAIN=local go test -race -count=1 -run '^TestSpeechFrames$' .` passed in the mobile Pen Go module.

At `75377d3336` the combined command `pnpm --filter @goat/mobile test reactCompilerCoverage colorClassCoverage startupModuleGraph hermesRuntimeSafety voice-input GoatBotScreen. GoatBotComposer.test.tsx thread-settings-sheet-state.test.ts mobilePresence.test.ts catalogs.test.ts native-queue.test.ts modules/goat-pen/index.test.ts penSocket.test.ts penHttpTunnel.test.ts useGoatBotDictation.test.tsx voiceTranscription. VoiceEnvironmentSettings.test.tsx --maxWorkers=3` passed 2,497 tests in 55 files. The first receipt capture detected this devlog being updated concurrently, so the final evidence run must use a stationary tree.

### Grok C review and disposition

Grok reviewed `16c76a8c62` and identified the same-text reply race and the fixed reply deadline. The matching fix in `37ef53540a` follows the accepted host input ID. The GOAT 2 wire builds send_input without the client message ID at `packages/client-runtime/src/goat2/commandMethod.ts:598`. The projection uses inputId at `packages/client-runtime/src/goat2/threadProjection.ts:1580`. A fake-clock case failed at 181 seconds in the queue (1 failed, 6 passed). At `e823739b9d` all 7 conversation tests passed. A missing projection still has a deadline. Queued, preparing, starting, running and waiting states can last longer than the previous three-minute limit.

`ecb296ca96` declares peer media explicitly in the isolated document and selects paired PCM if the platform lacks the RTC API before negotiation. The combined speech and conversation tests passed all 19 cases. A permission refusal or dropped media session fails closed. A backpressured stream prompts a retry. We do not retain an entire recording or replay ambiguous speech to an agent.

The stationary evidence run at `6e4d635667` passed all 2,497 tests and produced a clean receipt. See the PR for the final head rerun including the two new regressions.

## Follow-up after #5987, 2026-12-14

The full mobile suite reported an omitted queue review. On a clean branch from `edb28267089f2fb732326a683648a1a3f006222a`, `pnpm --filter @goat/mobile test freezeGuard.test.ts` reproduced 1 failure and 3 passes at `apps/mobile/src/freezeGuard.test.ts:282`. All six entries actually ran on main. Both native callback tests added at `2663110108` also failed before the fix.

- `9c6b6586fb` moves capture, speech and stop to dedicated serial queues. Android keeps blocking PCM reads on a separate reader so stop can unblock it. Engine callbacks, interruptions and teardown return to the owning queue. The only iOS main hop reads UIApplication state asynchronously. Before adding the six registry entries, the unchanged guard detected all six as async-own-queue. No existing guard assertion or exclusion changed.
- `36d74e7ef5` closes the pending-start cancellation window during the UIKit hop. Intentional stop settles successfully. An interrupted or replaced start rejects. The extra source regression failed before this correction. An isolated Swift harness using the queue and pending-start code, with simulated UIKit state and promise delivery, also verified queue identity and one settlement per request.
- At `36d74e7ef5`, the same freeze guard passed 4/4. `pnpm --filter @goat/mobile test live-audio-queue.test.ts voice-input --maxWorkers=3` passed 65/65. Mobile typecheck, oxlint and discipline passed. Swift parsing and a separate warnings-as-errors iOS SDK typecheck of the audio helpers passed with Expo boundary declarations supplied by the check.

NOT RUN: Full mobile suite, native Android build, full iOS application build, audio device testing and Release Hermes simulator proof in this lane. Native execution changed. The simulator evidence gate still applies.
