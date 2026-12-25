# iOS Build 33 lane 7: App Store policy blockers

## Goal

Build 33 has none of the rejection risks that code can fix from AUDIT-PreLaunch-1 (P0-2, P0-4, P1-1, P1-5, P1-6, P2-3, P2-4), and adding a computer never
removes the saved one (AUDIT-PreLaunch-4, P1-1).

- Base `009d00126fc`, branch `goat2_ios_b33_l7_appstore_policy_blockers`. Paths below are under `apps/mobile-ios/Sources/`.

## What changed

| Guideline | Before | Now |
|---|---|---|
| 3.1.1, 3.1.3 | Account sent people to the desktop or web to change a plan, and Usage linked to ChatGPT's usage page | Both texts, the billing status and the ChatGPT section are gone. The section is called Relay and shows the relay, the plan name and running agents |
| 2.2 | Settings, Threads had two Beta headers | "Thread list" and "Tool calls in chat" |
| 5.1.1(v) | Without a computer Account said to pair one first to delete an account | Delete account is always on the page. It deletes through the computer when that works, and opens `trygoat.ai/account/delete/` otherwise. If the page cannot open, its address is shown |
| 5.1.2(i) | A note on the pairing page | A sheet with Agree and Not now before the first message or file, with the provider, the computer and the Privacy Policy |
| 5.1.2(i) | The live voice notice said "the voice provider" | It names the provider the call uses, and the one it can fall back to |
| 1.2 | No way to report a reply | Report a problem on AI replies in bot chats and threads and in the Media Studio viewer opens a form that goes to GOAT. Settings, About opens a mail |
| 2.1(a) | Six Google apps said "Not available yet" | They are not listed. One that was connected stays, so the person can sign out |
| Pairing | A pairing page without an intent replaced the saved computer, and without dependents it did not ask | It adds a computer. Replacing needs `change-hub` |

## Decisions

- **Consent is recorded per computer and provider company.** An agreement that names Anthropic does not cover OpenAI. While a computer has not
  named its provider, the sheet says so, and that agreement counts only while the provider stays unknown.
- **Who is named.** The driver of the picked model, then its account, then the thread's driver. The first one with a name decides, so OpenCode in a Claude thread is OpenCode. A
  message to another bot names that bot's provider. A picture with Automatic names every provider that may get it, and needs an agreement with each. `ThreadAIProvider`
  reads the provider of a thread for Inbox answers, routines, the voice notice and notification replies.
- **One gate, `AIDataConsentGate`.** Send paths ask it, and `SecretTextWarning` shows the sheet, because every composer and question card already uses it. It
  covers threads, side chats, plans, rewinds, question answers, cards, bot chats, New task, Inbox answers, Media Studio with its masks, bot pictures and scheduled tasks. Files that upload as soon as they are
  attached ask at that moment.
- **The app turns the gate on in `GoatMobileiOSApp.init`.** Screens that tests and previews build on their own send at once, like `LiveVoiceConsentStore` before. A test
  checks that the line is there.
- **A notification cannot ask.** Its reply goes out only when the provider of its thread is known and agreed to. The follow-up notification says so otherwise.
- **Taking it back.** Settings, About shows "Stop sharing with AI providers" once there is an agreement. It also clears the voice notices.
- **The voice notice is asked again once**, because the earlier one did not name the provider. A notice that cannot name who hears the call offers Try again and
  accepts nothing. It also names the AI provider of the chat.
- **Reports about AI output go to `POST https://auth.trygoat.ai/v1/reports`** (goat-cloud, `apps/goat-cloud/src/reports.ts`). They carry the reason, an optional note, the provider, the
  app version and the language. The server refuses other fields, so the reply is never sent, and the form says so. A retry keeps its `clientReportId` and does not count twice.
- **Mail is the fallback**, to `jun@lidgeai.com` (`ProblemReport.address`), the address on `trygoat.ai/support`. A mail quotes up to 500 characters of the reply with keys replaced by
  their names, and the person reads it before sending. Without a mail app the text can be copied.
- **`googleDisconnectPurgeConfirmationUIImplemented` stays false.** Only the list changed.
- **New words are in `AppStoreComplianceL10n.swift`** in all nine languages. `Localizable.xcstrings` was not touched. Its entries for the removed texts are unused now.

## Proof

- Red on the base: the five tests of `Build33StoreBlockersTests` all failed (billing and beta words, report actions, Google apps, the default intent, the + button).
  `Build33StoreConsentTests` covers types that did not exist on the base, so it could not run there.
- `swift build --build-tests`: 0 warnings. `swift test` without the three hanging link tests of `Build26NewTaskListInboxTests`: 7,095 XCTest tests, 94 skipped,
  and 904 Swift Testing tests. One failure in the last full run, `Build22NewTaskAndAttachmentsTests.testAShareOpenedWithoutAProjectGetsOneOnTheNextLaunch`. It reads
  a folder while a background queue still deletes from it, in code this lane does not touch. It passed in the full run before and in 9 of 10 repeats.
- The library builds for the iOS device SDK with 0 warnings, and `GoatMobileiOSApp.swift` type-checks against it.
- `node scripts/check-native-mobile-ratchets.ts --ios` and `node scripts/check-discipline.ts`: 0 findings.

## Open

- **Notes, Start work** (`Features/Notes/NotesDetailAndFlowModels.swift:642`) sends a note to an agent without the question. The Notes files belong to another lane. It needs
  `AIDataConsentGate.shared.confirm` before `startWorkFromNote` and an `AIDataConsentPrompt` on its sheet.
- Dictation uploads speech to the computer for transcription without the question.
- Voice consent is per computer. A computer that switches its voice provider later does not ask again.
- Figma and Apple Apps would still say "Not available yet" on a computer that sends a reason for them. The current host sends none.
- `PrivacyInfo.xcprivacy` and the App Store privacy answers have to cover the report's note, provider and version. Those files belong to another lane.
- A plan card asks in its feed row. If the row is recycled while the sheet is open, the sheet closes as Not now and the draft stays.

NOT RUN: Simulator, a real iPhone, screenshots, VoiceOver, TestFlight and a PR, as the lane brief asks.
