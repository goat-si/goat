# Android local alerts

Compared Android `e04c94bd3fb` with RN `262794c8b540`, specifically `apps/mobile/src/features/agent-awareness/phoneAlerts.ts`, `goatBotLocalAlerts.ts`, `notificationDismissSync.ts` and `notificationPermissionPrompt.ts`.

- `b3d91e6ed3e` added bounded host-frame parsing, permission and channel checks, generic public lock-screen copy, sanitized host previews, private visibility, foreground suppression and event deduplication.
- `6b3f24f8faa` shared a device-local preference with Settings. `b5bf0adcc2c` added paired-socket presence on connection and visibility changes, a foreground Android 13 permission prompt after channel creation, notification test delivery, host-thread tap routing and request dismissal.
- `2d391b9e3c0` stores only opaque routing metadata in the notification extras, so request dismissal can reconcile Android-retained notifications after process restart. It preserves valid wire IDs containing the host-scope separator through a length-delimited composite identity.
- The legacy GOAT Bot attention feed is still intentionally unbound because the Android core has no paginated `channel.listBotAttention` client, durable cursor store or capability/mode/fatigue policy seam. Push relay registration and disconnected background delivery are also outside this slice. The native raw socket `phone_alert` feed is the implemented path.

Verification under the Gradle lock used `CI=true`, the Gradle-provisioned JDK 17 and `-Pkotlin.daemon.jvmargs=-Xmx6g`. The final focused command `:app:compilePreviewDebugKotlin :app:testPreviewDebugUnitTest` with PhoneAlert, Wave12F5, M3 integration, and settings charter filters passed 17 tests, zero failures, errors or skips. A previous combined focused run passed 52 tests before the final process-restart and separator cases, and the final 17-test run includes those cases.

NOT RUN: full three-flavor build, Android device notification permission and channel checks, native screenshots, hosted checks and CI. Independent Terra review reported the earlier P1s closed after the final persistence and identifier fixes. Live legacy attention and push transport remain follow-up work.
