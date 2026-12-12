# GOAT 2 app icon (owner 2026-11-30)

The app icon is the GOAT bot's head on a dark tile, the same head the rail and the mobile app draw
(v1 `packages/client-runtime/src/goatBot/faceHead.ts` `GOAT_BOT_HEAD_PATH` + idle eyes, colours from the
Paper board 2D0-1 "Default bot on the app tile": tile `#18181B`, head `#F4F4F5`). The in-app top-bar logo is unchanged.

| File | Use |
|---|---|
| `app-icon-macos.svg`, `goat2-macos-1024.png`, `goat2.icns` | macOS Dock/Finder, every channel (Apple icon grid: 824 px tile on a 1024 canvas; the head fills about 80% x 70% of the tile, #4759) |
| `tray-template.svg` | macOS menu bar template, cropped to the head: `apps/desktop/resources/tray/trayTemplate.png` 18x18 and `trayTemplate@2x.png` 36x36 (18 pt, head about 18 x 16 pt, #4759) |
| `app-icon-universal.svg`, `goat2-universal-1024.png` | full-bleed master for Windows, Linux and web |
| `goat2-windows.ico` | Windows exe / installer (16-256 px) |
| `goat2-512.png` | Linux `.desktop` icon and the window icon on Windows/Linux |
| `goat2-16/32/180/192.png` | web favicon / touch icons; `apps/web/public/favicon.ico` packs the 16 and 32 px PNGs byte for byte as its two entries |
| `apps/mobile/assets/android-*.png`, `agent_activity_mark.xml` | Android: adaptive launcher foreground (head #F4F4F5, eyes cut through to the channel background, inside the 66 dp safe circle), themed and notification silhouettes, Android 12+ splash icon (inside the 192 dp circle) and the agent activity notification vector |

Regenerate the macOS icon and menu bar template with `scripts/render-macos-icons.sh` (Google Chrome headless renders
the SVGs at 1024 px, Pillow downsamples, `iconutil` builds the icns, `scripts/embed-tray-assets.mjs` re-embeds the tray
PNGs); the output is byte-for-byte stable on one machine and `apps/desktop/src/tray/macIconAssets.test.ts` checks its
geometry. The other files: render the SVGs with `rsvg-convert`, Pillow for the `.ico`.

Regenerate the Android set with `node scripts/export-android-icons.ts` (pure TypeScript, the same pixels on every
machine; `--check` exits 1 when a committed file is stale, `--preview <dir>` writes launcher-mask and splash previews).
`apps/mobile/androidBrandAssets.test.ts` checks that the committed files match a fresh render, their sizes, the safe
zones and the `app.config.ts` references.
