// Android launcher, themed, notification and Android 12+ splash icons for the GOAT 2 phone app, rendered from the one
// GOAT 2 mark every other surface draws: the GOAT bot head (packages/goat2-client/src/shared/botFaceHead.ts
// GOAT_BOT_HEAD_PATH with its idle eyes), head #F4F4F5 as on the iOS and desktop tile (assets/goat2/README.md).
//
//   node scripts/export-android-icons.ts            write apps/mobile/assets/android-*.png and agent_activity_mark.xml
//   node scripts/export-android-icons.ts --check    exit 1 when a committed asset's pixels differ from a fresh render
//   node scripts/export-android-icons.ts --preview <dir>   also write launcher/splash mask previews (evidence only)
//
// Pure TypeScript (node:zlib only): paths are flattened, filled with a nonzero scanline rasterizer (16 sub-scanlines,
// exact horizontal coverage) and written as 8-bit RGBA PNGs, so a render is the same on every machine.
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { fileURLToPath } from "node:url";

import { GOAT_BOT_HEAD_PATH, goatBotHeadArt } from "../packages/goat2-client/src/shared/botFaceHead.ts";
import { BRAND_CHANNEL_ICON_BACKGROUND } from "../packages/goat2-client/src/shared/brandChannels.ts";

export const REPO_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const MOBILE_ASSETS = "apps/mobile/assets";

/** The tile's head colour on iOS and desktop (assets/goat2/app-icon-universal.svg). */
export const GOAT2_HEAD_COLOR = "#F4F4F5";
const WHITE = "#FFFFFF";
/** The mark's 20-unit box (GOAT_BOT_HEAD_VIEWBOX "2 2 20 20"); its centre sits at the canvas centre, as on iOS. */
const VIEWBOX_CENTER = 12;
const VIEWBOX_SIZE = 20;
/** The iOS/desktop tile draws the 20-unit box at 70% of the tile (717 of 1024 px); Android keeps that proportion. */
export const MARK_TO_VISIBLE_RATIO = 0.7;

export type Rgba = Uint8ClampedArray;
export interface Bitmap { readonly width: number; readonly height: number; readonly data: Rgba }
type Point = readonly [number, number];
/** Typed-array read that is 0 outside the array (keeps index math free of non-null assertions). */
const at = (array: ArrayLike<number>, index: number): number => array[index] ?? 0;

// ---------------------------------------------------------------------------------------------------------------
// Paths: M/L/H/V/C/Q/A (absolute and relative) and Z, flattened to closed polygons.

function tokenize(d: string): Array<string | number> {
  const out: Array<string | number> = [];
  const re = /([MmLlHhVvCcQqAaZz])|(-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?)/g;
  for (const match of d.matchAll(re)) out.push(match[1] ?? Number(match[2]));
  return out;
}

function arcPoints(from: Point, rxIn: number, ryIn: number, phiDeg: number, large: boolean, sweep: boolean, to: Point): Point[] {
  // SVG endpoint parameterization -> centre parameterization (SVG 1.1 F.6.5), then fixed steps.
  const [x1, y1] = from;
  const [x2, y2] = to;
  if (rxIn === 0 || ryIn === 0) return [to];
  const phi = (phiDeg * Math.PI) / 180;
  const cos = Math.cos(phi);
  const sin = Math.sin(phi);
  const dx = (x1 - x2) / 2;
  const dy = (y1 - y2) / 2;
  const xp = cos * dx + sin * dy;
  const yp = -sin * dx + cos * dy;
  let rx = Math.abs(rxIn);
  let ry = Math.abs(ryIn);
  const lambda = (xp * xp) / (rx * rx) + (yp * yp) / (ry * ry);
  if (lambda > 1) { rx *= Math.sqrt(lambda); ry *= Math.sqrt(lambda); }
  const num = rx * rx * ry * ry - rx * rx * yp * yp - ry * ry * xp * xp;
  const den = rx * rx * yp * yp + ry * ry * xp * xp;
  const coef = (large === sweep ? -1 : 1) * Math.sqrt(Math.max(0, num / den));
  const cxp = (coef * rx * yp) / ry;
  const cyp = (-coef * ry * xp) / rx;
  const cx = cos * cxp - sin * cyp + (x1 + x2) / 2;
  const cy = sin * cxp + cos * cyp + (y1 + y2) / 2;
  const angle = (ux: number, uy: number, vx: number, vy: number) => Math.atan2(ux * vy - uy * vx, ux * vx + uy * vy);
  const theta1 = angle(1, 0, (xp - cxp) / rx, (yp - cyp) / ry);
  let delta = angle((xp - cxp) / rx, (yp - cyp) / ry, (-xp - cxp) / rx, (-yp - cyp) / ry);
  if (!sweep && delta > 0) delta -= 2 * Math.PI;
  if (sweep && delta < 0) delta += 2 * Math.PI;
  const steps = Math.max(8, Math.ceil(Math.abs(delta) / (Math.PI / 64)));
  const points: Point[] = [];
  for (let i = 1; i <= steps; i += 1) {
    const t = theta1 + (delta * i) / steps;
    const ex = rx * Math.cos(t);
    const ey = ry * Math.sin(t);
    points.push(i === steps ? to : [cos * ex - sin * ey + cx, sin * ex + cos * ey + cy]);
  }
  return points;
}

/** Closed polygons of a path in its own units. */
export function flattenPath(d: string): Point[][] {
  const tokens = tokenize(d);
  const polygons: Point[][] = [];
  let current: Point[] = [];
  let pos: Point = [0, 0];
  let start: Point = [0, 0];
  let command = "";
  let i = 0;
  const num = () => {
    const value = tokens[i];
    if (typeof value !== "number") throw new Error("Bad path data near token " + String(i) + ": " + d);
    i += 1;
    return value;
  };
  const close = () => { if (current.length > 2) polygons.push(current); current = []; };
  while (i < tokens.length) {
    const token = tokens[i];
    if (typeof token === "string") { command = token; i += 1; if (command === "Z" || command === "z") { close(); pos = start; continue; } }
    const rel = command === command.toLowerCase();
    const base = (x: number, y: number): Point => (rel ? [pos[0] + x, pos[1] + y] : [x, y]);
    switch (command.toUpperCase()) {
      case "M": {
        close();
        pos = base(num(), num());
        start = pos;
        current = [pos];
        command = rel ? "l" : "L";
        break;
      }
      case "L": pos = base(num(), num()); current.push(pos); break;
      case "H": { const x = num(); pos = [rel ? pos[0] + x : x, pos[1]]; current.push(pos); break; }
      case "V": { const y = num(); pos = [pos[0], rel ? pos[1] + y : y]; current.push(pos); break; }
      case "C": {
        const c1 = base(num(), num()); const c2 = base(num(), num()); const end = base(num(), num());
        const p0 = pos;
        for (let s = 1; s <= 32; s += 1) {
          const t = s / 32; const u = 1 - t;
          current.push(s === 32 ? end : [
            u * u * u * p0[0] + 3 * u * u * t * c1[0] + 3 * u * t * t * c2[0] + t * t * t * end[0],
            u * u * u * p0[1] + 3 * u * u * t * c1[1] + 3 * u * t * t * c2[1] + t * t * t * end[1],
          ]);
        }
        pos = end;
        break;
      }
      case "Q": {
        const c = base(num(), num()); const end = base(num(), num()); const p0 = pos;
        for (let s = 1; s <= 24; s += 1) {
          const t = s / 24; const u = 1 - t;
          current.push(s === 24 ? end : [u * u * p0[0] + 2 * u * t * c[0] + t * t * end[0], u * u * p0[1] + 2 * u * t * c[1] + t * t * end[1]]);
        }
        pos = end;
        break;
      }
      case "A": {
        const rx = num(); const ry = num(); const phi = num(); const large = num() !== 0; const sweep = num() !== 0;
        const end = base(num(), num());
        current.push(...arcPoints(pos, rx, ry, phi, large, sweep, end));
        pos = end;
        break;
      }
      default: throw new Error("Unsupported path command " + command);
    }
  }
  close();
  return polygons;
}

// ---------------------------------------------------------------------------------------------------------------
// Rasterizing: nonzero winding, 16 sub-scanlines per row, exact horizontal span coverage.

const SUBSAMPLES = 16;

/** Coverage (0..1) of the union of polygons under the nonzero rule. */
export function rasterize(polygons: readonly (readonly Point[])[], width: number, height: number): Float32Array {
  const coverage = new Float32Array(width * height);
  const edges: Array<{ x0: number; y0: number; x1: number; y1: number; dir: number }> = [];
  for (const polygon of polygons) {
    for (let k = 0; k < polygon.length; k += 1) {
      const a = polygon[k];
      const b = polygon[(k + 1) % polygon.length];
      if (!a || !b || a[1] === b[1]) continue;
      edges.push(a[1] < b[1] ? { x0: a[0], y0: a[1], x1: b[0], y1: b[1], dir: 1 } : { x0: b[0], y0: b[1], x1: a[0], y1: a[1], dir: -1 });
    }
  }
  const crossings: Array<{ x: number; dir: number }> = [];
  for (let row = 0; row < height; row += 1) {
    for (let s = 0; s < SUBSAMPLES; s += 1) {
      const y = row + (s + 0.5) / SUBSAMPLES;
      crossings.length = 0;
      for (const edge of edges) {
        if (y < edge.y0 || y >= edge.y1) continue;
        crossings.push({ x: edge.x0 + ((y - edge.y0) / (edge.y1 - edge.y0)) * (edge.x1 - edge.x0), dir: edge.dir });
      }
      crossings.sort((p, q) => p.x - q.x);
      let winding = 0;
      for (let c = 0; c < crossings.length - 1; c += 1) {
        const here = crossings[c];
        const next = crossings[c + 1];
        if (!here || !next) continue;
        winding += here.dir;
        if (winding === 0) continue;
        const from = Math.max(0, here.x);
        const to = Math.min(width, next.x);
        if (to <= from) continue;
        const offset = row * width;
        const first = Math.floor(from);
        const last = Math.min(width - 1, Math.floor(to - 1e-9));
        for (let px = first; px <= last; px += 1) {
          const overlap = Math.min(to, px + 1) - Math.max(from, px);
          if (overlap > 0) coverage[offset + px] = at(coverage, offset + px) + overlap / SUBSAMPLES;
        }
      }
    }
  }
  for (let k = 0; k < coverage.length; k += 1) coverage[k] = Math.min(1, at(coverage, k));
  return coverage;
}

function transform(polygons: Point[][], scale: number, cx: number, cy: number): Point[][] {
  return polygons.map((polygon) => polygon.map(([x, y]) => [cx + (x - VIEWBOX_CENTER) * scale, cy + (y - VIEWBOX_CENTER) * scale] as Point));
}

/** The idle eyes of the canonical head (goatBotHeadArt("idle")). */
export const GOAT2_EYES_PATH = goatBotHeadArt("idle").eyes;

/** Alpha of the GOAT 2 head with its eyes cut through, the 20-unit box drawn at markSize px around (cx, cy). */
export function headMask(size: number, markSize: number): Float32Array {
  const scale = markSize / VIEWBOX_SIZE;
  const head = rasterize(transform(flattenPath(GOAT_BOT_HEAD_PATH), scale, size / 2, size / 2), size, size);
  const eyes = rasterize(transform(flattenPath(GOAT2_EYES_PATH), scale, size / 2, size / 2), size, size);
  for (let k = 0; k < head.length; k += 1) head[k] = at(head, k) * (1 - at(eyes, k));
  return head;
}

/** The farthest point of the head from the canvas centre, in px, for a mark drawn at markSize px. */
export function headReach(markSize: number): number {
  const scale = markSize / VIEWBOX_SIZE;
  let reach = 0;
  for (const polygon of flattenPath(GOAT_BOT_HEAD_PATH)) {
    for (const [x, y] of polygon) reach = Math.max(reach, Math.hypot(x - VIEWBOX_CENTER, y - VIEWBOX_CENTER) * scale);
  }
  return reach;
}

function hex(color: string): [number, number, number] {
  const m = /^#([0-9a-f]{6})$/i.exec(color);
  if (!m) throw new Error("Expected #RRGGBB: " + color);
  const v = Number.parseInt(m[1] ?? "", 16);
  return [(v >> 16) & 255, (v >> 8) & 255, v & 255];
}

export function solid(size: number, color: string): Bitmap {
  const [r, g, b] = hex(color);
  const data = new Uint8ClampedArray(size * size * 4);
  for (let k = 0; k < size * size; k += 1) data.set([r, g, b, 255], k * 4);
  return { width: size, height: size, data };
}

export function tint(mask: Float32Array, size: number, color: string): Bitmap {
  const [r, g, b] = hex(color);
  const data = new Uint8ClampedArray(size * size * 4);
  for (let k = 0; k < mask.length; k += 1) {
    const a = Math.round(at(mask, k) * 255);
    if (a > 0) data.set([r, g, b, a], k * 4);
  }
  return { width: size, height: size, data };
}

// ---------------------------------------------------------------------------------------------------------------
// The Android icon set (dp at xxxhdpi, 4 px per dp).

const PX_PER_DP = 4;
/** Adaptive icon: 108 dp canvas, 72 dp visible through the launcher mask, 66 dp safe circle. */
export const ADAPTIVE = { canvasDp: 108, visibleDp: 72, safeDp: 66 } as const;
/** Android 12+ splash icon without a background: 288 dp canvas, the icon shown inside a 192 dp circle. */
export const SPLASH = { canvasDp: 288, circleDp: 192 } as const;
/** Status bar icon: 24 dp with a 20 dp live area. */
export const NOTIFICATION = { canvasDp: 24, liveDp: 20 } as const;

export const ADAPTIVE_MARK_PX = MARK_TO_VISIBLE_RATIO * ADAPTIVE.visibleDp * PX_PER_DP;
export const SPLASH_MARK_PX = MARK_TO_VISIBLE_RATIO * SPLASH.circleDp * PX_PER_DP;
export const NOTIFICATION_MARK_PX = NOTIFICATION.liveDp * PX_PER_DP;

export type AndroidChannel = "dev" | "nightly" | "prod";
const CHANNEL_BACKGROUND: Record<AndroidChannel, string> = {
  dev: BRAND_CHANNEL_ICON_BACKGROUND.dev,
  nightly: BRAND_CHANNEL_ICON_BACKGROUND.nightly,
  prod: BRAND_CHANNEL_ICON_BACKGROUND.stable,
};

/** Every PNG the generator owns, by repo-relative path. */
export function renderAndroidIcons(): Map<string, Bitmap> {
  const adaptive = ADAPTIVE.canvasDp * PX_PER_DP;
  const splash = SPLASH.canvasDp * PX_PER_DP;
  const notification = NOTIFICATION.canvasDp * PX_PER_DP;
  const adaptiveMask = headMask(adaptive, ADAPTIVE_MARK_PX);
  const splashMask = headMask(splash, SPLASH_MARK_PX);
  const out = new Map<string, Bitmap>();
  out.set(MOBILE_ASSETS + "/android-icon-foreground.png", tint(adaptiveMask, adaptive, GOAT2_HEAD_COLOR));
  out.set(MOBILE_ASSETS + "/android-icon-mark.png", tint(adaptiveMask, adaptive, WHITE));
  out.set(MOBILE_ASSETS + "/android-notification-icon.png", tint(headMask(notification, NOTIFICATION_MARK_PX), notification, WHITE));
  out.set(MOBILE_ASSETS + "/android-icon-background-dev.png", solid(adaptive, CHANNEL_BACKGROUND.dev));
  out.set(MOBILE_ASSETS + "/android-icon-background-nightly.png", solid(adaptive, CHANNEL_BACKGROUND.nightly));
  // One splash mark for every channel (the window background carries the channel colour); a file per channel keeps
  // app.config.ts able to diverge later without a config change.
  for (const channel of ["dev", "nightly", "prod"] as const) {
    out.set(MOBILE_ASSETS + "/android-splash-icon-" + channel + ".png", tint(splashMask, splash, GOAT2_HEAD_COLOR));
  }
  return out;
}

// ---------------------------------------------------------------------------------------------------------------
// The agent activity notification's small icon (vector drawable), the same head with its eyes as holes.

const n3 = (value: number) => String(Number(value.toFixed(3)));

/** Eye capsules redrawn counter-clockwise so the nonzero rule cuts them out of the clockwise head. */
export function reversedEyesPath(eyes: string = GOAT2_EYES_PATH): string {
  const capsules = eyes.match(/M[^M]+/g) ?? [];
  return capsules.map((capsule) => {
    const v = (capsule.match(/-?\d*\.?\d+/g) ?? []).map(Number);
    if (v.length !== 18) throw new Error("Unexpected eye capsule: " + capsule);
    // M ax ay A r r 0 0 1 bx by L cx cy A r r 0 0 1 dx dy Z
    const [ax, ay, r, , , , , bx, by, cx, cy, , , , , , dx, dy] = v as [number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number, number];
    return "M" + n3(dx) + " " + n3(dy) + " A" + n3(r) + " " + n3(r) + " 0 0 0 " + n3(cx) + " " + n3(cy) + " L" + n3(bx) + " " + n3(by) +
      " A" + n3(r) + " " + n3(r) + " 0 0 0 " + n3(ax) + " " + n3(ay) + " Z";
  }).join(" ");
}

export const AGENT_ACTIVITY_MARK_PATH = "apps/mobile/modules/goat-agent-notifications/android/src/main/res/drawable/agent_activity_mark.xml";

export function agentActivityMarkXml(): string {
  // Status bar icon: the 20-unit box in a 24 dp viewport (2 dp live-area margin), white, nonzero fill.
  const pathData = GOAT_BOT_HEAD_PATH + " " + reversedEyesPath();
  return [
    "<!-- Generated by scripts/export-android-icons.ts from packages/goat2-client/src/shared/botFaceHead.ts. -->",
    '<vector xmlns:android="http://schemas.android.com/apk/res/android"',
    '    android:width="24dp" android:height="24dp"',
    '    android:viewportWidth="24" android:viewportHeight="24">',
    '    <path android:pathData="' + pathData + '"',
    '        android:fillColor="#FFFFFFFF" android:fillType="nonZero" />',
    "</vector>",
    "",
  ].join("\n");
}

// ---------------------------------------------------------------------------------------------------------------
// PNG (8-bit RGBA, no interlace).

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array): number {
  let c = 0xffffffff;
  for (const byte of bytes) c = at(CRC_TABLE, (c ^ byte) & 0xff) ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type: string, body: Uint8Array): Buffer {
  const head = Buffer.alloc(8);
  head.writeUInt32BE(body.length, 0);
  head.write(type, 4, "ascii");
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), body])), 0);
  return Buffer.concat([head, body, crc]);
}

export function encodePng(bitmap: Bitmap): Buffer {
  const header = Buffer.alloc(13);
  header.writeUInt32BE(bitmap.width, 0);
  header.writeUInt32BE(bitmap.height, 4);
  header.set([8, 6, 0, 0, 0], 8);
  const raw = Buffer.alloc((bitmap.width * 4 + 1) * bitmap.height);
  for (let y = 0; y < bitmap.height; y += 1) {
    raw[y * (bitmap.width * 4 + 1)] = 0;
    raw.set(bitmap.data.subarray(y * bitmap.width * 4, (y + 1) * bitmap.width * 4), y * (bitmap.width * 4 + 1) + 1);
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", header),
    chunk("IDAT", zlib.deflateSync(raw, { level: 9 })),
    chunk("IEND", new Uint8Array()),
  ]);
}

export interface DecodedPng extends Bitmap { readonly colorType: number; readonly bitDepth: number }

/** Decodes 8-bit RGB/RGBA PNGs (every filter type); returns RGBA. */
export function decodePng(bytes: Buffer): DecodedPng {
  if (!bytes.subarray(0, 8).equals(Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]))) throw new Error("Not a PNG");
  let offset = 8;
  let width = 0, height = 0, bitDepth = 0, colorType = 0, interlace = 0;
  const idat: Buffer[] = [];
  while (offset < bytes.length) {
    const length = bytes.readUInt32BE(offset);
    const type = bytes.toString("ascii", offset + 4, offset + 8);
    const body = bytes.subarray(offset + 8, offset + 8 + length);
    if (crc32(bytes.subarray(offset + 4, offset + 8 + length)) !== bytes.readUInt32BE(offset + 8 + length)) throw new Error("Bad CRC in " + type);
    if (type === "IHDR") { width = body.readUInt32BE(0); height = body.readUInt32BE(4); bitDepth = at(body, 8); colorType = at(body, 9); interlace = at(body, 12); }
    else if (type === "IDAT") idat.push(body);
    else if (type === "IEND") break;
    offset += 12 + length;
  }
  if (bitDepth !== 8 || (colorType !== 6 && colorType !== 2) || interlace !== 0) throw new Error("Unsupported PNG format");
  const channels = colorType === 6 ? 4 : 3;
  const stride = width * channels;
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const pixels = new Uint8Array(stride * height);
  for (let y = 0; y < height; y += 1) {
    const filter = at(raw, y * (stride + 1));
    for (let x = 0; x < stride; x += 1) {
      const value = at(raw, y * (stride + 1) + 1 + x);
      const left = x >= channels ? at(pixels, y * stride + x - channels) : 0;
      const up = y > 0 ? at(pixels, (y - 1) * stride + x) : 0;
      const upLeft = x >= channels && y > 0 ? at(pixels, (y - 1) * stride + x - channels) : 0;
      let predicted = 0;
      if (filter === 1) predicted = left;
      else if (filter === 2) predicted = up;
      else if (filter === 3) predicted = (left + up) >> 1;
      else if (filter === 4) {
        const p = left + up - upLeft;
        const pa = Math.abs(p - left), pb = Math.abs(p - up), pc = Math.abs(p - upLeft);
        predicted = pa <= pb && pa <= pc ? left : pb <= pc ? up : upLeft;
      } else if (filter !== 0) throw new Error("Bad PNG filter " + String(filter));
      pixels[y * stride + x] = (value + predicted) & 255;
    }
  }
  const data = new Uint8ClampedArray(width * height * 4);
  for (let k = 0; k < width * height; k += 1) {
    data[k * 4] = at(pixels, k * channels);
    data[k * 4 + 1] = at(pixels, k * channels + 1);
    data[k * 4 + 2] = at(pixels, k * channels + 2);
    data[k * 4 + 3] = channels === 4 ? at(pixels, k * channels + 3) : 255;
  }
  return { width, height, data, colorType, bitDepth };
}

// ---------------------------------------------------------------------------------------------------------------
// Previews (PR evidence only): the launcher icon through circle, squircle and rounded-square masks, and the
// Android 12+ splash circle, beside the iOS tile.

function over(dst: Bitmap, src: Bitmap, x0: number, y0: number, mask?: (x: number, y: number) => number) {
  for (let y = 0; y < src.height; y += 1) {
    for (let x = 0; x < src.width; x += 1) {
      const dx = x0 + x, dy = y0 + y;
      if (dx < 0 || dy < 0 || dx >= dst.width || dy >= dst.height) continue;
      const s = (y * src.width + x) * 4;
      const a = (at(src.data, s + 3) / 255) * (mask ? mask(x, y) : 1);
      if (a <= 0) continue;
      const d = (dy * dst.width + dx) * 4;
      const da = at(dst.data, d + 3) / 255;
      const outA = a + da * (1 - a);
      for (let c = 0; c < 3; c += 1) dst.data[d + c] = Math.round((at(src.data, s + c) * a + at(dst.data, d + c) * da * (1 - a)) / outA);
      dst.data[d + 3] = Math.round(outA * 255);
    }
  }
}

function scaled(src: Bitmap, size: number): Bitmap {
  // Box filter downsample, nearest-neighbour upsample (previews only).
  const data = new Uint8ClampedArray(size * size * 4);
  const f = src.width / size;
  if (f <= 1) {
    for (let y = 0; y < size; y += 1) for (let x = 0; x < size; x += 1) {
      const s = (Math.floor(y * f) * src.width + Math.floor(x * f)) * 4;
      data.set(src.data.subarray(s, s + 4), (y * size + x) * 4);
    }
    return { width: size, height: size, data };
  }
  for (let y = 0; y < size; y += 1) for (let x = 0; x < size; x += 1) {
    let r = 0, g = 0, b = 0, alpha = 0, count = 0;
    for (let sy = Math.floor(y * f); sy < Math.floor((y + 1) * f); sy += 1) for (let sx = Math.floor(x * f); sx < Math.floor((x + 1) * f); sx += 1) {
      const s = (sy * src.width + sx) * 4; const a = at(src.data, s + 3);
      r += at(src.data, s) * a; g += at(src.data, s + 1) * a; b += at(src.data, s + 2) * a; alpha += a; count += 1;
    }
    const d = (y * size + x) * 4;
    if (alpha > 0) { data[d] = r / alpha; data[d + 1] = g / alpha; data[d + 2] = b / alpha; }
    data[d + 3] = count > 0 ? alpha / count : 0;
  }
  return { width: size, height: size, data };
}

const shapeMasks: Record<"circle" | "squircle" | "rounded", (u: number, v: number) => boolean> = {
  circle: (u, v) => u * u + v * v <= 1,
  squircle: (u, v) => Math.abs(u) ** 4 + Math.abs(v) ** 4 <= 1,
  rounded: (u, v) => { const r = 0.36; const ax = Math.max(0, Math.abs(u) - (1 - r)); const ay = Math.max(0, Math.abs(v) - (1 - r)); return ax * ax + ay * ay <= r * r; },
};

/** One preview row: iOS tile, launcher icon in three masks, Android 12+ splash, all at tile px. */
export function previewRow(layers: { foreground: Bitmap; background: Bitmap; splash: Bitmap; splashBackground: string }, ios: Bitmap, tile = 288): Bitmap {
  const gap = 24;
  const width = gap + 5 * (tile + gap);
  const out: Bitmap = { width, height: tile + 2 * gap, data: new Uint8ClampedArray(width * (tile + 2 * gap) * 4) };
  for (let k = 0; k < out.width * out.height; k += 1) out.data.set([0x5b, 0x5f, 0x66, 255], k * 4);
  over(out, scaled(ios, tile), gap, gap, (x, y) => (shapeMasks.rounded((x + 0.5) / (tile / 2) - 1, (y + 0.5) / (tile / 2) - 1) ? 1 : 0));
  // A launcher draws the 72 dp visible part of the 108 dp layers at the tile size.
  const visible = Math.round(tile * (ADAPTIVE.canvasDp / ADAPTIVE.visibleDp));
  const inset = Math.round((visible - tile) / 2);
  const fg = scaled(layers.foreground, visible);
  const bg = scaled(layers.background, visible);
  (["circle", "squircle", "rounded"] as const).forEach((shape, index) => {
    const x0 = gap + (index + 1) * (tile + gap) - inset;
    const m = (x: number, y: number) => (shapeMasks[shape]((x - inset + 0.5) / (tile / 2) - 1, (y - inset + 0.5) / (tile / 2) - 1) ? 1 : 0);
    over(out, bg, x0, gap - inset, m);
    over(out, fg, x0, gap - inset, m);
  });
  // Android 12+ splash: the window background, the 288 dp icon centred, its 192 dp circle drawn at the tile size.
  const splashSize = Math.round(tile * (SPLASH.canvasDp / SPLASH.circleDp));
  const sInset = Math.round((splashSize - tile) / 2);
  const sx = gap + 4 * (tile + gap);
  over(out, solid(tile, layers.splashBackground), sx, gap);
  over(out, scaled(layers.splash, splashSize), sx - sInset, gap - sInset, (x, y) => (shapeMasks.circle((x - sInset + 0.5) / (tile / 2) - 1, (y - sInset + 0.5) / (tile / 2) - 1) ? 1 : 0));
  return out;
}

export function stack(rows: Bitmap[]): Bitmap {
  const width = Math.max(...rows.map((r) => r.width));
  const height = rows.reduce((h, r) => h + r.height, 0);
  const out: Bitmap = { width, height, data: new Uint8ClampedArray(width * height * 4) };
  let y = 0;
  for (const row of rows) { over(out, row, 0, y); y += row.height; }
  return out;
}

// ---------------------------------------------------------------------------------------------------------------

function main(argv: readonly string[]) {
  const check = argv.includes("--check");
  const previewIndex = argv.indexOf("--preview");
  const rendered = renderAndroidIcons();
  const stale: string[] = [];
  for (const [relative, bitmap] of rendered) {
    const file = path.join(REPO_ROOT, relative);
    if (check) {
      const current = fs.existsSync(file) ? decodePng(fs.readFileSync(file)) : null;
      if (!current || current.width !== bitmap.width || current.height !== bitmap.height || !Buffer.from(current.data).equals(Buffer.from(bitmap.data))) stale.push(relative);
    } else fs.writeFileSync(file, encodePng(bitmap));
  }
  const xmlFile = path.join(REPO_ROOT, AGENT_ACTIVITY_MARK_PATH);
  if (check) { if (fs.readFileSync(xmlFile, "utf8") !== agentActivityMarkXml()) stale.push(AGENT_ACTIVITY_MARK_PATH); }
  else fs.writeFileSync(xmlFile, agentActivityMarkXml());
  if (previewIndex >= 0) {
    // Reads the files on disk: after a write the new set, under --check the committed one (the "before" picture).
    const dir = argv[previewIndex + 1];
    if (!dir) throw new Error("--preview needs a directory");
    fs.mkdirSync(dir, { recursive: true });
    const read = (relative: string) => decodePng(fs.readFileSync(path.join(REPO_ROOT, relative)));
    const ios = read("assets/goat2/goat2-ios-1024.png");
    const rows = (["dev", "nightly", "prod"] as const).map((channel) => previewRow({
      foreground: read(MOBILE_ASSETS + "/android-icon-foreground.png"),
      background: channel === "prod" ? solid(432, CHANNEL_BACKGROUND.prod) : read(MOBILE_ASSETS + "/android-icon-background-" + channel + ".png"),
      splash: read(MOBILE_ASSETS + "/android-splash-icon-" + channel + ".png"),
      splashBackground: CHANNEL_BACKGROUND[channel],
    }, ios));
    fs.writeFileSync(path.join(dir, "android-icons-preview.png"), encodePng(stack(rows)));
    const tiles = [read(MOBILE_ASSETS + "/android-icon-mark.png"), read(MOBILE_ASSETS + "/android-notification-icon.png")];
    const sheet = solid(2 * 240 + 3 * 24, "#2B2E33");
    const themed: Bitmap = { width: sheet.width, height: 240 + 48, data: sheet.data.slice(0, sheet.width * (240 + 48) * 4) };
    tiles.forEach((tile, index) => over(themed, scaled(tile, 240), 24 + index * (240 + 24), 24));
    fs.writeFileSync(path.join(dir, "android-monochrome-preview.png"), encodePng(themed));
  }
  if (stale.length > 0) {
    console.error("Android icons differ from scripts/export-android-icons.ts; run it and commit:\n  " + stale.join("\n  "));
    process.exitCode = 1;
  } else console.log(check ? "android icons: in sync" : "android icons: wrote " + String(rendered.size + 1) + " files");
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2));

