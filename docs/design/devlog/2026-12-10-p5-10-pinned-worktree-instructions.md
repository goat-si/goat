# P5-10 Pinned worktree instructions

## Goal
Agents whose thread runs in a GOAT-managed worktree get short, pinned disk rules (build in the
worktree's own output folders, targeted builds first, leave other worktrees and shared caches alone,
clean up scratch), followed by the repository's own `worktree.agentRules` from `goat.json`. Threads in
the shared checkout or in an existing worktree GOAT does not manage get nothing new. Settings > Storage
shows a read-only preview of the built-in block.

## Baseline & Audit Evidence
- Baseline `origin/goat2` 9987bb71b2 (observed): no `agentRules` or pinned worktree text in
  `crates/goat2-host-worktree`, `crates/goat2-host-projects`, `crates/goat2-host-core/src/core/instructions.rs`,
  `crates/goat2-contracts/src/project.rs` or `apps/web/src/settings/` (`rg -i 'agentRules|agent_rules|pinned.?worktree'`
  matched only unrelated provider adapter code).
- GOAT 1 `packages/v1/contracts/src/goatProjectFile.ts:90-137` has worktree defaults but no agent rules (reviewer, R1).
- Ratchet headroom at baseline (observed, `pnpm check:ratchets`): prompt-budget 15206/15206,
  host-core-src-lines 152078/152090.

## Decisions
- Contract: `GoatProjectFile.worktree.agentRules`, a string or a list. Sizes are clamped (16 rules, 400
  characters each, 2,000 total) instead of rejected, so an oversized value never invalidates the rest of
  `goat.json` (setup scripts keep working). Wrong types and `null` are refused like the other fields.
  Each rule becomes one line (control characters and whitespace runs become one space).
- The text lives in `crates/goat2-host-worktree/src/worktree/agent_rules.rs`; host-core only carries
  `SessionInstructionsContext.worktree_block` (no string literals), so the resident prompt budget is
  unchanged for every session and the block exists only for managed worktree threads.
- Trust (review R1 P1): repository rules are labelled as checked-in repository text, ranked below GOAT's
  instructions and the user's requests, and `<`/`>` become `‹`/`›` so a rule cannot close or open a tag.
- I/O (review R1 P1): `goat.json` is read on a blocking thread, only when it is a regular file (no symlink,
  FIFO or device; Unix opens with `O_NONBLOCK | O_NOFOLLOW`) of at most 256 KiB.
- Preview: `packages/contracts-rs/src/worktreeAgentRules.ts` mirrors the formatter; both sides are tested
  against `packages/contracts-rs/test/worktreeAgentRules.fixture.json`. On a remote machine's Storage page
  the preview carries a note that the machine adds the rules of the version it runs (review R1 P2).

## Branch
`goat2_p5-10-pinned-worktree-instructions` (R1 head 963bdfcc96; fixes on top).

## Verification
See the lane report for the exact commands and results on the final head.

## Open
- The preview shows the built-in block only; a per-project preview of `worktree.agentRules` needs a host
  read of each project's `goat.json` (no web reader exists yet,
  `apps/web/src/v1/seam/lib/goatProjectFileDefaults.ts`).
- Repository rules ride in the system prompt with a lower-precedence label; moving them to a separate
  lower-priority message is a possible follow-up.
