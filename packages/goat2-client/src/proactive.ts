// Pure platform-neutral helpers for Proactive Bot Activity Memory, Morning Briefings,
// Contextual Nudges, and human-confirmed Draft Replies.
// Zero DOM, React, Electron, Node, or React Native imports (goat2-client-impure-imports: 0).
import type {
  ClientFrame,
  HostFrame,
  ProactiveAction,
  ProactiveBotSettings,
  ProactiveStatusSnapshot,
  QuietHoursSettings,
} from "@goat2/contracts-rs";

/** Default (on) Proactive Bot settings matching Rust `ProactiveBotSettings::default()`. */
export const DEFAULT_PROACTIVE_BOT_SETTINGS: ProactiveBotSettings = {
  enabled: true,
  proactivityLevel: "balanced",
  morningBriefingEnabled: true,
  morningBriefingTime: "08:30",
  morningBriefingWeekdays: [1, 2, 3, 4, 5],
  contextualNudgesEnabled: true,
  paused: false,
  sources: {
    threadsEnabled: true,
    githubEnabled: true,
    slackEnabled: false,
    slackChannelIds: [],
    discordEnabled: false,
    discordChannelIds: [],
  },
  mutedRepos: [],
  mutedChannels: [],
  mutedProjects: [],
  dailyTokenBudget: 50_000,
  nudgeCooldownMinutes: 30,
};

/** Builds a `proactive_action` client frame. */
export function buildProactiveActionFrame(
  reqId: string,
  clientRequestId: string,
  action: ProactiveAction,
): Extract<ClientFrame, { type: "proactive_action" }> {
  return {
    type: "proactive_action",
    reqId,
    clientRequestId,
    action,
  };
}

/** Type guard for live `proactive_changed` host frames on the cards subscription. */
export function isProactiveChangedFrame(
  frame: HostFrame,
): frame is Extract<HostFrame, { type: "proactive_changed" }> {
  return frame.type === "proactive_changed";
}

/** Extracts the `ProactiveStatusSnapshot` from a `proactive_changed` frame, or null. */
export function extractProactiveStatusFromFrame(frame: HostFrame): ProactiveStatusSnapshot | null {
  return isProactiveChangedFrame(frame) ? frame.status : null;
}

export type ProactiveSnoozePreset = "1h" | "4h" | "tomorrow_morning";

/** Computes the Unix epoch millisecond deadline for a snooze preset. */
export function computeProactiveSnoozeUntilMs(
  nowMs: number,
  preset: ProactiveSnoozePreset,
): number {
  if (preset === "1h") return nowMs + 60 * 60 * 1000;
  if (preset === "4h") return nowMs + 4 * 60 * 60 * 1000;
  const next = new Date(nowMs);
  next.setDate(next.getDate() + 1);
  next.setHours(8, 30, 0, 0);
  return next.getTime();
}

/** Minutes since midnight for a strict 24-hour HH:MM, or null. */
function parseWallClockMinutes(raw: string): number | null {
  const match = /^(\d{2}):(\d{2})$/u.exec(raw.trim());
  if (!match) return null;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  return hours > 23 || minutes > 59 ? null : hours * 60 + minutes;
}

function minutesOfDayIn(nowMs: number, timezone: string | undefined): number | null {
  const zone = timezone?.trim() ?? "";
  const lower = zone.toLowerCase();
  const now = new Date(nowMs);
  if (zone === "" || lower === "local") return now.getHours() * 60 + now.getMinutes();
  if (lower === "utc" || lower === "z") return now.getUTCHours() * 60 + now.getUTCMinutes();
  const offset = /^([+-])(\d{2}):(\d{2})$/u.exec(zone);
  if (offset) {
    const hours = Number(offset[2]);
    const minutes = Number(offset[3]);
    if (hours > 23 || minutes > 59) return null;
    const shifted = new Date(nowMs + (offset[1] === "-" ? -1 : 1) * (hours * 60 + minutes) * 60_000);
    return shifted.getUTCHours() * 60 + shifted.getUTCMinutes();
  }
  try {
    const parts = new Intl.DateTimeFormat("en-US", {
      timeZone: zone,
      hourCycle: "h23",
      hour: "2-digit",
      minute: "2-digit",
    }).formatToParts(now);
    const part = (type: string) => Number(parts.find((entry) => entry.type === type)?.value);
    const total = part("hour") * 60 + part("minute");
    return Number.isFinite(total) ? total : null;
  } catch {
    return null;
  }
}

/**
 * Whether the notification quiet hours window is active at nowMs, with the host's rules
 * (goat2-host-kit push::quiet_hours): off, equal start and end, or an unreadable time or zone mean inactive.
 * A "local" or absent zone is the zone of the machine running this code.
 */
export function isQuietHoursActive(quiet: QuietHoursSettings | undefined, nowMs: number): boolean {
  if (!quiet?.enabled) return false;
  const start = parseWallClockMinutes(quiet.start);
  const end = parseWallClockMinutes(quiet.end);
  if (start === null || end === null || start === end) return false;
  const now = minutesOfDayIn(nowMs, quiet.timezone);
  if (now === null) return false;
  return start < end ? now >= start && now < end : now >= start || now < end;
}

/**
 * Pure UTF-8 SHA-256 hex digest (FIPS 180-4) with zero runtime dependencies.
 * Used to bind human-confirmed draft reply text to `approvedTextSha256` across Web, Desktop, and Hermes Mobile.
 */
export function sha256HexUtf8(input: string): string {
  const bytes = utf8Encode(input);
  const bitLen = bytes.length * 8;
  const paddedLen = Math.ceil((bytes.length + 9) / 64) * 64;
  const padded = new Uint8Array(paddedLen);
  padded.set(bytes);
  padded[bytes.length] = 0x80;
  const view = new DataView(padded.buffer);
  const hi = Math.floor(bitLen / 0x100000000);
  const lo = bitLen >>> 0;
  view.setUint32(paddedLen - 8, hi, false);
  view.setUint32(paddedLen - 4, lo, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;

  const w = new Uint32Array(64);
  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i++) {
      w[i] = view.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i++) {
      const w15 = w[i - 15] ?? 0;
      const w2 = w[i - 2] ?? 0;
      const s0 = rotr(w15, 7) ^ rotr(w15, 18) ^ (w15 >>> 3);
      const s1 = rotr(w2, 17) ^ rotr(w2, 19) ^ (w2 >>> 10);
      w[i] = ((w[i - 16] ?? 0) + s0 + (w[i - 7] ?? 0) + s1) >>> 0;
    }

    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;

    for (let i = 0; i < 64; i++) {
      const s1 = rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25);
      const ch = (e & f) ^ (~e & g);
      const k = SHA256_K[i] ?? 0;
      const wi = w[i] ?? 0;
      const temp1 = (h + s1 + ch + k + wi) >>> 0;
      const s0 = rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22);
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (s0 + maj) >>> 0;

      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  return [h0, h1, h2, h3, h4, h5, h6, h7]
    .map((word) => word.toString(16).padStart(8, "0"))
    .join("");
}

function rotr(x: number, n: number): number {
  return (x >>> n) | (x << (32 - n));
}

function utf8Encode(str: string): Uint8Array {
  const out: number[] = [];
  for (let i = 0; i < str.length; i++) {
    let code = str.charCodeAt(i);
    if (code >= 0xd800 && code <= 0xdbff && i + 1 < str.length) {
      const next = str.charCodeAt(i + 1);
      if (next >= 0xdc00 && next <= 0xdfff) {
        code = 0x10000 + ((code - 0xd800) << 10) + (next - 0xdc00);
        i++;
      }
    }
    if (code < 0x80) {
      out.push(code);
    } else if (code < 0x800) {
      out.push(0xc0 | (code >> 6), 0x80 | (code & 0x3f));
    } else if (code < 0x10000) {
      out.push(0xe0 | (code >> 12), 0x80 | ((code >> 6) & 0x3f), 0x80 | (code & 0x3f));
    } else {
      out.push(
        0xf0 | (code >> 18),
        0x80 | ((code >> 12) & 0x3f),
        0x80 | ((code >> 6) & 0x3f),
        0x80 | (code & 0x3f),
      );
    }
  }
  return Uint8Array.from(out);
}

const SHA256_K = [
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
  0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
  0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
  0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
  0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
  0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];
