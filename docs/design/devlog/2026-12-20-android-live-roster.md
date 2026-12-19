# Android live bot roster

Base c2a7bce15f31. A02 contract f429040a453909b996d8d9fc4e63e12c0d963fbd copied unchanged. UI stays with A02.

## Plan and protocol audit

- Adapt the per-computer roster in origin/dev bd37d35b333b, apps/mobile/src/features/goat-bot/useMobileBotRoster.ts:17-62. Follow RN 262794c8b540 and packages/client-runtime/src/goat2/botMethods.ts:783-800,1080-1116 for the actual transport. Local list_bots is denied by crates/goat2-host-ws/src/ws/phone_policy.rs:169. Collect bot_changed and bot_removed on subscribe_cards. Reset and invalidate on replacement, failure, refusal or removal.
- Route actions through the selected paired socket only. Check phone_hello.scopes and wait for a complete roster. Use the main bot's actual model or an explicit catalog entry and require the host's creation receipt. Forward through the cutover gate only when open.
- Reuse the existing per-machine phone identity and Pen HTTP media service for managed avatar paths. Reject foreign paths and partial responses. Keep keys, paths and server error bodies out of diagnostics.
- Exercise replacement, retry, read-only scope, invalid receipts, avatar handling and cutover in targeted Android JVM tests. Coordinate separate client and runtime hooks with M3.

## Checks

- Red before wiring, the updated M3IntAndroidRealHubTest path2And3 test failed at line 166 because the phone still issued list_bots.
- Green after wiring, :app:testPreviewDebugUnitTest filtered to M3IntAndroidRealHubTest and M3IntAndroidE2EFixesTest passed 14 tests, LiveBotRosterTest passed 2, zero failures or skips. Used the existing Gradle JDK 17 after system Java lacked javac, with SDK downloads disabled.
- Direct paired environments only. Fleet-only peers require a validated Pool owner route. No synthetic local roster or provider fallback. Missing operate scope denies creation.
- NOT RUN: device, real Pen/native bindings, full gate, independent pre-merge review, CI. On integration pair two machines, compare the actual faces and sessions, switch during refresh, revoke one, create with inherited and explicit models, upload and generate an avatar and verify the selected computer alone received the action.
