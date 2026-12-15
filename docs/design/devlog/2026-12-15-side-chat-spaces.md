# Keep the Side Chat composer aligned with main chat

## Baseline and decision

On `37178cb2333dad7348abc81d5b99fe5f02f4019e`, `apps/web/src/rightPanel/V1ThreadRightPanel.tsx:831-836`
passes the active surface kind to Spaces. `apps/web/src/components/RightPanelTabs.tsx:777-779` places
the docked bar after the flexible content. An idle background browser tab alone consumed 24 CSS pixels.
GOAT 1 (`bd37d35b333b06b79ef3de8c69716730300e1510`, `apps/web/src/components/RightPanelTabs.tsx:1003-1031`)
renders the panel children without this Spaces footer.

On `goat/84a7a51b`, `205729d3c65a42a232635e076c69731c862e0431` gates visibility and the deadline
effect in `apps/web/src/preview/SpacesChip.tsx:113-143`. The existing hover controller follows visibility.
Switching back evaluates current wall time. Both composers already have the same bottom inset.

## Observed verification

- `pnpm --filter @goat2/web test HoverPreviewAndSpaces.test.tsx` with the new tests on the baseline
  produced three failures and 17 passes. The bar appeared for waiting and close feedback, and an idle
  deadline survived switching tabs. All 20 passed with the fix.
- Playwright Chromium, demo host, Side 1 beside main chat with an expired background browser tab,
  1512 × 900 viewport at 2×. In both Light and Dark the composer stack bottoms changed from
  880 and 856 to 880 and 880. The status bar and chip were absent after the change.
- `node apps/web/scripts/check-entry-bundle.mjs` passed on both versions. Raw entry size stayed
  at 4,839,062 bytes. Gzip went from 1,426,122 to 1,426,117 bytes.

At `afe8441d22`, the test file exceeded the 1,000-line ratchet. The final split keeps deadline
coverage in the unit suite and tests waiting, close feedback and a pending hover through a lifted
sheet round trip in `SpacesChip.browser.test.tsx`. Running the two files against the baseline
component failed one unit test and two Chromium tests. The same files passed 18 and 5 with the fix.

NOT RUN: packaged Electron and mobile suites. This change is confined to the web panel.
