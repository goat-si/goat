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
2. **Retain contiguous unphased trailing assistant replies in Web `turnFolds.ts` & Zen mode**, clamped to the active `steerSegments` boundary (`segmentStart`) and excluding explicit `phase === "commentary"`, so already-persisted multi-segment logs stay visible without breaking `steerBottom.test.tsx` or `deriveSupersededAttemptFolds`.
3. **Scope `table { width: max-content }` to wide (`>= 60rem`) breakout-eligible thread panes**, restoring `width: 100%` everywhere else (640–900px panes, bot timelines, right panels, full width) and adding `observeContent="horizontal"` + subtle resting horizontal scrollbar when overflowing.
4. **Add dedicated unlisted `thread.set_model` MCP tool** routed over `SURFACE_PATHS` (`MESH_CAP_REMOTE_SET_MODEL`), keeping `prompt-budget` at `+0 B` (`15206 / 15206`) and moving pure JSON summary helpers (`thread_fold_state`, `thread_summary_json`, `thread_full_json`, `project_summary_json`, `card_json`) from `goat2-host-core` to `goat2-host-ports` so `host-core-src-lines` stays net `<= 0`.

## Active Branches/SHAs
| Branch | Owner | Scope | Tip SHA |
|---|---|---|---|
| `goat2_fix-antigravity-acp-full-audit` | Antigravity ACP audit lane | Slices 1–4 (ACP projector/protocol, Web fold & tables, `thread.set_model` MCP + Pen 2) | Pending commit |

## Verification Proofs
*(Updated after final verification pass on HEAD.)*
- `NOT RUN:` Full verification pending completion of Slice 4 tests and multi-round independent review.

## Open Gaps
- `session/fork` (`EngineFactory::fork`) remains unimplemented in `goat2-engine-acp`; `can_fork_thread` is now honestly `false` so portable fork runs reliably.
- `autoReview` metadata is parsed (including structured `{type, detail}` triggers) and preserved on `ToolState`; UI badge presentation remains a separate product slice.
