#!/usr/bin/env python3
"""Recolour the Stable app icons into the Nightly ones.

Every Stable raster blends two colours, the tile and the head. A linear map of those two colours keeps each
antialiased edge and all transparency, so the Nightly icons have the same silhouette as the Stable ones.

  assets/goat2/{goat2.icns,goat2-512.png,goat2-windows.ico} -> assets/goat2/nightly/
  AppIcon.appiconset (iOS)                                  -> AppIconNightly.appiconset

Android needs no raster: apps/mobile-android/app/src/preview/res/drawable/ic_launcher_background.xml holds the tile.
Run it again after a Stable icon changes. macOS only (iconutil), needs Pillow. Usage: scripts/render-nightly-icons.py
"""
import io
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
STABLE = ROOT / "assets/goat2"
NIGHTLY = STABLE / "nightly"
CATALOG = ROOT / "apps/mobile-ios/Resources/Assets.xcassets"

# (tile, head) of the Stable files, then of the Nightly ones.
STABLE_DESKTOP = ((0x18, 0x18, 0x1B), (0xF4, 0xF4, 0xF5))
STABLE_IOS = ((0x0B, 0x0B, 0x0D), (0xF1, 0xF2, 0xF4))
TILE = (0x4C, 0x35, 0xB5)
TILE_DARK = (0x2E, 0x20, 0x73)
NIGHTLY_DESKTOP = (TILE, STABLE_DESKTOP[1])
NIGHTLY_IOS = (TILE, STABLE_IOS[1])
NIGHTLY_IOS_DARK = (TILE_DARK, STABLE_IOS[1])


def recolour(image, old, new):
    """Map old tile -> new tile and old head -> new head; the blend is read from the red channel."""
    (old_tile, old_head), (new_tile, new_head) = old, new
    red = image.getchannel("R")

    def table(channel):
        span = old_head[0] - old_tile[0]
        step = (new_head[channel] - new_tile[channel]) / span
        # Resampling overshoots both colours a little; clamping keeps the head and the tile exact.
        return [round(new_tile[channel] + min(span, max(0, value - old_tile[0])) * step) for value in range(256)]

    channels = [red.point(table(channel)) for channel in range(3)]
    if image.mode == "RGBA":
        channels.append(image.getchannel("A"))
    return Image.merge(image.mode, channels)


def desktop(image):
    return recolour(image.convert("RGBA"), STABLE_DESKTOP, NIGHTLY_DESKTOP)


def png_bytes(image):
    buffer = io.BytesIO()
    image.save(buffer, "PNG", optimize=True)
    return buffer.getvalue()


def windows_ico(source):
    """Same frames in the same order; every frame of the Stable .ico is a PNG."""
    _, _, count = struct.unpack_from("<HHH", source)
    header, body = source[:6], b""
    for index in range(count):
        entry = source[6 + 16 * index : 22 + 16 * index]
        size, offset = struct.unpack_from("<II", entry, 8)
        frame = png_bytes(desktop(Image.open(io.BytesIO(source[offset : offset + size]))))
        header += entry[:8] + struct.pack("<II", len(frame), 6 + 16 * count + len(body))
        body += frame
    return header + body


def argb_entry(icns, kind, size):
    """The 16 and 32 px entries hold four run-length coded channels; iconutil changes their edge colours on export."""
    start = icns.index(kind) + 8
    data, position, planes = icns[start:], 4, []
    assert data[:4] == b"ARGB", kind
    for _ in range(4):
        plane = bytearray()
        while len(plane) < size * size:
            code = data[position]
            if code < 128:
                plane += data[position + 1 : position + code + 2]
                position += code + 2
            else:
                plane += data[position + 1 : position + 2] * (code - 125)
                position += 2
        planes.append(Image.frombytes("L", (size, size), bytes(plane)))
    alpha, *colours = planes
    return Image.merge("RGBA", (*colours, alpha))


def mac_icns(source, target):
    with tempfile.TemporaryDirectory() as work:
        iconset = Path(work) / "goat2.iconset"
        subprocess.run(["iconutil", "-c", "iconset", "-o", iconset, source], check=True)
        for path in iconset.glob("*.png"):
            path.write_bytes(png_bytes(desktop(Image.open(path))))
        for kind, size in ((b"ic04", 16), (b"ic05", 32)):
            entry = argb_entry(source.read_bytes(), kind, size)
            (iconset / f"icon_{size}x{size}.png").write_bytes(png_bytes(desktop(entry)))
        subprocess.run(["iconutil", "-c", "icns", "-o", target, iconset], check=True)


def main():
    NIGHTLY.mkdir(exist_ok=True)
    mac_icns(STABLE / "goat2.icns", NIGHTLY / "goat2.icns")
    (NIGHTLY / "goat2-512.png").write_bytes(png_bytes(desktop(Image.open(STABLE / "goat2-512.png"))))
    (NIGHTLY / "goat2-windows.ico").write_bytes(windows_ico((STABLE / "goat2-windows.ico").read_bytes()))

    stable, nightly = CATALOG / "AppIcon.appiconset", CATALOG / "AppIconNightly.appiconset"
    nightly.mkdir(exist_ok=True)
    # Stable Light is a black head on a white tile. Nightly keeps its tile coloured in Light too, so both come from Dark.
    dark = Image.open(stable / "AppIcon-Dark.png")
    light = recolour(dark, STABLE_IOS, NIGHTLY_IOS)
    renders = {
        "Light": light,
        "Dark": recolour(dark, STABLE_IOS, NIGHTLY_IOS_DARK),
        # iOS replaces the colour in Tinted, so Nightly differs there by its lighter tile.
        "Tinted": light.convert("L"),
    }
    for name, image in renders.items():
        (nightly / f"AppIconNightly-{name}.png").write_bytes(png_bytes(image))
    contents = (stable / "Contents.json").read_text()
    (nightly / "Contents.json").write_text(contents.replace("AppIcon-", "AppIconNightly-"))


if __name__ == "__main__":
    if shutil.which("iconutil") is None:
        raise SystemExit("iconutil not found (macOS only)")
    main()
