// Pure-TypeScript fail-closed PNG pixel redactor (RFC 2083 + node:zlib) for zero-DOM-mutation
// capture redaction (B033). Paints opaque #808080 boxes directly onto captured PNG pixels without
// touching live DOM attributes or inline styles.
import { deflateSync, inflateSync } from "node:zlib";

export interface RedactCssRect {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface PngRedactionOptions {
  readonly cssWidth?: number;
  readonly cssHeight?: number;
  readonly dpr?: number;
  readonly cropRect?: RedactCssRect;
  readonly marginPx?: number;
  readonly fillColor?: readonly [number, number, number, number];
}

export class PngRedactionError extends Error {
  constructor(message: string) {
    super(message);
    this.name = "PngRedactionError";
  }
}

const PNG_SIG = new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
const MAX_DIM = 16_384;
const MAX_PIXELS = 64 * 1024 * 1024;
const DEFAULT_FILL: readonly [number, number, number, number] = [0x80, 0x80, 0x80, 0xff];
const DEFAULT_MARGIN_PX = 2;

const CRC_TABLE = (() => {
  const table = new Uint32Array(256);
  for (let n = 0; n < 256; n += 1) {
    let c = n;
    for (let k = 0; k < 8; k += 1) {
      c = (c & 1) !== 0 ? (0xedb88320 ^ (c >>> 1)) >>> 0 : c >>> 1;
    }
    table[n] = c >>> 0;
  }
  return table;
})();

function crc32(bytes: Uint8Array, start = 0, end = bytes.length): number {
  let c = 0xffffffff;
  for (let i = start; i < end; i += 1) {
    const byte = bytes[i] ?? 0;
    c = (CRC_TABLE[(c ^ byte) & 0xff] ?? 0) ^ (c >>> 8);
  }
  return (c ^ 0xffffffff) >>> 0;
}

function readU32BE(buf: Uint8Array, offset: number): number {
  const b0 = buf[offset] ?? 0;
  const b1 = buf[offset + 1] ?? 0;
  const b2 = buf[offset + 2] ?? 0;
  const b3 = buf[offset + 3] ?? 0;
  return (((b0 << 24) >>> 0) | (b1 << 16) | (b2 << 8) | b3) >>> 0;
}

function writeU32BE(buf: Uint8Array, offset: number, value: number): void {
  buf[offset] = (value >>> 24) & 0xff;
  buf[offset + 1] = (value >>> 16) & 0xff;
  buf[offset + 2] = (value >>> 8) & 0xff;
  buf[offset + 3] = value & 0xff;
}

function paethPredictor(a: number, b: number, c: number): number {
  const p = a + b - c;
  const pa = Math.abs(p - a);
  const pb = Math.abs(p - b);
  const pc = Math.abs(p - c);
  if (pa <= pb && pa <= pc) return a;
  if (pb <= pc) return b;
  return c;
}

export function decodePngRgba(pngBytes: Uint8Array): {
  readonly width: number;
  readonly height: number;
  readonly rgba: Uint8Array;
} {
  if (pngBytes.byteLength < 33) {
    throw new PngRedactionError("PNG buffer too small");
  }
  for (let i = 0; i < 8; i += 1) {
    if (pngBytes[i] !== PNG_SIG[i]) {
      throw new PngRedactionError("Invalid PNG signature");
    }
  }

  let offset = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = -1;
  let sawIhdr = false;
  let sawIend = false;
  let palette: Uint8Array | undefined;
  let trns: Uint8Array | undefined;
  const idatChunks: Uint8Array[] = [];
  let totalIdatBytes = 0;

  while (offset + 12 <= pngBytes.byteLength) {
    const length = readU32BE(pngBytes, offset);
    if (length > 0x7fffffff || offset + 12 + length > pngBytes.byteLength) {
      throw new PngRedactionError("Truncated PNG chunk");
    }
    const typeStart = offset + 4;
    const dataStart = offset + 8;
    const dataEnd = dataStart + length;
    const expectedCrc = readU32BE(pngBytes, dataEnd);
    const actualCrc = crc32(pngBytes, typeStart, dataEnd);
    if (actualCrc !== expectedCrc) {
      throw new PngRedactionError("PNG chunk CRC mismatch");
    }
    const chunkType = String.fromCharCode(
      pngBytes[typeStart] ?? 0,
      pngBytes[typeStart + 1] ?? 0,
      pngBytes[typeStart + 2] ?? 0,
      pngBytes[typeStart + 3] ?? 0,
    );
    if (chunkType === "IHDR") {
      if (sawIhdr || length !== 13) {
        throw new PngRedactionError("Invalid IHDR chunk");
      }
      width = readU32BE(pngBytes, dataStart);
      height = readU32BE(pngBytes, dataStart + 4);
      bitDepth = pngBytes[dataStart + 8] ?? 0;
      colorType = pngBytes[dataStart + 9] ?? -1;
      const compression = pngBytes[dataStart + 10] ?? 1;
      const filter = pngBytes[dataStart + 11] ?? 1;
      const interlace = pngBytes[dataStart + 12] ?? 1;
      if (
        width <= 0 ||
        height <= 0 ||
        width > MAX_DIM ||
        height > MAX_DIM ||
        width * height > MAX_PIXELS
      ) {
        throw new PngRedactionError("Unsupported PNG dimensions");
      }
      if (bitDepth !== 8 || compression !== 0 || filter !== 0 || interlace !== 0) {
        throw new PngRedactionError("Unsupported PNG encoding parameters");
      }
      if (![0, 2, 3, 4, 6].includes(colorType)) {
        throw new PngRedactionError(`Unsupported PNG color type ${colorType}`);
      }
      sawIhdr = true;
    } else if (chunkType === "PLTE") {
      palette = pngBytes.subarray(dataStart, dataEnd);
    } else if (chunkType === "tRNS") {
      trns = pngBytes.subarray(dataStart, dataEnd);
    } else if (chunkType === "IDAT") {
      if (!sawIhdr) throw new PngRedactionError("IDAT before IHDR");
      const slice = pngBytes.subarray(dataStart, dataEnd);
      idatChunks.push(slice);
      totalIdatBytes += slice.byteLength;
    } else if (chunkType === "IEND") {
      sawIend = true;
      break;
    }
    offset = dataEnd + 4;
  }

  if (!sawIhdr || !sawIend || idatChunks.length === 0) {
    throw new PngRedactionError("Incomplete PNG stream");
  }

  const bpp = colorType === 6 ? 4 : colorType === 2 ? 3 : colorType === 4 ? 2 : 1;
  const stride = width * bpp;
  const expectedRawLen = height * (stride + 1);
  const compressed = new Uint8Array(totalIdatBytes);
  let pos = 0;
  for (const chunk of idatChunks) {
    compressed.set(chunk, pos);
    pos += chunk.byteLength;
  }

  let raw: Uint8Array;
  try {
    raw = new Uint8Array(inflateSync(compressed, { maxOutputLength: expectedRawLen }));
  } catch (cause) {
    throw new PngRedactionError(`Failed to inflate PNG IDAT: ${String(cause)}`);
  }
  if (raw.byteLength !== expectedRawLen) {
    throw new PngRedactionError("Inflated PNG byte count mismatch");
  }

  const recon = new Uint8Array(height * stride);
  for (let y = 0; y < height; y += 1) {
    const rawRow = y * (stride + 1);
    const filterType = raw[rawRow] ?? 0;
    const outRow = y * stride;
    const prevRow = (y - 1) * stride;
    for (let x = 0; x < stride; x += 1) {
      const filt = raw[rawRow + 1 + x] ?? 0;
      const a = x >= bpp ? (recon[outRow + x - bpp] ?? 0) : 0;
      const b = y > 0 ? (recon[prevRow + x] ?? 0) : 0;
      const c = y > 0 && x >= bpp ? (recon[prevRow + x - bpp] ?? 0) : 0;
      let val: number;
      switch (filterType) {
        case 0:
          val = filt;
          break;
        case 1:
          val = (filt + a) & 0xff;
          break;
        case 2:
          val = (filt + b) & 0xff;
          break;
        case 3:
          val = (filt + ((a + b) >>> 1)) & 0xff;
          break;
        case 4:
          val = (filt + paethPredictor(a, b, c)) & 0xff;
          break;
        default:
          throw new PngRedactionError(`Unknown PNG filter type ${filterType}`);
      }
      recon[outRow + x] = val;
    }
  }

  const rgba = new Uint8Array(width * height * 4);
  if (colorType === 6) {
    rgba.set(recon);
  } else if (colorType === 2) {
    for (let i = 0, j = 0; i < recon.byteLength; i += 3, j += 4) {
      rgba[j] = recon[i] ?? 0;
      rgba[j + 1] = recon[i + 1] ?? 0;
      rgba[j + 2] = recon[i + 2] ?? 0;
      rgba[j + 3] = 255;
    }
  } else if (colorType === 0) {
    for (let i = 0, j = 0; i < recon.byteLength; i += 1, j += 4) {
      const g = recon[i] ?? 0;
      rgba[j] = g;
      rgba[j + 1] = g;
      rgba[j + 2] = g;
      rgba[j + 3] = 255;
    }
  } else if (colorType === 4) {
    for (let i = 0, j = 0; i < recon.byteLength; i += 2, j += 4) {
      const g = recon[i] ?? 0;
      rgba[j] = g;
      rgba[j + 1] = g;
      rgba[j + 2] = g;
      rgba[j + 3] = recon[i + 1] ?? 255;
    }
  } else if (colorType === 3) {
    if (!palette || palette.byteLength < 3) {
      throw new PngRedactionError("Indexed PNG missing PLTE chunk");
    }
    for (let i = 0, j = 0; i < recon.byteLength; i += 1, j += 4) {
      const idx = recon[i] ?? 0;
      const pOff = idx * 3;
      if (pOff + 2 >= palette.byteLength) {
        throw new PngRedactionError("Indexed PNG palette index out of range");
      }
      rgba[j] = palette[pOff] ?? 0;
      rgba[j + 1] = palette[pOff + 1] ?? 0;
      rgba[j + 2] = palette[pOff + 2] ?? 0;
      rgba[j + 3] = trns && idx < trns.byteLength ? (trns[idx] ?? 255) : 255;
    }
  }

  return { width, height, rgba };
}

function makeChunk(type: string, data: Uint8Array): Uint8Array {
  const out = new Uint8Array(12 + data.byteLength);
  writeU32BE(out, 0, data.byteLength);
  out[4] = type.charCodeAt(0);
  out[5] = type.charCodeAt(1);
  out[6] = type.charCodeAt(2);
  out[7] = type.charCodeAt(3);
  out.set(data, 8);
  writeU32BE(out, 8 + data.byteLength, crc32(out, 4, 8 + data.byteLength));
  return out;
}

export function encodePngRgba(width: number, height: number, rgba: Uint8Array): Uint8Array {
  if (
    !Number.isInteger(width) ||
    !Number.isInteger(height) ||
    width <= 0 ||
    height <= 0 ||
    width > MAX_DIM ||
    height > MAX_DIM ||
    width * height > MAX_PIXELS ||
    rgba.byteLength !== width * height * 4
  ) {
    throw new PngRedactionError("Invalid RGBA buffer for PNG encoding");
  }
  const ihdr = new Uint8Array(13);
  writeU32BE(ihdr, 0, width);
  writeU32BE(ihdr, 4, height);
  ihdr[8] = 8;
  ihdr[9] = 6;
  ihdr[10] = 0;
  ihdr[11] = 0;
  ihdr[12] = 0;

  const stride = width * 4;
  const raw = new Uint8Array(height * (stride + 1));
  for (let y = 0; y < height; y += 1) {
    const rawRow = y * (stride + 1);
    raw[rawRow] = 0;
    raw.set(rgba.subarray(y * stride, (y + 1) * stride), rawRow + 1);
  }
  const compressed = new Uint8Array(deflateSync(raw, { level: 3 }));
  const ihdrChunk = makeChunk("IHDR", ihdr);
  const idatChunk = makeChunk("IDAT", compressed);
  const iendChunk = makeChunk("IEND", new Uint8Array(0));

  const out = new Uint8Array(
    PNG_SIG.byteLength + ihdrChunk.byteLength + idatChunk.byteLength + iendChunk.byteLength,
  );
  let pos = 0;
  out.set(PNG_SIG, pos);
  pos += PNG_SIG.byteLength;
  out.set(ihdrChunk, pos);
  pos += ihdrChunk.byteLength;
  out.set(idatChunk, pos);
  pos += idatChunk.byteLength;
  out.set(iendChunk, pos);
  return out;
}

export function redactPngBuffer(
  pngBytes: Uint8Array,
  rects: ReadonlyArray<RedactCssRect>,
  options?: PngRedactionOptions,
): Uint8Array {
  if (rects.length === 0) return pngBytes;
  const { width, height, rgba } = decodePngRgba(pngBytes);
  const cropX = options?.cropRect ? options.cropRect.x : 0;
  const cropY = options?.cropRect ? options.cropRect.y : 0;
  if (!Number.isFinite(cropX) || !Number.isFinite(cropY)) {
    throw new PngRedactionError("Non-finite cropRect coordinates");
  }
  const refCssW =
    options?.cropRect && options.cropRect.width > 0
      ? options.cropRect.width
      : options?.cssWidth;
  const refCssH =
    options?.cropRect && options.cropRect.height > 0
      ? options.cropRect.height
      : options?.cssHeight;
  const fallbackDpr =
    typeof options?.dpr === "number" && Number.isFinite(options.dpr) && options.dpr > 0
      ? options.dpr
      : 1;
  const scaleX =
    typeof refCssW === "number" && Number.isFinite(refCssW) && refCssW > 0
      ? width / refCssW
      : fallbackDpr;
  const scaleY =
    typeof refCssH === "number" && Number.isFinite(refCssH) && refCssH > 0
      ? height / refCssH
      : scaleX;
  const margin =
    typeof options?.marginPx === "number" && Number.isFinite(options.marginPx) && options.marginPx >= 0
      ? options.marginPx
      : DEFAULT_MARGIN_PX;
  const fill = options?.fillColor ?? DEFAULT_FILL;

  for (const rect of rects) {
    if (
      !Number.isFinite(rect.x) ||
      !Number.isFinite(rect.y) ||
      !Number.isFinite(rect.width) ||
      !Number.isFinite(rect.height)
    ) {
      throw new PngRedactionError("Non-finite redaction rect");
    }
    if (rect.width <= 0 || rect.height <= 0) continue;
    const lx0 = rect.x - cropX;
    const ly0 = rect.y - cropY;
    const lx1 = lx0 + rect.width;
    const ly1 = ly0 + rect.height;
    const px0 = Math.max(0, Math.min(width, Math.floor(lx0 * scaleX) - margin));
    const py0 = Math.max(0, Math.min(height, Math.floor(ly0 * scaleY) - margin));
    const px1 = Math.max(0, Math.min(width, Math.ceil(lx1 * scaleX) + margin));
    const py1 = Math.max(0, Math.min(height, Math.ceil(ly1 * scaleY) + margin));
    if (px1 <= px0 || py1 <= py0) continue;
    for (let y = py0; y < py1; y += 1) {
      const row = y * width * 4;
      for (let x = px0; x < px1; x += 1) {
        const idx = row + x * 4;
        rgba[idx] = fill[0];
        rgba[idx + 1] = fill[1];
        rgba[idx + 2] = fill[2];
        rgba[idx + 3] = fill[3];
      }
    }
  }

  return encodePngRgba(width, height, rgba);
}
