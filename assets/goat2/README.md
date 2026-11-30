# GOAT 2 app icon (owner 2026-11-30)

The app icon is the GOAT bot's head on a dark tile, the same head the rail and the mobile app draw
(v1 `packages/v1/client-runtime/src/goatBot/faceHead.ts` `GOAT_BOT_HEAD_PATH` + idle eyes, colours from the
Paper board 2D0-1 "Default bot on the app tile": tile `#18181B`, head `#F4F4F5`). The in-app top-bar logo is unchanged.

| File | Use |
|---|---|
| `app-icon-macos.svg`, `goat2-macos-1024.png`, `goat2.icns` | macOS (Apple icon grid: 824 px tile on a 1024 canvas) |
| `app-icon-universal.svg`, `goat2-universal-1024.png` | full-bleed master for Windows, Linux and web |
| `goat2-windows.ico` | Windows exe / installer (16-256 px) |
| `goat2-512.png` | Linux `.desktop` icon and the window icon on Windows/Linux |
| `goat2-16/32/180/192.png` | web favicon / touch icons |

Regenerate: render the SVGs with `rsvg-convert`, `iconutil -c icns` for the iconset, Pillow for the `.ico`.
