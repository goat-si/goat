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
`goat2_p5-10-pinned-worktree-instructions`: R1 head 963bdfcc96, R1 fixes 352385cb4c.

## Review
- R1 (Codex gpt-6.1-terra xhigh, on 963bdfcc96): P1 trust boundary, P1 blocking read, P2 remote preview.
  Blocking read and remote preview fixed in 352385cb4c (R2 confirmed).
- R2 (on 352385cb4c): keeps the trust-boundary P1: repository text still reaches the system prompt; a
  label and bracket escaping do not lower its authority. Open, owner decision: the drivers have no
  lower-priority message channel (`Instructions.first_message_preamble` also lands in the system slot on
  Claude and Codex, `crates/goat2-engine-claude/src/engine.rs:657`, `crates/goat2-engine-codex/src/engine/start.rs:9`).
  Options: land as is (the same trust the harnesses already give checked-in AGENTS.md files), or pin
  only the built-in rules and point the agent at `goat.json` for the repository's own rules.

## Verification (observed on 352385cb4c)
- `cargo test -p goat2-contracts`: all suites pass (agent rules: 3 new lib tests, roundtrip/normalize/invalid fixtures).
- `cargo test -p goat2-host-worktree --lib agent_rules`: 9 passed (fixture parity, managed-only, legacy t3.json,
  oversized, symlink, FIFO without blocking, tag escaping, async reader).
- `cargo test -p goat2-host-core --lib core::instructions`: 29 passed (incl. prompt_budget snapshot and
  pinned_worktree_block_is_added_only_for_worktree_sessions).
- `cargo test -p goat2-host-ports --lib docs`: 9 passed.
- `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings` on goat2-contracts,
  goat2-host-worktree, goat2-host-ports, goat2-host-core: clean.
- `apps/web` vitest `src/v1/seam/goat2/storageSettings.test.tsx`: 22 passed (both projects).
- `pnpm -r typecheck`, `pnpm check:ratchets` (prompt-budget 15206/15206, host-core-src-lines 152086/152090,
  react-effect-hooks 141, manual-memo-hooks 37, use-render-phase-calls 35, v1-seam-pkg-v1-imports 201,
  react-compiler-bailouts 0), `pnpm check:i18n` (0 problems), `v1-lift.py --check` (0 problems),
  `check-discipline.ts origin/goat2 HEAD` (0 findings): pass.
- NOT RUN: whole-workspace cargo tests, macOS/Windows runs, a live engine session in a managed worktree.

## Open
- The preview shows the built-in block only; a per-project preview of `worktree.agentRules` needs a host
  read of each project's `goat.json` (no web reader exists yet,
  `apps/web/src/v1/seam/lib/goatProjectFileDefaults.ts`).
- Repository rules ride in the system prompt with a lower-precedence label; moving them to a separate
  lower-priority message is a possible follow-up.
