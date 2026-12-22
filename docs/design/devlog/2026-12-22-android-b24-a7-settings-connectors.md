# Android Beta .24 lane A7: settings, bot settings and connectors

## Goal

The bot, connector, microphone and machine pages show what the computer really has, and no switch erases a setting made on the computer.

## Baseline & Audit Evidence

Branch goat2_android_b24_p0_a7_settings_connectors on e88ae92503, the tip of pr/android-native-beta23 on 2026-12-22. It contains 5fb707c076,
and the settings and bots folders are the same in both commits. The findings come from audit 2524 (reported) and were confirmed by tests that
failed on the unchanged app (observed).

| Finding | On the unchanged app | Now |
|---|---|---|
| BO-01 | The switch sent fastRouting with enabled only, so the fast model and the effort choice were erased | The whole object from the computer goes back with enabled changed |
| GP-01 | A bot without limits showed Read; another bot kept the levels of the one before | defaultAccess is read, no limits mean full access, every connector is worked out again |
| GP-02 | Refused, unreachable, degraded, failed and expired connectors showed Connected | Setup state and health decide together, as on Web |
| GP-03 | A held action showed Approve install and Approve & install | Its own card with target, reason, class, expiry and the scopes the computer offers |
| GP-04 | No sign-out, no list of standing grants | Both, including the read-only allowances of one bot |
| GP-05 | The page kept its old state after the browser | It reloads on return and shows the result once the callback reaches it |
| BO-07 | Manage models on a computer always failed | The rows are off, with a line that says where models are managed |
| ST-04 | No choice of bot alerts | Needs you, Needs you and results, Off |
| ST-06 | Prompt suggestions sat on a page nothing opens | Also on Thread behavior |
| PL-05 | Four fixed rows | The eight permissions from phone_hello |
| TH-03 (from lane A2) | Two pages saved Show GOAT Bot threads under two keys | Either page writes both, and both read them in the same order |

## Decisions

- **BO-01 reads the bot roster.** The audit names list_bots, but a computer refuses it to a directly connected phone (phone_policy.rs). It sends the
  full profile in bot_changed, and LiveBotRosterFrames.kt dropped fastRouting. The field is kept now. Where the computer has not said, for example
  behind a Hub, the switch is off with an explanation and nothing is sent.
- **The switch is called Fast replies.** The old label described a GOAT 1 feature and meant the opposite.
- **An access level nobody reported is not shown.** When /api/connectors/bots does not answer, no level is marked as chosen.
- **An unknown kind of approval is shown as an action,** never as an install or an email.
- **GP-05 needs one line in MainActivity.deliverLink,** which lane A8 owns. The patch went to the integrator. Without it the page still reloads
  when the person comes back, but a cancelled or failed sign-in is not reported.
- **A sign-in result does not survive a closed app.** The state of a started sign-in is kept in memory. After a restart the page loads fresh.
- **The return key choice** on the unreachable Keyboard page is still unreachable. The audit mentions it under ST-06, but it is a separate setting.

## Proofs

Written after the final run.

## Open

- NOT RUN: a device or emulator check with a real connector sign-in, a held tool call and a real computer.
- iOS lane I7 has the same GP-01, GP-02 and GP-03 faults and is not part of this branch.
