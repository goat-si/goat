# Bot attachments through a paired computer

## Goal and baseline

For #7758 a phone paired to A can add photos, camera shots, files and pasted images to a bot chat on B.
On `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`, Android's `LiveGoatBotFullService.kt:449` hid the actions
and `LiveGoatBotSendAndProactive.kt:73–89` required a direct socket to B. The headless Android reproduction
on `ebfcb0ba2d80` (same mobile sources) showed only the routine and two reset actions. Paste added zero images.

## Decisions and review

- GOAT 1 `bd37d35b333b`, `apps/mobile/src/features/goat-bot/goatBotAttachments.ts:17–34`, required stored uploads.
  GOAT 2 already forwards drafts on the sender's peer stream in
  `crates/goat2-host-core/src/mcp/remote_dispatch/ui_control.rs:42–100`. No new protocol or permission was needed.
- `goat/c6f3371d` at `5d1fcbc3850` uses the existing Android uploader on A, omitting the machine and thread
  when signing. Only the send names B, its chat and expected owner. A missing route explains the disabled
  actions and image paste. Both clients can read the owner's resulting attachment before fleet discovery.
- Independent review found that cached rosters could disappear during a transition and a stale upload could
  survive an owner change. The corrections through `9c527ad41e8` use pairing state for unavailable relays,
  retain paired-home recovery, scope iOS upload retries to the chat and owner, and refresh Android after busy writes.
- Review of `311983103d0` found an offline delivery problem. The new disconnect assertion failed on that
  revision because `LiveGoatBotRouting.kt:97–103` treated an unpaired node as a direct outbox destination.
  Offline delivery now requires a paired environment. An unavailable relay keeps the attachment in the draft.
- Two probes failed on `cf96b55dcdd`. A batch of nine 9 MiB images requested upload URLs and a retry on
  a paired offline owner kept the previous relay's draft. The Android upload step now checks the existing
  composer limits first and queues local files again when a fresh attempt goes to a paired offline computer.
- The UI audit on `0b21472fdf3a` identified a late read that could enter the next tab, a removal button
  that appeared to cancel an upload, and English actions under the Korean notice. Android now reserves slots
  against the originating draft and holds its send until reads finish, like iOS `GoatBotUnsentFiles.swift:91–100`.
  A file in flight stays visible through completion. The menu uses the existing Android text resources.
- After syncing with `bb7743ebc17a`, review of `3e62812936c6` found two more races. Android carries the
  visible computer and raw thread through the send coroutine and checks them before signing and dispatch.
  On iOS, the editor now reserves slots on the original chat before clipboard encoding. The completion
  consumes its own reservation, so removing the computer also cancels that paste.
- The review on `7216cc2070f1` confirmed the two earlier races were closed. We also addressed its two
  follow-ups. The iOS file, library and camera pickers hold the chat from launch, and a removed pairing
  invalidates image work that was already running. Both apps show when a paste is being prepared.
  Android uses the common relative dates so a Korean chat shows 어제 and 오늘.

## Batch 18 integration

Merging `24877dd4b5f1` into `044b6f35fc56` touched the same busy update in
`GoatBotFullViewModel.kt:195–202`. The single catch-up after a load or write now covers tab title changes,
attachment relay transitions and reconnects. The host-scoped tab projection and iOS tab rename handling
from #8130 remain intact. The PR records the merged commit, focused checks and refreshed native captures.

At `2a02366faf41`, Android 57, Swift 30 and Rust 13 focused checks passed. A separate review found
that a file picked via A for an also-paired B could enter B’s offline queue without the owner required by
`crates/goat2-host-core/src/core/commands/send_owner.rs:83–99`. An Android retry probe on that commit
failed on the missing `expectedPoolOwner`. The service now remembers the last pool route for this chat.
Before queuing directly to B it checks the owner against the original carrier’s status and B’s pairing.
An unavailable or conflicting owner leaves the draft on the phone. The host checks the saved expectation
again on delivery. The paired case has its own fixture so the existing one-computer reconnect stays intact.

Review of `cccb98cf599d` traced a second transition. An Android probe connected B after offline
preparation and before submission. It failed because attachments were offered after `phone_hello`
and before B reported its owner. `LiveGoatBotRouting.withConfirmedOwner` now holds the draft during
that window. The paired-file regression checks both the queued owner and restored attachment availability.

The first-connection check passed on `f35416162cb1`. Review also found that a second connection could
reuse a standalone or ready status from an earlier socket. Android now records the receiving socket on
each in-memory host status. A cached status can still support offline delivery, but a live pool route
requires status from its own socket. The paired regression seeds the earlier standalone status before
checking the handoff. Neither the wire format nor the persisted outbox schema changes.

## Verification

- The Android routing regression failed on the original menu. On the candidate,
  `./gradlew :app:testPreviewDebugUnitTest` passed the two routing, three direct or relayed service and three
  paste/keyboard cases. The text paste case uses a 16 ms Robolectric frame clock to keep face animation bounded.
- Rust-linked `swift test -j 4` passed seven focused cases on the review patch, including roster removal,
  direct and relayed sends, offline recovery, paste and retry. Headless native renders on `5d1fcbc3850`
  confirmed the populated menu and one pasted image on Android and the pasted image on iOS in both themes.
- The Rust test runner reported 10 passes for `cargo test --locked -p goat2-host --test remote_attachments_pen2`
  and two for `cargo test --locked -p goat2-host-ws --lib` filtered to the phone owner and scope checks
  on `fdf5020d2775` and `3e62812936c6`. This change adds no Rust code.
- On the disconnect correction, the Android relay regression and paired offline control passed in separate
  Gradle invocations. Together their test fixtures had conflicted over a process-wide vault. A SwiftPM probe
  also verified that a staged photo survives an owner transition and can be sent after recovery.
- With the last Android correction, both probes and the retained routing regression passed together
  in `:app:testPreviewDebugUnitTest` (3 passed, no failures, errors or skips).
- On `0b21472fdf3a`, the three Android audit probes failed in Robolectric. On the first correction,
  all six UI probes passed, including a delayed clipboard read, a refused upload with removal unlocked
  afterwards, and the Korean menu in Light and Dark. The live routing case also passed.
- Two Android probes against `3e62812936c6` detected an upload URL request after either the visible host
  or thread changed. Both passed with the fix, alongside the routing and removal tests. A SwiftPM probe
  delayed the bot editor callback across a tab change. It failed on that revision and passed with the
  fix, including the send guard and the attachment returning only to the original tab.
- At `7216cc2070f1`, 51 focused Android checks and 18 SwiftPM checks passed. The generic iOS Simulator
  build also passed. Two further SwiftPM probes then reproduced a file and photo arriving in the new
  tab and a photo over 10 MiB reappearing after removing its computer. Both passed with the correction.
  Two more Android probes reproduced a missing progress label and an English date in the Korean chat.
- Final head, native captures and Stage 1 checks are recorded on the PR.

NOT RUN: physical phone to two live desktops, camera hardware, full workspace tests or release builds.
