#!/usr/bin/env bash
# Render the macOS app icon and the macOS tray template from their SVG sources (issue #4759).
#   assets/goat2/app-icon-macos.svg -> assets/goat2/goat2-macos-1024.png + assets/goat2/goat2.icns
#   assets/goat2/tray-template.svg  -> apps/desktop/resources/tray/trayTemplate.png (18x18) + trayTemplate@2x.png (36x36)
# then re-embeds the tray PNGs (scripts/embed-tray-assets.mjs). macOS only (iconutil).
# Needs Google Chrome (headless SVG rasteriser; override with GOAT2_ICON_CHROME), python3 with Pillow and node.
# Usage: scripts/render-macos-icons.sh
set -euo pipefail
cd "$(dirname "$0")/.."
CHROME="${GOAT2_ICON_CHROME:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
[[ -x "$CHROME" ]] || { echo "Google Chrome not found at $CHROME (set GOAT2_ICON_CHROME)" >&2; exit 1; }
command -v iconutil >/dev/null || { echo "iconutil not found (macOS only)" >&2; exit 1; }
python3 -c 'import PIL' 2>/dev/null || { echo "python3 Pillow not found" >&2; exit 1; }
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

file_url() { python3 -c 'import pathlib, sys; print(pathlib.Path(sys.argv[1]).resolve().as_uri())' "$1"; }

render_1024() { # <svg> <png>: rasterise a 1024x1024 SVG with a transparent background
  "$CHROME" --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=1 \
    --default-background-color=00000000 --window-size=1024,1024 --user-data-dir="$WORK/chrome" \
    --screenshot="$2" "$(file_url "$1")" >/dev/null 2>&1
  [[ -s "$2" ]] || { echo "Chrome did not render $1" >&2; exit 1; }
}

render_1024 assets/goat2/app-icon-macos.svg "$WORK/app.png"
render_1024 assets/goat2/tray-template.svg "$WORK/tray.png"

python3 - "$WORK" <<'PY'
import sys
from PIL import Image
work = sys.argv[1]
app = Image.open(f"{work}/app.png").convert("RGBA")
assert app.size == (1024, 1024), app.size
app.save(f"{work}/goat2-macos-1024.png", optimize=True)
iconset = f"{work}/goat2.iconset"
import os
os.makedirs(iconset)
for points in (16, 32, 128, 256, 512):
    for scale in (1, 2):
        pixels = points * scale
        name = f"icon_{points}x{points}{'@2x' if scale == 2 else ''}.png"
        app.resize((pixels, pixels), Image.LANCZOS).save(f"{iconset}/{name}", optimize=True)
tray = Image.open(f"{work}/tray.png").convert("RGBA")
alpha = tray.getchannel("A")
for pixels, name in ((18, "trayTemplate.png"), (36, "trayTemplate@2x.png")):
    # Template image: pure black, coverage in alpha (macOS tints it for the menu bar).
    a = alpha.resize((pixels, pixels), Image.LANCZOS)
    out = Image.new("RGBA", (pixels, pixels), (0, 0, 0, 0))
    out.putalpha(a)
    out.save(f"{work}/{name}", optimize=True)
PY
iconutil -c icns -o "$WORK/goat2.icns" "$WORK/goat2.iconset"
# Every output exists before any tracked file changes.
cp "$WORK/goat2-macos-1024.png" "$WORK/goat2.icns" assets/goat2/
cp "$WORK/trayTemplate.png" "$WORK/trayTemplate@2x.png" apps/desktop/resources/tray/
node scripts/embed-tray-assets.mjs
echo "rendered goat2-macos-1024.png, goat2.icns, trayTemplate.png, trayTemplate@2x.png; re-embedded trayAssets.ts"
