# 2026-12-29 — Aside Streaming Citation XML Tag Parsing & Legacy Client Display Fallback

## Summary

Fixed raw Aside / Anthropic inline XML citation tags (`<citation refs="...">inner</citation>`, `<cite ...>`, `<antml:cite ...>`, `<antml:citation ...>`) leaking verbatim into GOAT 2 assistant messages, `goat.jsonl`, and `latestAnswerExcerpt` previews.

- **Base:** `origin/goat2` @ `2123945b07`
- **Work class:** C2 (`$cxc-loop` PABCD + RED->GREEN + independent Code C-Gate review)
- **Exclusions verified (0 changes):**
  - `crates/goat2-host-core/src`: `+0L`
  - `crates/goat2-engine-acp/src/probe_aside.rs` & Aside quota files: `+0L`
  - `crates/goat2-aside-acp` MCP caller identity / `shareActiveThreadMcp` paths: `+0L`
  - `apps/mobile-ios/` & `apps/mobile-android/`: `+0L`

## Root Cause & Audit (Phase P/A)

Two read-only audit lanes inspected Aside Bayside WS/CLI payloads and client display/preview paths:

1. **`crates/goat2-aside-acp` (`src/remote_stream.rs`, `src/cli.rs`):**
   - Remote Control WS `draft` `*:text` chunks, committed `assistant` fallback text blocks, and CLI `stdout` UTF-8 chunks were forwarded verbatim into `agent_message_chunk` and `assistant_text`, leaking raw `<citation refs="VKVvM9weAuqsagapmm6N9">...</citation>` tags directly into streamed replies, persisted `goat.jsonl`, and `latestAnswerExcerpt`.
   - No existing code in `goat2-aside-acp` parsed or stripped citation XML tags or extracted per-turn citation URLs from `toolResult` / message metadata.
2. **Legacy persisted messages & excerpts (Web + `goat2-client-core`):**
   - `packages/goat2-client/src/shared/goatBotPreviewText.ts` (`threadAnswerPreview`, `botPreviewLine`, `JobMissionControl`, `InboxSidebar`, `WorkerPanel`), `apps/web/src/bot-home/botReplySanitizer.ts`, `apps/web/src/components/chat/TimelineAssistantRows.tsx` (provisional/non-HTML-parsed renders, sent messages, copy/read-aloud, quote replies), `apps/web/src/voice/liveVoicePanelData.ts`, and `crates/goat2-client-core` (`internal_delivery/assistant_reply.rs`, `domains/bot_session/roster.rs`, `pipeline/parser.rs`, `projection/projector.rs`) emitted persisted `<citation ...>` tags verbatim.

## Changes Made (Phase B)

| Layer | Files | Behavior |
|---|---|---|
| Aside streaming filter | `crates/goat2-aside-acp/src/citations.rs`, `src/lib.rs`, `src/remote_stream.rs`, `src/cli.rs`, `tests/citations.rs` | Added `CitationStreamFilter` + `CitationCatalog`: streaming-safe across arbitrary 1-byte / 1-char / mid-tag / mid-Korean-char / mid-backtick / mid-fence splits; code-aware (` ``` ` / `~~~` fenced blocks, `` `...` `` inline code spans, backslash escapes `\<` / `` \` ``); strips `<citation>`, `<cite>`, `<antml:cite>`, `<antml:citation>` (opening/closing/self-closing, single/double quotes, multi-ref, extra attrs); resolves verified `http(s)://` URLs from `toolResult` / message metadata (512 KiB JSON cap, depth <= 8, <= 256 entries, safe `[label](url)` escaping without breaking nested links or trailing backslashes) and falls back to zero-buffering immediate unwrap otherwise; flushes buffered state on committed assistant message, `turnEnd`, steer `ack` reset, `lost`, `cancel`, and `ended.take()` early exits (zero lost text). |
| TS / Web legacy fallback | `packages/goat2-client/src/shared/citationTags.ts`, `citationTags.test.ts`, `goatBotPreviewText.ts`, `goatBotPreviewText.test.ts`, `apps/web/src/bot-home/botReplySanitizer.ts`, `botReplySanitizer.test.ts`, `apps/web/src/components/chat/TimelineAssistantRows.tsx`, `apps/web/src/voice/liveVoicePanelData.ts` | Added pure, zero-regex, strictly O(N) (`indexParagraphBackticks` `lastRuns` map), code-aware `stripCitationTags` and wired it into previews (`latestAnswerExcerpt`), bot reply sanitizer, timeline assistant/sent/copy/quote paths, and voice thread previews. |
| Rust client-core legacy fallback | `crates/goat2-client-core/src/internal_delivery/citation_tags.rs`, `internal_delivery.rs`, `assistant_reply.rs`, `tests_reply.rs`, `domains/bot_session/roster.rs`, `pipeline/parser.rs`, `projection/projector.rs` | Added matching O(N), zero-allocation-on-clean-text `strip_citation_tags` (`Cow<'_, str>`) and wired it into `sanitize_assistant_reply` and mobile card `latestAnswerExcerpt` parsing (`roster`, `parser`, `projector`), fixing iOS and Android via the shared Rust core without touching native Swift/Kotlin files. |

## Independent Code C-Gate Review (Phase C)

- **Reviewer:** Independent `task.create` (`role: "review"`, `antigravity` / `gemini-4-neon` / `thought_level: high`)
- **Round 1 (`FAIL` — 0 P0, 2 P1, 4 P2):**
  - **P1-1:** Steered turns ending via `early.idle` / `ack_by` / `MAX_UNANSWERED` without a second `turnEnd` bypassed `flush_citations`. Fixed by calling idempotent `flush_citations` inside `if media.is_idle() && sent.is_none() && let Some(end) = ended.take()` in `crates/goat2-aside-acp/src/remote_stream.rs` + integration regression test.
  - **P1-2:** Unclosed `<citation ...` / `<cite ...` attributes allowed `\n`/`\r`, risking swallowing subsequent lines/blockquotes up to 4096 bytes. Fixed across `citations.rs`, `citation_tags.rs`, and `citationTags.ts` by rejecting `\n`/`\r` inside tag attributes and closing whitespace + regression tests.
  - **P2-3:** Super-linear backtick lookahead on adversarial unmatched runs in client `stripCitationTags` / `strip_citation_tags` (177.3 ms on 180 KB 400-run input). Fixed via per-paragraph `lastRuns` indexing (dropped to 7.90 ms, strict O(N)).
  - **P2-4:** Backslash-escaped backticks (`` \` ``) opened inline code spans; fixed across all three scanners while preserving closing `</citation>` after a trailing `\` (e.g. `C:\`).
  - **P2-5:** Trailing odd backslash in resolved link label (`C:\`) escaped closing `]`; fixed in `escape_markdown_link_label` (`[C:\\](url)`).
  - **P2-6:** Extended `TimelineAssistantRows.tsx` fallback to `SentMessageTimelineRow`, copy/read-aloud text, and `quoteMessage`.
- **Round 2 (`PASS` — 0 P0, 0 P1, 0 P2):** All 6 findings verified resolved on current tree.

## Verification Proofs (RED -> GREEN)

### RED (before fix)
- `cargo test -p goat2-aside-acp --test citations`: **4 failed / 0 passed** (exact Korean `<citation refs="...">` leaked verbatim on WS streaming, WS committed fallback, code/unclosed, and CLI stdout).
- `cargo test -p goat2-client-core --lib internal_delivery::tests_reply::citation_xml_tags_unwrap_while_preserving_code_blocks_and_inline_code`: **1 failed / 0 passed**.
- `pnpm --filter @goat2/client exec vitest run src/shared/goatBotPreviewText.test.ts`: **3 failed / 23 passed**.
- `pnpm --filter @goat2/web exec vitest run src/bot-home/botReplySanitizer.test.ts`: **1 failed / 16 passed**.

### GREEN (fresh post-R2-fix runs)
- `cargo test -p goat2-aside-acp`: **PASS** (58 unit + 97 integration = 155 passed, 0 failed across all 11 test targets including `citations`).
- `cargo test -p goat2-client-core --lib internal_delivery`: **PASS** (39 passed, 0 failed; full `goat2-client-core --lib` also passed 950/950 prior to R2).
- `cargo clippy -p goat2-aside-acp --all-targets -- -D warnings`: **PASS** (0 warnings).
- `cargo clippy -p goat2-client-core --all-targets -- -D warnings`: **PASS** (0 warnings).
- `cargo fmt --check`: **PASS** (exit 0).
- `pnpm check:parity`: **PASS** (`surface parity: 0 finding(s)`, `client parity pairs: 0 finding(s)`).
- `node scripts/check-regex-linear.ts`: **PASS** (0 open).
- `node scripts/check-ratchets.ts`: **PASS** (all ratchets pass).
- `python3 scripts/check-layers.py --manifests`: **PASS** (80 crates, 0 violations).
- `python3 scripts/check-frontend-layers.py`: **PASS** (4785 files, 0 violations).
- `pnpm --filter @goat2/client exec vitest run src/shared/citationTags.test.ts src/shared/goatBotPreviewText.test.ts`: **PASS** (31 passed, 0 failed).
- `pnpm --filter @goat2/web exec vitest run src/bot-home/botReplySanitizer.test.ts src/voice/liveVoiceSession.test.ts src/sidebar/cardShell.test.ts`: **PASS** (62 passed, 0 failed).
- `pnpm --filter @goat2/client typecheck`: **PASS** (exit 0).
- `pnpm --filter @goat2/web typecheck`: **PASS** (verified on R2 head).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: **PASS** (verified on committed HEAD).

### NOT RUN
- `NOT RUN:` Live end-to-end turn against production Aside cloud with `opencodex/anthropic/claude-opus-5-6` (requires live user `ASIDE_API_TOKEN`; reproduced and verified via mock Axum Bayside WS + fake CLI integration tests in `crates/goat2-aside-acp/tests/citations.rs` using JUN's exact Korean strings).
- `NOT RUN:` Full workspace `cargo test --workspace` and native iOS/Android simulator builds (out of scope for targeted C2 slice; `apps/mobile-ios/` and `apps/mobile-android/` are untouched).
