# 2026-12-18 — Bot UI Clean Chat Feed, Full-Width Bubble Actions, and NO_REPLY Leak Guard

- **Base:** `origin/goat2` (`8d76392153d`)
- **Work Class:** C2 (Web/Desktop Bot chat UI + feed filter + CSS layout; zero `apps/mobile/**`, Rust, or contract changes)
- **Scope Guard:** No edits to composer/model-picker props (`Wave 5E`), `settings/routines/*` (`W1-D`), or `apps/mobile/**` (`Bot-UI-MobileCleanChat`).

## Problems Fixed

1. **Inline internal plumbing leaked into Bot Chat stream**
   - `apps/web/src/bot-home/botChatRows.ts` used a denylist over `system_notice` / `notification` work rows, allowing rewritten `Update from another thread` rows, raw `[GOAT watchdog: SILENT_DEATH]` (and `STALLED`, `RUNAWAY_FANOUT`, `REMOTE_SILENT`, `[GOAT work queue]`) system wakes, `user.notified` watchdog/routine inline notices, and routine notifications to clutter the Bot conversation stream.
   - **Fix:**
     - Tagged standalone `Decision answered:` system notices on bot threads with deterministic `decision-answer:${inputId}` in `apps/web/src/timeline/projectThread.ts`.
     - Replaced the work-row denylist in `apps/web/src/bot-home/botChatRows.ts` with a strict allowlist: Bot chat keeps only chat messages, answer meta, bot-made visuals/artifacts (`html-render`, `mcp-app`, `artifact-cards`), named person-facing events (`run_interrupt_result`, `error`, `human_handoff`, `secret_request`), error work rows, person decision/ask notices (`ask:`, `decision-answer:`, `questionAnswer`), and explicit session-reset dividers (`session_cleared:`).
     - Tightened `fromAnotherThread` and `isBotChatDraft` to suppress `system`/`agent`/`child` inputs and non-human watchdog echoes while preserving human pastes (`createdBy === "user" && creationSource !== "provider"`).
     - Skipped `source === "system"` in offline `fallbackTranscript` (`apps/web/src/app/BotChat.tsx`).
     - Normal coding threads never pass `rowsFilter={botChatRows}` and stay untouched.

2. **Copy / Reply / timestamp disappeared on full-width Bot chat bubbles**
   - **Root cause (Chromium-verified):** `apps/web/src/bot-home/botChatPolish.css` line 366 used an invalid nested `:has(...:has(...))` selector, which Chromium dropped completely (`CSS.supports === false`). Full-width bubbles (`table`, `pre`, live visuals) expanded to `grid-column: 1 / -1; width: 100%`, pushing `[data-bot-slot="actions"]` into `grid-column: 2` outside `.chat-content-lane.overflow-x-clip`. Narrow docked panes (`<= 520px` inside wide windows) also missed the viewport-only `@media (max-width: 520px)` fallback.
   - **Fix (Recessed Precision, corpus-aligned with Claude / ChatGPT / Aside / OpenMausBot `ReplyBlocks`):**
     - Replaced the invalid nested `:has()` rule with valid sibling combinators (`~ [data-bot-slot="actions"]`) covering `table`, `pre`, `[data-markdown-mermaid]`, `[data-live-visual]`, `[data-chart-json]`, `[data-genui-card]`, `iframe`, and `[data-bot-visual="true"]`.
     - Placed full-width and narrow-pane (`@container goat2-markdown-pane (max-width: 520px)` + `@media (max-width: 520px)`) actions in a calm, flat, borderless bottom-footer row (`grid-column: 1 / -1; grid-row: auto; justify-self: start; margin-top: 4px; opacity: 1; pointer-events: auto;`) — zero text occlusion, zero `Copy table` / `Show more` overlap, zero attachment collision, zero horizontal clipping across `default`/`wide`/`full` widths and collapsed/expanded fold states.
     - Increased standard right-rail reservation from `124px` to `144px` for wide localized timestamps and anchored right-side actions to bubble foot (`align-self: end; padding-bottom: 6px;`), preserving Grok Bot `4px` consecutive-bubble rhythm.

3. **Strengthened `NO_REPLY` / leaked prompt XML UI defense & Rust parity**
   - Mirrored Rust Layer 1 `NO_REPLY` parity in `packages/goat2-client/src/botNotifyDedup.ts` (and `botNotifyDedup.test.ts`): inline backticks (`` `NO_REPLY` ``) and whole-message fenced code blocks (```` ```\nNO_REPLY\n``` ````, ```` ```text\nNO_REPLY\n``` ````) match as silent placeholders while scanning only to the **first** matching closing fence so multi-fence legitimate answers starting with a fenced `[SILENT]` block stay untouched.
   - Added `apps/web/src/bot-home/botReplySanitizer.ts` (and `botReplySanitizer.test.ts`), wired across `projectThread.ts`, `botChatText.ts`, `BotLiveStatusFooter.tsx`, and `BotChat.tsx` fallback:
     - Single-pass O(N) stripping of trailing top-level leaked `<USER_REQUEST>...</USER_REQUEST>` and `<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>` blocks (with partial-streaming EOF & strong-context inline guards so already-stripped blocks never re-expose while subsequent tags stream in), while preserving prose mentions and fenced code examples.
     - Suppresses bot bubbles (both completed and streaming, `assistant_message` and `user.notified` `ack`/`result`) whose leading line or leading fenced silent block is `NO_REPLY` / `[SILENT]` followed strictly by internal prompt/watchdog/`<remote_reports>` blocks — including the exact reported `NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH]...\n</USER_REQUEST>\n<ADDITIONAL_METADATA>...</ADDITIONAL_METADATA>` leak.

## Verification

- **Red -> Green unit & jsdom suite (`pnpm --filter @goat2/web exec vitest run ...` & `@goat2/client` & `@goat2/client-runtime`):**
  - Red before fix: 6 failures across `botChatRows.test.ts`, `BotChatCleanView.test.tsx`, `BotGrokUx.test.tsx`; 1 failure on `NO_REPLY` leak test before `botReplySanitizer.ts`.
  - Green after final Round 2 fixes:
    - `@goat2/client` `botNotifyDedup.test.ts`: **5/5 passed** (including Rust parity vectors and `measureHoldWork` O(1) perf guard)
    - `@goat2/client-runtime` `threadProjection.botNoReply.test.ts`: **2/2 passed**
    - `@goat2/web`: **140/140 passed** across 9 suites (`botChatRows.test.ts`, `botReplySanitizer.test.ts`, `BotChatCleanView.test.tsx`, `BotGrokUx.test.tsx`, `BotChatPolish.test.tsx`, `BotChatUxChips.test.tsx`, `botChatText.test.ts`, `BotLiveStatusFooter.test.ts`, `projectThread.test.ts`) plus `BotStallDock.test.tsx` (**5/5 passed**).
- **Red -> Green Chromium browser geometry suite (`pnpm --filter @goat2/web exec vitest run --project browser ...`):**
  - Red before fix: `BotChatGrokRhythm.browser.test.tsx` full-width bubble test failed (`opacity: 0`, actions missing on full-width folded table bubble).
  - Green after fix: `BotChatGrokRhythm.browser.test.tsx` **9/9 passed** (including folded+expanded table, code block, `live-html` visual, `default`/`wide`/`full` chat widths, and `320px` narrow pane), `chatRichBlockAlignment.browser.test.tsx` **4/4 passed**, `BotReadReceipt.browser.test.tsx` **2/2 passed**.
- **C-Gate Review (Astra 6.3, `gpt-6.3-astra` high, `continueFrom` continuity):**
  - Round 1: FAIL (3 P1s: streaming partial tag re-exposure, quadratic repeated XML scan, prose false positives) -> fixed.
  - Round 2: FAIL (2 P1s: inline `<ADDITIONAL_METADATA>now` / repeated `user\n<USER_REQUEST>` streaming prefixes + fenced `NO_REPLY` tail; multi-fence `unwrapWholeCodeMarker` matching last close instead of first close) -> fixed.
  - Round 3: **PASS (0 P0 / 0 P1)**.
- **Typecheck, Ratchets & i18n:** `pnpm -r typecheck` (22/22 projects passed), fresh `@goat2/client` + `@goat2/web` typecheck, `pnpm check:ratchets` (0 non-null assertions, 0 Recessed Precision violations), `pnpm check:i18n` (9 languages, 11,648 keys, 0 problems).
- **Visual check:** Rendered and inspected Dark and Light Chromium captures (`before-dark.png`, `after-dark.png`, `after-light.png`); ready to upload to the PR via `scripts/pr-evidence-upload.sh`.
- **NOT RUN:** `cargo test` (no Rust files changed), iOS/Android simulator builds (zero `apps/mobile/**` changes).
