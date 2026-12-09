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

## Build & Check (2026-12-09)
Branch `goat2_icon-size-4759`; implementation commit `09ba472595`.

- Plan audit (Terra xhigh): PASS, P2 only. Taken: tray PNGs and embedding documented in `assets/goat2/README.md` and
  `docs/PROVENANCE.md`; renderer checked in as `scripts/render-macos-icons.sh`; glyph thresholds set below the rendered
  values (tray glyph >= 17 x 15 pt at 1x and 2x, rendered 18 x 16 pt; Dock glyph >= 75% x 66% of the tile, rendered
  656 x 581 px = 79.6% x 70.5%). The 18 pt size is a design choice that matches neighbouring menu bar extras; the probe
  captures are its evidence.
- Observed: the renderer run twice gives byte-identical `goat2.icns`, `goat2-macos-1024.png` and `trayTemplate@2x.png`;
  run on the old SVGs it reproduces the old 1024 PNG up to edge anti-aliasing (802 pixels differ by > 16).
- C-Gate (Terra xhigh): PASS, P2/P3 fixed before the PR: the renderer passes a percent-encoded file URL (a checkout path with a space and # renders byte-identical output) and writes tracked files only after every output exists; the icns test validates chunk lengths, checks ic04/ic05 by chunk type and checks tile and glyph geometry on every PNG size (32..1024 px), failing on the baseline with "ic12 glyph is 34 of 52 px wide".
- Red-first: `node --test src/tray/macIconAssets.test.ts` (apps/desktop) fails 2 of 3 with the baseline assets (template
  size; "Dock glyph is 538 px wide") and passes 3 of 3 with the new ones.
- `node --test 'src/tray/*.test.ts'`: 32 pass, 0 fail, 2 cancelled; the 2 cancelled are in `stopComputerUse.test.ts` and
  cancel the same way on the baseline (unrelated).
- `pnpm run typecheck` (apps/desktop) exit 0; `pnpm check:ratchets` exit 0; `node scripts/check-discipline.ts cbc1142527 HEAD`
  0 findings.
- Visual: an AppKit probe put the old (16 pt) and new (18 pt) template in the real menu bar of a macOS 27 Mac on a 1x
  display; the new glyph matches the neighbouring extras. The old and new icns drawn by AppKit at 64 pt next to the
  system icons of Notes, ChatGPT, Mail and Calendar: the tile already matched, the new glyph matches the neighbours'.

NOT RUN: packaged-app check of the Dock and menu bar (no `build-dev-app.sh` run; the bundle copies the same
`assets/goat2/goat2.icns` and embeds `trayAssets.ts` unchanged in code), Retina (2x) menu bar capture (this Mac's display
is 1x; the 2x PNG is covered by the geometry test), light menu bar appearance capture.
