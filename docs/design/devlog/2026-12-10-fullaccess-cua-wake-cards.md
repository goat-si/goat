# FullAccess computer use and approval cards when a report wakes the thread

## Goal
On a FullAccess thread the person is driving, foreground computer use works even when a remote
report, a pull request watch update or a child report arrives seconds after the person's message.
An open "Allow GOAT foreground computer use?" (or app approval) card stays open until the person
answers it, stops the thread, or it expires; a report waking the thread never dismisses it.

## Baseline & Audit Evidence
Baseline `origin/goat2` b9b3010414 (2026-12-10).

- Reported (owner, live coordinator, 2026-12-10): FullAccess coordinator got
  `foreground_not_approved`; a foreground card asked for with a 15 minute expiry showed
  "Dismissed Allow GOAT foreground computer use? request · GOAT" seconds after a lane report
  (cc-02 Completed) arrived.
- Observed (RED on b9b3010414, tests below): bug 1 reproduces: `full_access_run` is false for a
  person's FullAccess run once a remote report and a host System wake are steered into it. Bug 2
  reproduces: the card is resolved `cancel` with text "the run ended" when the asking turn ends;
  the report then starts the next run, which is why the dismissal looked tied to the report.
- Inferred from code (b9b3010414):
  - `crates/goat2-host-cua/src/cua/desk_log/log_reads.rs` `inspect_run_inputs_in` returns
    `Unauthorized` for any run input that is neither person, verified agent nor (when allowed)
    child wake, so one relayed report poisons the person's run.
  - `crates/goat2-host-cua/src/cua/desk_log.rs` `DeskEvents::keep` dropped System inputs, so a
    PR watch update steered into a run looked like an unknown input in the desk's view.
  - `crates/goat2-host-core/src/core/actor/finish.rs` `finish_run_body` cancels every open
    `cua_` and grant request of the run at its end, whatever the outcome.
  - The foreground and app approval ids are per (thread, run) (`desk_log/ids.rs`), so an answer
    given after the run ended decided nothing for later runs and reached no agent.

## Decisions
- Host wakes are data. New `is_host_wake_input`: an input with no author, sender, creation source
  or kind that comes from a child or remote peer (`InputSource::Child`), or is a host System wake
  keyed `pr-watch:` / `background-wait:`. In a run holding at least one person-authored input,
  such wakes never make the run untrusted, and their child-wake checks are skipped. Scheduled
  firings, Slack messages, agent sends from non-ancestors and agent-created inputs imitating a wake
  key still fail closed. `person_started_in` takes the same rule for a batched start.
- Boundary kept (#4917): a run with no person input (started only by a report or PR watch wake)
  is still untrusted remote data: no FullAccess auto-admission, foreground needs the card. Owner
  rule "never blocked because a wake woke the thread between user turns" is met by bug 2's fix:
  the card the agent opens in that wake run survives and, once answered, carries to the next run.
- Person cards (computer_use.request foreground or app approval, `is_person_cua_card`) outlive a
  run that ends `completed`, `failed` or `unknown`. An `interrupted` end (the person's Stop or
  stop-and-send) still cancels them. Other desk requests (permissions, resume, Esc stop) and grant
  requests still close with their run.
- The person's Stop (`stop_thread`, also on an idle thread) closes every person card still open
  on the thread, from any run.
- Expiry: `bot::expiry` also closes a person card whose run is no longer active once its
  `expiresAt` passed, or 15 minutes after it opened when it names none
  (`PERSON_CARD_DEFAULT_TTL_MINUTES`). An answer that arrives after that time is refused and the
  card closes `expired` at once, before the sweep. Expired decides nothing.
- Late answer: answering such a card after its run ended appends a host System follow-up
  `answer:<requestId>` so the agent wakes. It is never person-authored, so the run it starts is not
  person-started and gets no FullAccess admission. Only a foreground decision carries: the run that
  input starts records Allow once (or Decline, which wins over any Approve for the same run) under
  its own foreground request id in its `run.started` append, so the desk and
  `computer_use.request` read it unchanged. App approvals never carry (a revoke may come after the
  answer); the agent asks again. A late app Decline does carry (it also blocks `@App` mention
  admission in that run). The person's Stop drops every late approval still waiting to start its
  run (Declines stay). The carry is in memory only: after a host restart the answer still reaches
  the agent and the agent asks again.
- GOAT 1 (reported by review): `packages/v1/contracts/src/agentSurface/entries/computer_use.ts:32`
  revokes foreground at Stop or turn end. GOAT 2 deliberately keeps the card past a normal turn
  end (owner 2026-12-10) and bounds it by Stop and expiry instead.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix-fullaccess-cua-wake-dismiss | Fix-FullAccess-CUA-Wake | both bugs | see PR (2026-12-10) |

## Verification Proofs
- RED on b9b3010414 + tests: `cargo test -p goat2-host-cua --lib desk_log::log_reads` ->
  `person_run_with_concurrent_host_wakes_stays_authorized` FAILED (left Unauthorized);
  `cargo test -p goat2-host-core --lib wake_lifecycle` ->
  `full_access_person_run_keeps_foreground_when_report_and_pr_watch_wakes_steer_in` FAILED,
  `open_foreground_card_survives_report_wakes_and_turn_end_until_the_person_answers` FAILED
  (`outcome: Cancel, text: "the run ended"`); boundary tests passed before and after.
- Review round 1 (Codex gpt-6.1-terra xhigh, read-only, on c5500ae82c): P1 person-attributed late
  answer widened FullAccess admission; P1 carried AcceptForSession could undo a revoke; P1 Stop
  missed cards of ended runs; P1 answers after expiresAt accepted before the sweep; P2 first carried
  answer won over a later Decline. All fixed in the follow-up commit with tests
  (`full_access_wake_only_run_still_asks_for_foreground` extended,
  `late_decline_of_a_foreground_card_denies_the_answered_run`,
  `person_stop_while_idle_closes_a_card_left_by_an_ended_run`,
  `answer_after_expiry_is_refused_and_the_card_expires`).
- Review round 2 (same reviewer, on db7e240f6f): round-1 P1s resolved; new P1 late app Decline
  dropped so `@App` mention admission could admit the app in the answered run; new P1 a late
  approval queued behind another run survived the person's Stop. Both fixed in the next commit with
  `late_app_decline_carries_and_late_app_approve_does_not` and
  `person_stop_drops_a_pending_late_approval`. No third round (AGENTS.md: at most two).
- GREEN: see the PR body for the commands and results on the branch head.
- PR #5064 fast CI (2026-12-10, on db0d8b8de4): only `pnpm check:ratchets` failed,
  host-core-src-lines 152315 / 152090. Fixed after merging `origin/goat2` (no rebase) by moving
  the pure card logic (expiry, late answer text, carry, Stop close) and the foreground card builder
  from goat2-host-core into `crates/goat2-host-cua/src/cua/desk_log/late_cards.rs`, and folding the
  three identical card-opening blocks of `computer_use.request({ foreground: true })` into one;
  behavior unchanged. Ratchet after: 152018 / 152090.

## Open Gaps
- The late-answer carry does not survive a host restart between the answer and the next run's
  start (the agent asks again; nothing is granted wrongly).
- A late app approval does not carry; the agent opens a new card in its new run.

