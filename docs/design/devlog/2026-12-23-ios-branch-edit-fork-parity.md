# iOS: Edit, Fork and < 1 / 2 > on a user message

## Goal

A user message in the native iOS app offers what the web offers since #6159: Copy, Fork and Edit in one row, the
branch switcher under it, and the banner after a rewind. The controls appear whenever the host says it serves them, even
when it says so late. An edit can put the files back too, on hosts that allow it from a phone.

## Baseline & Audit Evidence

Baseline `40fefe7343` (iOS Build 23). Read from code at that commit.

- `ThreadDetailViewModel+Branches.swift` took one `host_status` answer and closed the subscription. A first answer without
  the flag, or no attached socket, left Edit and the switcher hidden until the connection phase changed.
- `ThreadBranchProjection.swift` already kept a turn accepted with mode `steer` and `startsRun` editable. Two other
  cases were wrong. A steer the running turn did not take, which then started its own turn, stayed uneditable. An echoed
  `promoted_queued_to_steer` counted as editable.
- The host refuses `restoreCheckpointTurn` without `expectedPlanHash`
  (`crates/goat2-host-ports/src/checkpoint_restore.rs:252-266`). The hash comes from a `checkpoint_restore` dry run, which
  `crates/goat2-host-ws/src/ws/phone_policy.rs:796-798` does not admit from phones.
- A refused restore answers without `branchSwitched`. The old parser would have read that as a successful rewind.

## Decisions

- Fork starts after the run before the message on the active branch, and the prompt becomes the new thread's draft (web
  `userMessageFork.ts`). A tap forks in the same folder. A long press also offers a new worktree. When the page starts at
  the message, a tap loads earlier messages first.
- The thread screen stays subscribed to `host_status` while it is open, and asks again when there was no socket to ask on.
- How an input was delivered decides whether it is a steer. The mode it was accepted with does not.
- A thread of the paired host follows `conversationBranching`. A thread the host relays follows
  `remoteConversationBranching`, and also needs the shared routing table to allow `machine` on both branch frames. The table
  refuses it at this baseline, so relayed controls stay hidden until the host and FFI change lands.
- The restore switch shows when the host sends `remoteConversationBranching` and `checkpointRestorePlan` and a ready
  checkpoint exists for the parent run. It starts off. Turning it on asks for the plan and lists what changes, and only
  that plan's hash is sent. A refused or stale plan keeps the typed text.

## Proofs

- Observed at `c5ba972fe0` on a Mac with Xcode, from `apps/mobile-ios`:
  - `swift build --build-tests -j 4 -Xswiftc -warnings-as-errors`: exit 0, no warnings.
  - `swift test --skip-build --filter 'Build24ConversationBranchingTests|Build22ThreadDetailWiringTests|Build21CreditsRecoveryGroupsRpcsTests|Build23CapabilityMentionTests|Build22LiveFeedMediaGenToolsTests'`:
    99 tests, 0 failures, 0 skipped. 25 of them are new.
  - `swift test --skip-build`: XCTest 4909 tests, 84 skipped, 0 failures. Swift Testing 867 passed.
- Red checks at `1d921b0889`. Putting back each old behavior on its own failed its test: steers that started their own turn,
  echoes of promoted steers, stopping at the first `host_status` answer, and reading a refused restore as success. The tests for
  Fork, the restore switch and relayed threads cover new code and have no red run.
- `node scripts/check-discipline.ts 40fefe7343 HEAD`: 0 findings. `node scripts/check-native-mobile-ratchets.ts`: iOS file
  size passes, and the largest file changed here has 605 lines.
- Independent review (Sonnet 5.6, high). Round 1 on `1d921b0889` and round 2 on `cd3790697b` both passed with no P0, P1 or P2.
  Round 1 had five P3 notes, answered in `cd3790697b`. Round 2 had two, answered in `c5ba972fe0`, which was not reviewed again.

## Open

- The host and FFI change has to admit phone `RewindBranch` and `SwitchBranch` with `machine`, `restoreCheckpointTurn`, and
  `checkpoint_restore` dry runs (with `machine` for relayed threads). It also has to update the shared routing table and
  the Swift fallback table in `MobileWireRoutingBridge.swift`.
- A phone cannot undo a file restore. The desktop app can.
- Attachments of a forked prompt are not copied into the draft, as on the web.
- NOT RUN: simulator or device check of the new footer and sheet, light and dark screenshots.
- NOT RUN: a live host that advertises `remoteConversationBranching`. None exists yet.
