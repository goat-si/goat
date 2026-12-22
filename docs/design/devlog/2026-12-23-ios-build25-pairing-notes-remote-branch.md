# iOS Build 25, lane I8: pairing, removed phones, Notes entry, branching on another machine

Base: `03779827608`. Findings from Audit 2524: DM-01, PL-01, PL-02, PL-04, and the pairing half of AP-08. Also the phone
side of #7061 (`e90f030138`).

## What changed

- **DM-01.** Open Notes in the Library and Start work on a note show only for a computer that answered a call of its own
  Notes service. GOAT 2 hosts have none, so both stay hidden. A typed `goat2://notes` link says that the computer has no
  Notes. The old notes folder a host can list does not count as a service.
- **PL-01.** A failed pairing shows a reason and a next step in all nine languages. The transport's text goes to the log
  only. An expired code, a relay this build does not allow and an invite from a newer format each have their own sentence.
  The addresses in the invite decide between the Local Network, Tailscale and general advice, and the Local Network
  one has the Open Settings button. The host's own no (declined, expired, full) shows as a refusal.
- **PL-02.** A close with 4401 and the reason `unlisted` clears that computer's threads, drafts, unsent messages, terminals,
  files, saved artifacts and saved first screen, with the same steps as removing it by hand. The pairing row stays and says why. Any other
  4401 (a restart, `unregistered`) deletes nothing. Pairing again waits for a purge that still runs.
- **PL-04.** Address, Code and Connect are gone, with the code behind them. A scanned or pasted GOAT 1 link gets an
  explanation.
- **AP-08.** The pairing page has a card to turn on notifications. It shows while iOS has not been asked, points to iOS
  Settings after a no, and is absent once alerts are on.
- **#7061.** `rewind_branch`, `switch_branch` and `checkpoint_restore` go to another machine only when the connected host's
  `host_status` says `remoteConversationBranching: true`. A restore must be a dry run, and a rewind that restores files must
  name its plan. `checkpoint_redo` never leaves for another machine.

## Decisions

- The generated `FfiRemoteCommandGateFlags` gains a field in #7061, and Swift cannot test for one symbol. The bridge sets the
  fields one by one and reads the new one through a protocol with a default, so one source builds against both cores. With
  the older core the branch frames stay closed, because that core refuses them.
- `methodSupportsRemoteMachine(_:)` answers for the build, as the thread screen asks it beside the host's flag. Sending uses
  the overload that takes the flags of the host that carries the frame.
- The branch frames open on the first status that says so. The other gates still wait for a complete status.
- No host flag for Notes exists, so none was invented. When a Notes service lands, the host should announce it, because
  nothing else opens the entry before a first call.

## For the Build 25 integrator

1. The saved bot roster of a revoked computer still shows. `BotRosterDiskCache.removeMachine(_:)` comes from lane I6. When
   both lanes are merged, add this line under `await clearCachedArtifacts(machineID: id)` in
   `Core/Transport/LiveGoatCoreClient+RevokedMachineData.swift` and in `removeMachine` of
   `Core/RPC/LiveGoatCoreClient+MachinesAndPairing.swift`:

   ```swift
   BotRosterDiskCache.shared.removeMachine(id)
   ```

2. The core from `origin/goat2` at `e0a494577d` adds a frame kind. `mapFfiKind` in
   `Core/RPC/LiveGoatCoreClientFrames+HostFrames.swift` needs `case .clientPong` with that core, and cannot have it before.

## Review

Round 1 (Sonnet 5.6, high) found three P1s, all fixed: the shipping services never got the notification center, so the card
never showed. The purge left saved artifacts. Expired, newer and disallowed-relay invites all read as damaged. Each has a
test now. Removing a computer by hand also deletes its saved artifacts.

Round 2, on `35ee8c5309`, confirmed those fixes and found one more P1: an expired, newer or disallowed-relay invite opened with
the iOS Camera still said only "Invalid pairing link", in English. It now gives the same reasons as a scan, with a test. That
last fix has had no review of its own, since two rounds is the limit.

## Verification

- The new suite on the base's sources, with the new names standing for the old behaviour: 12 of its first 15 tests fail. The
  3 that pass guard behaviour that must stay.
- `swift build --build-tests`: no warnings. `swift test`: 5162 XCTests (85 skipped) and 867 Swift Testing tests, 0 failures.
- `GOAT2Native` Debug for the simulator builds with the core from before #7061.
- Linked on macOS with the real core of `origin/goat2` at `e0a494577d`, which has #7061: the routing, branching and lane suites
  pass, and the core reports the branching flag.
- Headless renders of the pairing page in Light and Dark, English and Korean.
- The routing, branching and lane suites pass 53 of 53 on `d94306a206` with each real core, the one from before #7061 and the
  one of `origin/goat2` at `e0a494577d` (with the `.clientPong` line above added to the test copy).
- `check-discipline`: 0 findings. `check:ratchets` passes, with 0 Swift files over 800 lines.
- NOT RUN: the app on a simulator or a phone. The simulator check is a build only.
- NOT RUN: a branch, switch or restore between two real machines, and a removal by a real host. Tests cover both.
- NOT RUN: the iOS build and the full `swift test` with the core that has #7061.
