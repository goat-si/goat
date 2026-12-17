# Board: join after a sidebar reparent, off-board messaging rule, board_only wake guide (#6220)

## Goal
A thread that moves itself under another thread with `thread.organize` reparent can `board.join` that
thread's board even when the owner never used a board tool; a refused join still creates nothing.
Agents keep using `thread.send` to hand work to independent threads outside their boards, and
the `board.post` guide says what wakes a `board_only` owner.

## Baseline & Audit Evidence
- Baseline: `origin/goat2` at `e75a058c83`.
- Reported (issue #6220): after `thread.organize` reparent A under B, `board.join({boardId: "brd_" + B})`
  answers `not_found` / "no such board".
- Observed (read at `e75a058c83`): boards are created only by the owner or a direct execution child
  (`board/access.rs` `ensure_tree_membership`); `prepare_join` ended with
  `roster(...).ok_or(NotFound)` after passing its tree, history, runtime-mode checks.
- Observed: the UI join (`crates/goat2-host-ws/src/ws/board.rs` `join_thread`) already creates a missing
  board after its own checks, so creation on a permitted join has a precedent.
- Observed: `messaging_rule(true)` (`crates/goat2-host-core/src/core/instructions.rs`) rendered
  "`thread.send` only steers a busy child.", dropping the any-thread messaging scope.
- Observed: `BoardEffectiveWakePolicy::for_new_board(None)` is `board_only` by design
  (devlog `2026-12-16-board-hotfix-boardonly-dedup.md`; pinned by
  `crates/goat2-board/tests/store_wakes.rs` `a_new_board_is_board_only_unless_its_link_is_escalation_only`
  and `a_board_only_owner_reads_a_routine_post_to_it_from_the_board`).
- Observed: no invite primitive in `crates/goat2-board` or the `board/` MCP dispatch.

## Decisions
- `prepare_join` creates the owner's board only after every existing check passed; `create_board` refuses a
  caller in another partition before writing. A sidebar-placed joiner has no parent link to the owner,
  so the board is `board_only`, the same default as every new board.
- `not_found` from MCP `board.*` says how a board comes to exist (`errors::explain_not_found`).
- Messaging rule with board tools: "`thread.send` for a busy child or off-board threads." The
  orchestration section had 18 B left under its 2,000 B ceiling (`instructions_tests.rs` tier1 test), so
  the mode scope stays with `thread.send` itself; `prompt_budget.json` refreshed (+13 B on the four
  profiles that list the board tools; `minimal` unchanged).
- Invite without a sidebar move (issue request 2) is out of scope: it needs a new public MCP
  primitive; left as a follow-up in the PR.
- Review round 1 (Astra 6.3, P1): `board.join` now takes the same Hub write admission
  (`begin_board_write`) as `board.post`, because a join can create a bot's board and writes a
  membership; a frozen Hub answers `board_frozen` (retryable) and creates nothing. The P2s made the
  `board.post` guide exact (the `escalation_only` creator exception; members cannot broadcast) and
  scoped the join creation promise to the owner's host (a join forwarded from another machine does not
  create the board).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| lane branch | Board lane 8 | #6220 | `3f8ee3596e` red tests, `c46bdd47d2` fix (2026-12-17) |

## Verification Proofs
- Red on the base code (tests at `3f8ee3596e`, fix not applied):
  `cargo test -p goat2-host --test board_mcp -- a_thread_moved_under` failed first on the pre-join
  `board.read` hint (message was only "no such board"). A scratch copy of that test without the hint
  assertion (never committed) then failed at the join itself: `board.join` answered `not_found`
  "no such board". `cargo test -p goat2-host-core --lib messaging_rule_keeps` failed on "only steers a
  busy child".
- Red before the round 1 guard: `hub_freeze_refuses_a_join_that_would_create_a_bot_board` -> the join
  succeeded on a frozen Hub (membership in the main bot's new board); green after the guard.
- Green and gate results: see the PR description for the exact head.

## Open Gaps
- Invite or approval flow for an independent thread without a sidebar move (issue request 2).
