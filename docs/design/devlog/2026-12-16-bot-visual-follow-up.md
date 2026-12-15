# Wait for the bot reply's live visual

## Reproduction

On `716fe9e7d14f798454a9f95c8acc79fcac23185a`, the first case failed at
`apps/web/src/bot-home/BotVisualFollowUp.test.tsx:110` before dispatching the iframe load event.
The isolated run passed 3/4. The default Bot Home run passed 263/263, but the unit group with
the transform cache disabled and four workers failed at the same assertion (239/240).

## Cause and decision

In #6115 (`311d7c9ca1`), `apps/web/src/components/files/BrowserDocumentFrame.tsx:47` switched
to a separate file-drag hook. This removed a static import of LiveVisualFrame. Reversing just
the two frame files from that change locally made the original cold test pass 4/4.
Both files were restored before applying the test fix.

`apps/web/src/components/ChatMarkdown.tsx:191-196` loads the visual on demand. A zero-delay
timer could expire while the module was still loading. In `2036b286fa23818200357484f3037b7c0c34027f`,
the test waits for the dynamic import inside React's `act` before querying the iframe.
This exercises the real deferred render and preserves the send, blank, fenced and approval checks.

## Verification

Observed with the test change above, from `apps/web` (base update `93c2e32317` changed only
unrelated tests and a devlog).

- `pnpm exec vitest run src/bot-home/BotVisualFollowUp.test.tsx` passed 4/4 three times and again with `--no-fsModuleCache`.
- `pnpm exec vitest run --project unit --no-fsModuleCache --maxWorkers=4 src/bot-home/*.test.tsx` passed 240/240 in 33 files.
- NOT RUN: production web build and bundle check. The change affects tests and documentation only.
