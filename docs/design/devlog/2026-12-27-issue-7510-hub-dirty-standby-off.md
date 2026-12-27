# A copy under way ends when standby copies go off (2026-12-27)

Issue #7510, branch `fix/hub-dirty-standby-off-create-bot`, started from `goat2` 929b8d5042 and rebased onto a54574e949.

## What was already fixed

#7547 (b647ab1ddf) landed the main fix the same day, see
[the earlier entry](./2026-12-27-hub-standby-off-release-and-agy-quota-answer.md): with `hubStandbyReplication` off the Hub owner
releases a revision that still waits for a copy (`hub.dirty`), without exporting or sending one. Its five tests pass on 929b8d5042.

## What was left

A background copy keeps the roster guard and the copy lock until its receivers answer, for up to 600 s. Turning copies off did not
end it. The release then came too late: the coordinator was inside that copy, a new bot waited 10 s for the roster guard, and it failed with
"The Hub or its bot roster changed or is unavailable.", the message of the issue. Routine timers waited as well.

- A copy now ends when the person turns copies off (`transfer/standby.rs`, `turned_off`). Its locks go with it, and the next pass or
  edit releases the revision.
- A timer claim that was being sealed puts its occurrences back, as after any failed seal. The next claim fires them under the lease.
- A move and a machine's adoption copy with the setting off too, so they go on. So does the copy of a revision that a roster edit
  reserved for itself, because releasing that one would move the roster revision under the edit.
- An edit that waited too long logs what held it and says the Hub is busy. An edit whose revision no machine can take says that it
  waits for a standby computer. Both keep the reason `brain_fenced`.

## Audit of the revision states

| Record | Copies off | Copies on |
|---|---|---|
| nothing waits, no copy | writes and edits need the lease only | the next pass reserves a revision and copies it |
| nothing waits, verified copy | withdrawn by the next pass or write | kept until the next write |
| a revision waits | released by the next pass, write or edit | copied; an edit needs that copy first |
| a revision waits, copy under way | the copy ends, then as above (new) | an edit waits up to 10 s, then says so |

Off to on: a released revision counts as no copy (`HubState::copies`), so the coordinator reserves a new one and makes a real copy. The tests
turn copies on again after a release and after an ended copy, and the latter check that the copy carries the current roster revision and every bot in it, the new one included. No
second owner can appear in between: a takeover needs a verified receipt that matches the target's stored copy, and there is none
while copies are off. A receipt that arrives after the release is refused, because no revision waits for it.

## Known limits

- When the last other machine is removed while a revision waits, the Hub is left alone with a revision that names no machine. It can
  then create no bot, also with copies off, until another machine joins. `dirty_6212_last_replica_allows_ack_but_refuses_roster` holds this on
  purpose. With copies off the revision is normally released before a removal. Removing the machine could release it first with
  `Clean` and `Roster`, which format 4 accepts. That changes a membership decision, so it is left to the owner.
- With copies on, a new bot can still be refused while a slow copy runs. The message now says to try again.
- The switch going off between the leader's commit of a certificate and its reply has no test of its own. Read from the code: the
  certificate is then withdrawn by the next pass, write or edit.

## Review

One independent round (gpt-6.1-terra, xhigh) on d7599611b6, before the rebase: no P0 or P1. Its lower finding was a move or adoption that
starts after a copy read the record and before copies go off. No code change: such a move reserves a revision for its own target, so the
copy that ends was not its copy. The comment on `turned_off` says so. After the review only that comment and a wait in a test changed.

## Verification proofs

- Before the change, on 929b8d5042 plus the tests: `auto_hub_7510_standby_off_ends_a_copy_that_holds_a_new_bot` and
  `auto_hub_7510_an_edit_held_by_other_bot_work_says_so` failed with the message of the issue, and
  `auto_hub_7510_standby_off_ends_a_copy_that_holds_a_timer` timed out.
- On 39a273cedd (this branch on a54574e949, without this section), Linux x86-64, all passed: `cargo test -p goat2-host-bot -p goat2-host-mesh
  -p goat2-control` (595, 502 and 265 tests), `cargo test -p goat2-host-core --lib roster` (20), Clippy with warnings as errors on
  `goat2-host-bot` and `goat2-host-mesh` with all targets, `cargo fmt --check`, `check-layers --manifests`, `check-ratchets` (no ceiling
  raised) and `check-discipline`.
- The nine #7510 tests ran 15 times in a row before the rebase, without a failure.

NOT RUN: a real fleet over a slow link, a mixed-version fleet, macOS or Windows, the full workspace suite.
