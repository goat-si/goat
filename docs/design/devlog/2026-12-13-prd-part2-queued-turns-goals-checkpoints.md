# PRD Part 2: Queued Turns, 1-Click Goal Controls, Side Chat Create & 65% Pre-Compaction Context Fork

## Goal

Ship vertical end-to-end support across contracts, host/MCP/peer/WS, `@goat2/client`, and the Web UI (9 locales) for:
1. All 5 queued-turn RPCs (`hold_queue`, `reorder_queued`, `edit_queued`, `cancel_queued`, `list_queued` / MCP `queue.{hold,reorder,edit,cancel,list}`) with monotonic persisted `queueRevision` CAS (`expectedQueueRevision` + `queue_revision_mismatch` recovery).
2. 1-Click Goal control (`goal_control` / MCP `goal.{pause,resume}`) plus automatic goal pause on `USER_STOP` (`StopThread` / `StoppedBy::Person`), leaving non-person stops untouched.
3. Dedicated `create_side_chat` (`thread.side_chat.create`) with sequential `"Side N"` titles and depth-1 enforcement, plus 65% context fork pre-compaction (`pre_compact_fork` / `thread.pre_compact_fork`) and a redacted 9-section structured checkpoint summary delivered once via `HandoffStrategy::CheckpointSummary`.
4. Strict invariants: `crates/goat2-host-core/src/` net production lines `<= 0` (ceiling `110,330`), zero modifications to `crates/goat2-host-checkpoint/` (owned by sibling lane), and clean-room public hygiene.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` @ `f5ffafa7251` (2026-12-13), `host-core-src-lines`: `110,329 / 110,330`.
- Dual A-Gate reviews (`antigravity / gemini-4-neon`, `full-access`) identified and resolved before Build:
  - Allow `LogEvent::ProviderSwitched` with `HandoffStrategy::CheckpointSummary` on fresh forks (`card.forked_from.is_some()`), suppress `portable_fork_payload` when `CheckpointSummary` is pending to prevent double-injection, and scrub every extracted fragment + final rendered markdown against `ApprovalValues`, stored provider secrets, and `blobs/` paths.
  - Persist monotonic `queueRevision` alongside `held_queues` (`QueueHoldStore`) so revisions never regress across host restart; mark `Command::ListQueued` `read_only` in admission/dedupe; guard wire-only card overlay fields inside `if card.machine.is_none()`.
  - Wire every `@goat2/client` export into production `apps/web/` callers (0 orphan exports), keep `BotChat.tsx` under 1000 lines via `useQueueControl.ts`, fix nested `<button>` DOM structure in `ComposerQueuedMessages.tsx`, and add all thread-scoped frames to `REMOTE_THREAD_OPS`, `REMOTE_FORWARDED_WRITES`, `FakeHost`, `goat2-host-peer`, and `goat2-host-ws/phone_policy.rs`.

## Decisions

- Extracted pure side-chat creation/rendering, queue-policy, queue-revision persistence (`QueueHoldStore`), goal-control helpers, and 9-section pre-compaction summary logic upward into `crates/goat2-host-ports/src/core/` so `crates/goat2-host-core/src/` shrank net `-51` lines (`110,278 / 110,330`).
- Preserved `crates/goat2-host-checkpoint/` untouched (`0` diff) to maintain lane isolation.
- Placed the 65% pre-compaction fork action inside the `ContextUsageRing` popover to preserve the composer footer layout and Recessed Precision monochrome styling (`var(--goat2-...)` tokens only, 0 raw hex).

## Active Branches/SHAs

| Branch | Owner | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/28b16999` | PRD Part 2 lane | Contracts, host-ports/core/peer/ws/mcp, `@goat2/client`, Web UI + 9-locale i18n + tests | `fbcdfea475` on `f5ffafa7251` (2026-12-13) |

## Verification Proofs

Observed on `fbcdfea475` (after Dual C-Gate Round 1 P0/P1 fixes and Round 2 `PASS` sign-off from both reviewers):
- Dual C-Gate Review 1 (Rust Contracts, Host, MCP, Security & Invariants): `PASS` (0 P0/P1)
- Dual C-Gate Review 2 (`@goat2/client`, Web UI, Design System, 9-Locale i18n & Hygiene): `PASS` (0 P0/P1)
- `cargo fmt --all -- --check` -> PASS
- `cargo clippy -p goat2-contracts -p goat2-host-api -p goat2-thread-store -p goat2-host-ports -p goat2-host-peer -p goat2-host-ws -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-mcp-dispatch -p goat2-host-core -p goat2-host --all-targets -- -D warnings` -> PASS (0 warnings)
- `cargo test -p goat2-contracts --test generated --test roundtrip` -> PASS (6/6 + 45/45)
- `cargo test -p goat2-thread-store -p goat2-host-ports -p goat2-host-peer -p goat2-host-ws -p goat2-host-mcp-catalog -p goat2-host-mcp --lib` -> PASS (`goat2-host-ports`: 254/254)
- `cargo test -p goat2-host --test prd_part2_queue_goals_precompact --test orch_v2_queue_and_receipts` -> PASS (3/3 + 11/11)
- `pnpm -r typecheck` -> PASS
- `pnpm --filter @goat2/contracts-rs test` -> PASS
- `pnpm --filter @goat2/client test` -> PASS (253 files / 2,389 tests)
- `pnpm --filter @goat2/web exec vitest run src/threads/QueuedMessages.test.tsx src/threads/ContextUsageRing.test.tsx src/sideChat/sideChatPort.test.ts src/sideChat/remoteSideChat.test.tsx` -> PASS (4 files / 36 tests)
- `pnpm --filter @goat2/web exec playwright test e2e/prd-part2-queue-goals-precompact.spec.ts e2e/queued-system-steer.spec.ts` -> PASS (2/2)
- `pnpm run check:i18n` -> PASS (9 languages, 10,479 keys, 0 missing, 0 hardcoded)
- `python3 scripts/check-frontend-layers.py` -> PASS (0 violations)
- `pnpm run lint:oxlint` on all 13 touched TS files -> PASS (0 warnings, 0 errors)
- `pnpm run check:ratchets` -> PASS (`host-core-src-lines: 110,290 / 110,330`, net `-39` vs baseline `110,329`; `file-lines-over-1000: 0 / 0`; 8 ratchets improved, 0 regressions)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> PASS (0 findings)
- `NOT RUN: cargo test --workspace` (full workspace Rust tests — scoped to touched crates + integration tests; CI opt-in labels frozen during merge freeze)
- `NOT RUN: apps/mobile` tests (no `apps/mobile/` files changed)

## Open Gaps

- Open Ready PR (merge freeze: `0` `ci:*` labels, `merge=false`), upload UI screenshots via `scripts/pr-evidence-upload.sh`, link & watch Fast CI.
