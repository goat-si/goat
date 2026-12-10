# Antigravity ACP Audit, Multi-Segment Turn Folding, Table Layout & `thread.set_model`

## Goal
1. Eliminate assistant reply clipping/swallowing into the collapsed `Worked for ...` turn fold when an ACP runtime emits multiple consecutive assistant segments (distinct step-keyed `messageId`s, late `tool_call_update` completions, subagent completion updates, or completed turns ending in URLs/brackets) without an intervening tool call.
2. Fix right-edge Markdown table clipping in GOAT 2 thread timelines (especially 3–4 column comparison tables at 640–900px pane widths) and overflow containers (`WorkLog`, `WorkerPanel`) while preserving wide-table right-gutter breakout at `>= 60rem` (1440px).
3. Close verified Antigravity ACP protocol gaps (`autoReview` structured `trigger` object parsing, `elicitation/create` `qN_other` folding for `required` & `MultiChoice` fields, `category == "model"` + `setup.models` `SetModel` fallback & video detection, ACP v2 array `agent_message`/`agent_thought` & `wake.rs`, `usage_update` deferred-finalize timer preservation, `can_fork_thread` honesty, per-server `forceAllToolsEager` for `"goat"`, leading whitespace-only delta guard).
4. Expose existing-thread model and reasoning-effort switching (`thread.set_model`) over GOAT MCP (both locally and over Pen 2 `SurfaceWrite`) while keeping conversation history and worktree intact and staying strictly within `prompt-budget` (`15206`) and `host-core-src-lines` (`152090`).

## Baseline & Audit Evidence
- Baseline commit: `3aaaf1a367f` (`origin/goat2`, 2026-12-10).
- **Observed / Inferred Findings (`path:line` on baseline)**:
  - `crates/goat2-engine-acp/src/items/projector/mod.rs:471-480`: `TurnProjector::append_segment` closed an open assistant segment with `phase: None` whenever `messageId` changed (`open != new`) even when zero tools intervened; only the final trailing segment received `FinalAnswer` in `finish()`, causing the timeline to fold the main multi-section reply behind `Worked for ...`.
  - `crates/goat2-engine-acp/src/items/projector/updates.rs:55-62` & `crates/goat2-engine-acp/src/subagents.rs:489`: late `tool_call_update` / subagent completion updates closed open assistant segments while writing the tool/subagent back at its earlier launch ordinal.
  - `crates/goat2-engine-acp/src/items/projector/updates.rs:213-218`: `finish(Completed)` suppressed `FinalAnswer` whenever `MarkdownScan::unfinished()` tripped on a trailing URL or unclosed `[`.
  - `apps/web/src/v1/seam/goat2/timeline/messages-timeline/turnFolds.ts:348-377` & `apps/web/src/v1/components/chat/MessagesTimeline.toolCallVisibility.ts:124-139`: hid every non-terminal `assistant_message` without explicit `phase === "final_answer"` even when contiguous with the terminal reply inside the same steer segment.
  - `apps/web/src/v1/seam/v1-entry.css:264-321`: unconditional `table { width: max-content; min-width: 100%; }` inside `[data-goat2-timeline-root]` forced 4-column prose tables with `max-width: 22rem` cells to expand past 1100px inside 760–900px panes; `MarkdownTable.tsx:67` omitted horizontal resize observation and `WorkLog.tsx` / `BotMarkdown.tsx` / `botHome.css` lacked `min-w-0` guards.
  - `crates/goat2-engine-acp/src/agents/antigravity_protocol.rs:81-95`: `parse_auto_review` only read string `trigger`, dropping structured `{type, detail}` objects.
  - `crates/goat2-engine-acp/src/elicitation.rs:321,380-409`: skipped `<id>_other` folding on `required` and `MultiChoice` fields and dropped mixed known+custom multi-select answers.
  - `crates/goat2-engine-acp/src/engine/shared_rpc.rs:527-532`: incremented `finalize_generation` before checking `counts_as_activity`, allowing non-activity `usage_update` frames to invalidate deferred-finalize timers.
  - `crates/goat2-engine-acp/src/capabilities.rs:119`: advertised `can_fork_thread = init.session_fork` despite `EngineFactory::fork` being unimplemented, routing to `ForkStrategy::Native` instead of portable fork.

## Decisions
1. **Coalesce consecutive assistant `messageId`s with no intervening tool** (`Segment.work_intervened`), preserving `m1 -> tool -> m2` splitting while eliminating artificial splits and duplicate `\n\n` seams; keep `TextDelta` concatenation byte-identical to `ItemCompleted.text`.
2. **Retain contiguous unphased trailing assistant replies in Web `turnFolds.ts` & Zen mode**, clamped to the active `steerSegments` boundary (`segmentStart`), stopping at superseded attempt boundaries, and excluding explicit `phase === "commentary"`, so already-persisted multi-segment logs stay visible without breaking `steerBottom.test.tsx` or `deriveSupersededAttemptFolds`.
3. **Scope `table { width: max-content }` to wide (`>= 60rem`) timeline containers** (excluding the docked/sheet right panel), restoring `width: 100%` below `60rem` so 4-column comparison tables wrap cleanly at 640–900px while 12-column wide tables still scroll cleanly across 900px/1440px (including `wide`, `full`, and `bot` panes) and keep right-gutter breakout at 1440px; add `observeContent="horizontal"` and a subtle resting horizontal scrollbar when overflowing.
4. **Add dedicated unlisted `thread.set_model` MCP tool** routed over `SURFACE_PATHS` (`MESH_CAP_REMOTE_SET_MODEL`), keeping `prompt-budget` at `+0 B` (`15206 / 15206`) and moving pure JSON summary, schedule conversion, and runtime-mode helpers from `goat2-host-core` to `goat2-host-ports` so `host-core-src-lines` stays well under ceiling. Pre-key decode + `model_shape_hint` + blank/length checks run in `call_pipeline.rs`; local/remote command keys are namespaced via `mcp_command_key` / `remote_command_key`; permission/Plan-mode option smuggling is rejected while option-based Plan mode is preserved across model switches; primary bot session threads are refused (directing to `bot.update`); and cross-provider switching is refused while any target thread has an active run (`provider_switch_busy`).

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `goat2_fix-antigravity-acp-full-audit` | Antigravity ACP audit lane | Slices 1–4 (`d015ad4d979` + C-Gate R1 fixes `41a0fe051b6` + merge `origin/goat2` `fb051607200`) | See git HEAD |

## Independent Review (C-Gate)
- **Round 1 (`d015ad4d979`)**: `REQUEST_CHANGES` — 0 P0, 5 P1 (`call_pipeline.rs` pre-key decode & blank `clientRequestId`, global `DedupeCache` key namespacing, Plan-mode option anti-smuggling & preservation, primary bot thread refusal, active-run cross-provider guard across all callers), 3 P2 (superseded attempt boundary in Web turn folds/Zen mode, fence-before-reads in `mcp_thread_set_model`, negative/boundary test coverage).
- **Round 2 (`41a0fe051b6`)**: `APPROVE` — 0 P0, 0 P1, 0 P2.

## Verification Proofs
*(Run fresh on merged HEAD prior to PR open)*:
- `cargo fmt --check`: PASS
- `cargo clippy -p goat2-engine-acp -p goat2-host-api -p goat2-host-peer -p goat2-host-ports -p goat2-host-mcp-catalog -p goat2-host-mcp -p goat2-host-core -p goat2-host --all-targets --locked -- -D warnings`: PASS (0 warnings)
- `cargo test -p goat2-engine-acp`: PASS (614 unit tests + all integration suites including 49/49 `tests/antigravity.rs`)
- `cargo test -p goat2-host-api -p goat2-host-peer -p goat2-host-ports -p goat2-host-mcp --lib`: PASS (`goat2-host-api` 42/42, `goat2-host-ports` 198/198, `goat2-host-mcp` 237/237)
- `cargo test -p goat2-host-core --lib thread_set_model`: PASS (3/3)
- `cargo test -p goat2-host-core --lib instructions`: PASS (30/30)
- `cargo test -p goat2-host-core --lib remote_dispatch`: PASS (92/92)
- `pnpm --filter @goat2/web exec vitest run src/threads/steerBottom.test.tsx src/bot-home/botChatRows.test.ts`: PASS (14/14)
- `pnpm --filter @goat2/web exec vitest run --project browser src/v1/seam/components/chat/MarkdownTableLayout.browser.test.tsx`: PASS (7/7)
- `pnpm --filter @goat2/web exec playwright test e2e/chat-rich-block-alignment.spec.ts`: PASS (10/10, visually verified rendered 900px and 1440px screenshots)
- `pnpm -r typecheck`: PASS
- `pnpm check:ratchets`: PASS (all 40 ratchets green, `prompt-budget: 15206/15206`, `react-compiler-bailouts: 0/0`)
- `pnpm check:i18n`: PASS (0 missing, 0 problems)
- `python3 scripts/v1-lift.py --check`: PASS (0 problems)
- `node scripts/check-discipline.ts origin/goat2 HEAD`: PASS (0 findings)
- `NOT RUN:` Full cross-platform `cargo test --workspace` (deferred to CI / wave full run), `apps/mobile` Hermes simulator suite (no `apps/mobile/` files changed).

## Open Gaps
- `session/fork` (`EngineFactory::fork`) remains unimplemented in `goat2-engine-acp`; `can_fork_thread` is now honestly `false` so portable fork runs reliably.
- `autoReview` metadata is parsed (including structured `{type, detail}` triggers) and preserved on `ToolState`; UI badge presentation remains a separate product slice.
