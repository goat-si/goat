# Hub standby replication is opt-in (2026-12-22)

JUN decided that copying bot archives to other machines in the background is off by default.

- Settings `hubStandbyReplication` (default false) and `hubStandbyMachines` (empty lets GOAT choose). Person-only, and left
  out of the settings JSON while off or empty. The Home machine's own setting decides.
- Off: the Hub owner writes, claims timers and seals under its live lease, without a standby copy. A verified copy left
  from before is withdrawn by publishing the same roster again.
- A move a person asks for still copies to its target, and an online move needs no earlier copy. A move whose copy keeps
  failing for 60 s is called off. A leader that does not own the bots gives up after 15 minutes.
- On: copies run as before, limited to the chosen machines when there are any. While none of them is reachable, writes
  and timers do not wait.
- Settings > Machines > Home > Standby backup shows the switch, and the target and live status only while it is on.
  `controlPlane.standbyCopyNodeIds` lists the machines that hold the current verified copy.

## Landing

PR #7033 merged at JUN's direct request before it compiled, and broke the `goat2` build. #7034 repaired the build and
#7036 the contracts and the host-core line limit. #7037 carries the behaviour fixes from the review.

## Review

Two independent rounds (claude-sonnet-5-6, high). Round 1 found the broken build, five P1 bugs and stale contracts.
Round 2 found two more P1 bugs. All were fixed; the last fixes had no third round. The author also found that the 60 s
move limit forgot its timer between passes.

## Known limits

- With copies off there is no offline takeover. With copies on it still needs three voters and a person's confirmation.
- A revision that was already waiting for its copy when copies went off is released without one since 2026-12-27
  ([#7510](./2026-12-27-hub-standby-off-release-and-agy-quota-answer.md)).
- A copy already being sent ends when copies go off, since 2026-12-27
  ([#7510](./2026-12-27-issue-7510-hub-dirty-standby-off.md)).
- After a manual move, the new Home machine uses its own setting.
- `Gates` in transfer.rs is held weakly, so the retry waits of an earlier fix are likely lost between passes. Not changed.

NOT RUN here: Rust tests and Clippy (the build machine runs out of memory generating code for goat2-contracts).
