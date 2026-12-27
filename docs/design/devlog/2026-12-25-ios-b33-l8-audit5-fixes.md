# iOS Build 33, lane 8: a bot's push, slow media, theme reset, and typed text that was lost

## Goal

Fix four P1 and three P2 findings of the fifth pre-launch audit in `apps/mobile-ios`.

## Baseline & Audit Evidence

Base 009d00126f. All seven were confirmed in the code and then by tests that failed on the unchanged production code.

| Finding | Cause on the base | Seen failing |
|---|---|---|
| P1-1: a push about a bot's reply opens the bot's first chat | `GoatDeepLink.swift` and `HostPhoneAlertEvent.deepLink` dropped the thread of the push | the asked chat was nil, for a push, an alert and a cold start |
| P1-2: media results after two minutes are lost | `mediaStudioGenerateTimeoutMs` was 120 s. Rust allows 300 s (`MAX_HTTP_TIMEOUT_MS`) | 120000 for image, edit and video |
| P1-7: Reset to default resets another computer | `LiveHostAppearanceService` took the first computer that is online | the reset went to the first of two computers, with the second one active |
| P1-8: closing a line comment, a PR edit or a commit loses the text | no swipe lock and no question on Cancel | in real sheets: a swipe could close all four, and Cancel closed the PR edit and the commit |
| P2-5: a PR comment can be posted twice | the phone gave up after 15 s. The host asks for permissions and then writes, with 30 s for each | 15000 for six kinds of write |
| P2-6: text for a remote page is lost when it cannot be sent | `sendText` emptied the field and forgot the text | the field stayed empty |
| P2-7: a pasted password loses its outer spaces | trimmed on paste, and a plain secret again on send | "pass word" instead of " pass word " |

## Decisions

- **P1-1:** the push now opens the thread, and the navigator already turns a bot's own thread into Bot Chat with the right tab. The wait for the
  bots after a cold start covers it too. A push without a thread opens the bot as before. A thread the phone cannot match to a bot opens as a thread.
- **P1-7:** the service asks the live client which computer is active, so neither `SettingsPageRegistry.swift` nor `GoatAppDestinations.swift`
  changed. Reset goes to the computer whose look the page shows. The phone can move to a standby computer by itself while the page is open, and
  the reset must not follow it there. A computer that is away is never replaced by another one.
- **P1-8:** one small modifier, `GoatUnsavedTextGuard.swift`, with texts that were already in the catalog. The line comment sheet had no button to
  close it, only the swipe. With the swipe locked nobody could leave it, so it got a Cancel button like the PR edit sheet.
- **P1-8, the host of all sheets:** the first version passed on the Mac and failed in real sheets. `GoatNavigationHost.swift` put
  `interactiveDismissDisabled(false)` around every sheet, and that cancels a lock set by the page inside. The host now sets a lock only while the
  navigator has a reason to hold the sheet (`GoatSheetLock`), and otherwise says nothing. The locks that the pairing
  sheet and the PR review sheet already had work now too. The review sheet had no button to leave it while it sends, so it got Cancel. Its text is
  a kept draft, so Cancel does not ask.
- **P1-8, late answers:** a commit, a PR edit or a review closes only the sheet it was started in (`GoatNavigator.close`). A sheet that was
  opened again in the meantime stays, with its new text.
- **P2-5:** the audit asked for 35 s, and the first version had it. The review showed that one write is two calls on the host (`pr_writes.rs`), so
  35 s can still end before a comment that is then posted. It is 75 s now, for all writes that share the request function, issues included.
  It does not cover the slowest case: the host lets one GitHub call take up to 120 s. Reads keep 15 s. Cancel in the PR edit sheet stays usable while saving, as the wait can be long.
- **P2-6:** as on Android, unsent text goes in front of what was typed since. Several texts come back in the order they were sent. Enter or Tab
  belongs to the text before it, so neither is pressed when the text failed. The field no longer writes its old content over returned text.
- **P2-7:** spaces stay in passwords and keys. The line break of a copied line still goes, and codes and user names are still trimmed. A plain secret
  is sent as typed, as in the web app. The composer's "Add a private key" still trims, also as in the web app.
- Two older tests expected the old push route and one the old media limit. They now expect the new behavior.

## Active Branches/SHAs

| Branch | Owner | Scope | Base |
|---|---|---|---|
| `goat2_ios_b33_l8_audit5_push_media_appearance_forms` | iOS Build 33, lane 8 | this entry | 009d00126f |

## Review

Independent review of 0002708853 (Opus 5.6, high): PASS with 0 P0, 0 P1, 4 P2 and 6 P3. All four P2 are fixed: a commit that finishes after its
sheet was closed no longer closes the page below, the PR time limit, the text field, and Enter after a failed text. So are two P3: Reset during a
reload, and Cancel while saving.

Left as they are: a bot's thread the phone cannot match to a bot opens as a thread. A retyped word can mix with a later text that returns. Text the
host took just before a timeout can be sent twice, as on Android. The older inbox answer in `LiveGoatCoreClient+InboxActions.swift` still trims a
plain secret, which no screen reaches today. `MAX_PEN_HTTP_TIMEOUT_MS` in `crates/goat2-client-core/src/contract_verify/mod.rs` still says 120 s,
and no iOS code calls that check today.

Second independent review, of f1c61863ad (Opus 5.6, high): PASS with 0 P0, 0 P1, 4 P2 and 3 P3. Fixed: no way out of the review sheet while it
sends, a late commit that closed a sheet opened again, and iOS tests that passed over the swipe lock in silence (they now report a skip). Left as
they are: a write that GitHub finishes after 75 s can still be reported as failed. "Discard changes" during a save closes the sheet, but the save
can still arrive. The package's own test runner has no host app, so CI does not check the swipe itself.

## Verification Proofs

On 3b4d2d8d26, Xcode 27.2, Swift 6.4.2:

- `swift build --build-tests -Xswiftc -warnings-as-errors`: exit 0, 0 warnings.
- `swift test` without the three known hanging link tests of `Build26NewTaskListInboxTests`: exit 0. XCTest 7,089 run, 95 skipped, 0 failures.
  Swift Testing 904 passed.
- iOS Simulator, `Build33UnsavedTextSheetTests` in a host app with a scene: 10 of 10 passed, none skipped.
- iOS Simulator, real swipes in a scratch app with the app's own sheets (line comment in Light and Dark, PR title, PR comment, commit, and an
  untouched sheet): 5 of 6 passed. The PR comment test failed because another app came to the front during a tap. Run again alone, it passed
  3 of 3.
- Native ratchets 0 over the limit, discipline 0 findings.

Seen failing first: the seven audit findings on the base (table above). The swipe lock on d610b24238, before the change to the sheet host. Enter
after a failed text and the returned text, each with the older source file. A sheet opened again, with the check for the own sheet taken out.

NOT RUN: a paired app against a real host, a real push notification from Apple's servers, a real slow GitHub or a media job over two minutes, a
real iPhone, iPad and VoiceOver, CI, and a third independent review of the last code change (3b4d2d8d26).

## Merging

Conflicts with lane 3 (1cdb9a0fa0) in three files, none with the other iOS lanes of this build:

- `PullRequestReviewRouteScreens.swift`: lane 3's title with `GoatL10n.sourceText("Add comment")`, and this lane's `onCancel: closeSheet`.
- `PullRequestEditView.swift`: this lane's action with lane 3's `localized("Cancel")`.
- `LiveGoatCoreClient+SettingsHost.swift`: drop the block that calls `primaryEnvironmentID()`, and wrap the same message further down in
  `GoatL10n.sourceText`.
