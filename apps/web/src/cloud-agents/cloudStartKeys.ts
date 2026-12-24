// Starts whose outcome is not known yet. A start can cost money, so its request key is on this device before the request goes out
// and stays through a reload. The same request then goes out with the same key, and the host never starts it twice. Only a
// fingerprint of the request is kept, never its text.
export interface OpenStart {
  readonly key: string;
  readonly print: string;
  /** lost: asking again with the key can still tell. unknown: the host said that it does not know. */
  readonly said: "lost" | "unknown";
  readonly at: number;
}

const STORAGE = "goat2:cloud:open-starts:v1";
const MAX_OPEN = 8;
/** By then a person has long seen the session, or its absence, at the provider. */
const KEPT_MS = 24 * 60 * 60 * 1000;
let memory: ReadonlyArray<OpenStart> = [];

const isOpenStart = (value: unknown): value is OpenStart => {
  if (typeof value !== "object" || value === null) return false;
  const start = value as Partial<OpenStart>;
  return typeof start.key === "string" && typeof start.print === "string" && typeof start.at === "number" && (start.said === "lost" || start.said === "unknown");
};

export function openStarts(now = Date.now()): ReadonlyArray<OpenStart> {
  try {
    const stored: unknown = JSON.parse(window.localStorage.getItem(STORAGE) ?? "[]");
    memory = Array.isArray(stored) ? stored.filter(isOpenStart) : [];
  } catch {
    // Storage can be unavailable (private windows). The starts of this window are still known.
  }
  return memory.filter((start) => now - start.at < KEPT_MS);
}

function write(starts: ReadonlyArray<OpenStart>) {
  memory = starts.slice(-MAX_OPEN);
  try {
    if (memory.length === 0) window.localStorage.removeItem(STORAGE);
    else window.localStorage.setItem(STORAGE, JSON.stringify(memory));
  } catch {
    // As above.
  }
}

/** Two 32-bit rolling hashes and the length: enough to tell one draft from another. */
export function requestPrint(value: unknown): string {
  const text = JSON.stringify(value);
  let a = 0x811c9dc5;
  let b = 0x1b873593;
  for (let index = 0; index < text.length; index += 1) {
    const code = text.charCodeAt(index);
    a = Math.imul(a ^ code, 0x01000193);
    b = Math.imul(b ^ code, 0x5bd1e995);
    b ^= b >>> 13;
  }
  return [text.length, a >>> 0, b >>> 0].map((part) => part.toString(36)).join("-");
}

export function rememberStart(start: OpenStart): void {
  write([...openStarts().filter((open) => open.key !== start.key), start]);
}
export function forgetStart(key: string): void { write(openStarts().filter((open) => open.key !== key)); }
/** A person was told that the earlier start may cost money too, and starts another. */
export function forgetOpenStarts(): void { write([]); }

/** An earlier start may be running, and this request would not ask about it. */
export function needsStartAnother(print: string, starts = openStarts()): boolean {
  return starts.some((open) => open.print !== print || open.said === "unknown");
}
