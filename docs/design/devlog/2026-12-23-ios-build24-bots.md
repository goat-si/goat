# iOS Build 24: bots lane

## Goal

On iPhone, tapping a bot's face always opens it, a cold launch never shows a wrong face, bot chats read
like threads, and a chat behind a Hub comes back after an outage by itself.

## Baseline & Audit Evidence

- Base: 40fefe7343 (Build 23), 2026-12-22. Branch: goat2_ios_b24_l1_bots_hit_context_streaming.
- Reported (Build 23 live QA): taps on the moving face fail 9 of 9 times, wrong faces show for about 6 s
  after a cold launch.
- Causes read from the code at the base, paths under apps/mobile-ios/Sources/Features/Bots:
  1. The moving layer lets touches through (Tab/BotDrawnFace.swift:42) and the button had no content shape.
  2. The workspace saved for a cold launch has no faces. A face was made up from the bot's id, and that
     roster then replaced the saved faces.
  3. Bubbles, Copy, Quote, Find and the queued list used the text as the host stores it.
  4. Replies were drawn from plain blocks, without list markers, alerts or the open last fence.
  5. Each chat numbered its picked photos from 1 in one shared folder, so chats overwrote each other's files.
  6. A failed reload of a relayed chat was dropped, and the reload is also what subscribes. The relayed
     subscription was not registered for the next socket.
  7. Nothing ended a voice call when its computer was removed.
  8. The work dot kept its repeating animation when hidden.
  9. The app's two client wrappers did not forward goatBotCancelQueued and goatBotIsSyncing. A script over the
     protocol found no other missing call.
 10. GoatBotOutbox.attach unwrapped one wrapper of two, so the shipping app never used the Rust outbox.

## Decisions

- An unknown face or a photo still loading shows a neutral circle. A photo that keeps failing for 10 s gives
  way to the drawn face. The host contract makes the face a required field.
- Photos from a computer are kept in the existing media disk cache, which removing the computer purges.
- Failed chats retry after 1, 2, 4 up to 30 s while the chat is open. A workspace change shortens the wait.
- Bot copy lives in BotL10n.swift and BotL10n+*.swift. Every language is a parameter, so a missing one does not
  compile. Text the code compares, stores or sends stays English.

- Unsent messages are not pruned while the saved computers are unread. The outbox never replaces a copy it keeps.
- Send failures are sorted by the untranslated error. Errors are translated only where they are shown.
- A thread without a title, or with the thread list's English stand-in, shows a translated one.

## Verification Proofs

- Head: dccc018681bc95680422ada96e55b8986f135557, six commits on 40fefe7343, no PR.
- Red first: 9 of the first tests fail on 40fefe7343. The tests added for review findings failed before each fix,
  except the Bot Home sheet face (no test) and the closed chat title (test written with the fix). The photo name and
  work dot tests were checked by undoing their fixes.
- Strict build 0 errors and 0 warnings. swift test: 4,915 run, 84 skipped, 0 failures. Build24BotsTests: 31.
- GOAT2Native Simulator build (arm64, Debug) passes with a prebuilt Rust core from a Build 23 worktree, one core
  commit older than this branch. File lines 0/0, discipline 0.
- Independent review: four earlier heads failed on P2s, dccc018681 passed with 0 P0, P1 and P2.
- Real taps on an iPhone 16e Simulator (demo data) opened the bot from the moving face, its corners, a row and the
  chat header. That was at 44256b5053, not repeated on the final head.

## Open Gaps

In the lane, all P3:
- New Bot sheet errors stay English (Tab/NewBotSheetModel.swift:200). The busy-connection message is English outside ko and en.
- A chat that has unsent messages does not say why its first load failed (Chat/GoatBotFullViewModel+Outbox.swift:34).
- Thread and app mentions show raw Markdown once the host echoes them, as before (Chat/GoatBotChatRow+Text.swift:7).
- Photos of bots behind a Hub stay on disk after the Hub is removed (Tab/BotKnownFaces.swift:105).
- With the file store only, a delivered message whose result cannot be saved can offer a Retry that fails.

Outside the lane:
- Features/Threads/List/ThreadListBotsFold.swift:156 does not set botFacesComeFromComputers, so the Threads tab can
  show a made-up face on a cold launch.
- A voice call started from a thread before the Bots tab was ever shown may not be watched for a removed computer.

NOT RUN: a paired device or Simulator, a real Hub outage, a cold launch against live computers, the Rust outbox and
Markdown parser at runtime, CI, and a native speaker's review of the translations.
