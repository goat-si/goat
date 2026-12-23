# iOS Build 27: Browser, Computer and Phone Use, filter chips, closing terminals

Lane `iOS-B27-UseUXChipsAndTerminalClose`, branch `goat2_ios_b27_use_chips_terminal`, class C3.

## Base

- `BASE_SHA` is `deb863258be9694b0c5e1954138bb1e6aa097773`. The feature commits are `BASE_SHA..HEAD`.
- It merges Build 26 I3 `5cf0e57f32942ced0a4552e3d4846b1f47daecb9`, I5 `4157e15ea25ba62cd9a55fa81b973308fcb7e32c` and X1 `9bac963bbe`.
  X1 is an addition to the brief: `LiveVoiceV2SessionController+Calls.swift` (P3-A5) exists only there.
- `Localizable.xcstrings` was merged key by key and no key was lost.

## Decisions

### Browser, Computer and Phone Use

- A float card exists only for an open tab. The card without a tab and the trigger from past browser work are gone.
- The live picture is asked for before an empty tab list is believed, so a headless or relayed browser shows its page.
- `LiveBrowserTabList` keeps the tabs per thread. The marker at the end of a refresh drops the tabs the computer did not name. A lag or
  a reset starts the list again.
- An owner the computer cannot name is `unknown`. It is never shown as a person, and its tab stays only while it is on screen.
- A tab closed on the phone stays closed until the computer has listed the thread without it.
- Stop shows only with something live and a running agent step. A finished run and an emergency stop have separate texts, and only the
  emergency stop offers to resume.
- Close tab is in the tabs menu from the first tab on, and on the float card with a 44 pt touch area. The card keeps its width before its
  picture arrives.
- The device list is read again every 5 seconds while the screen is open and right after a stream error. Remove from thread is hidden when
  the host answers 404.

### Chips

- `WorkspaceChipStyle` draws glass or fill on the 34 pt pill and then adds the clear 44 pt touch area. iOS 26 stretches glass on the label
  of a Menu over the whole touch area, which made All projects taller than its neighbours.
- Threads, Pull requests, Terminals, Artifacts and Issues use it. The Inbox can take the same style at integration.
- The order of the chips on the Threads list is unchanged. The Terminals chip stays in place and shows no number for none.

### Closing terminals

- A terminal closes from its row, a swipe, a long press, its own screen, or together with every ended one. A starting, running or
  reconnecting terminal asks first. An ended one closes at once.
- The row and the number go before the computer answers and come back with a reason when it refuses.
- `LiveTerminalSessionStore` counts closes. A list that was requested before a close cannot bring that terminal back, and a later list can
  bring a new terminal with the same ID.
- After a close the screen opens the previous live terminal of the same thread on the same computer, or goes back. The former test expected
  a terminal of another thread and was changed.
- The terminal screen tells the Threads list which terminal it closed, so the list does not wait for the network.

### Parity

- P3-A4: Unarchive and Delete work for an archived thread of a relayed computer whose host has `remoteDeleteArchive`.
- P3-A5: a call uses the voice service the person chose. The fixed order applies only when nothing was chosen.

## Verification

Run on a Mac with Xcode 27.0, Swift package tests on macOS and the app on an iOS 26.0 simulator.

- swift build --build-tests from an empty build folder: exit 0, 0 warnings.
- swift test: 5522 XCTest tests with 87 skipped and 0 failures, and 871 Swift Testing tests passed. The base had 5432 with 87 skipped and 0 failures.
- GOAT2Native Debug for the simulator: BUILD SUCCEEDED.
- check-ratchets, check-native-mobile-ratchets and check-discipline: exit 0. The largest changed production file has 799 lines.
- The former expectations changed on purpose are in `S13aRemoteBrowserFloatTests`, `S13aLiveBrowserFloatFeederTests`,
  `S13aRemoteBrowserSurfaceTests`, `Wave11ARemoteBrowserTests`, `Wave11BDevicePreviewTests` (file count), `Build22ThreadDetailWiringTests` and
  `TerminalViewModelTests`.
- Failing first: all 9 tests of `Build27UseUXTests` ran on the base code and failed (13 assertions). In `Build27TerminalCloseTests` and
  `Build27UseControlsTests` the tests for a second try after a restart, the signal from the terminal screen and its effect on the list, a
  refused close behind a hub, a reused terminal ID and a late device list were seen failing before their fixes. The other Build 27 tests use
  new types, do not compile on the base and have no failing run.
- No automated test catches a chip whose glass covers the 44 pt touch area. The simulator measurement below is the evidence.
- Seen in the simulator with preview data, in Korean: the chips measure 102 px at 3x (34 pt) for Button and Menu in Light and Dark, closing with a
  question, the number leaving the Terminals chip, the swipe, the terminal header, the float cards, the browser and device menus, the pull
  request filters and the artifact filters.

NOT RUN: a real paired computer, a relayed or headless browser, and a host that answers 404 for Remove from thread. Tests with fake hosts cover them.
NOT RUN: an iOS 18 simulator. The build Mac only has the iOS 26.0 runtime.
NOT RUN: Phone Use. The build Mac is not a device host of this thread, so a throw-away XCUITest drove the app.

## Independent review

Round 1 on `fc5c3b4a01` by claude-opus-5-6 at high effort: PASS, 0 P0/P1, 1 P2, 6 P3.

- Fixed: P2, a close refused by one hub was checked on another hub of the same computer and could be reported as done. P3, a list requested
  before a close removed a new terminal with the same ID. P3, a device list requested before a removal brought the device back. P3, no test
  loaded a late terminal roster. P3, two English VoiceOver labels of the live picture. P3, this entry was wrong about the failing runs.
- Open, P3: behind a hub the phone is not told that agent control was resumed, so the stopped notice stays until the live view is opened again.
- Open, P3: some texts of the device screen outside the menu are still English, as in Build 26.
- Remove from thread stays hidden with today's host, which has no `/api/device/close`. The app shows it when a GET on that path answers 405.
