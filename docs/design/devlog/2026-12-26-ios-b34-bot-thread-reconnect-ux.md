# iOS Build 34: reconnecting in bot chats and threads

## Goal

A lost connection is named calmly in bot chats and threads, saved messages stay on screen, and an unsent message says what it waits for.
Base 7649fd2bf4, branch `goat2_ios_b34_bot_thread_reconnect_ux`, code up to 4513ffe972.

## Decisions

- **One strip for both screens.** `MobileLinkStatusStrip` has a neutral surface and a thin border. The colour is in the symbol alone. It tells apart
  a phone without a network, reconnecting to the computer, and a computer that is asleep or unreachable.
- **Delays in a bot chat.** Trouble shows after a quiet time and stays for a moment, so a short interruption shows nothing. A computer is
  called unreachable after 15 s. Time without a phone network does not count.
- **Try now** asks for a new connection (at most 4 s), reads the chat again (at most 12 s) and then sends what waits. Leaving the screen ends it.
- **Unsent messages.** Nothing shows for 1.2 s. Then the bubble dims to 0.62 with "Will send when X reconnects", "Waiting for earlier message"
  or "Queued". In a bot chat the last but one means a message that is being sent, because a failed one holds nothing back there.
- **Not confirmed is separate from Not Delivered.** A send that left the phone and got no answer may have arrived. This needed two changes in the core
  code, approved by the coordinator: the outbox records an unanswered `send_input` as uncertain, and `send_input` keeps the reason
  `unknown_outcome`. The request ID stays the same on every retry.
- **Resend without an answer** is tried again after 300 ms. It used to wait for the next reconnect.
- **A bot whose computer is not paired** counts as away when no paired computer is online.

## Wiring for the integration

Both hooks are on `GoatBotFullViewModel` and are nil until they are set:

- `onRequestTransportReconnect`: replace the connection to the bot's computer, and return once the new one is up or has failed.
- `linkHealthProvider`: return `BotLinkHealthSignal(path:showsSlowNotice:isMachineUnreachable:isPhoneOffline:)`. It is read about once a second while the
  chat is on screen, so it must be cheap. Leave `isPhoneOffline` nil to use the phone's network monitor.

Threads already replace their connection through `recoverThreadConnection`. They have no notice about another computer taking over. A screen that
adds one sets `.environment(\.linkOutageExplained, true)` while it shows, and the strip gives way to it.

## Review

Two independent reviews by Claude Opus 5.6 at high effort, reading only.

- d5dfaaa462: changes required, 3 P1 and 7 P2. All fixed, one of them only in part.
- 40f07e40d2: PASS, 0 P0, 0 P1, 3 P2, 3 P3. The three P2 (one is the rest of that part) and one P3 are fixed in 4513ffe972, each P2 with a test that
  failed before. That last commit had no review of its own.

## Verification

iOS Simulator, Xcode `build-for-testing` and `test-without-building`, on 4513ffe972:

- Build passed. 210 tests of the related suites passed.
- Full suite without 42 crashing tests: 7,400 passed, 109 skipped, 8 failed.
- Seven of the eight fail on the base too. The eighth, `testP0_1_AllUncoalescedFrameTypesAcross20HostsCoalesceIntoBoundedBurst`, counted 3 updates where 2
  are allowed. Alone it passed 5 of 5 times here and on the base.
- The 42 tests end the test process with "pointer being freed was not allocated". All 42 do so on the base too.
- Two older tests in `Build20ComposerQueueOutboxTests` failed now and then during the work, then passed 10 of 10 times here and on the base. They ask for
  one drain, which returns at once when another is running. That cause comes from reading the code and was not reproduced.
- 40 pictures in Light and Dark, English and Korean: seven states of a bot chat, three of a thread. They are drawn without the app or a host.

## Known limits

- The header of a thread says "Offline" while the strip says "Reconnecting". Its words are in `ThreadOpenPresentation.swift`, which this lane may not edit.
- In the Dark pictures the system's subtitle of a thread is almost black. The line that sets it is unchanged. Look at it on a phone.
- A bot message that a busy connection turned away, or whose file upload timed out, also says that it may have arrived.
- A queued new thread with an unknown outcome is still called failed, as before.
- Edit stays possible on an unconfirmed bot message, with a warning. It sends a new message.

NOT RUN: a paired live app, a real outage or sleeping computer, VoiceOver by ear, a phone or iPad, CI, archive, TestFlight. No PR.
