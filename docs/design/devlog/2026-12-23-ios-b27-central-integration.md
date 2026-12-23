# iOS Build 27: central integration

Date: 2026-12-23

## Goal

One branch with everything of Build 27, ready for the release build: `pr/ios-native-tf27-build27`, stacked on the shipped Build 26 head
`758655c980`. No pull request and no TestFlight upload yet.

## Merged

The commits were picked one by one, in this order, and keep their messages and their original SHA.

| Source | Range | Commits here |
|---|---|---|
| `goat2_ios_b27_feed_send_blank_goal` | `59f6fc1705..daaea74cac` | `76d1a70388..24cc32571a` |
| P3-B1 patch (SHA-256 `b6ba184847e05d7473e4c365c6dc0c487f39f5c3044e9435dbd25138d8d2a630`) | | `5cdc4b1caf` |
| `goat2_ios_b27_use_chips_terminal` | `deb863258b..e739a65549` | `76d2d87868`, `61fa8b0de2` |
| `goat2_ios_b27_inbox_and_bot_raw` | `c0f9b6ac45..b85b7be3c6` | `390b8dafc5..3be8458264` |
| `goat2_ios_b27_feed_send_blank_goal`, later commits | `daaea74cac..c16fa21cc7` | `51ee867ce5..018af4aa0f` |

- `Localizable.xcstrings` was merged per key and per language with three versions: 1,740 keys of Build 26 and 41, 112 and 15 new ones make
  1,908, all in nine languages. No key is lost and no two sides changed the same text.
- `ThreadDetailViewModel+Actions.swift`: the lane's one bubble per message and the secret handling of #7100 both stay.
- `InboxRowBodies.swift` and `InboxViewModel.swift`: every answer names the request on screen, and the check for keys in an answer (#7100) runs
  before it. The Inbox still takes no secret value, so the lane's change to that form was dropped with the form.
- `discardOwnedData` keeps both new lines: the starts of Work locally and the unsaved file texts of a removed computer.

## Wired here

- **One chip.** The Inbox kind chips use `WorkspaceChipStyle`. Terminals, Artifacts and Issues had its opaque form and now use the glass one, so
  all six screens look the same.
- **Bots search** (owner request during integration). A button left of the plus opens the field. Cancel, the clear button, opening a chat on
  a phone, and a roster that can no longer be searched close it. On Threads the clear button keeps the field open. Here it closes it, as
  the request asked.
- **Two links** that failed in the Build 26 run with the Rust core: a note in a folder, and a thread link with an unusable computer name.
  `GoatDeepLink.urlForCoreCheck` prepares them. Rust still refuses path climbing and control characters. No Rust change.
- The Build 25 voice tests say that their device has no WebRTC. On iOS the app has it.
- Build number 27.

## Found here

- **A private key could go out twice.** The feed lane counts a message as sent when its answer got lost but the thread has it. The key chip
  stayed in the composer then. It now leaves with the message, also after a timeout, and answers a request the agent opened meanwhile.
- **Seven tests of #7100 recorded nothing** after the merge, because messages now leave through a call that carries a request ID. Their fake
  client has that call now. No expectation changed.

## Review

Plan audit by `gpt-6.1-terra`: two blockers. Both compared the lane's tree with Build 26 and not the merge, which has every guard of #7100.

Independent review by `anthropic/claude-opus-5-6` at high effort, reading only.

| Round | Head | Result |
|---|---|---|
| 1 | `a27efbb9b3` | PASS, 0 P0, 0 P1, 1 P2, 3 P3. All four fixed in `ef0b72d950`, each with a test that failed before |
| 2 | `018af4aa0f` | PASS, 0 P0, 0 P1, 0 P2, 1 P3, fixed in `9dedcfc30b` |

Round 1 covered the lane commits nobody had reviewed (`29a38010ad`, `e739a65549`, `a6b5dd69ef`), the P3-B1 patch and the text catalog. Round 2
covered the three later commits of the feed lane. `9dedcfc30b` came after round 2 and was not reviewed. It changes one line that clears a wrong note.

## Verification

On `9dedcfc30b`. Later commits change this file only.

| Check | Result |
|---|---|
| `scripts/disk-preflight.sh` | ok |
| `swift build --build-tests -Xswiftc -warnings-as-errors` from an empty build folder | exit 0, 0 warnings |
| `swift test`, twice in a row | both: 6,166 XCTest, 87 skipped, 0 failures, and 871 Swift Testing tests passed |
| Same on Build 26 (`758655c980`) on this Mac | 5,999 XCTest, 87 skipped, 0 failures, and 871 passed |
| `GOAT2Native` and `GOAT2NativeWidgets`, Debug, simulator | BUILD SUCCEEDED, 0 warnings, build number 27 |
| Seven suites on an iOS 26.0 simulator, with the two that only run there | 95 tests, 0 failures |
| `check-ratchets`, `check-native-mobile-ratchets --ios` | exit 0, 0 / 0. The longest changed Swift source has 799 lines |
| `check-discipline 758655c980 HEAD` | 0 findings |
| `Package.swift` | unchanged |

Seen on the simulator with demo data, in Korean and Light, at 402 pt: the Bots header with the whole computer name and two 44 pt buttons, the search
opened, without results and cancelled, the Inbox chips beside the computer chip, and the Threads controls in their former order. A test
measures the Bots header at 393 pt.

NOT RUN: a physical phone, a paired computer, Dark mode, and a Release build.
NOT RUN: the app with the Rust core linked. The two link fixes are tested up to the text handed to Rust.
NOT RUN: CI. There is no pull request yet.

## Open gaps

- P3: the shadow of the glass chips is cut off at the edges of the strip on Threads. Build 26 has the same code.
- P3: a thread page built by the Rust core leaves out the line about skipped Codex hooks. Known since Build 26.
- The open points of each lane are in `2026-12-23-ios-b27-feed-send-blank-goal.md`, `2026-12-23-ios-b27-use-chips-terminal.md` and
  `2026-12-23-ios-b27-inbox-and-bot-raw.md`.
- Next: the release build with the real Rust core, the start check, TestFlight 1.0.0 (27) and the pull request.
