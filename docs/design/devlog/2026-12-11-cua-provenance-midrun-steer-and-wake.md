# CUA provenance: a person's mid-run steer, Turn 2 on a launched child, and child-report wakes

## Goal
On FullAccess threads, computer use follows who is actually driving each run:

- A run the person started or steered into is the person's run, even when it also holds a report
  (host wake) or a message from the thread's own launcher chain (launch message, `thread.send`
  follow-up).
- A child launched (or a report sent) by a run counts as the person's only when the person's input
  reached that run before the dispatch. A later steer never vouches for what the run did before it.
- Untrusted triggers stay fail-closed: remote peer reports alone, schedules, Slack and other
  external channels, untrusted bots, agent input from threads that are not ancestors, and a
  person's message the engine never took into the run.

## Baseline & Audit Evidence
Baseline `origin/goat2` 3b4e51b977 (2026-12-11).

- Reported (owner, live macOS, 2026-12-11): a FullAccess coordinator whose run was woken by a child
  report (`<remote_reports>`) took a direct person message mid-run, then called `thread.launch`;
  the child was asked "Allow GOAT to use com.apple.TextEdit?". A sibling launched from a plain
  person turn was not. Later the person sent Turn 2 directly into the launched child and all ten
  apps still asked.
- Not inspected: the live thread log. A cross-host `thread.read` from this lane was refused
  (`capability_denied`), so the causes below are reproduced on the real host paths in tests, not
  read from the live log.
- Inferred from code (3b4e51b977):
  - `crates/goat2-host-cua/src/cua/desk_log/log_reads.rs` `inspect_run_inputs_in` already counts
    mid-run steers (`InputSteering`, non-declined `InputDelivered`), and since #5064 a person's
    input in a run waives its host-wake dependencies. It did not waive ancestor agent inputs: a
    person's run that also holds the launcher's message still required the launcher's sender run to
    verify. A coordinator run woken by an unverified report therefore made the person's own turn on
    the child ask, as soon as the coordinator's follow-up was batched or steered into it.
  - `crates/goat2-host-cua/src/cua/desk_log/provenance.rs` judged each sender run as it stands at
    check time. A person's steer that reached the coordinator's wake run after it launched a child
    also authorized that child (a launch possibly driven by the untrusted report).
  - Not a bug: the provenance check never latches a thread's first run or its launch. A run made of
    the person's message alone on a launched FullAccess child is admitted (test below). The thread
    ancestry walk (`full_access_cua_ancestry`) still needs every ancestor local, FullAccess and not
    in Plan mode; a launcher in Plan mode or narrowed to approval-required makes its children ask,
    person turns included (unchanged; #4917 test 5c covers the dispatched run).
- Observed RED (3b4e51b977 + new tests):
  - `cargo test -p goat2-host-cua --lib desk_log::log_reads::tests`:
    `person_run_with_ancestor_agent_inputs_needs_no_sender_run_verification` FAILED
    (`agent_deps: [in_a]`).
  - `cargo test -p goat2-host-mcp-dispatch --lib midrun_steer_provenance`:
    `person_turn_on_launched_child_is_admitted_with_coordinator_input_in_it` FAILED ("coordinator
    input is data in Turn 2": `app_needs_approval`);
    `person_steer_into_wake_run_admits_later_launches_only` FAILED ("a later steer must not
    launder a child launched before it": `computer_use_driver_missing`, i.e. admitted);
    `declined_person_steer_does_not_admit_the_wake_run` passed (already fail-closed).
  - The (b) sequence itself (wake run, person steer, then launch) was already admitted on the
    baseline; its assertions pass before and after.

## Decisions
- Person runs waive ancestor agent inputs (`inspect_run_inputs_before`): in a run with an on-time
  person-authored input, inputs from the thread's own verified local ancestors are data, like host
  wakes since #5064. Agent input from a thread that is not an ancestor still returns
  `Unauthorized` immediately, person or not. A top-level thread has no ancestors, so any agent input
  in it fails closed.
- Dispatch point: every hop above the asking run is judged at the moment its dispatch left the
  sender run (`DispatchPoint`). A person input steered into the sender run counts only when its
  `input.delivered {steer, accepted}` line was written before that point. A late person input neither
  authorizes nor poisons; any other late input still poisons (fail-closed, keeps the #4917 P1-2
  live revoke). The asking run itself (depth 0) is judged as it stands now.
  - Exact point: `DispatchedInputRuns::record_pending` stores the sender thread's last log seq at
    the dispatch (`thread.launch`, `thread.start`/`task.create` (both sites), `thread.send`,
    child wait, `origin.report` wake, completion wake).
  - After eviction or a host restart (durable fallback for launch and start inputs): the dispatched
    input's own `at` on the target log, compared strictly (an equal instant is late). Times are
    compared as normalized UTC keys; any other shape fails closed.
  - Durable child-report wakes (key only, no binding): no point is known, so no person steer into
    the child's run counts; its start inputs still do.
- Multi-hop child-report wakes (a): kept as #4917 designed it. A report from an owned local
  FullAccess child propagates only after the child's exact run verifies recursively
  (`issue_4917_local_full_access_child_wake_provenance_positive_and_fail_closed_negatives` case 1,
  "Person-started FullAccess P -> local FullAccess L -> origin.report wakes P ... C auto-admits").
  Remote peer reports, lower-privilege, steered/compromised and unowned children stay fail-closed
  (same test, negatives 1-4). The report text is never trusted; only the verified run behind it is.
  This change adds the dispatch point to that recursion, so a person's later steer into the child
  cannot vouch for a report the child already sent.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-cua-provenance-steer-wake | CUA provenance steer/wake lane | this fix | see PR (2026-12-11) |

## Verification Proofs
- GREEN on the branch: `cargo test -p goat2-host-cua --lib` (825 passed, 10 ignored);
  `cargo test -p goat2-host-mcp-dispatch --lib cua::desk` (16 passed: the 3 new tests, the #4917
  suite, wake lifecycle and launder regressions). Further commands and results are in the PR body.

## Open Gaps
- A person card opened in Turn 1 (kept past the run end since #5064) stays open until answered,
  Stop or expiry, even when the person's Turn 2 is admitted without asking. If the live "Turn 2
  prompts" were those kept Turn 1 cards, this change does not close them.
- `thread.send` follow-ups have no durable fallback (in-memory binding only): after eviction or a
  restart a run started only by such a follow-up asks (fail-closed, unchanged).
