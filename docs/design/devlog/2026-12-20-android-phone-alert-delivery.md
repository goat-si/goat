# Android phone alert delivery

Base: b3d91e6ed3e320dd01fa51238f80169b1499804a. Preserve the alert poster and raw host-frame callback work in this lane. Host `phone_alert` frames are delivered via the native raw ingress and use generic lock-screen content, permission and channel checks, event deduplication, and explicit deep-link intents.

The legacy bot attention feed remains unbound. At RN reference 262794c8b540, `apps/mobile/src/features/agent-awareness/goatBotLocalAlerts.ts` gates the watcher on capability and permission. `packages/client-runtime/src/goatBot/attention.ts` reads paginated `channel.listBotAttention` on task-change notifications, persists a sequence cursor before presentation, and supplies the server alert mode. Native Android needs equivalent capability and permission state, task-change subscription, RPC response decoding, durable per-environment cursor and mode/fatigue policy before it can safely invoke `onAttention`. Treating arbitrary raw frames as attention events would replay history and bypass policy.

Tests added in `apps/mobile-android/app/src/test/java/si/goat/mobile/PhoneAlertDeliveryTest.kt` cover intended thread and bot deep links, a malformed optional bot ID and a blocked channel. The lead owns Gradle and device runs.

NOT RUN: Gradle tests, Android device notification delivery, lifecycle threading, permission revocation and native screenshots (delegated to lead). The code does not yet connect push-registration state, legacy attention, or the local-alert preference; assess these before release. Independent C4 review remains required before merge.
