# Test hygiene and dev Pen deep link

## Goal
Three unit tests that failed on a clean `goat2` pass again without weakened assertions, and the GOAT 2 Dev
mobile build pairs from its own `goat2-dev://pair?pen=<payload>` deep link.

## Baseline & Audit Evidence
Baseline `4d22122afc`. All observed on that commit unless noted.

- `apps/desktop/src/updates/applyVerifiedUpdate.test.ts` "single-file app (AppImage) is replaced by one rename"
  exits 1 on macOS: the helper's single-file branch runs `mv -T -f` (GNU only; BSD mv: illegal option -- T).
  `selectMethod` picks `linux-appimage` only on Linux (read in code), so production macOS never takes it.
- `apps/web/src/ui-state/shellPolish.test.tsx` gutters test: its regex required `closeRightPanelOverlay` to be the
  last key of the shortcut deps factory; #4903 added `toggleShortcutsHelp` and `closeShortcutsHelp` after it.
- `apps/web/src/v1/seam/state/queries.test.tsx` scoped search test (fails in both vitest projects): the fixture nested
  the message under `item.body`, while `apps/web/src/host/fakeSearch.ts` reads the flattened wire `TurnItem` since
  #4883, so the demo host returned no hits.
- Mobile: `resolvePenPairingDeepLink` rebuilt a bare `pen` param as `goat2://`; in the development build
  `classifyPairingInput` then reported a channel mismatch ("This pairing code is for GOAT 2, not GOAT 2 Dev").

## Decisions
- Desktop: gate the test to Linux like the file's other Linux-only helper tests; the script stays as is.
- Mobile: rebuild bare payloads on the scheme of the build's Pen channel (`goat2-dev` for dev, else `goat2`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_test-hygiene-deeplink | test-hygiene lane | the four items above | see PR head (2026-12-10) |

## Verification Proofs
- New mobile screen test failed before the fix (dialed `goat2://`, showed "Pairing failed"), passes after; connection
  suites 126/126.
- Web: both files fail on the baseline, 52/52 after.
- Desktop on macOS: 36 pass, 5 Linux-only skipped; on Linux (Node 22): 41/41 pass, including the gated test.
- Typecheck web, desktop, mobile; `pnpm check:ratchets`; `python3 scripts/v1-lift.py --check`;
  `node scripts/check-discipline.ts origin/goat2 HEAD`; `cargo fmt --all --check`: all pass.
- NOT RUN: simulator/device end-to-end of the dev deep link; full CI suites.

## Open Gaps
- PR Evidence needs a Hermes simulator screenshot for the mobile change (AGENTS.md mobile rule).
