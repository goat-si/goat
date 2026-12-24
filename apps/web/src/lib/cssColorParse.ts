// Reads the CSS colors a theme may use into channels of 0..1. Pure: theme import, theme CSS and the studio share it.
export interface RgbTuple {
  readonly r: number;
  readonly g: number;
  readonly b: number;
}

export interface RgbaTuple extends RgbTuple {
  readonly a: number;
}

const NUMBER_RE = /^[+-]?(?:\d+(?:\.\d+)?|\.\d+)$/;

export function clamp01(value: number): number {
  return Math.min(1, Math.max(0, value));
}

function parseAlphaToken(token: string | undefined): number | null {
  if (token === undefined) return 1;
  const trimmed = token.trim();
  if (trimmed.endsWith("%")) {
    const raw = trimmed.slice(0, -1);
    if (!NUMBER_RE.test(raw)) return null;
    const n = Number.parseFloat(raw);
    return Number.isFinite(n) ? clamp01(n / 100) : null;
  }
  if (!NUMBER_RE.test(trimmed)) return null;
  const n = Number.parseFloat(trimmed);
  return Number.isFinite(n) ? clamp01(n) : null;
}

function parseHueDegrees(token: string): number | null {
  const lower = token.trim().toLowerCase();
  if (lower === "none") return 0;
  let factor = 1;
  let numStr = lower;
  if (lower.endsWith("deg")) {
    numStr = lower.slice(0, -3);
  } else if (lower.endsWith("grad")) {
    factor = 0.9;
    numStr = lower.slice(0, -4);
  } else if (lower.endsWith("rad")) {
    factor = 180 / Math.PI;
    numStr = lower.slice(0, -3);
  } else if (lower.endsWith("turn")) {
    factor = 360;
    numStr = lower.slice(0, -4);
  }
  if (!NUMBER_RE.test(numStr)) return null;
  const n = Number.parseFloat(numStr);
  if (!Number.isFinite(n)) return null;
  const deg = (n * factor) % 360;
  return deg < 0 ? deg + 360 : deg;
}

function parsePercentage01(token: string): number | null {
  const trimmed = token.trim();
  if (!trimmed.endsWith("%")) return null;
  const raw = trimmed.slice(0, -1);
  if (!NUMBER_RE.test(raw)) return null;
  const n = Number.parseFloat(raw);
  return Number.isFinite(n) ? clamp01(n / 100) : null;
}

function parseHexToRgba(hex: string): RgbaTuple | null {
  const body = hex.slice(1);
  if (!/^[0-9a-fA-F]+$/.test(body)) return null;
  if (body.length === 3 || body.length === 4) {
    const r = Number.parseInt(body.charAt(0) + body.charAt(0), 16);
    const g = Number.parseInt(body.charAt(1) + body.charAt(1), 16);
    const b = Number.parseInt(body.charAt(2) + body.charAt(2), 16);
    const a = body.length === 4 ? Number.parseInt(body.charAt(3) + body.charAt(3), 16) : 255;
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) || Number.isNaN(a)) return null;
    return { r: r / 255, g: g / 255, b: b / 255, a: a / 255 };
  }
  if (body.length === 6 || body.length === 8) {
    const r = Number.parseInt(body.slice(0, 2), 16);
    const g = Number.parseInt(body.slice(2, 4), 16);
    const b = Number.parseInt(body.slice(4, 6), 16);
    const a = body.length === 8 ? Number.parseInt(body.slice(6, 8), 16) : 255;
    if (Number.isNaN(r) || Number.isNaN(g) || Number.isNaN(b) || Number.isNaN(a)) return null;
    return { r: r / 255, g: g / 255, b: b / 255, a: a / 255 };
  }
  return null;
}

function splitFunctionalArgs(body: string): { readonly channels: string[]; readonly alpha: string | undefined } | null {
  const trimmed = body.trim();
  if (!trimmed) return null;
  if (trimmed.includes(",")) {
    // Legacy comma-separated syntax cannot mix with `/` alpha.
    if (trimmed.includes("/")) return null;
    const parts = trimmed.split(",").map((part) => part.trim());
    if (parts.some((part) => part.length === 0)) return null;
    if (parts.length !== 3 && parts.length !== 4) return null;
    return {
      channels: parts.slice(0, 3),
      alpha: parts[3],
    };
  }
  // CSS Color 4 space-separated syntax with optional `/ alpha`.
  const slashParts = trimmed.split("/");
  if (slashParts.length > 2) return null;
  const channels = (slashParts[0] ?? "").trim().split(/\s+/).filter(Boolean);
  if (channels.length !== 3) return null;
  const alpha = slashParts.length === 2 ? (slashParts[1] ?? "").trim() : undefined;
  if (slashParts.length === 2 && (!alpha || /\s/.test(alpha))) return null;
  return { channels, alpha };
}

function hslToRgb(hDeg: number, s: number, l: number): RgbTuple {
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs(((hDeg / 60) % 2) - 1));
  const m = l - c / 2;
  let r1 = 0;
  let g1 = 0;
  let b1 = 0;
  if (hDeg < 60) {
    r1 = c;
    g1 = x;
  } else if (hDeg < 120) {
    r1 = x;
    g1 = c;
  } else if (hDeg < 180) {
    g1 = c;
    b1 = x;
  } else if (hDeg < 240) {
    g1 = x;
    b1 = c;
  } else if (hDeg < 300) {
    r1 = x;
    b1 = c;
  } else {
    r1 = c;
    b1 = x;
  }
  return {
    r: clamp01(r1 + m),
    g: clamp01(g1 + m),
    b: clamp01(b1 + m),
  };
}

/** Parses hex, rgb()/rgba(), hsl()/hsla(), and oklch() colors including alpha channel. Returns null if malformed. */
export function parseColorToRgba(raw: string): RgbaTuple | null {
  const value = raw.trim();
  if (value.length === 0 || value.length > 64) return null;
  if (/[;{}<>\\"']/.test(value)) return null;
  if (value.startsWith("#")) {
    return parseHexToRgba(value);
  }
  const fnMatch = /^(rgba?|hsla?|oklch)\(([^()]+)\)$/i.exec(value);
  if (!fnMatch) return null;
  const fnName = (fnMatch[1] ?? "").toLowerCase();
  const body = fnMatch[2] ?? "";

  if (fnName === "rgb" || fnName === "rgba") {
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const parseCh = (token: string | undefined): number | null => {
      if (!token) return null;
      if (token.endsWith("%")) {
        const rawNum = token.slice(0, -1);
        if (!NUMBER_RE.test(rawNum)) return null;
        const n = Number.parseFloat(rawNum);
        return Number.isFinite(n) ? clamp01(n / 100) : null;
      }
      if (!NUMBER_RE.test(token)) return null;
      const n = Number.parseFloat(token);
      return Number.isFinite(n) ? clamp01(n / 255) : null;
    };
    const r = parseCh(args.channels[0]);
    const g = parseCh(args.channels[1]);
    const b = parseCh(args.channels[2]);
    const a = parseAlphaToken(args.alpha);
    if (r === null || g === null || b === null || a === null) return null;
    return { r, g, b, a };
  }

  if (fnName === "hsl" || fnName === "hsla") {
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const h = parseHueDegrees(args.channels[0] ?? "");
    const s = parsePercentage01(args.channels[1] ?? "");
    const l = parsePercentage01(args.channels[2] ?? "");
    const a = parseAlphaToken(args.alpha);
    if (h === null || s === null || l === null || a === null) return null;
    const rgb = hslToRgb(h, s, l);
    return { ...rgb, a };
  }

  if (fnName === "oklch") {
    if (body.includes(",")) return null;
    const args = splitFunctionalArgs(body);
    if (!args) return null;
    const lRaw = args.channels[0] ?? "";
    const cRaw = args.channels[1] ?? "";
    const hRaw = args.channels[2] ?? "";
    const lNum = lRaw.endsWith("%") ? lRaw.slice(0, -1) : lRaw;
    const cNum = cRaw.endsWith("%") ? cRaw.slice(0, -1) : cRaw;
    if (!NUMBER_RE.test(lNum) || !NUMBER_RE.test(cNum)) return null;
    const l = lRaw.endsWith("%") ? Number.parseFloat(lNum) / 100 : Number.parseFloat(lNum);
    const c = cRaw.endsWith("%") ? Number.parseFloat(cNum) * 0.004 : Number.parseFloat(cNum);
    const hDeg = parseHueDegrees(hRaw);
    const a = parseAlphaToken(args.alpha);
    if (!Number.isFinite(l) || !Number.isFinite(c) || c < 0 || hDeg === null || a === null) {
      return null;
    }
    const hRad = (hDeg * Math.PI) / 180;
    const labA = c * Math.cos(hRad);
    const labB = c * Math.sin(hRad);
    const l_ = l + 0.3963377774 * labA + 0.2158037573 * labB;
    const m_ = l - 0.1055613458 * labA - 0.0638541728 * labB;
    const s_ = l - 0.0894841775 * labA - 1.291485548 * labB;
    const l3 = l_ * l_ * l_;
    const m3 = m_ * m_ * m_;
    const s3 = s_ * s_ * s_;
    const toSrgb = (lin: number): number => {
      const clamped = clamp01(lin);
      return clamped <= 0.0031308 ? 12.92 * clamped : 1.055 * Math.pow(clamped, 1 / 2.4) - 0.055;
    };
    return {
      r: toSrgb(4.0767416621 * l3 - 3.3077115913 * m3 + 0.2309699292 * s3),
      g: toSrgb(-1.2684380046 * l3 + 2.6097574011 * m3 - 0.3413193965 * s3),
      b: toSrgb(-0.0041960863 * l3 - 0.7034186147 * m3 + 1.707614701 * s3),
      a,
    };
  }

  return null;
}

/** The WCAG contrast of two colors, read as opaque. */
export function contrastRatio(one: RgbTuple, other: RgbTuple): number {
  const channel = (value: number) => (value <= 0.04045 ? value / 12.92 : Math.pow((value + 0.055) / 1.055, 2.4));
  const luminance = ({ r, g, b }: RgbTuple) => 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
  const [low = 0, high = 0] = [luminance(one), luminance(other)].sort((a, b) => a - b);
  return (high + 0.05) / (low + 0.05);
}
