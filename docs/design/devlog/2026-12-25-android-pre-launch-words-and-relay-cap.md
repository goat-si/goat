# Android before launch: download link, plain words for the hub, and the relay's data cap

## Goal

The Android app links a page that offers only computer apps, says "computer" where it said "Hub", and keeps the pause the relay asks
for (close code 4430, monthly data cap) when a person presses Reconnect.

## Baseline & Audit Evidence

Baseline `452ae38407` (`origin/goat2`), 2026-12-25.

- Observed: `https://trygoat.ai/download/desktop/` answers 200 and its raw HTML never says APK. The former link
  `https://trygoat.ai/download/?os=mac` says it twice.
- Observed: `DirectSupervisorUniFfi.kt:344-349` removed the host from the Rust supervisor on every manual Reconnect, and the pause went
  with it. The new tests fail on the baseline with the real Rust library and with the Kotlin stand-in.
- Observed: about 80 texts per language said Hub. Chinese used three different words for it.

## Decisions

- **Reconnect.** After a 4430 the binding calls `requestDisconnect`, which ends the open circuit and the failure count and keeps the
  pause. In every other case it still removes the host, which also resets the attempts. A revoked host is always removed, because
  nothing else lifts a revocation, so a revocation inside the 60 seconds still ends the pause. The Kotlin stand-in does the same.
- **The exported Rust functions did not change**, and neither did the reconnect engine (`LiveGoatCoreClientReconnect.kt`).
- **Words.** "computer" (컴퓨터 in running text, 기기 on buttons, as in `2026-12-25-mobile-korean-words.md`) is the computer a phone
  pairs with. "main computer" (메인 기기) is the role that was called Hub. 기본 기기 was taken: it is the default machine for new work.
- Settings changed together with the Connections page, because one app must not have two names for the role. **Web, desktop and iOS
  still say Hub.**
- `SecretVaultStrings.kt` still says hub. Its lines are shared word for word with web and iOS and change in all three or in none.
- "Device hub" stays. It is the name of the tool that drives phones and simulators.
- Resource names, ids, search keywords and log lines keep the word. Searching the settings for "hub" still finds the page.
- `HubWordingTest.kt` reads every text resource in every language and fails when the word comes back.

## Verification Proofs

| Check | Result |
|---|---|
| `ManualReconnectOverCapTest` on the baseline, stand-in | 6 run, 4 failed, as they should |
| the same on the baseline, real Rust library | the same 4 fail |
| the same with the fix, both | 6 passed |
| supervisor and reconnect suites with the real Rust library | 105 run, 6 failed. The same 6 fail on the baseline |
| `:app:testPreviewDebugComposeUnitTest` | 727 run, 1 skipped, 0 failed |
| `:app:testPreviewDebugUnitTest` | 5,735 run, 25 skipped, 1 failed (see below) |
| Android ratchets | 0 findings |
| `:app:contactSheetPreviewDebug` (screenshot suites, not in CI) | 146 run, 2 skipped, 9 failed. The same 9 fail on the baseline at the same lines |

`Wave12FGoatBotFullTest.b2_dayLabelUsesLocaleUsAndUtc` fails on the baseline too: JDK 21 writes U+202F before AM. CI uses JDK 17.
`ThreadsRenderTest` and `ThreadsRosterAndEmptyRenderTest` are among the 9 and stop before most of their changed lines.

NOT RUN: a phone or emulator, screenshots from the head for a pull request, dev and production flavors, CI.

## Open Gaps

1. Web, desktop and iOS still name the role Hub. The owner decides whether they follow.
2. The secret entry texts need one change across Android, iOS and web.
