# iOS Build 33 lane 4: demo mode for a phone without a computer

## Goal

A person who opens the app without a paired computer, such as an App Store reviewer (Guideline 2.1), can look around the whole
app with sample data and leave it again without a trace. The first launch also says what GOAT2 needs and where to get it
(AUDIT-PreLaunch-1 P1-4).

Status: written, walked through on the Simulator and reviewed twice. The results and what is open are below.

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
- **Limits.** Large sheets, such as the machine list, cover the pill. The legal page loads from the web, also in the demo.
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

Reviews, all read-only (Opus 5.6, high): round 1 on e40d2d4442 found 2 P1, 5 P2 and 3 P3. Round 2 on d0f33e5139 found 1 P1, 1 P2 and 5 P3.
The last round on b5c498670a passed (0 P0, 0 P1) with 4 P2 and 1 P3, controls inside allowed pages that failed, did nothing or opened empty. They are fixed
after it: the Microphone page with its Live Voice keys, Run now on a routine, the model picker in bot chat, two rows of About, and dictation.
One P3 stays: a session left open by a build of e40d2d4442 cannot be restored. Only test devices ran that build.

Simulator (GOAT Dev iPhone, iOS 26.0, Debug build, Light, English), started with `-goat-preview-unpaired`, which gives the real shell a preview client without
computers:

- First screen and pairing page: the sentence about what GOAT2 needs, "Get GOAT for your computer" and "Explore demo".
- In the demo: the four tabs, a thread with work log and code, a message and its reply in a thread and in bot chat, an approval, a decision, the model picker, the
  machine list, Library files, memory and artifacts, Settings, Appearance.
- Both ways out end on the pairing page.
- Appearance set to Dark in the demo and messages sent: after the way out the app was Light again, the preferences file was empty as before, and no file of the app held
  text of the demo. The same after a restart. The file reaches the disk a few seconds late.
- The app ended during the demo: the next launch removed the session folder and put the storage back.

The walk found what the reviews and tests had missed, all fixed: the pill over the navigation bar, the voice call and private key offers, a history button without
a page, the setup steps marked as done, a thread that did not show its reply, and a pill whose element reached under the Dynamic Island.
