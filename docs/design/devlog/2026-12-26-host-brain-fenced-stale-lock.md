# Bot chats stay refused with `brain_fenced` after a desktop joins

## Goal

After a desktop is added to a person's computers, the GOAT bot's main chat keeps taking messages, or
says exactly why it cannot, and it opens again by itself once the cause is gone. Nobody has to run
`goat2 host restart --force` and lose running work. A computer that is not the Hub's owner, or whose
lease no quorum confirms, still refuses every bot write.

## Baseline & Audit Evidence

Baseline `8bb2f7c8a7a067eb5ec3ea06e6d4f7c20f03f1e3` (`goat2`, 2026-12-26). All line numbers below are at
that commit. `AH` = `crates/goat2-host-bot/src/bot/auto_hub`.

Reported (2026-12-26, an external beta tester's computer, relayed by the mobile coordinator): right
after a new Desktop and the nightly mobile app were installed, every message to the GOAT bot's main
chat reached the host, waited about 5 s and was refused with `failed_precondition (brain_fenced)`, for
about 50 minutes. No raw log line, thread id or Hub state was available, so **which of the causes
below hit that computer is not known**.

Observed now, on unmodified code, with new regression tests:

| Test | Failure before the fix |
|---|---|
| `owner_keeps_writing_while_a_granted_desktop_never_joins` | `no independent Hub replica available` |
| `a_committed_grant_is_finished_after_the_owner_became_more_active` | `Previous Hub adoption is unresolved` |
| `an_open_voter_change_does_not_stop_the_owners_lease` | `VotersChanging { version: 3 }` |

### Wiring

| # | Site | Role | Clears by itself before this change |
|---|---|---|---|
| 1 | `crates/goat2-host-core/src/bot/runtime/admission.rs:35` | `hub_unavailable`: assigned, but the control record is not active or not automatic | When the record runs again |
| 2 | `crates/goat2-host-core/src/bot/runtime/admission.rs:49` | `Admission::enter` refuses on `hub-writes.frozen` | On `thaw` only |
| 3 | `crates/goat2-host-core/src/bot/runtime.rs:416,428` | `BotWrite::admit` / `effect`: `brain_fenced` for tool calls | With 1 and 2 |
| 4 | `crates/goat2-host-core/src/bot/hooks/work_ledger.rs:68` | `start_ticket`: `brain_fenced` for a bot's child starts | With 1 and 2 |
| 5 | `crates/goat2-host-core/src/core/actor/bot_write.rs:108-190` | Mailbox admission of every bot message, and the text a person sees | With the causes below |
| 6 | `crates/goat2-host-core/src/core/commands/execute_2_3.rs:680` | Only `remove_worktree` past its call deadline, not a chat message | Per call |
| 7 | `AH/barrier.rs:51` from `AH/formation.rs:542` | The only production `freeze` | See 8 and 9 |
| 8 | `AH/barrier.rs:55` from `AH/formation.rs:497` | `thaw` when a fresh drain fails before the seal | Yes |
| 9 | `AH/barrier.rs:55` from `AH/formation.rs:479`, called at `AH.rs:627` | `thaw` by `recover_admission` | **No**: one refused try is remembered as done until the Hub's key changes |
| 10 | `AH/formation.rs:609` | A sealed desktop whose rank was overtaken never finishes joining | **No**, also not after a restart |
| 11 | `AH/transfer/replication.rs:68,274` | A lone owner with a grant for a desktop that never joined cannot reserve a write | **No** |
| 12 | `AH/transfer/standby.rs:208`, `AH/transfer.rs:723` | A prepared move is called off only while its copy is pending, and an adoption never | **No** while the target is away |
| 13 | `crates/goat2-control/src/node/membership.rs:435` | No lease renewal while a voter change is open | **No** while a new voter does not answer |
| 14 | `crates/goat2-host-bot/src/bot/pool_brain_auto.rs:347` | On-demand lease renewal gives up after `BRAIN_RENEW_EVERY` (5 s) | When the leader answers |
| 15 | `crates/goat2-host-service/src/host_restart.rs:414`, `crates/goat2-host-core/src/core/host_services.rs:304` | Restart refuses while threads are busy | Never reads `bot-work-ledger.json` |

The wait of about 5 s: row 14 is the one admission step with exactly that bound. It runs only after the
local lease ended, and the chat can still look ready then, because the clients' phase does not look at
the lease. Rows 11 and 13 refuse at once, so they explain a refusal that lasts, not the wait. Inferred
from reading the code.

A stuck freeze (rows 2, 9 and 10) reports the Hub as preparing, and `send_owner.rs:51` refuses a
person's message as `not_available` before the mailbox. It reaches `brain_fenced` through the bot's tool
calls, child starts, wakes and routines.

## Decisions

1. **Lone owner with a pending grant (row 11).** `solo()` no longer needs `grant.is_none()`. It already
   needs this computer to be the only admitted member, the only voter, the owner of a ready Hub and to
   have no certified copy anywhere, and it still proves the lease at the quorum for each write. When the
   desktop does join, `prepare` reserves a new revision for it and copies everything.
2. **Committed grant, overtaken rank (row 10).** The leader answers `adopt` for the desktop its record
   already granted, and accepts the identical grant again without comparing ranks. The staging step
   still compares them and keeps the owner's bots if they are newer. Because of decision 1 the owner now
   accepts messages while the desktop is away, and a cleared chat ranks as never used. So before its
   first write under a grant the owner notes where each chat's log ends (`AH/transfer/adoption.rs`, slot
   `granted`). Anything a person does past that point, a clear included, ranks above every other computer's
   bots, whatever the two clocks say. A routine's fresh session past it neither counts nor hides anything.
3. **Seal without a grant, overtaken rank (row 10).** With a leader that follows decision 2 (new hello
   capability `hub/adoption_receipt/1`), `adopt: false` proves that no grant is committed, so the desktop
   joins as any other. With an older leader it stays closed, as today. The leader remembers that answer and
   refuses a Grant of the same desktop that was still on its way, until it invites that desktop to adopt again.
   Both run under the `transitions` lock, and a delayed request does not outlive the leader's process, so
   the note stays in memory.
4. **Recovery is tried on every pass while writes are frozen (row 9).** The conditions of
   `recover_admission` do not change.
5. **A dead move is called off in every phase before its commit (row 12).** 60 s of failures for a move a
   person asked for, as today for its copy, and 15 min for an adoption, because calling that off gives up
   merging the desktop's history. Every uncommitted transfer counts: pinned or adoption, copy pending
   (`dirty`) or already certified (`clean`). `advance` can replace the owner's vote and then fail, so
   the view the pass started with is stale. Right before the abort, and still under the coordinator's
   `transitions` lock, the record is read again. The abort is skipped unless this computer leads with a
   fresh quorum, the same operation is still pending, the membership is uniform and the Hub's owner is
   in it as a voter. No other code changes the voters of an automatic record without that lock
   (`AH.rs:847`, `AH/voters.rs:298`, `AH.rs:900`), so nothing moves between the read and the abort. A commit
   whose reply was lost has raised the generation, and the abort names the old one.
6. **Lease commands during a voter change (row 13).** In an automatic record, brain lease acquire and
   check, and the Hub's dirty and clean entries, are written while the voters change, if every voter of
   both sets recorded the format. Prepare, abort and commit still wait, because they decide what the
   voter change is for. Commit needs both majorities, so this confirms nothing a partition could deny.
7. **Messages.** The person's text names the cause, read from the current state (`HubNow` in
   `crates/goat2-host-ports/src/bot/brain_fence.rs`). The refused reason
   and the time it took go to the host log as a warning. Until now they were logged at debug only.
   One helper in host-core chooses the text. The mailbox (row 5) uses it for `brain_fenced`, and
   `send_owner.rs:18` uses it for the `not_available` a person gets while the Hub is frozen or moving. The
   mailbox logs each refused message of a person once, with the exact reason and the elapsed time, and
   `send_owner.rs` logs the ones it stops. Tool
   calls and child starts keep the exact reason in their own error.
8. **No manual thaw command.** It could only skip the proof that no other computer owns the bots.
9. **`goat2-client-ffi` keeps its schema.** `RpcResponseReceived` is an enum variant that the iOS client
   destructures by position, so a new field breaks its source. Follow-up below.

## Active Branches/SHAs

| Branch | Scope | Tip |
|---|---|---|
| `fix/host-brain-fenced-stale-lock` | This entry | see the pull request |

## Verification Proofs

Observed on macOS, on this branch before its commit:

- Red first. The three tests in the baseline table failed on unmodified code. With only the matching
  production lines disabled, `a_refused_recovery_is_tried_again_on_the_next_pass`,
  `a_seal_without_a_grant_joins_plainly_only_if_the_leader_can_tell` and
  `a_certified_move_is_called_off_when_its_target_stays_away` failed too.
- Code review round 1 found one P1 and two P2. With only the matching production lines disabled,
  `an_older_seal_never_replaces_what_the_owner_accepted_and_cleared_since` failed because the older bots took
  the Hub, and `a_grant_that_arrives_after_its_refusal_is_not_committed` failed because the late grant was
  committed. Both pass now. The third finding was a test that depended on timing; the limits are now
  checked without a clock.
- Code review round 2 found one P1 and one P2. The first version of the fix above compared times of two
  computers. `what_a_person_does_after_a_grant_outranks_its_bots_whatever_the_clocks_say` failed on it and
  passes now that the order of the owner's log decides. The text for an unavailable Hub no longer claims
  that the computer is disconnected.
- The results on the final commit are in the pull request.

NOT RUN: a real two-computer join over Pen, Linux, the full workspace suite and the opt-in CI jobs.

## Open Gaps

- The tester's exact cause. The new warning in `host.jsonl` names it if it happens again.
- A committed move whose new owner disappears before it installed the copy stays closed until that
  computer returns. The old owner must not write then.
- A control record that fails to start after a desktop retired its own record stays failed until the
  host restarts.
- `reason` is dropped at `crates/goat2-client-ffi/src/native_client_ffi/ingest/parser.rs:212`. Adding it to
  `RpcResponseReceived` needs a change to the iOS mapping in the same pull request.
