# Android launcher icon and splash: one GOAT 2 head

## Goal
Owner report (2026-12-12): Android showed a different logo on the launcher than iOS and desktop, and another one on
the launch splash. Every Android icon surface now draws the GOAT 2 bot head the iOS and desktop tiles draw.

## Baseline & Audit Evidence
Baseline `451a9ebe41` (`goat2`). Observed: `apps/mobile/assets/android-icon-foreground.png`, `android-icon-mark.png`,
`android-notification-icon.png`, `android-splash-icon-{dev,nightly,prod}.png` and the agent activity vector
`agent_activity_mark.xml` still drew the retired horns mark (commit `cfe41c57cb`), while `app.config.ts` points iOS at
`assets/goat2/goat2-ios-1024.png` (the bot head). The splash PNGs were opaque squares with the channel colour baked in.
No JS boot screen draws a logo: the native splash is held until Home lays out (`apps/mobile/src/App.tsx`); the
top-bar wordmark (`GoatWordmark.tsx`) is out of scope by the owner's earlier decision (`assets/goat2/README.md`).

## Decisions
- One source: `GOAT_BOT_HEAD_PATH` and the idle eyes from `packages/goat2-client/src/shared/botFaceHead.ts`, head
  `#F4F4F5`, eyes cut through so they show the channel colour (on iOS they show the tile colour).
- Proportion: the 20-unit mark at 70% of the visible tile, as on iOS (717 of 1024 px). Launcher: 72 dp visible, head
  reach 24 dp from centre, inside the 66 dp safe circle. Splash: transparent 288 dp canvas, head at 70% of the 192 dp
  circle. Channel colours stay (`BRAND_CHANNEL_ICON_BACKGROUND`) for the launcher background and both splash modes.
- `scripts/export-android-icons.ts` is pure TypeScript (no new dependency) so the pixels are the same on every machine.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `fix/android-unified-brand-icon-and-splash` | this lane | Android icons and splash | see the PR (2026-12-12) |

## Verification Proofs
- `apps/mobile/androidBrandAssets.test.ts`: 3 of 7 failed on the old assets, 7 pass after.
- `node scripts/export-android-icons.ts --check`: in sync. `pnpm --dir apps/mobile typecheck` exit 0.
  `pnpm run check:ratchets` exit 0 (the first run flagged 48 non-null assertions in the new script; removed).
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Review (Codex gpt-6.1-terra, high): no P0/P1.
- NOT RUN: Android prebuild, build and on-device launcher/splash capture (no emulator on this Linux lane); the PR shows
  generated mask previews instead.

## Open Gaps
1. A device capture of launcher -> Android 12 splash -> Home on `goat-dev`.
2. The app's first screen uses the theme background, not the channel colour (pre-existing, reviewer P2).

