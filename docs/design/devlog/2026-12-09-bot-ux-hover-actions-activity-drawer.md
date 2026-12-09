# Bot Chat Hover Actions, Worker Activity Drawer, Compact Activity Panel & Antigravity Native Subagent Parsing

## Goal

Deliver a calmer, tighter, human-readable Bot & Native Subagent experience across Web (`apps/web/src/`) and Rust ACP (`crates/goat2-engine-acp/`):

1. **Hover-attached right-side bot bubble actions**:
   - Remove the permanent bottom footer bar (`[Copy] [Reply] [time]`) under bot bubbles so consecutive bubbles sit cleanly with zero vertical bloat.
   - Reveal borderless monochrome SVG icon actions (`Copy`, `Reply`, with `HintTooltip`, zero native `title=`) plus a quiet `12px` `tabular-nums` timestamp snugly attached to the right side of each bot bubble on `:hover` / `:focus-within` / copy-confirmation state (with full-width bubble top-right neutral capsule fallback for tables/code/live visuals and `@media (pointer: coarse)` touch fallback).
   - Preserve any `<AssistantStatusBadge>` (e.g. Interrupted) if present inside v1's bottom meta container while hiding duplicate Copy/time controls.
2. **Worker Activity Drawer (`WorkerPanel`) overhaul**:
   - Replace legacy `WorkFold` (which expanded all steps by default) with `WorkerActivityFold` (`<button type="button" aria-expanded="false">`, default collapsed, keyed by `${threadId}:${e.key}`), displaying duration and step count.
   - Anchor the Activity scroll viewport (`[data-worker-panel]`) to the **bottom-most latest work** on open and while pinned to bottom, respecting manual scroll-up and resetting pin state on thread switch.
   - Humanize `Latest step` (reading live `view.running` tool items first, then latest completed step, then `copy.peekStarting`) and every activity row via `workerStepPresentation.ts` + seam bridge `workerStepTools.ts` (`resolveGoatMcpItemCall` + `commandDisplayText` + leading `cd ... &&` unwrapper), eliminating raw leaks such as `goat-direct.goat_call` and `/bin/zsh -lc "..."`.
3. **Compact Activity Tab (`BotInspector` right panel)**:
   - Enforce strict **2-line max** per task row in `BotOverviewTasks` (Line 1: title + peer pill; Line 2: status/time + inline single-line compact PR chip `#N Open` or `#N +K`, `flex-nowrap`, never wrapping to 3–4 lines).
   - Cap default visible rows across the Activity tab at **2** (`BOT_TASKS_DONE_LIMIT = 2`, `BOT_ROUTINES_ROW_LIMIT = 2`, `BOT_COMPUTERS_ROW_LIMIT = 2`) with existing expand / Manage footers.
4. **Antigravity Native Subagent Parsing & Transcript Raw Text Cleanup**:
   - `crates/goat2-engine-acp/`: recognize completed/bare `invoke_subagent` titles and `tool.name`, extract `conversationId` across nested JSON shapes and `logAbsoluteUri`, resolve explicit PascalCase `Model` (ignoring `"inherit"`), add role-based child session fallback under `<profile>/antigravity-acp/brain/<parent>/.system_generated/subagents/*.json` (with UUID and canonicalize containment checks), strip `Created At:` / `Completed At:` headers on `GENERIC` tool outputs, and preserve live steps when transcript steps are empty.
   - `apps/web/src/agents/AgentTranscript.tsx`: fold parallel model tool calls with `tool_output` steps in FIFO order, preserve canonical `toolName` for v1 icon/tool classification while setting humanized `title`, strip timestamp boilerplate, and suppress raw JSON/XML/code/line-banner dumps from inline `toolSummary`.

## 4-Layer Vertical Wiring Table

| Layer | Files | Responsibility | Proof |
|---|---|---|---|
| **1. Core / Rust & Pure Logic** | `crates/goat2-engine-acp/src/agents/{antigravity.rs,antigravity_subagent.rs,antigravity_transcript.rs}`, `flavor.rs`, `subagents.rs`, `engine/session_engine.rs`, `apps/web/src/bot-home/{workerStepPresentation.ts,botChatText.ts}` | Antigravity native subagent parsing + descriptor fallback + timestamp stripping; humanized worker/MCP/shell step labels; `BotAnswer.at` | `cargo test -p goat2-engine-acp` (33/33), `workerStepPresentation.test.ts` (7/7) |
| **2. Seam / Contract** | `apps/web/src/v1/seam/goat2/botHome/{workerStepTools.ts,BotTaskPullRequestChips.tsx}`, `surfaces.ts`, `surfaces.types.ts`, `apps/web/src/i18n/translations/*/botHome.json` (9 locales) | V1 seam bridge for MCP/command humanization (0 inward imports); compact single-line PR chips + 9-locale sr-only overflow keys | `BotTaskPullRequestChips.browser.test.tsx`, `pnpm check:i18n`, `python3 scripts/v1-lift.py --check`, `tsc -p tsconfig.json --noEmit` |
| **3. UI / CSS** | `apps/web/src/bot-home/{BotTimelineOverlay.tsx,botChatPolish.css,WorkerPanel.tsx,BotOverviewTasks.tsx,BotOverviewRoutines.tsx,BotOverviewComputers.tsx,botHome.css}`, `apps/web/src/agents/AgentTranscript.tsx`, `apps/web/src/threads/ThreadMode.tsx` | Right-side hover bubble actions, collapsed default work folds, bottom-anchored scroll, 2-line task rows, 2-item cutoffs, FIFO native transcript folding, dead `WorkFold` removal | 13 Vitest unit + browser files (123/123) |
| **4. Visual / E2E / Gates** | `apps/web/e2e/bot-chat-activity-redesign.spec.ts`, `apps/web/e2e/bot-ui-4245.spec.ts` | Real Chromium Light & Dark 1280x800 visual captures + geometry assertions + repo ratchets/discipline checks | Playwright 8/8 + visual inspection + `pnpm check:ratchets` |

## Audit Findings Folded

### Phase A Plan Audit (folded before implementation)
- **P0-1 (V1 Seam Boundary)**: Routed `@goat/shared/goatMcpToolPresentation` and `@goat/client-runtime/work-log/command-label` strictly through `apps/web/src/v1/seam/goat2/botHome/workerStepTools.ts` -> `@v1/surfaces` (keeping `web-v1-inward-imports: 0`).
- **P1-1 (Status Badge Preservation)**: Tagged v1 bottom meta containers with `data-bot-v1-meta` + `data-bot-has-badge="true"` (when `span.font-mono` present) so hiding duplicate Copy/time never hides `<AssistantStatusBadge>`.
- **P1-2 (CSS Grid & Existing Contracts)**: Used CSS Grid on assistant `body` while preserving `BotChatCleanView.test.tsx` CSS rule substrings, `BotChatUxChips.test.tsx` zero-gradient / zero-side-accent rules, and `bot-ui-4245.spec.ts` wide/table bubble widths.
- **P1-4 / P1-5 (WorkerPanel Live Data, Scroll & React Compiler)**: Indexed raw `TurnItem`s from `view.lines` + `view.running`, keyed `WorkerActivityFold` by `${threadId}:${e.key}`, reset `pinnedToBottomRef` inside `useLayoutEffect` (never during render), and annotated the effect hook with `// ratchet-allow react-effect-hooks`.
- **Visual Audit Catch**: Tightened `RAW_WIRE_ID_RE` in `workerStepPresentation.ts` after inspecting `worker-activity-expanded-dark.png` where git branch `codex/pr-7712` had been misclassified as a wire ID.

### Phase C Independent Code Review (Round 1 -> Round 2 PASS)
- **Round 1 findings folded**:
  - **P1 + P2-1 (`AgentTranscript.tsx` + `AgentDetail.composer.test.tsx`)**: Emit commentary `assistant_message` before the `tools` loop (keeping `pendingTools` intact for FIFO folding when a `model` step carries both text and tool calls), omit `output` when timestamp stripping yields empty text, and add regression test.
  - **P2-2 (`botChatPolish.css`)**: Bound assistant grid track 1 with `fit-content(min(calc(100% - 124px), 84%, 38rem))` (plus `wide` / `full` variants) to prevent horizontal clipping on 521px–700px widths.
  - **P2-3 (`WorkerPanel.tsx`)**: Include `card ? 1 : 0` in `activitySignature` so bottom-anchoring fires even when `card` loads after cached `view`.
  - **P2-4 (`workerStepPresentation.ts`)**: Strip underscore MCP server names with `.replace(/^mcp__.+?__/iu, "")`.
  - **P2-5 + P3-3 (`antigravity_transcript.rs`)**: Raise descriptor scan/size caps to 256 files / 256 KiB and use synthetic placeholder UUIDs in unit tests.
  - **P3-1 (`BotTimelineOverlay.tsx`)**: Remove redundant `role="group" aria-label` from `.bot-bubble-actions`.
- **Round 2 verdict**: **PASS** (0 P0, 0 P1).

### Mobile Audit Notes (Read-Only, Deferred to Dedicated Mobile PR)
Inspected `apps/mobile/src/features/goat-bot/` (`MobileBotWorkRow.tsx`, `MobileBotTaskList.tsx`, `MobileBotPeek.tsx`):
- `MobileBotWorkRow.tsx:93-120`: title `<Text>` lacks `numberOfLines={1}`, metadata `<View>` uses `flex-wrap`, and PR chips render on a separate 3rd row (`VISIBLE_PULL_REQUESTS = 2`), allowing 3–4 line task rows.
- `MobileBotPeek.tsx:50`: `<ScrollView>` is top-anchored rather than anchored to latest bottom work.
- Intentionally left `apps/mobile/` untouched in this PR so mobile runtime edits ship in a dedicated PR with its required iOS Simulator Hermes build + screenshot evidence gate.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/7b4d8e99` | local lane | Bot chat hover actions, WorkerPanel activity drawer, compact Activity panel, Antigravity native subagent parsing | baseline `5002ad13226` (2026-12-09) |

## Verification Proofs

- `scripts/disk-preflight.sh`: PASS (`928 GB free`, `kache 2.4.0`)
- `cargo test -p goat2-engine-acp --lib -- antigravity_subagent antigravity_transcript subagents::tests`: PASS (33/33)
- `pnpm --filter @goat2/web exec tsc -p tsconfig.json --noEmit`: PASS (0 errors)
- Focused Vitest unit + browser suite (13 files): PASS (124/124)
  - `BotChatPolish.test.tsx`, `BotChatCleanView.test.tsx`, `BotChatUxChips.test.tsx`, `BotGrokUx.test.tsx`, `BotChatGrokRhythm.browser.test.tsx`, `WorkerPanel.test.tsx`, `workerStepPresentation.test.ts`, `BotOverviewTasks.test.tsx`, `BotOverviewRoutines.test.tsx`, `BotOverviewComputers.test.tsx`, `BotInspector.test.tsx`, `BotTaskPullRequestChips.browser.test.tsx`, `AgentDetail.composer.test.tsx`
- Playwright E2E (`bot-chat-activity-redesign.spec.ts` + `bot-ui-4245.spec.ts`, Light & Dark 1280x800): PASS (8/8), all before/after captures visually inspected.
- `pnpm check:ratchets`: PASS (0 failures; `ts-orphan-exports-and-stubs` 301/303, `react-compiler-unlisted-bailouts` 0/0, `web-v1-inward-imports` 0/0, `native-title-tooltips` 0/0, `react-effect-hooks` 194/194).
- `pnpm check:i18n`: PASS (9 locales, 8043 keys, 0 missing, 0 new hard-coded UI text; baseline shrank from 60 to 59).
- `python3 scripts/v1-lift.py --check`: PASS (`1571 lifted, 228 bridges, 68 externals, 0 problems`).
- `NOT RUN:`
  - `apps/web/scripts/tsc-v1.mjs tsconfig.v1.json` (workspace `packages/v1/*` npm dependencies such as `effect`/`three` are not installed under `packages/v1/*/node_modules` in this worktree; `tsc -p tsconfig.json --noEmit` passed with 0 errors and `v1-lift.py --check` passed with 0 problems).
  - External Grok 4.7 `xhigh` review via `goat_call` (`task.create` MCP permission was denied earlier in this session; independent local C-Gate review performed via read-only `research` subagent).
  - Mobile runtime edits and iOS Simulator Hermes build/screenshot (audited read-only; deferred to a dedicated mobile PR).
