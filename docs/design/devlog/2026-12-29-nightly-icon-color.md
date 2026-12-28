# Nightly app icon colour

## Goal

GOAT 2 Nightly is recognisable at a glance next to Stable on desktop, iOS and Android. It has the same GOAT head on its own
tile colour. The Stable icon files do not change.

## Baseline & Audit Evidence

- Baseline commit `5fdcd83582` (2026-12-29). Inferred from reading code at that commit:
  - `scripts/build-dev-app.sh:1126,1134` copied one icon for every macOS channel.
  - `scripts/release/package-platform-release.ts:639,826` did the same for Linux and Windows.
  - iOS targets all used the `AppIcon` set, and Android had one launcher icon in `src/main`.
- Stable is never made from Nightly binaries. Desktop Stable is a separate build and `validateStageTransition` refuses
  `nightly -> stable`. The mobile workflows build other targets (`GOAT2ProductionCutover`, `productionRelease`) for Stable.

## Decisions

1. **Indigo-violet tile `#4C35B5`** (lane, for the owner to approve on the comparison sheet). It stays visible at 16 px on light
   and dark backgrounds. The GOAT 1 Nightly tile `#1E1B4B` is hard to tell from the Stable tile `#18181B` at that size.
2. **Recolour the Stable files** with `scripts/render-nightly-icons.py`. The head shape and every transparent edge stay the same.
3. **iOS Light has a coloured tile.** Stable Light is a black head on a white tile. iOS Dark uses the darker `#2E2073`. iOS Tinted has
   a lighter grey tile than Stable, because the system replaces the colour there.
4. **Android overrides only the tile** in `src/preview/res`. The head and the themed icon stay in `src/main`.
5. **Dev keeps the Stable icon.** The computer use helper, the menu bar template, the Windows setup file and the web favicon are unchanged.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/nightly-color-app-icons` | Nightly colour lane | icons, channel selection, tests | see the pull request (2026-12-29) |

## Verification Proofs

- Red first, with the new tests on the old packaging code: the Nightly cases in `windows-exe-identity.test.ts`,
  `linux-desktop-wrapper.test.ts` and `macIconAssets.test.ts` failed, and the Stable cases passed.
- macOS, Xcode 27.0: `xcodegen generate` gives `AppIconNightly` to `GOAT2Native` only. `actool` compiled both sets, and each catalog
  contains only the set it was asked for.
- An independent Opus review found no P0 or P1. Its two P2 test gaps are closed: the 16 and 32 px `.icns` entries and every
  `.ico` frame are now compared with Stable, and the copy lines in `build-dev-app.sh` must be active. Putting a Stable file or
  a commented copy line back fails the tests.
- Test results on the final commit are in the pull request.

## Open Gaps

- NOT RUN: packaged Nightly apps on macOS, Windows and Linux, and an installed iOS or Android build.
- `scripts/lib/brand-assets.ts` still lists the GOAT 1 Nightly icons. Nothing imports it.
- Android themed icons use the system colour, so Nightly and Stable look the same there.
- `mipmap-anydpi-v26` is the only launcher icon folder while `minSdk` is 24. This was already the case.
