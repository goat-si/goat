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
  accepts nothing. It also names the AI provider of the chat, and Start records that agreement too. A call to, or a call that moves to, a chat whose provider was not
  agreed to shows the notice again.
- **An agreement is kept under the provider's company, or under the driver when the company is not known.** Labels and account names are only shown. Agents of the registry are told apart by their own id.
- **Reports about AI output go to `POST https://auth.trygoat.ai/v1/reports`** (goat-cloud, `apps/goat-cloud/src/reports.ts`). They carry the reason, an optional note, the provider, the
  app version and the language. The server refuses other fields, so the reply is never sent, and the form says so. A retry keeps its `clientReportId` and does not count twice.
- **Mail is the fallback**, to `jun@lidgeai.com` (`ProblemReport.address`), the address on `trygoat.ai/support`. A mail quotes up to 500 characters of the reply with keys replaced by
  their names, and the person reads it before sending. Without a mail app the text can be copied.
- **`googleDisconnectPurgeConfirmationUIImplemented` stays false.** Only the list changed.
- **New words are in `AppStoreComplianceL10n.swift`** in all nine languages. `Localizable.xcstrings` was not touched. Its entries for the removed texts are unused now.

## Proof

- Red on the base: the five tests of `Build33StoreBlockersTests` all failed (billing and beta words, report actions, Google apps, the default intent, the + button).
  The consent and report tests cover types that did not exist on the base, so they could not run there.
- Independent review, Opus 5.6 high. Round 1 at `1b34e0a3f72`: 4 P1 (bot pictures, scheduled tasks, messages to another bot, naming of providers the list does not know), all fixed
  with a test each. Round 2 at `23e5409931e`: 1 P1 (a live call sent words to a chat provider nobody agreed to), fixed with a test. Round 3 at
  `137050c6374`: PASS, 0 P0 and 0 P1. Its voice findings are fixed after it: no microphone for a phone that was locked during the check, the old session ends before a move is checked, and
  a provider set up during a call is named first.
- At `e76236b7bff`: `swift build --build-tests` with 0 warnings, and the library builds for the iOS device SDK with 0 warnings. `swift test` without the three hanging link tests of
  `Build26NewTaskListInboxTests`: 7,083 XCTest tests, 94 skipped, 0 failures. Of 904 Swift Testing tests one failed in that run,
  `SettingsProviderDraftRaceTests.olderResponsePreservesNewInteractionDraft`, which waits two seconds for a stream and ran at a load average of 201. All 904 passed in three reruns.
- `POST /v1/reports` was checked with an invalid category (400 `invalid_category`). No real report was sent to production.
- `node scripts/check-native-mobile-ratchets.ts --ios` and `node scripts/check-discipline.ts`: 0 findings.

## Open

- **Notes, Start work** (`Features/Notes/NotesDetailAndFlowModels.swift:642`) sends a note to an agent without the question. The Notes files belong to another lane. It needs
  `AIDataConsentGate.shared.confirm` before `startWorkFromNote` and an `AIDataConsentPrompt` on its sheet.
- Dictation uploads speech to the computer for transcription without the question.
- Voice consent is per computer. A computer that switches its voice provider later does not ask again.
- Figma and Apple Apps would still say "Not available yet" on a computer that sends a reason for them. The current host sends none.
- `PrivacyInfo.xcprivacy` and the App Store privacy answers have to cover the report's note, provider and version. Those files belong to another lane.
- Messages that already wait in the outbox when the person takes the agreement back are still sent, and the row in About says so. Holding them needs a check in
  `LiveGoatCoreClient+OutboxRetry.swift`, which another lane owns.
- A bot's purpose and instructions are saved on the computer without the question. They reach the provider when the bot answers.
- A plan card asks in its feed row. If the row is recycled while the sheet is open, the sheet closes as Not now and the draft stays.

NOT RUN: Simulator, a real iPhone, screenshots, VoiceOver, TestFlight and a PR, as the lane brief asks.
