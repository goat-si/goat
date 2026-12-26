# lane=full: the last three Linux failures

## Goal

CI `lane=full` run 51946844655 on `9ec4b97e2f` failed in three Linux tests, in `host-crates` and `host-it-1-of-3`. All three pass
with and without `adb` on the machine, and under load.

## Causes

All three are faults of the tests. The host behaved as designed.

| Test | Cause |
|---|---|
| device `an_agent_gets_no_picture_of_an_android_phone_that_does_not_name_its_app` | #7488 renamed the fake phone to `no-such-phone`. The fake hub gives that name no emulator serial, so the boot asked the real `adb` for one. CI has no `adb` |
| scheduler `deleting_a_schedule_cancels_its_wake_still_waiting_in_the_queue` | The fake engine shows a turn as active before the actor stores the delivery that takes the input off the queue. The test read the queue in between |
| host `a_persons_message_during_board_work_is_answered_after_it_across_a_restart` | `finish_run` clears `active_run` before it stores `run.finished` and the owed reply. The test read the owed replies in between |

## Decisions

- The foreground check of `screenshot_for_agent` reads through `AndroidTools`, as the device listing does. The real tools run the same
  `dumpsys window` reads as before. The fake ones never name an app, so the test starts no `adb`.
- The two other tests wait for the stored line on the thread's live stream, subscribed before the turn ends. `finish` in
  `board_bot_collab.rs` then takes the thread's fence, because the bot guards run after `run.finished` under that fence. It no
  longer waits for an empty `active_run`, which a wake can fill again at once.

## Verification Proofs

Linux x64, 16 copies at a time on two cores, the same load before and after:

| Test | Before | After |
|---|---|---|
| scheduler | 32 of 200 failed, at the line CI reports | 0 of 400 failed |
| host | 21 of 200 failed, at the line CI reports | 0 of 400 failed |

The device test fails on `9ec4b97e2f` with an empty home folder and no `adb` on `PATH`, with the error CI reports. It passes 20 of 20
there now, and 20 of 20 with `adb` installed. An `adb` that only logs its calls was started once before and never after.
`PATH` alone does not show the fault on a machine with an Android SDK in the home folder, because GOAT finds `adb` there.

## Open Gaps

- NOT RUN: macOS and Windows.
