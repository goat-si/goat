# TypeScript deduplication: Web vs `@goat2/client` & `@goat2/contracts` (`PR-TS-1`)

## Goal

Eliminate duplicated pure TypeScript logic between `apps/web` and `@goat2/client` / `@goat2/contracts` with zero visual UI changes, zero Rust/Cargo changes, and zero file overlap with open PRs `#7781` and `#7784`.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `51d05d1650` (2026-12-29). Work class: C3 (shared client/contract boundaries and deletion of a duplicated web module).
- Observed via file inspection and `git grep`:
  1. `apps/web/src/timeline/threadSearchOccurrences.ts` duplicated `packages/goat2-client/src/shared/threadSearch.ts` (`countThreadSearchOccurrences`) solely to preserve Unicode NFC normalization before folding (#5839). Only `apps/web/src/timeline/ThreadFind.tsx` imported it in production.
  2. `apps/web/src/lib/liveVisual/liveVisualShell.ts` duplicated `trimIncompleteHtmlTail` from `packages/goat2-client/src/shared/htmlRender.ts` while adding progressive top-level `<style>` prefix extraction (`extractCompleteCssPrefix`) and unclosed `<!--` comment trimming.
  3. `apps/web/src/lib/contextWindow.ts` (`formatContextWindowTokens`) differs intentionally in both signature and formatting from `packages/goat2-client/src/providerManifest.ts::formatContextWindowTokens` (live turn counter `"0"` / lowercase `"1.5k"` / `"128k"` / `"1m"` with decimal rounding vs model capability badge `null` on `<= 0` / uppercase `"512K"` / `"1M"` with binary 1024/1048576 rounding) and from `packages/goat2-client/runtime/shared/formatTokens.ts`.
  4. `apps/web/src/settings/projects/projectHelpers.ts` duplicated `MAX_SCRIPT_ID_LENGTH`, `SCRIPT_ID_PATTERN`, and `inferProjectTitleFromPath` from `@goat2/contracts` (`keybindings.ts`) and `@goat2/client/project-paths`.
  5. `apps/web/src/skillsMcpLogic.ts` duplicated `goatMcpProviderName`, MCP server/env/header/URL validation regexes and URL checks, and the base driver support entries from `@goat2/contracts` (`mcpServers.ts`), while adding 5 additional web-supported direct drivers (`opencode`, `muse`, `pi`, `omo`, `mhc`), `MCP_ENV_KEY_MAX_LEN = 128`, and control/outer-whitespace rejection.
  6. `apps/web/src/settings/slackSettingsModel.ts` duplicated `SLACK_BOT_BINDING_LIMIT = 100` from `@goat2/contracts` (`slackChannel.ts`). (`DEFAULT_SLACK_UNLINKED_RUNTIME_MODE = "full-access"` intentionally differs from `SLACK_DEFAULT_UNLINKED_RUNTIME_MODE = "approval-required"` and was kept.)
  7. `apps/web/src/dock/requests.ts` was initially changed to delegate CUA app name fallback to `@goat2/client/work-log::computerUseAppName`, but because `dock/requests.ts` lives in the entry chunk (`assets/index-*.js`), importing `@goat2/client/work-log` hoisted `packages/goat2-client/src/work-log/computerUse.ts` (2,977 B) out of `assets/surfaces-*.js` into the entry chunk, shifting `index-*.js` export mangling and pushing `goat.bot-inspector` over its 26,000 B gzip ceiling (`26,022 B` vs `25,859 B` on `origin/goat2`). Keeping the 3-line local fallback in `dock/requests.ts` restores `work-log/computerUse.ts` to `surfaces-*.js` and brings `goat.bot-inspector` down to `25,851 B` gzip (8 B under `origin/goat2`).
  8. `apps/web/src/settings/machines/lanConnectionsStore.ts` cast `status.lanConnections` directly instead of validating via `@goat2/client::readLanConnections`, duplicated listener-address filtering from `@goat2/client::listenerAddress`, and repeated the timeout/abort watch scaffold between `readLanConnections` and `waitForLanListener`.
- Observed via `gh pr view 7781` and `gh pr view 7784`: 0 overlapping files with either open PR (`packages/goat2-client/src/providerManifest.ts` untouched).

## Decisions

- **Thread search NFC scoping (P1 fixed in Review Round 1 -> Round 2):** Scoped `.normalize("NFC")` strictly to `countThreadSearchOccurrences(text.normalize("NFC"), query.normalize("NFC"))` inside `packages/goat2-client/src/shared/threadSearch.ts`, keeping `foldThreadSearchCase` and `findThreadSearchOccurrences` raw UTF-16 offset-preserving. Putting NFC inside `foldThreadSearchCase` shifted highlight offsets in `apps/web/src/components/chat/threadFindHighlights.ts` after NFD prefixes (`cafe\u0301 needle`, NFD Hangul) and diverged from Rust parity pair `crates/goat2-client-core/src/domains/conversation_find/find_text.rs`. Deleted `apps/web/src/timeline/threadSearchOccurrences.ts`, its test, and its two entries in `apps/web/v1-lift-manifest.json`; migrated count/edge/NFC tests into `packages/goat2-client/src/shared/threadSearch.test.ts`.
- **Live visual progressive CSS trimming:** Promoted `extractCompleteCssPrefix` and upgraded `trimIncompleteHtmlTail` into `packages/goat2-client/src/shared/htmlRender.ts` and re-exported both from `apps/web/src/lib/liveVisual/liveVisualShell.ts` (0 duplicate logic, existing tests keep passing).
- **`contextWindow.ts` kept distinct:** Preserved exact web live-turn token formatting in `apps/web/src/lib/contextWindow.ts` without touching `providerManifest.ts`, adding a clarifying comment.
- **`projectHelpers.ts` alignment:** Reused `MAX_SCRIPT_ID_LENGTH` and `SCRIPT_RUN_COMMAND_PATTERN` from `@goat2/contracts`, and delegated `inferProjectTitleFromPath` to `@goat2/client/project-paths` (guarding blank/separator-only inputs to return `""`). Deliberate edge-case alignment with Command Palette / `fakeProjects.ts`: `\\srv\share` -> `\\srv\share` (was `share`), `C:\` -> `C:\` (was `C:`), `/home/a\b` -> `a\b` (was `b`). Covered in `apps/web/src/settings/projects/projectHelpers.test.ts`.
- **`skillsMcpLogic.ts`, `slackSettingsModel.ts`, `lanConnectionsStore.ts`:** Reused `@goat2/contracts` (`mcpServers.ts`, `slackChannel.ts`) and `@goat2/client` (`directMode.ts`) helpers while preserving all web-specific checks (128-char env keys, outer whitespace/control checks, extra direct drivers, `"full-access"` Slack default, `typeof lan.direct === "string"` runtime guard). Kept `apps/web/src/dock/requests.ts` free of `@goat2/client/work-log` runtime imports so `packages/goat2-client/src/work-log/computerUse.ts` stays out of the entry chunk and `goat.bot-inspector` stays within its 26,000 B gzip budget (`25,851 B`).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/ts-dedup-web-vs-client-contracts` | PR-TS-1 TS dedup lane | Web vs `@goat2/client` & `@goat2/contracts` dedup | `ecda8b8f0c` (initial), `4609d105b2` (R1 P1/P2/P3 fixes) (2026-12-29) |

## Cross-Model Pre-PR Review

- Reviewer: `codex` / `anthropic/claude-opus-5-6` (`reasoningEffort: high`, `full-access`).
- Round 1 (`ecda8b8f0c`): 0 P0, 1 P1 (NFC normalization in `foldThreadSearchCase` shifted `findThreadSearchOccurrences` UTF-16 offsets after NFD prefixes), 2 P2 (NFD offset test, `inferProjectTitleFromPath` edge-case alignment), 3 P3.
- Round 2 (`4609d105b2`): **0 P0, 0 P1** — verified P1 fixed in real `collectThreadFindRanges` plus 200,000 random text/query pairs (0 count or offset diffs); remaining P3 `projectHelpers.test.ts` cases (`\\srv\share`, `C:\`) added in the final commit.

## Verification Proofs

- Replacement check (`git grep -n "threadSearchOccurrences" apps/ packages/`): 0 matches.
- `pnpm --filter @goat2/web typecheck` (`ecda8b8f0c`): exit 0.
- Fresh verification on final HEAD (re-run after final commit):
  - `pnpm --filter @goat2/client typecheck` (`tsconfig.json` + `runtime/tsconfig.json`): exit 0.
  - `pnpm --filter @goat2/client test`: 371 files / 5,070 tests passed.
  - Targeted `@goat2/web` Vitest (21 files covering all touched modules + ThreadFind): 21 files / 241 tests passed.
  - `pnpm check:i18n`: exit 0 (0 missing keys, 0 problems).
  - `pnpm check:frontend`: exit 0 (0 violations).
  - `pnpm check:ratchets`: exit 0 (0 regressions; `ts-unreached-modules` 449 / 450).
  - `python3 scripts/check-layers.py --manifests`: exit 0 (80 crates, 0 violations).
  - `node scripts/check-client-parity-pairs.ts`: exit 0 (81 pairs, 0 findings).
  - `node apps/web/scripts/check-web-flat.mjs`: exit 0.
  - `node scripts/check-discipline.ts origin/goat2 HEAD`: exit 0 (0 findings).
- NOT RUN: Cargo / Rust builds and tests (prohibited on this host; zero Rust files modified), Swift / Kotlin native mobile suites, Playwright browser/e2e suites, full `@goat2/web` Vitest suite, and web `tsc` re-run after final 2-line test/devlog commit (Stage 1 PR Fast CI validates full web typecheck on the pushed head).

## Open Gaps

- P3 follow-up: Add an NFD-prefix offset vector to `crates/goat2-client-core/tests/fixtures/client-rules.json` in a Rust-capable lane so `check-client-parity-pairs` enforces NFD offset parity in both TS and Rust.
- P3 follow-up: Update stale comment references to `threadSearchOccurrences.ts` in `crates/goat2-thread-store/src/find.rs:4,55` (out of scope: Rust file) and `docs/design/devlog/2026-12-27-anti-bloat-shared-reexports-v1-dupes.md:109`.
