# Desktop menu update results

## Scope and ownership

The clean start was `fdf5020d277546f37dc11bd88f3a2c9fbf56e843`. Local merge
`436fc4aceac9d35b6aba67f0d82bad1fb0575f37` retained F and included the revised
#8139 parent `80dada8e6cbc3498f99136f992b816054a217bc5` on `goat2_update-notices`.
Compare this layer to that parent. GOAT 1 `916b5ccc1b2` at
`apps/desktop/src/window/DesktopApplicationMenu.ts:71-160` reports the check, offers
download or deferral, warns about restart and reports a failed installation.

## Audit and correction

The isolated demo at `c81888dc0221b61313a9f721f32ce0e02615affc` showed a restart prompt after a
menu check alone in both themes. The revised tests failed for missing result data and blocked
download details on desktop, and for a missing check result in both web projects.

- `apps/desktop/src/mainReady.ts` captures the existing window before activation can create one.
  `apps/desktop/src/updates/DesktopUpdaterIpc.ts` binds each request to the trusted top frame of that window.
  Loss, navigation, failed delivery or a two-second timeout returns the result to the system dialog.
- `apps/desktop/src/updates/menuUpdateCheck.ts` supplies the check's localized result, including
  the version, installation restrictions and failures. A download belongs to its updater snapshot.
- `apps/web/src/updates/UpdateButton.tsx` uses the existing non-modal popover. Only the mounted
  rail accepts a menu request. Main grants a live ticket and watches for a visible frame before dropping the fallback.
  The ready prompt requires an explicit menu choice or button press. The snooze, half-second guard, active
  work confirmation and main and popout draft checks remain in the restart path.
- The service version in `apps/desktop/src/hostSupervisor.ts:243-244` belongs to a different owner.
  Keep `OlderHostBanner` visible. The fleet window can restart the attached stale host core.
  Workspace and forwarded shortcuts retain their existing handlers.

## Proof

A local matrix compared 16 statuses on native and in-app paths, including both failure continuations.
The demo used an isolated desktop bridge. Escape and outside clicks returned focus to the rail
after ready and available results. The PR records final-head checks, review and images.

NOT RUN: live installation, packaged relaunch and real host shutdown. The test feed and demo
exercise the UI without replacing an app or interrupting running work.


## Independent review

Review of `74ee132145e52be861fb280aa974517e690c19a1` identified two restart and delivery risks.
Closing the window between accepting a request and rendering it must still produce a native result.
The IPC test now closes, navigates and crashes after the claim. The native fallback defaults to Later
and verifies the same snapshot, deferral and half-second guard before installing. A mock clock checks
499 and 500 ms without restarting a real app.


At `ed5375569a14780793892891482a087ce1a5b6aa`, the title mounted before Base UI finished positioning.
Check visibility including ancestor opacity across two animation frames before reporting display.
An explicit action also acknowledges receipt. The native and in-app guards remain independent.

## Explicit menu choice

The previous version at `b772656da588fca6d61ed3c7c18cf232788c6269` showed an extra OK step
for a ready update. Both themes reproduced it. The menu now shares the button's Later and Restart
now choices for the checked version. Removed the extra guidance from all nine languages.
An ordinary result stays informational when a background download finishes.

The first regression run returned ready after automatic download, allowed a stale request through
IPC and omitted Restart now from a fresh menu result. The focused rerun passed. The menu returns
the feed result before background completion. A visible prompt starts a fresh 500 ms delay and
requires acknowledgement from main. Changes to the snapshot or snooze invalidate the prompt.
Recheck the approved version after refreshing work and the feed. A refusal by the readiness gate
cannot leave a delayed interactive retry. Preserve the automatic policy and explicit work choices.

The dedicated menu test covers the feed, timing and version transition together. Existing renderer,
IPC and restart tests cover delivery, actual presentation and stale requests. See #8152 for
final checks, independent review, paired screenshots and limits of the isolated bridge.

Review of `e315d36200bcd6c440bba6184a89a665ac0a5661` found that a running-work answer
could install a replacement version. The regression first observed an install after a newer offer.
The dialog now returns its attempt ID. Main rejects stale answers and keeps the version restriction
during confirmation and deferral. The same regression now leaves the new version available.
A popout with a stale host core no longer offers a restart that main will refuse, and the system
dialog drops a stale download action after automatic download starts.

The confirmation review also covered manual updates outside the menu. Scope the approved target to
its own attempt so a paused automatic policy still permits a separate manual install. If the person
explicitly waits for work to finish, a temporary readiness hold keeps that choice pending. A fake
clock and the live-dialog branch cover both cases independently of the native question.

## Ready app with an older core

`DesktopUpdates.setHostCore` publishes a core change without clearing a staged app. In the
standalone button used by `OfflineUpdates` and `SurfacePopoutChrome`, the service banner cannot
represent this core. A regression reproduced a missing button on `83f5df12b5c6`. The standalone
button now opens a read-only warning with both core versions and the ready app version. Clearing
the stale core dismisses the warning without opening restart choices. The rail still opens the
fleet dialog. Neither route bypasses the installation restriction.
