// macOS icon geometry (#4759): the menu bar template and the Dock icon must not read smaller than their neighbours.
import { it } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { inflateSync } from 'node:zlib';
import * as assets from './trayAssets.ts';

interface Rgba { width: number; height: number; pixels: Uint8Array }

function byteAt(bytes: Uint8Array, index: number): number {
  const value = bytes[index];
  if (value === undefined) throw new RangeError('PNG data ends early at byte ' + index);
  return value;
}

// Minimal PNG reader for 8-bit RGBA, non-interlaced (what Pillow and iconutil write here).
function decodePng(png: Buffer): Rgba {
  assert.equal(png.subarray(1, 4).toString('latin1'), 'PNG');
  let offset = 8, width = 0, height = 0;
  const data: Buffer[] = [];
  while (offset < png.length) {
    const length = png.readUInt32BE(offset);
    const type = png.subarray(offset + 4, offset + 8).toString('latin1');
    const body = png.subarray(offset + 8, offset + 8 + length);
    if (type === 'IHDR') {
      width = body.readUInt32BE(0);
      height = body.readUInt32BE(4);
      assert.deepEqual([body[8], body[9], body[12]], [8, 6, 0], 'expected 8-bit RGBA, non-interlaced');
    } else if (type === 'IDAT') data.push(body);
    offset += 12 + length;
  }
  const raw = inflateSync(Buffer.concat(data));
  const stride = width * 4;
  const pixels = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = byteAt(raw, y * (stride + 1));
    assert.ok(filter <= 4, 'unknown PNG filter ' + filter);
    for (let x = 0; x < stride; x++) {
      const value = byteAt(raw, y * (stride + 1) + 1 + x);
      const left = x >= 4 ? byteAt(pixels, y * stride + x - 4) : 0;
      const up = y > 0 ? byteAt(pixels, (y - 1) * stride + x) : 0;
      const upLeft = x >= 4 && y > 0 ? byteAt(pixels, (y - 1) * stride + x - 4) : 0;
      const p = left + up - upLeft;
      const pa = Math.abs(p - left), pb = Math.abs(p - up), pc = Math.abs(p - upLeft);
      const paeth = pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft;
      const predictor = filter === 0 ? 0 : filter === 1 ? left : filter === 2 ? up : filter === 3 ? (left + up) >> 1 : paeth;
      pixels[y * stride + x] = (value + predictor) & 0xff;
    }
  }
  return { width, height, pixels };
}

/** Bounding box of pixels matching `keep`, as [left, top, right, bottom) in pixels. */
function bbox(image: Rgba, keep: (r: number, g: number, b: number, a: number) => boolean) {
  let left = image.width, top = image.height, right = 0, bottom = 0;
  for (let y = 0; y < image.height; y++) for (let x = 0; x < image.width; x++) {
    const i = (y * image.width + x) * 4;
    if (!keep(byteAt(image.pixels, i), byteAt(image.pixels, i + 1), byteAt(image.pixels, i + 2), byteAt(image.pixels, i + 3))) continue;
    left = Math.min(left, x); top = Math.min(top, y); right = Math.max(right, x + 1); bottom = Math.max(bottom, y + 1);
  }
  return { left, top, width: right - left, height: bottom - top };
}

const fromDataUrl = (url: string) => decodePng(Buffer.from(url.slice(url.indexOf(',') + 1), 'base64'));

it('renders the macOS menu bar template at 18 pt with a tight glyph at 1x and 2x', () => {
  for (const [url, scale] of [[assets.template, 1], [assets.template2x, 2]] as const) {
    const image = fromDataUrl(url);
    assert.deepEqual([image.width, image.height], [18 * scale, 18 * scale]);
    // Coverage above 25% alpha: the glyph is about 18 x 16 pt; the old 16 pt template drew about 15 x 12.5 pt.
    const glyph = bbox(image, (_r, _g, _b, a) => a > 64);
    assert.ok(glyph.width >= 17 * scale, `template glyph ${glyph.width / scale} pt wide at ${scale}x`);
    assert.ok(glyph.height >= 15 * scale, `template glyph ${glyph.height / scale} pt tall at ${scale}x`);
  }
});

it('keeps the Windows and Linux tray icons at their own sizes', () => {
  assert.deepEqual([fromDataUrl(assets.normal).width, fromDataUrl(assets.normal2x).width, fromDataUrl(assets.linux).width], [16, 32, 32]);
});

it('draws the Dock icon glyph large inside the Apple grid tile at every size', () => {
  const icns = readFileSync(new URL('../../../../assets/goat2/goat2.icns', import.meta.url));
  assert.equal(icns.subarray(0, 4).toString('latin1'), 'icns');
  assert.equal(icns.readUInt32BE(4), icns.length, 'icns header length');
  const types = new Set<string>();
  const images = new Map<string, Rgba>();
  for (let offset = 8; offset < icns.length;) {
    assert.ok(offset + 8 <= icns.length, 'truncated icns chunk header at byte ' + offset);
    const type = icns.subarray(offset, offset + 4).toString('latin1');
    const length = icns.readUInt32BE(offset + 4);
    assert.ok(length >= 8 && offset + length <= icns.length, 'bad icns chunk length ' + length + ' for ' + type);
    const body = icns.subarray(offset + 8, offset + length);
    types.add(type);
    if (body.subarray(1, 4).toString('latin1') === 'PNG') images.set(type, decodePng(body));
    offset += length;
  }
  // Every iconutil representation is present: 16 and 32 px as ARGB (ic04, ic05), the rest as PNG.
  for (const type of ['ic04', 'ic05']) assert.ok(types.has(type), 'goat2.icns has no ' + type + ' representation');
  const sizes = Object.fromEntries([...images].map(([type, image]) => [type, image.width] as const).sort());
  assert.deepEqual(sizes, { ic07: 128, ic08: 256, ic09: 512, ic10: 1024, ic11: 32, ic12: 64, ic13: 256, ic14: 512 });
  for (const [type, image] of images) {
    // The tile stays on Apple's macOS grid: 824 px with 100 px margins on the 1024 canvas, scaled (+-1 px).
    const tile = bbox(image, (_r, _g, _b, a) => a > 128);
    const expected = (image.width * 824) / 1024;
    assert.ok(Math.abs(tile.width - expected) <= 1 && Math.abs(tile.height - expected) <= 1, type + ' tile is ' + tile.width + ' px');
    assert.ok(Math.abs(tile.left + tile.width / 2 - image.width / 2) <= 1, type + ' tile is centred');
    // The head (light pixels) fills about 80% x 70% of the tile at every size; it was 65% x 58%.
    const glyph = bbox(image, (r, g, b, a) => a > 128 && r + g + b > 3 * 128);
    assert.ok(glyph.width >= 0.75 * tile.width, type + ' glyph is ' + glyph.width + ' of ' + tile.width + ' px wide');
    assert.ok(glyph.height >= 0.66 * tile.height, type + ' glyph is ' + glyph.height + ' of ' + tile.height + ' px tall');
    assert.ok(Math.abs(glyph.left + glyph.width / 2 - image.width / 2) <= Math.max(1, image.width / 256), type + ' glyph is centred');
  }
});
