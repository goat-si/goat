# iOS Build 28, lane 1: open threads, keys in files, merges and Google apps

## Goal

Fix the release blockers P0-1, P0-2 and P0-3 of the Build 28 audit, and its points P1-4 and P2-4.

## Baseline

- Base: `pr/ios-native-tf28-build28` at `497faf8cca`. Branch: `goat2_ios_b28_l1_p0_nav_files_gate`.
- Android references are from `pr/android-native-beta26`: `FileEditDrafts.kt`, `FileLineComments.kt` and `PullRequestMergeHead.kt`.

## Decisions

- **Open threads.** A new list of computers closes a thread only when the thread's computer was in the last list and is missing
  from the next one. A change of the active computer closes nothing. With threads of two computers open, only those of the
  removed one close. The cached screen state follows the same rule, so an open page is not rebuilt.
- **Pairing.** The live trace showed a second cause. The failover kept an older computer that did not answer as its home and
  made it active again. A new pairing now takes its place through `promoteStandbyHub`. A connected home keeps its place, because two
  existing tests require that a second pairing never closes the first socket. A hub picked in Settings also stays.
- **Unsaved files.** A file of keys by its name, or a key in the original or the draft, keeps the text in memory only. The store
  is first used at app start, where it deletes such records of Build 27 and records nobody can read back. A round that could not
  read every file is made again. The folder is left out of backups.
- **Line comments.** Known keys are hidden in every file and all values in files of keys. The whole file is scanned, so one line
  from the middle of a key is hidden too. Android looks only at the chosen lines and shows the end of a key that is padded with
  "=".
- **Merges without a commit.** Auto-merge and merge queues read the pull request again with `refresh` first and compare it with the
  commit on screen when the question was asked. The usual invalidation call was not used, because it names no thread and a
  computer behind a hub refuses that.
- **Google apps.** `SettingsConnectorCatalog.offersGoogleApps` needs `googleDisconnectPurgeSupported` and a fingerprint, also for each bot
  whose AI needs an answer. No computer sends the purge flag today, so all six apps show "Not available yet". Sign-in, setup,
  adding, allowing tools, turning on, approving an install and pasted addresses are refused too. Signing out and turning off
  still work. The coordinator approved the two edits under `Features/Bots` that read the flag.
  Added at integration (`b4d8251892`): the app must also be able to ask before a sign-out deletes data. It cannot yet, so
  `ConnectAppsGoogle.googleDisconnectPurgeConfirmationUIImplemented` is false and no computer opens these apps in Build 28.

## Changed expectations in existing tests

- `GoatTokensAndNavigationTests`: picking another computer keeps the open thread. It used to close it.
- `ConnectAppsConsentTests`, `ConnectAppsSignInTests` and `ConnectAppsProjectionTests`: their computer now sends both parts of the gate.
  A computer that names no AI is refused, where it used to get a general question.

## Verification

Observed on 2026-12-24 at `5cd0ee09ce`, the last code commit:

- `swift build --build-tests -Xswiftc -warnings-as-errors`: no warnings.
- `swift test`: 6346 XCTest tests, 88 skipped, 0 failures, and 871 Swift Testing tests passed. Two of the three earlier full runs on this
  work had one failure each. The first was the thread expectation named above. The second was
  `testStalledBotHydrationRPCDoesNotBlockWorkspaceSnapshotBeyondGraceWindow`, which passed 8 of 8 times alone. A partial run
  also failed once in `testBootstrapWiresLiveActivityAndWatchDriversAcrossLifecycleAndApprovals`, which waits 20 yields, and it
  passed 8 of 8 times alone. The Mac was under load from other work both times.
- Each fix had tests that failed before it: 19 for the first five points, 2 for pairing and 3 after the review.
- GOAT2Native Debug for the iOS Simulator: no warnings, without the Rust core.
- On the shared iPhone simulator, at `e485bca7d3`: records as Build 27 wrote them were put in the app's folder and the app was
  started. The two with keys were gone, the ordinary one stayed, and the folder was left out of backups. No file was opened.
- check-native-mobile-ratchets passes, check-discipline has 0 findings, and the longest changed Swift file has 790 lines.
- Independent review, two rounds: one P1 in round 1 (the end of a padded key in a line comment), fixed. Round 2 passed with no P0
  or P1.

NOT RUN: a phone, a build that links the Rust core, pairing or a merge against a live computer or forge, screenshots of the closed
Google apps, CI, TestFlight.

## Remaining Work

- Hosts: send `googleDisconnectPurgeSupported: true` in `/api/connectors/snapshot` once signing out deletes the Google data. Delete only
  when the request carries an explicit confirmation: Build 28 can sign out without warning about a deletion.
- App: add the question before that deletion, and set the constant above to true in the same change.
- A computer that had removed this phone and is paired again during a failover: the Rust supervisor still counts it as revoked and
  refuses the promotion, so its socket can close. This needs a way to clear that state in the core.
- A connector with a name of its own and a Google address can be turned on, because the phone is not told the address. Its Google
  sign-in stays closed.
- Line comments on files of keys can still show text before "=" in three unusual shapes: the padded last line of a longer value
  followed by a remark or a backslash, a secret in capitals on its own line, and `user:pa=ss` in a file named `credentials`.
- With a connected home, the failover can still make that home active again after a pairing. No thread closes.
- No new texts were needed. "Not available yet" and "This app isn't released in GOAT yet." are in the catalog.
