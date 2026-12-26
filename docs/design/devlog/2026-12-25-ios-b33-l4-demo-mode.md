# iOS Build 33 lane 4: demo mode for a phone without a computer

## Goal

A person who opens the app without a paired computer, such as an App Store reviewer (Guideline 2.1), can look around the whole
app with sample data and leave it again without a trace. The first launch also says what GOAT2 needs and where to get it
(AUDIT-PreLaunch-1 P1-4).

Status: done at 71963aa965. Later commits on the branch change only this file. The results and what was not run are below.

## Baseline & Audit Evidence

- Baseline 009d00126f (Build 32 branch).
- Read in the code: without a computer the four tabs show empty states that lead only to pairing. The only demo was the launch argument
  `-goat-preview-demo`, which exists in Debug builds only.
- The preview client is part of Release builds, but its samples hold internal text (a signing team, keychain work, machine names). It
  answers no message in a thread, and its bot chat starts with a message that failed to send.
- The real screens save to `UserDefaults` and to five places below Application Support (`DemoModeStorageGuard.guardedPaths`).

## Decisions

- **Same shell, other client.** The demo is `GoatAppRootView` over `PreviewGoatCoreClient` with samples of its own
  (`DemoModeFixtures`). The preview for tests and design renders is unchanged, because `demoMode` is nil there.
- **Honest.** A bar on top always says that this is a demo. Each message gets one finished reply that calls itself a sample.
  What would claim more is not offered: voice calls, dictation, private keys, the setup
  checklist with its "Done" marks, new tasks, new bots, running or editing
  a routine, resetting a bot and the bots' model picker. The Microphone and Notifications pages are closed, because their permissions would outlast the demo.
- **A list of allowed pages** (`DemoModePages`). The preview client also fills pull requests, terminals, files, boards and side chats, with internal
  names. Pages that are not on the list are unregistered, and buttons ask the navigator before they show.
- **The way out has a step of its own.** Screens save drafts while they close. So the demo's shell goes first, then the shared stores
  stop writing, then the storage is put back, then the stores read it again, and only then the real shell is built. If putting it back
  fails, the app shows Retry and does not go on with the demo's storage. All windows wait for the same run.
- **The app can be ended during the demo.** The copy of the storage stays on disk until it was put back, and the next launch does that before
  the first screen. Without a copy the demo does not start.
- **The conversation database is left out.** The real client keeps it open. The demo's bot chat has an outbox of its own, in memory.
- **The pill stands above the page.** A safe area inset looked right in the code, but the bar of a navigation stack ignores it: Back, the account and
  search were under the pill. Only the Simulator showed it.
- **Limits.** Large sheets, such as the machine list, cover the pill. The legal page loads from the web, also in the demo. After an answer inside a
  thread, Inbox and the thread list show the old state until the workspace loads again. One text in Notes still says "selected hub", because its
  key is in the catalog of another lane.
- **No pairing with sample data.** The preview client would accept any link. Every way to the pairing form, and every link from outside, ends the
  demo and opens the real page.
- **Texts in a table of the lane** (`DemoModeText`, nine languages), because another lane owns `Localizable.xcstrings` in this build.
- **"Computer" for "hub"** in the empty states of Threads, New task and Notes. Three older tests asserted the old words and were changed on the
  coordinator's request.
- Live view of a browser or device has no sample in Release, so its buttons stay hidden. `LiveSurfaceDestinations` is unchanged.
- The Google apps stay closed: `googleDisconnectPurgeConfirmationUIImplemented` is false.

## For the integrator

- Keys for the catalog, if the table moves there: the cases of `DemoModeText`.
- Without these uses now: `adaptive_connect_hub_title`, `adaptive_connect_hub_detail`, `source:Connect your hub`,
  `source:Connect your hub before creating a task.`

## Verification Proofs

Final code: 71963aa965.

- macOS: swift build --build-tests exit 0 without warnings. swift test: 7,103 XCTest, 94 skipped, 0 failures, and 904 Swift Testing tests, 0 failures. The
  three link tests of Build26NewTaskListInboxTests that wait for a mouse-up are left out.
- iOS Simulator builds: GOAT2NativeDev in Debug and GOAT2ProductionCutover in Release, both without warnings. The Release app contains the demo and neither
  of the launch arguments -goat-preview-demo and -goat-preview-unpaired.
- Native ratchets pass, discipline has 0 findings.
- Review (Opus 5.6, high, read-only): 0 findings.
- Simulator, GOAT Dev iPhone, iOS 27.0: entering the demo, bot chat, a thread, all three requests in the inbox, editing an artifact, Settings and leaving by the
  pill. More than 10 seconds later the preferences had no keys, the only file was an empty drafts file, and no text of the demo was found.

At 6ae271a989, three small commits earlier: a walk of 12 steps passed. It includes leaving by Settings, and ending the app during the demo and starting it again.
DemoModeControllerTests passed on the Simulator, 17 of 17.

Two tests were shown to fail with the old code: the pill over the navigation bar (0 instead of at least 44 points) and the bots' message box (12 instead of 56).

What the rounds found, all fixed unless it says otherwise:

| Round | Result |
|---|---|
| Review e40d2d4442 | 2 P1, 5 P2, 3 P3: internal samples in most pages, and a failed restore that could overwrite real data |
| Review d0f33e5139 | 1 P1, 1 P2, 5 P3: board, file search and side chat with internal samples |
| Simulator walk from 330bf32ba9 on | the pill over the navigation bar, voice call and private key offers, a history button without a page, setup steps marked as done, a thread without its reply |
| Review b5c498670a | 0 P1, 4 P2, 1 P3: controls inside allowed pages that failed or did nothing |
| Review 445c143188 | 1 P1, 1 P2: the bots' message box collapsed, because its layout needs four parts and had three |
| Review and walk 6ae271a989 | 0 findings in the review. The walk: artifact actions with an error, labels of answered threads, a real permission prompt |

One P3 stays: a session left open by a build of e40d2d4442 cannot be restored. Only test devices ran that build.

One test failed once in a full run under load and passed 3 of 3 alone: Build22NewTaskAndAttachmentsTests.testAShareOpenedWithoutAProjectGetsOneOnTheNextLaunch. Two
objects with separate queues use one folder there, so its last line can read before the other one has deleted. It is unchanged.

NOT RUN: a physical iPhone, iPad, VoiceOver, languages other than English on screen, running with the network off, the download link, the pickers for
photos and files, and Keychain contents (the demo has no code that uses the Keychain for its data, by reading only).
