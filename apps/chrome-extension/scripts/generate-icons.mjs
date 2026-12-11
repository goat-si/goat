#!/usr/bin/env node
// Deterministic zero-dependency PNG generator for GOAT Browser Bridge monochrome geometric icons.
import * as fs from "node:fs";
import * as path from "node:path";
import { fileURLToPath } from "node:url";
import * as zlib from "node:zlib";

const rootDir = fileURLToPath(new URL("..", import.meta.url));
const iconsDir = path.join(rootDir, "icons");
const SIZES = [16, 32, 48, 128];

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) {
      c = (c & 1) !== 0 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes) {
  let c = 0xffffffff;
  for (let i = 0; i < bytes.length; i++) {
    c = CRC_TABLE[(c ^ bytes[i]) & 0xff] ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const typeBytes = Buffer.from(type, "ascii");
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length, 0);
  const crcInput = Buffer.concat([typeBytes, data]);
  const crcBuf = Buffer.alloc(4);
  crcBuf.writeUInt32BE(crc32(crcInput), 0);
  return Buffer.concat([len, typeBytes, data, crcBuf]);
}

function encodeRgbaPng(width, height, rgba) {
  const signature = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]);
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8; // bit depth
  ihdr[9] = 6; // color type RGBA
  ihdr[10] = 0; // compression
  ihdr[11] = 0; // filter
  ihdr[12] = 0; // interlace

  const stride = width * 4;
  const raw = Buffer.alloc((stride + 1) * height);
  for (let y = 0; y < height; y++) {
    raw[y * (stride + 1)] = 0; // filter type None
    rgba.copy(raw, y * (stride + 1) + 1, y * stride, (y + 1) * stride);
  }
  const compressed = zlib.deflateSync(raw, { level: 9 });
  return Buffer.concat([
    signature,
    pngChunk("IHDR", ihdr),
    pngChunk("IDAT", compressed),
    pngChunk("IEND", Buffer.alloc(0)),
  ]);
}

function roundedBoxSdf(px, py, halfW, halfH, radius) {
  const qx = Math.abs(px) - halfW + radius;
  const qy = Math.abs(py) - halfH + radius;
  const outDist = Math.hypot(Math.max(qx, 0), Math.max(qy, 0));
  const inDist = Math.min(Math.max(qx, qy), 0);
  return outDist + inDist - radius;
}

function segmentDistance(px, py, ax, ay, bx, by) {
  const pax = px - ax;
  const pay = py - ay;
  const bax = bx - ax;
  const bay = by - ay;
  const denom = bax * bax + bay * bay;
  const h = denom === 0 ? 0 : Math.max(0, Math.min(1, (pax * bax + pay * bay) / denom));
  return Math.hypot(pax - bax * h, pay - bay * h);
}

// Geometric monochrome GOAT bridge mark in normalized [-1, 1] coordinates:
// carbon rounded tile with subtle border and crisp symmetric angular crown/bridge glyph.
function samplePixel(nx, ny, size) {
  const tileDist = roundedBoxSdf(nx, ny, 0.9, 0.9, 0.34);
  if (tileDist > 0) {
    return [0, 0, 0, 0];
  }

  // Subtle 1px-proportional inner catchlight rim
  const rimWidth = Math.max(0.055, 2.2 / size);
  let r = 15;
  let g = 15;
  let b = 17;
  if (tileDist > -rimWidth) {
    r = 46;
    g = 46;
    b = 51;
  }

  // Geometric emblem strokes (symmetric V-bridge + dual upright horns)
  const stroke = Math.max(0.095, 2.6 / size);
  const segs = [
    // Left horn + outer cheek
    [-0.44, -0.44, -0.24, -0.14],
    // Right horn + outer cheek
    [0.44, -0.44, 0.24, -0.14],
    // Top bridge bar
    [-0.24, -0.14, 0.24, -0.14],
    // Lower V chin left
    [-0.38, 0.04, 0.0, 0.44],
    // Lower V chin right
    [0.38, 0.04, 0.0, 0.44],
    // Inner bridge node line
    [-0.14, 0.06, 0.14, 0.06],
  ];

  let minSeg = Infinity;
  for (const [ax, ay, bx, by] of segs) {
    const d = segmentDistance(nx, ny, ax, ay, bx, by);
    if (d < minSeg) minSeg = d;
  }

  if (minSeg <= stroke) {
    return [243, 243, 244, 255];
  }
  return [r, g, b, 255];
}

function renderIcon(size) {
  const rgba = Buffer.alloc(size * size * 4);
  const samples = 4;
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sr = 0;
      let sg = 0;
      let sb = 0;
      let sa = 0;
      for (let sy = 0; sy < samples; sy++) {
        for (let sx = 0; sx < samples; sx++) {
          const u = ((x + (sx + 0.5) / samples) / size) * 2 - 1;
          const v = ((y + (sy + 0.5) / samples) / size) * 2 - 1;
          const [r, g, b, a] = samplePixel(u, v, size);
          sr += r * (a / 255);
          sg += g * (a / 255);
          sb += b * (a / 255);
          sa += a;
        }
      }
      const total = samples * samples;
      const outA = Math.round(sa / total);
      const idx = (y * size + x) * 4;
      if (outA === 0) {
        rgba[idx] = 0;
        rgba[idx + 1] = 0;
        rgba[idx + 2] = 0;
        rgba[idx + 3] = 0;
      } else {
        const alphaSum = sa / 255;
        rgba[idx] = Math.min(255, Math.round(sr / alphaSum));
        rgba[idx + 1] = Math.min(255, Math.round(sg / alphaSum));
        rgba[idx + 2] = Math.min(255, Math.round(sb / alphaSum));
        rgba[idx + 3] = outA;
      }
    }
  }
  return encodeRgbaPng(size, size, rgba);
}

fs.mkdirSync(iconsDir, { recursive: true });
for (const size of SIZES) {
  const png = renderIcon(size);
  const outPath = path.join(iconsDir, `icon-${size}.png`);
  fs.writeFileSync(outPath, png);
}
console.log(`Generated ${SIZES.length} deterministic PNG icons in ${path.relative(rootDir, iconsDir)}`);
