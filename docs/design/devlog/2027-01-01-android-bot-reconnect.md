# Android bot delivery after a reconnect

## Scope and audit

Base `24641117d785`, branch `fix/android-bot-poolmain-recovery`. The Android Compose run reported three empty offline queues and one missing page after reconnect.
The missing local member route is a separate defect. GOAT 1 `bd37d35b333b` keeps the saved bot on its computer in
`apps/mobile/src/features/goat-bot/goatBotHomeMode.ts:58–90`. GOAT 2 adds owner confirmation on each connection.

## Plan

- Host. Compare `crates/goat2-host-core/src/core/commands/ws_host/pool_status.rs:26–34,131–142` with `send_owner.rs:62–99`. A manual pool can name a different main without moving local members. A managed pool requires a matching owner.
- Client. Check the status on the active socket in `LiveGoatCoreClientFleetFrames.kt` and `LiveGoatBotRouting.kt`. Keep missing pairings, incomplete owners and old sockets from authorizing delivery.
- Chat. Exercise a local member through the live service. Confirm direct delivery without a relay address or owner tuple. On a relay, confirm a fresh status restores the open chat, its page and addressed sends.
- Tests. Supply a persisted pairing in `Beta22BotsAndNotesTest.kt` and current-socket status in `LiveTF3AndroidGoatBotParityTest.kt`. Run the focused Android tests, Compose suite, discipline, ratchets and parity. Compare the native Light and Dark renders and get an independent review before opening the PR.
