# iOS Build 22 integration

## Goal

One branch with every completed Build 22 slice of the native iOS app on the current goat2, wired so
each feature is reachable, and ready for the Rust client framework rebuild and TestFlight.

## Baseline & Audit Evidence

- Base: 16bcaf1156354c4030140b9b75c381f1b7f30711 (goat2), 2026-12-22.
- Observed: seven slices start from 68bc2755d9, the Build 21 branch tip. Its `apps/mobile-ios` tree is
  identical to the squash 8f169bb295 already on goat2.
- Observed: the full macOS suite fails on the base too, 73 distinct tests (84 assertion failures in
  4101 XCTest tests, 9 issues in 866 Swift Testing tests). Hosted Native iOS run 50967060175 on goat2
  fails as well, with 88 assertion failures.

## Decisions

- 68bc2755d9 is merged with the `ours` strategy first. This records it as already landed, so the
  slices merge against it and Build 21 changes do not conflict with their own squash.
- A completed command, edit or search is recorded as failed, declined or stopped when the host says
  so. An ended item whose status is still open counts as completed, so no row works forever.
- A reply hidden by Zen joins the feed first, and the feed scrolls to it one frame later.
- Cached inline text is keyed by its `Font`. The font's description names neither size nor weight, so
  two sizes of the same words shared one entry.
- Issue and pull request watch numbers also print without thousands separators. This is the same
  defect as the reported run numbers.
- The terminal tests of the board slice moved to their own file, which keeps both under 800 lines.

## Active Branches/SHAs

| Branch (origin) | Scope | Tip |
|---|---|---|
| pr/ios-native-tf22-build22 | integration | this branch |
| goat2_ios_b22_i1_notes_p0 | Notes | c7868f813d |
| goat2_ios_b22_i12_live_voice_persistence | thread detail, Live Voice | 07d3b72a34 |
| goat2_ios_b22_b_thread_list | thread groups and attention | 7afb3e5496 |
| goat2_ios_b22_i7_bots_full_parity | Bots | 7af0ce8d3b |
| goat2_ios_b22_d_git_worktrees_files | Git, worktrees, files | e4b8212859 |
| goat2_ios_b22_i10_settings_fleet_connections | Settings, Usage, Connections | 0e9df41247 |
| goat2_ios_b22_child_wake_internal_delivery | child wake card | 716ef0f9b9 |
| goat2_ios_b22_i2_live_feed_mediagen_tools | live feed, media cards | c5bd6f5698 |
| goat2_ios_b22_i5_newtask_attachments_zip | New Task, attachments | 2b1c918ed9 |
| goat2_ios_b22_i9_board_terminal | board plan, terminal | 98735058c2 |
| goat2_ios_b22_i13_dynamic_type_text_size_prefs | text size, reading settings | d572936b8d |
| goat2_ios_b22_thermal_cpu_bot_home_cap | idle CPU, Bot Home cap | 7a7fbbb2f8 |
| goat2_ios_b22_live_ux_keyboard_scroll_table | keyboard, blank feed, tables | ea58917a84 |

## Verification Proofs

On the plain merge, before the wiring commit:

- The new integration tests failed: 32 assertion failures in 8 tests.

On 2548afeca4:

- Independent review: no P0 or P1. Its three P3 findings are fixed in 7960e81cd1.
- Full macOS suite: testOfflineOutboxAutoDrainsOnReconnectWithoutManualRetry failed once. It passed
  alone 5 of 5 times and in the full run on 7960e81cd1. The test asserts while the automatic drain
  may still be acknowledging, in code this branch does not change.

On the code of 7960e81cd1 (later commits change only this entry):

- `swift build --build-tests -Xswiftc -warnings-as-errors`: passed.
- Build 22 suites and S12PullRequestNumberAndDemoGitTests on macOS: 420 tests, 1 skipped, 0 failures.
- Full macOS suite: no test fails that passes on the base. One base failure is fixed
  (S12PullRequestNumberAndDemoGitTests).
- iOS Simulator: app build, test target build, and the package build with warnings as errors passed.
- The same suites plus Build21FeedBlankWorkingTokensTests on an iPhone simulator: 440 tests,
  4 skipped, 0 failures.
- Ratchets 0 / 0, discipline 0 findings.
- Independent review, second round: no P0, P1 or P2.

On fb34ae6940 (merge of goat2 49053c179e with the Wave 21-R Rust rules, version 1.0.0 build 22):

- Rust client framework rebuilt once: `check-macos` passed, device and simulator slices export 2,756
  functions each. All `#if canImport(GoatClientCore)` code compiled for the first time with no source
  change.
- With the framework also linked on macOS (local package edit, not committed): the strict build passed,
  and the Build 22 suites ran 419 tests, 1 skipped, 0 failures, with one test left out (next point).
- testLiveUsageLosesToANewerRunOrAClear crashes on a Mac with the macOS 27.2 beta 26B5091g. The SDK
  expects `Date >=` in Foundation on every 27.2 system and that beta does not have it. Build 21 already
  calls the same function. An iOS 27.2 beta without it could crash the same way (not tested).
- One test fixture kept an unowned reference that a late request could outlive. It is weak now.
- Release simulator app, signed with the team's Keychain group, app group and Apple sign-in: paired to
  an isolated seeded host. The thread list and a thread drew in Light and Dark, Bots in Light, with no
  crash.
- A simulator paired to 21 machines, updated in place: pairings kept, 60 s idle Threads CPU 12.9%
  average and 23.9% peak, the busiest thread opened with content, Bot Home showed 5 rows and Show more.

NOT RUN: closing the keyboard by tap or drag on the paired simulator. Phone Use refuses touches while
the keyboard is up (`screen_not_readable`). The child wake card and table line breaks were not looked at
live. Unit tests cover all three.

## Open Gaps

1. The linked pull request badge takes taps near the middle of a thread row, so such a tap opens the
   pull request sheet and not the thread.
2. React Native keeps an unfinished Claude task list after a newer run starts, and this banner hides
   it. The feed does not say which provider wrote a list, so no production code passes
   `keepsListAcrossRuns`.
3. The 72 remaining base failures keep the opt-in Native iOS job red.
