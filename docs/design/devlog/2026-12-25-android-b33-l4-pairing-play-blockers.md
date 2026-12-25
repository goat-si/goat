# Android Beta .33, slice L4: pairing data loss and Google Play blockers

Branch `goat2_android_b33_l4_p0_pairing_and_play_blockers`, based on `goat2` at 039284051d. No pull request: the Beta .33 integration takes the branch.

## Goal
A saved computer is never removed by accident, the app no longer contains what Google Play refuses, and no secret goes through a notification.
The items come from the briefs AUDIT-PreLaunch-2 and AUDIT-PreLaunch-4. Their files were not on this machine.

## Baseline & Audit Evidence
- Pairing without an intent became "Change machine" as soon as a computer was saved. It then removed the first saved computer, and asked only when
  another computer depended on it.
- `LiveVoiceForegroundService` had no production caller, and the manifest declared it with the microphone type.
- `needs_you` alerts offered Reply, Approve and Deny for every request. The `phone_alert` frame of the host has no request kind
  (`crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs`).
- Observed on 2026-12-25 from the build machine: `goat.si` resolves to 0.0.0.0, `app.goat.si` and `app.trygoat.ai` do not resolve, and
  `trygoat.ai` answers. `https://trygoat.ai/.well-known/assetlinks.json` answers 404.
- No host method, relay path or website takes a report about an AI answer.

## Decisions
- **Pairing adds.** Only the explicit intent `change-hub` replaces a computer. Its target is the computer the page was opened for, else the one in use, and it is
  fixed when the page opens, because the new computer is in use after pairing. With several computers and none known to be in use, nothing is removed.
- **The page always asks** before it removes a computer, and says that drafts, unsent messages and tasks go with it. Closing the question keeps the computer.
- **Notification buttons need a known request.** The inbox of the phone decides: Approve and Deny for an approval, Reply for one question that takes free
  text. Without a listed request only a bot attention event that says "approval" counts. Its "question" also covers decisions and newer kinds.
  Everything else opens the app. The receiver checks again, so a notification from an older version cannot send its text. A bot reply keeps
  Reply, but not while the inbox lists a secret, a sign-in or a handoff in the same thread.
- **Signing out of the account asks first**, on the pairing page and in Cloud projects. It removes the computers that the account added and their unsent work, and
  one tap was enough. The sign-out in Settings signs out the computer and removes nothing here, so its text stays.
- **Reports of AI answers** are written in the app: reason, optional text, consent, then a finished report to copy. The sheet says that nothing was sent, because
  nothing is. It never opens a browser or a mail app. The address is the one on the legal page of the website.
- **Backups** leave out new task drafts, unsent uploads, pull request review drafts and the push token, in both rule files.
- **Connection help** is written in English in `LivePairingHost` and translated when it is shown. "Copy diagnostics" stays in English for support.
- New texts are in `strings_beta33_l4.xml` in nine languages. The two plan notes about buying and the two texts of the old report dialog are deleted.

## Verification Proofs
The build machine has no Android SDK and no JDK 17. A private check stood in for Gradle: aapt2 and kotlinc 2.2.21 with the Compose plugin on the Maven jars that
`libs.versions.toml` names, JDK 21, the stub bindings, and Robolectric through JUnit. It is not the Gradle build.
- All main and test sources of `previewDebug` compile, and all resources and the manifest link.
- 67 test classes that touch the changed code, 814 tests: 807 passed and 7 failed. The 7 (six in `Beta23BotsVoiceTest`, one in
  `AndroidTF5AShellPushResilienceTest`) fail in this check in the same way with the old behaviour put back, so Gradle has to decide on them.
- Red first: with the old behaviour put back, 16 of the 17 tests in `Beta33PairingAndPlayBlockersTest` fail, and so do 10 new or changed tests in
  `PairingRouteViewModelTest`, `PairingInputTest`, `Beta20AppLinksBgSyncWidgetFoldTest`, `Beta28StoreComplianceTest` and `Beta21PushAndTextAppearanceTest`. The 17th reads
  the new texts of all nine languages, which the old version does not have.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- Independent review (claude-opus-5-6, high, reading only). Round 1 of 9080772dd5: FAIL, no P0, one P1 (signing out removed computers without asking), three P2, four P3.
  The P1, the P2 items in the app and the P3 items on tests and wording are fixed. The Codex one is host work, see below.
  Round 2 of 2fcb6bddf1: PASS, no P0, P1 or P2, two P3, both listed under the risks. Only this file changed after that.
- Looked at headless renders of the report sheet (light, dark, 360 x 640 dp, English, Korean, German) and of both new dialogs.
- NOT RUN: Gradle (`testPreviewDebugUnitTest` and the other variants), lint, a device or emulator, a signed build, the app with the real bindings, and CI.

## Remaining Risks & Next Steps
- **Open, owner and server: an endpoint for reports of AI answers.** Google Play asks for a report that reaches the developer from inside the app. This sheet
  still ends with an email that the person sends, so Google Play can refuse it. With an endpoint, "Create report" sends the report.
- **Open, web: `assetlinks.json` on trygoat.ai.** Without it Android 12 and later open the links in the browser.
- An alert can arrive before the inbox lists its request, or while the app is closed. It then has no buttons and a tap opens the thread. A request kind in the
  `phone_alert` frame and in pushes would bring them back.
- **Open, host: a Codex question marked secret.** The Codex schema has `isSecret` on `requestUserInput`, and `UserInputQuestion` in `crates/goat2-engine-codex/src/protocol/server.rs` does not read it, so the phone sees an ordinary
  question and offers Reply. The flag has to reach the phone first.
- A push of kind `goat-bot-attention` without a request id is read as a bot reply (`GoatDeepLink.alertKindFor`) and has Reply. No sender of it was found in the repository.
  A bot reply push with an unusable request id loses the id before the alert is built (`resolvePushNotification`) and has Reply too. The host sends none.
- After a cold start the inbox is empty, so a bot reply has Reply even while its thread waits for a secret. The host would have to say so in the alert.
- `NewTaskProjectScreen.kt` still labels its button "Change hub", and it now adds a computer. The file belongs to another slice.
- The contact address is a personal mailbox, as on the website.
