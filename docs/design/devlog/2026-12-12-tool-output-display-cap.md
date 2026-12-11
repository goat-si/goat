# Inline tool output display cap

## Goal
Keep large command and tool output responsive while retaining the complete received output for copying.

## Baseline & Audit Evidence
Observed at baseline `907259c81ed82b48ed37a3d7e320ff3aecd95ab2`: `apps/web/src/components/chat/CommandOutputPanel.tsx:44` reads the complete output, parses it at line 58, renders it at line 73 and copies it at line 60. `apps/web/src/components/chat/V2ItemInspector.tsx:246` renders complete tool output in both views and copies it at line 248. The command panel follows the end of the output at lines 47-49.

## Decisions
Keep the last 64 KiB of UTF-8 output without splitting a code point. Report the size of the received output, which may itself have been truncated upstream. Keep the source text for existing copy and other consumers. Preserve the existing source parity check by reversing only the explicitly asserted adaptation before hashing.

## Active Branches/SHAs
| Branch | Scope | Baseline |
|---|---|---|
| `goat2_pr054-tool-output-display-cap` | Web output rendering | `907259c81ed82b48ed37a3d7e320ff3aecd95ab2` |

## Verification Proofs
Observed before the fix: `pnpm --filter @goat2/web exec vitest run --project unit CommandOutputPanel.cap` failed with rendered length 2097159, expected less than 66000. `pnpm --filter @goat2/web exec vitest run --project unit V2ItemInspector.cap` against the baseline inspector failed with rendered length 2097155, expected less than 66000. RED commits `7db512e733d` and `0f99c13f978`.

The cap helper test asserts 65536 bytes of ASCII output after the change; component tests assert rendered output including the notice is below 66000 characters and copy retains the original 2 MiB input. `pnpm --filter @goat2/web exec vitest run --project unit toolOutputDisplayCap V2ItemInspector CommandOutputPanel outputPanels commandOutput` passed 5 files and 15 tests before the final notice assertions.

Observed on `ef51851d70f`: `pnpm -r typecheck` passed. `pnpm run check:i18n` passed with 9 languages, 0 missing keys, 0 problems and 0 new hard-coded strings. `node scripts/check-discipline.ts origin/goat2 HEAD` reported 0 findings. The filtered component and helper run passed 5 files and 15 tests. On `004499ac5b6`, `pnpm --filter @goat2/web test toolOutputDisplayCap V2ItemInspector CommandOutputPanel` passed 3 files and 5 tests.

The requested `pnpm --filter @goat2/web test -- toolOutputDisplayCap V2ItemInspector CommandOutputPanel` passed the separator through to the test runner and started the entire web suite; it was stopped after failures outside this slice. A focused run of `V1ThreadComposer.test`, `remoteThreadMentionWire.test` and `MemorySettingsPage.test` reported 28 passed and two failures in the composer button-order assertion. Baseline reproduction has not been established. The first `pnpm run check:ratchets` failed on a non-null assertion introduced by this slice, subsequently removed.

NOT RUN: browser rendering and interactive verification. Final gate results are reported by the lane after execution.

## Open Gaps
The display tail can begin after a terminal color escape; presentation may differ from a full terminal replay. The byte size describes received output, not data omitted upstream.
