# macOS tray and Dock icon sizing (#4759)

## Goal
On macOS the GOAT 2 menu bar (tray) icon and the Dock icon read as the same visual size as neighbouring
icons, for every channel (Dev, Nightly, Stable).

## Baseline & Audit Evidence
Baseline `cbc1142527` (goat2), 2026-12-09.

- Reported (issue #4759, Nightly 0.1.0-nightly.20261209.1, macOS 27.3): menu bar glyph and Dock glyph look smaller
  than their neighbours.
- Observed: every channel ships the same assets. `scripts/build-dev-app.sh:992-995` copies
  `assets/goat2/goat2.icns` for dev, nightly and stable; the tray uses `apps/desktop/src/tray/trayAssets.ts`
  (generated from `apps/desktop/resources/tray`) on every channel (`apps/desktop/src/tray/DesktopTray.ts:24-30`).
  The Icon Composer projects in `assets/{dev,nightly,prod}/app-icon.icon` are not used by any build script.
- Observed (Pillow on the iconset of `goat2.icns`): the tile is the Apple grid tile (alpha bbox 100..924, 824 px),
  but the glyph's bbox is 538 x 476 px = 65% x 58% of the tile.
- Observed: `trayTemplate.png` is 16x16 and `trayTemplate@2x.png` 32x32; the @2x glyph bbox is 30 x 25 px,
  i.e. about 15 x 12.5 pt, because the template renders the full 24-unit viewBox of `assets/goat2/tray-template.svg`
  with its padding.

## Plan
1. Dock (C2 asset): in `assets/goat2/app-icon-macos.svg` keep the 824 px tile (rx 185) and scale the head from
   28.84 to 35.2 px per unit, bbox centred on the canvas centre (glyph about 651 x 581 px, 79% x 71% of the tile).
   Re-render `goat2-macos-1024.png` and the `goat2.icns` iconset (16..1024, @1x/@2x) from it.
2. Tray (C2 asset): crop `assets/goat2/tray-template.svg` to the glyph (viewBox `2.65 2.5 18.7 18.7`) and render
   the macOS template at 18 pt: `trayTemplate.png` 18x18 and `trayTemplate@2x.png` 36x36 (glyph about 18 x 16 pt,
   inside Apple's 22 pt menu bar extra limit). Regenerate `trayAssets.ts` with `node scripts/embed-tray-assets.mjs`.
   Windows/Linux tray PNGs are unchanged.
3. Renderer: a checked-in script `scripts/render-macos-icons.sh` (Chrome headless renders the SVG at 1024 px, Pillow
   downsamples with LANCZOS, `iconutil` builds the icns) so the assets are reproducible; README documents it.
4. Red-first check: `apps/desktop/src/tray/trayAssets.test.ts` asserts the macOS template is 18 pt / 36 px with a glyph
   at least 16 pt tall, and a `scripts/` test asserts the icns 1024 representation keeps the 824 tile and a glyph wider
   than 75% of the tile. Both fail on the baseline.
5. Visual proof: a throw-away AppKit probe shows the old and new template in the real menu bar and the old and new icns
   as the Dock icon, captured before/after.

## Verification
- `node --test` / vitest for the new tray asset test, the icns geometry test.
- `pnpm -r typecheck`, `pnpm check:ratchets`, `scripts/check-discipline.ts` on the diff.
- Before/after captures in the PR body.
