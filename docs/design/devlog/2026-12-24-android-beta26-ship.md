# Android native Beta .26: four lanes, two patches, their joins, and the release

Branch `pr/android-native-beta26`, based on `goat2` at 26732404bb, later merged with `goat2` at ca14ee31d9.

## Branches

| Source range | Lane |
|---|---|
| 7f8b977603..dddcb93f33 | Browser, Computer and Phone Use, closing terminals, one chip size |
| e4f8e7b1db..f421f7e82b | Inbox answers from any device, the bot chat without raw text |
| 02ec9f565e..97624eff99 | Feed, sending with files, one line for goal and agents |
| a6f83724d8..a6914dcd7a | Bots and threads that write to each other, choosing the bot a message goes to |

Each lane has its own entry of 2026-12-23. The commits were transplanted in this order, followed after the third lane by its two patches:
file marks, line comments and the dictation cursor for the Beta .25 screens, then drafts of file edits and the merge check.

## Joined between the lanes

- **Secrets and early release (#7095 and the sending lane).** A message with files frees the composer while they upload. Its key names were
  marked as sent only at the end, so the next message would have named them again. They are marked when the composer is freed, and also
  when a send that is already saved is cancelled.
- **Edits of sent messages** carry their key names and the fixed request id.
- **Secret requests in the Inbox** keep the form of #7095, which opens the thread. Declining asks for a live request, as the Inbox lane wants.
- **Two passes over the bot chat.** Work results join first, then messages of one bot. Neither moves a row.
- **Links in work results and webhook posts** use `RoutedMarkdown`. The wrapper they were written with is gone since Beta .25.
- **Links in terminals** share the refused pages with messages and open pull requests through `openPullRequestRoute`.
- **Search in the Bots header** (owner request). A button beside "New bot" opens the field of the Threads header. Closing it, or changing the
  computer, clears the query. No lane had it.
- The Inbox badge needed no change. No lane added a second count.

## Review

Independent review (claude-opus-5-6, high, reading only), two rounds.

- Round 1 of b0f407823b: FAIL. One P1: the question before a merge read the pull request again when the person confirmed, so a commit pushed
  meanwhile was merged unseen. Four P2 and four P3. The P1, all P2 and three P3 are fixed in 6d65f78386.
- Round 2 of 18de8b5341: PASS. Two P2, fixed in 10ad2728e9: the check covers merge queues and auto-merge too, and comments on file lines hide
  keys. No reviewer has read that commit or the merge of `goat2` after it.
- Round 1 read 8ec9d940ad of the Inbox lane in full, which no review had seen before, and found nothing.
- Not read by the reviewer: live view and browser overlay beyond 27078d2095, chip components, the work sheet and status line views, computer
  use history, media views, the turn thread cards, scheduled task and connector screens, translations, most older test bodies.

## Proofs (observed 2026-12-24)

- JDK 17, the test tasks CI runs, with stub bindings, on 10ad2728e9: preview 4,790 unit and 678 Compose tests, dev and production 4,790 and
  676. 0 failed, 13 unit tests and 1 Compose test skipped in each.
- A first dev run ended without a result, because its Gradle daemon was stopped from outside. It was repeated with a daemon registry of its own.
- Failed with the old code, pass now: the key names after early release and after a cancelled send, a push while the merge question is open
  (three merge methods), files with keys on disk, and keys in line comments.
- `check-native-mobile-ratchets.ts --android`: 0 / 0 / 0. `check-discipline.ts`: 0 findings.
- The contact sheets of the Bots tab and of the secret screens pass.

## Release

`goat2-native-android-v0.1.0-beta.20261224.26`, published on 2026-12-23 16:45 UTC, before the pull request was opened, as the coordinator asked.
Built from 10ad2728e9, version code 29967396, the same signing key as Beta .25.

| APK | Beta .25 | Beta .26 | Rust library before | Rust library now |
|---|---|---|---|---|
| arm64-v8a | 54.6 MB | 55.4 MB (+1.5%) | 34.9 MB | 35.3 MB |
| armeabi-v7a | 43.8 MB | 44.5 MB (+1.5%) | 24.1 MB | 24.4 MB |
| x86_64 | 60.5 MB | 61.4 MB (+1.4%) | 40.7 MB | 41.2 MB |
| x86 | 64.0 MB | 64.9 MB (+1.4%) | 44.3 MB | 44.9 MB |

- The Rust libraries were built from the crates at 26732404bb, with #7146 and #7149. Later changes of `goat2` are not in them.
- Built with the real bindings and `-PgoatRequireNativeFfi=true`. APKs and all their libraries are aligned for 16 KB pages. Each APK has all 14
  functions of the terminal library.
- The files were downloaded again before and after publishing and match the local builds.
- AS-01 stays open: no `google-services.json`, so this build has no push. The release notes say so.

NOT RUN: any start of these APKs on a device or emulator, the update from Beta .25, pairing, a real secret, an upload during a change of network,
a real merge, a physical phone, and the unit suites with the real bindings. `goat-dev` was paused by a person, also after it was started again
through `device.open`, so nothing was installed on it or tapped. The screenshots are headless renders.

## Open

- **Start and update this build on `goat-dev`** once the pause ends.
- Between the check and a merge that names no commit is a short gap. A merge queue and auto-merge take later commits by design.
- Keys are found by file name or known format. A plain password in another file is still saved with its draft.
- An unsaved edit is kept per computer id. A computer known by its node id through a Hub and by its environment id directly counts as two.
- A worker's question that a newer computer cuts at 240 characters would stay folded. No host sends that field yet.
- The limits each lane lists in its own entry.
