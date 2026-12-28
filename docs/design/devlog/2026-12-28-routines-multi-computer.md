# Routines on every connected computer (#7636)

## Goal
A person sees and manages the routines of any connected computer from one window. An empty list says which computer is empty and
leads to the ones that have routines. A computer that did not answer is never shown as having none.

## Baseline & Audit Evidence
Baseline `6fb06edf2873f2ae57e1abeab07f5c1a3479e655` (`goat2`), read 2026-12-28.

- Observed: the Routines page had no computer picker, and its empty state named no computer.
- Observed: the routine frames had no `machine` field, so a client could only ask its own host.
- Observed: `BotInspector.tsx` left Routines out for a bot on another computer.
- Observed: `schedule.run` had no `host`, while `schedule.list` and `schedule.update` did.

## Decisions
1. **One picker.** The page uses the Settings scope picker with its own words: All computers, or one. All computers groups the cards under
   a heading per computer and names the computer in each sidebar row.
2. **Unknown is not zero.** An offline computer, or one with an older GOAT 2, gets a line that says so and is not counted.
3. **Empty leads somewhere.** "No routines on Mac mini" is followed by one row per computer that has routines. A click switches to it.
4. **The owning computer runs the action.** Nine frames take an optional `machine`: list, create, update, delete, run, gate test, webhook
   delivery list, webhook test and replay. They go only to a peer that advertises `ui_remote_settings.routines/1`. Clients read the
   `remoteRoutines` host status flag. Without it the page works as before, for this computer only.
5. **Webhook secrets stay home.** Changing a webhook's address or signing secret stays on the computer that owns it. Replies to another
   computer carry no webhook address, and webhook or app event triggers cannot be made from there.
6. **A hidden text is not written back.** An update from another computer cannot replace a gate script or prompt with its redacted form.
7. **`schedule.run` with `host`** has its own capability, `remote_dispatch.schedule_run/1`, because older peers route the other schedule
   tools but would not know this one. The caller needs full access.
8. **Ids carry the computer.** Two computers can have the same task id, so the web client keys rows by computer and task.
9. **Schedule fields are unchanged.** Another lane adds a start time to the same form (#7657).

## Found while looking at the page
- The picker's styles were loaded only by the Settings sidebar, so the standalone page showed plain browser buttons. The picker now
  loads its own stylesheet.
- Computer names were cut off at the sidebar's edge. The row now fits, and the name gives way before the schedule does.
