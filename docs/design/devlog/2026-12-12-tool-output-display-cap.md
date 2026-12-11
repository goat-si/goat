# Inline tool output display cap

## Goal
Keep large command and tool output responsive while retaining the complete received output for copying.

## Baseline & Audit Evidence
Observed at baseline `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`: `apps/web/src/components/chat/CommandOutputPanel.tsx:44` reads the complete output, parses it at line 58, renders it at line 73 and copies it at line 60. `apps/web/src/components/chat/V2ItemInspector.tsx:246` renders complete tool output in both views and copies it at line 248. The command panel follows the end of the output at lines 47-49.

## Decisions
Keep the last 64 KiB of UTF-8 output without splitting a code point. Report the size of the received output, which may itself have been truncated upstream. Keep the source text for existing copy and other consumers. Preserve the existing source parity check by reversing only the explicitly asserted adaptation before hashing.

Review round 2 (P1): every capped surface keeps the complete original reachable. The full-height fetched output that expanded read tools show (`TimelineWorkEntryRow.tsx` -> `FetchedToolOutput` -> `ToolOutput` without `compact`) had no copy affordance, so the beginning of an output over 64 KiB, often its first error, was unreachable. When capped it now uses the same `CopyRegion` "Copy output" as the compact card; uncapped output keeps GOAT 1's plain view. The notice says the end is shown, the beginning is hidden and the copy button copies all of it, and it sits inside `CopyRegion` above the scroller (`pe-7`, beside the button), so the tail-following command panel keeps it in view.

Review round 2 (P2): a cut inside an escape sequence moves past the rest of that sequence (CSI, string sequences ended by BEL, ST, newline or ESC, and two-byte escapes, following `packages/shared/src/terminalOutputEscape.ts`), searching back at most 4096 units and stopping at a newline. The per-update byte count stays on native `TextEncoder`: on 2 MiB flat strings (Node, 200 runs) encode took 0.105 ms (ASCII) and 1.777 ms (mixed Hangul, emoji, ASCII) against 2.696 ms and 3.061 ms for a JavaScript counting loop, so a counting guard would be slower.

## Active Branches/SHAs
| Branch | Scope | Baseline |
|---|---|---|
| `goat2_pr054-tool-output-display-cap` | Web output rendering | `907259c81ed82b48ed37a3d7e320ff3aecd95ab2` |
| `goat2_pr054-tool-output-display-cap` (round 2) | Full-output access, escape boundary | `db6a965ce666` |

## Verification Proofs
Observed before the fix: `pnpm --filter @goat2/web exec vitest run --project unit CommandOutputPanel.cap` failed with rendered length 2097159, expected less than 66000. `pnpm --filter @goat2/web exec vitest run --project unit V2ItemInspector.cap` against the baseline inspector failed with rendered length 2097155, expected less than 66000. RED commits `7db512e733d` and `0f99c13f978`.

The cap helper test asserts 65536 bytes of ASCII output after the change; component tests assert rendered output including the notice is below 66000 characters and copy retains the original 2 MiB input. `pnpm --filter @goat2/web exec vitest run --project unit toolOutputDisplayCap V2ItemInspector CommandOutputPanel outputPanels commandOutput` passed 5 files and 15 tests before the final notice assertions.

Observed on `ef51851d70f`: `pnpm -r typecheck` passed. `pnpm run check:i18n` passed with 9 languages, 0 missing keys, 0 problems and 0 new hard-coded strings. `node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings. The filtered component and helper run passed 5 files and 15 tests. On `004499ac5b6`, `pnpm --filter @goat2/web test toolOutputDisplayCap V2ItemInspector CommandOutputPanel` passed 3 files and 5 tests.

The requested `pnpm --filter @goat2/web test -- toolOutputDisplayCap V2ItemInspector CommandOutputPanel` passed the separator through to the test runner and started the entire web suite; it was stopped after failures outside this slice. A focused run of `V1ThreadComposer.test`, `remoteThreadMentionWire.test` and `MemorySettingsPage.test` reported 28 passed and two failures in the composer button-order assertion. Baseline reproduction has not been established. The first `pnpm run check:ratchets` failed on a non-null assertion introduced by this slice, subsequently removed.

NOT RUN: browser rendering and interactive verification. Final gate results are reported by the lane after execution.

Round 2 RED commit `15a825ddb2a` (`cd apps/web && pnpm exec vitest run --project unit toolOutputDisplayCap V2ItemInspector.cap CommandOutputPanel.cap TimelineWorkEntryRow.outputCap`): 4 failed, 4 passed. The route test (`TimelineWorkEntryRow.outputCap.test.tsx`, expanded fetched read tool with 2 MiB output) failed with `expected null not to be null` for the Copy output button; both component tests failed on the notice wording; the escape test failed with `["\u001b[0;31m",1,"maaaaaaaaaaa"]` (a stray `m` from a split SGR sequence). After fix `af468b8a878`: `cd apps/web && pnpm exec vitest run --project unit toolOutputDisplayCap V2ItemInspector CommandOutputPanel outputPanels commandOutput TimelineWorkEntryRow` passed 7 files and 20 tests; `pnpm run check:ratchets`, `pnpm run check:i18n` (0 missing keys, 0 problems) and `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings) passed.

NOT RUN (round 2): browser rendering in a live app; the full web unit suite (`src/composer/V1ThreadComposer.test.tsx` "places voice immediately before send" is a known failure on `origin/goat2`).

## Open Gaps
The tail drops the color state set before the cut, so its first lines can render in the default color until the next SGR sequence. The byte size describes received output, not data omitted upstream.
