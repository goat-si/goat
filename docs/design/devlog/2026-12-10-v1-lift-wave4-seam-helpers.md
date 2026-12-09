# v1-lift wave 4: voice WAV, terminal labels and agent durations off packages/v1 (2026-12-10)

Part 3 `v1-lift`, after #4965 (usage number formatting) and #4978 (changed-file kinds); #4990 (search ranking,
video MIME) is open and untouched here.

## What

Three GOAT 2 seam files stop importing packages/v1 and import seam-local pure copies:

| Seam consumer | New local module | GOAT 1 source @ `916b5ccc1b2` |
|---|---|---|
| `apps/web/src/v1/seam/goat2/composer/ComposerVoiceControl.tsx` | `composer/voiceWav.ts` | `packages/contracts/src/voiceWav.ts` (`encodeMonoPcm16Wav`, `uint8ArrayToBase64`, header writer) |
| `apps/web/src/v1/seam/goat2/terminal/terminalSurfaceClose.ts` | `terminal/terminalLabels.ts` | `packages/shared/src/terminalLabels.ts` (`getTerminalLabel`, `resolveTerminalSessionLabel`) |
| `apps/web/src/v1/seam/goat2/agents/V1AgentTimeLabel.tsx` | `agents/agentDuration.ts` | `packages/shared/src/orchestrationTiming.ts` (`formatDuration`) |

The v1 files in `packages/v1/` are byte-identical to GOAT 1 at `916b5ccc1b2`. The function bodies are copied
unchanged. The only differences are local declarations: the 24 kHz default rate (equal to the v1 contract's
`VOICE_TRANSCRIPTION_SAMPLE_RATE_HZ`) and the terminal summary type (`{ readonly label: string }`, equal to
`Pick<TerminalSummary, "label">`). Lifted v1 files and the other seam callers of `@goat/shared/terminalLabels`
(`seam/state/threadTerminals.ts`, `seam/components/rightPanelSurfaceMenu.ts`) keep the v1 module.

## Why these domains

The audit of `apps/web/src/v1/seam/goat2/` left out `timeline/messages-timeline/` and `palette/command-palette/`
(digest-pinned `split:` folders in `scripts/v1-lift.d`), Schema decoders, and the files of #4965, #4978 and #4990.
Of the rest, these three are pure (no I/O, settings or Schema), small, and have one seam consumer each, so a
copy keeps output identical. Claude resume-compaction parsing was a candidate but both its consumers are in the
pinned timeline folder.

## Audit

A-Gate and C-Gate (Codex gpt-6.1-terra, xhigh) on `490dff6ff7`: pass, no P0/P1/P2. The reviewer compared the
function bodies and the GOAT 1 blobs and confirmed the PROVENANCE ranges. One P3 fixed: an older PROVENANCE row
for the composer voice control said it encodes through the lifted `voiceWav.ts`; it now names the seam copy.
Noted, no action: the two terminal label copies can drift apart only if someone edits one, and the parity test
fails when they do.

## Verification

At code head `490dff6ff7` (the follow-up commit changes only `docs/`), on macOS:

- New parity tests (`voiceWav.test.ts`, `terminalLabels.test.ts`, `agentDuration.test.ts`): 68 tests passed. They
  compare WAV bytes and base64 text across same-rate, integer-stride, fractional and upsampled input split over
  chunk boundaries, clamping and NaN samples; duration rounding at every unit boundary; terminal id regex cases and
  label fallbacks. A mutation check (PCM scale, terminal regex flag, minute/second rule) failed the tests each time.
- Vitest unit project `apps/web/src/v1/seam/goat2/{composer,terminal,agents}`: 53 files, 382 tests passed.
- `pnpm -r typecheck`, `pnpm check:i18n`, `pnpm check:ratchets` (react-compiler-bailouts 0 / 0): exit 0.
- `python3 scripts/v1-lift.py --check`: 1571 lifted, 228 bridges, 68 externals, 0 problems.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.

NOT RUN: browser-project Vitest for these folders, full web Vitest suite, Playwright/e2e, cross-platform full CI
(pure helper move; fast CI covers the PR).
