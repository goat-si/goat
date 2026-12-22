# Hub standby replication is opt-in (2026-12-22)

JUN decided that copying bot archives to other machines in the background is off by default.

- Settings `hubStandbyReplication` (default false) and `hubStandbyMachines` (empty lets GOAT choose). Person-only.
- Off: the Hub owner writes, claims timers and seals under its live lease, without a standby copy. A verified copy left
  from before is withdrawn by publishing the same roster again.
- A move a person asks for still copies to its target. An online move no longer needs an earlier copy. A move whose copy
  keeps failing for 60 s is called off.
- On: copies run as before, limited to the chosen machines when there are any.

Known limits: with copies off there is no offline takeover. A revision that was already waiting for its copy when copies
went off stays pending, and the next bot created or archived makes one copy to clear it.

Merged at JUN's direct request before verification.

NOT RUN: compile check to completion, Rust tests, Clippy, contract generation, ratchets, independent review verdict.
Next: contract generation, verification, then the Settings screen in a second PR.
