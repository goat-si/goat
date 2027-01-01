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

## Findings and decisions

- The unmodified base failed the four reported cases in `:app:testPreviewDebugComposeUnitTest` with the Rust JVM bindings. The three offline cases sent a hello but never persisted the pairing that `BotTargetRoute.deliveryHost` checks. The paired computer now survives a new client, and the tests inspect queued payloads and order before reconnect.
- With the tests at `fd242727728` and unchanged app code, all three offline cases passed. The local member was offline at `BotThreadRoutingLiveTest.kt:208`. The open chat subscribed but missed its page at `LiveTF3AndroidGoatBotParityTest.kt:814` even after fresh status. The latter is a separate race exposed by removing a manual reload.
- `LiveGoatBotFullService.observeLink` used to see a new socket before its status and report no route. If the screen never observed an offline frame, nothing asked for the missing messages. Re-evaluate the link when the host status changes, keeping the existing deduplication and retry logic. GOAT 1 `bd37d35b333b` likewise follows session changes in `packages/client-runtime/src/rpc/client.ts:529–543`.
- For direct local members, accept a remote main pointer only from the current socket and only with no owner field. An unreadable owner cannot mean manual mode. The host omits absent values in `crates/goat2-contracts/src/subscribe/host_frame_status_parts/host_status.rs:690–708`. A different automatic owner still blocks a local send outside its roster. No wire or iOS changes.

## Links that name no bot

Review of `30761d751aa` found that a link naming only a computer could write to that computer's first bot. Three lookups ended in "the first bot": `directProfile` and `selectProfile` in `LiveGoatBotFullService.kt`, and `matchWorkspaceBot` in `LiveGoatBotRouting.kt`.

- A link without a bot now means the main bot. With no main known, nothing opens and nothing is sent. The phone no longer assumes the id `goat` for the send, because a former main can keep that id as a member.
- When the main is on another computer, a direct send needs a bot that this computer lists as a member on the open connection. Unknown bots, a former main and a list that has not arrived are refused. `observeLink` also follows the bot list, so an open member chat loads when its bot arrives.
- A computer that joins a pool makes its main a member with the same id, archives it, and only then names the new main (`crates/goat2-host-bot/src/bot/pool.rs:713–734`, `pool_view.rs:39–51`). In between, a chat opened without a bot no longer uses the thread it remembered.
- Pairing, owner tuple and roster checks are unchanged. iOS is unchanged and still has a first-bot fallback in `GoatBotFullNavigation.swift:102`. Whether it can reach a send was not checked.
- `BotThreadRoutingLiveTest.kt` opens links with no bot, the main, an unknown bot and `ops`. Before the fix the first four cases failed, and the demotion case failed until its own guard was added.

## Verification

- On `9917ea4254a` the Rust-backed retry animation kept Robolectric in one frame. Restricting saved pairings to the three offline cases alone did not fix it. The fixture now paces frames and lays out the lists like `Beta21BotsFullParityTest.kt:84–105`. The chat still loads from the screen. No assertion or test was removed.
- With that fixture on `9917ea4254a`, `./gradlew :app:testPreviewDebugComposeUnitTest --tests si.goat.mobile.Beta22BotsAndNotesTest --tests si.goat.mobile.LiveTF3AndroidGoatBotParityTest --rerun` passed 40 and 8 cases respectively with the Rust JVM library. `cargo test --locked -p goat2-client-core --lib routing::tests::` passed six. No skips or failures in those runs.
- The final PR records verification after merging `51cca23a120`, the reviewed head and Light and Dark evidence.

NOT RUN: hardware phone and physical desktop reconnection. The Android tests drive the real client through a scripted bridge.
