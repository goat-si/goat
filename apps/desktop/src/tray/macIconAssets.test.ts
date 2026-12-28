// macOS icon geometry (#4759): the menu bar template and the Dock icon must not read smaller than their neighbours.
import { it } from 'node:test';
import { execFileSync } from 'node:child_process';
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

const repoFile = (path: string) => readFileSync(new URL('../../../../' + path, import.meta.url));

/** The 16 and 32 px .icns entries: alpha, red, green and blue, each run-length coded. */
function decodeArgb(body: Buffer, size: number): Rgba {
  assert.equal(body.subarray(0, 4).toString('latin1'), 'ARGB');
  const pixels = new Uint8Array(size * size * 4);
  let offset = 4;
  for (const channel of [3, 0, 1, 2]) {
    for (let pixel = 0; pixel < size * size;) {
      const code = byteAt(body, offset++);
      const run = code < 128 ? code + 1 : code - 125;
      for (let k = 0; k < run; k++) pixels[pixel++ * 4 + channel] = byteAt(body, code < 128 ? offset + k : offset);
      offset += code < 128 ? run : 1;
    }
  }
  return { width: size, height: size, pixels };
}

/** The images of an .icns, after checking its container and that every iconutil representation is there. */
function icnsImages(icns: Buffer): Map<string, Rgba> {
  assert.equal(icns.subarray(0, 4).toString('latin1'), 'icns');
  assert.equal(icns.readUInt32BE(4), icns.length, 'icns header length');
  const images = new Map<string, Rgba>();
  for (let offset = 8; offset < icns.length;) {
    assert.ok(offset + 8 <= icns.length, 'truncated icns chunk header at byte ' + offset);
    const type = icns.subarray(offset, offset + 4).toString('latin1');
    const length = icns.readUInt32BE(offset + 4);
    assert.ok(length >= 8 && offset + length <= icns.length, 'bad icns chunk length ' + length + ' for ' + type);
    const body = icns.subarray(offset + 8, offset + length);
    if (body.subarray(1, 4).toString('latin1') === 'PNG') images.set(type, decodePng(body));
    else if (type === 'ic04' || type === 'ic05') images.set(type, decodeArgb(body, type === 'ic04' ? 16 : 32));
    offset += length;
  }
  // Every iconutil representation is present: 16 and 32 px as ARGB (ic04, ic05), the rest as PNG.
  const sizes = Object.fromEntries([...images].map(([type, image]) => [type, image.width] as const).sort());
  assert.deepEqual(sizes, { ic04: 16, ic05: 32, ic07: 128, ic08: 256, ic09: 512, ic10: 1024, ic11: 32, ic12: 64, ic13: 256, ic14: 512 });
  return images;
}

it('draws the Dock icon glyph large inside the Apple grid tile at every size', () => {
  for (const [type, image] of icnsImages(repoFile('assets/goat2/goat2.icns'))) {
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

/** The frames of an .ico whose images are all PNG. */
function icoImages(ico: Buffer): Map<string, Rgba> {
  return new Map(Array.from({ length: ico.readUInt16LE(4) }, (_, index) => {
    const entry = 6 + 16 * index;
    const start = ico.readUInt32LE(entry + 12);
    const image = decodePng(ico.subarray(start, start + ico.readUInt32LE(entry + 8)));
    return ['ico ' + image.width, image] as const;
  }));
}

/** Head coverage of a pixel (0 tile, 1 head) from its red channel. */
const coverage = (red: number, tile: number, head: number) => Math.min(1, Math.max(0, (red - tile) / (head - tile)));

it('gives Nightly the Stable silhouette on its own tile colour', () => {
  const icons = (dir: string) => new Map([
    ...icnsImages(repoFile(dir + 'goat2.icns')),
    ...icoImages(repoFile(dir + 'goat2-windows.ico')),
    ['png 512', decodePng(repoFile(dir + 'goat2-512.png'))] as const,
  ]);
  const stable = icons('assets/goat2/');
  const nightly = icons('assets/goat2/nightly/');
  assert.equal(stable.size, 18);
  assert.deepEqual([...nightly.keys()].sort(), [...stable.keys()].sort());
  for (const [type, before] of stable) {
    const after = nightly.get(type);
    assert.ok(after, 'nightly has no ' + type);
    for (let i = 0; i < before.pixels.length; i += 4) {
      const alpha = byteAt(before.pixels, i + 3);
      assert.equal(byteAt(after.pixels, i + 3), alpha, type + ' transparency at byte ' + i);
      if (alpha === 0) continue;
      // Weighted by alpha: the colour of a nearly transparent pixel is coarse and does not show.
      const drift = (alpha / 255) * Math.abs(coverage(byteAt(after.pixels, i), 0x4c, 0xf4) - coverage(byteAt(before.pixels, i), 0x18, 0xf4));
      assert.ok(drift < 0.02, type + ' edge moved at byte ' + i);
      const color = (image: Rgba) => Buffer.from(image.pixels.subarray(i, i + 3)).toString('hex');
      if (alpha === 255 && color(before) === '18181b') assert.equal(color(after), '4c35b5', type + ' tile at byte ' + i);
    }
  }
});

it('packages the Nightly icon for Nightly only', () => {
  const script = repoFile('scripts/build-dev-app.sh').toString('utf8');
  const start = script.indexOf('ICON_DIR=');
  const identity = script.slice(start, script.indexOf('\nesac\n', start) + 6);
  const iconDir = (channel: string) =>
    execFileSync('bash', ['--norc', '-euc', identity + 'printf %s "$ICON_DIR"'], { env: { CHANNEL: channel, SIGN_IDENTITY_ARG: '' }, encoding: 'utf8' });
  assert.deepEqual(['dev', 'nightly', 'stable'].map(iconDir), ['assets/goat2', 'assets/goat2/nightly', 'assets/goat2']);
  assert.match(script, /^cp "\$ICON_DIR\/goat2\.icns" "\$RES\/goat2\.icns"$/mu);
  assert.match(script, /^cp "\$ICON_DIR\/goat2-512\.png" "\$APP_STAGE\/icon\.png"$/mu);
});
