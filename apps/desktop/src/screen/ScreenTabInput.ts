const DEFAULT_DRAG_MIN_STEPS = 8;
const DEFAULT_DRAG_MAX_STEPS = 24;
const DEFAULT_DRAG_STEP_SPACING_PX = 12;
export const MAX_DRAG_POINTS = 64;

export function parsePointArray(raw: unknown): ReadonlyArray<{ readonly x: number; readonly y: number; readonly coordinateSpace?: "css" | "screenshot" }> | null {
  if (!Array.isArray(raw) || raw.length < 2 || raw.length > MAX_DRAG_POINTS) return null;
  const out: Array<{ readonly x: number; readonly y: number; readonly coordinateSpace?: "css" | "screenshot" }> = [];
  for (const item of raw) {
    if (typeof item !== "object" || item === null) return null;
    const rec = item as Record<string, unknown>;
    if (typeof rec["x"] !== "number" || !Number.isFinite(rec["x"]) || typeof rec["y"] !== "number" || !Number.isFinite(rec["y"])) {
      return null;
    }
    const space = rec["coordinateSpace"];
    if (space !== undefined && space !== "css" && space !== "screenshot") return null;
    out.push({ x: rec["x"], y: rec["y"], ...(space !== undefined ? { coordinateSpace: space } : {}) });
  }
  return out;
}

export function interpolateDragSegment(
  start: { readonly x: number; readonly y: number },
  end: { readonly x: number; readonly y: number },
  requestedSteps: number | undefined,
): Array<{ readonly x: number; readonly y: number }> {
  const dist = Math.hypot(end.x - start.x, end.y - start.y);
  const count =
    requestedSteps ??
    Math.max(DEFAULT_DRAG_MIN_STEPS, Math.min(DEFAULT_DRAG_MAX_STEPS, Math.ceil(dist / DEFAULT_DRAG_STEP_SPACING_PX)));
  const out: Array<{ readonly x: number; readonly y: number }> = [start];
  for (let step = 1; step <= count; step += 1) {
    const frac = step / count;
    out.push({ x: Math.round(start.x + (end.x - start.x) * frac), y: Math.round(start.y + (end.y - start.y) * frac) });
  }
  return out;
}

export async function raceWithTimeout<T>(promise: Promise<T>, timeoutMs: number): Promise<{ readonly timedOut: false; readonly value: T } | { readonly timedOut: true }> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  try {
    return await Promise.race([
      promise.then((value) => ({ timedOut: false as const, value })),
      new Promise<{ readonly timedOut: true }>((resolve) => {
        timer = setTimeout(() => resolve({ timedOut: true }), Math.max(1, timeoutMs));
      }),
    ]);
  } finally {
    if (timer !== undefined) clearTimeout(timer);
  }
}

const MODIFIER_BITS: Readonly<Record<string, number>> = {
  alt: 1,
  ctrl: 2,
  meta: 4,
  shift: 8,
};

const NAMED_KEYS: Readonly<Record<string, { readonly key: string; readonly code: string; readonly vk: number; readonly text?: string }>> = {
  Enter: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Esc: { key: "Escape", code: "Escape", vk: 27 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  Delete: { key: "Delete", code: "Delete", vk: 46 },
  Insert: { key: "Insert", code: "Insert", vk: 45 },
  Space: { key: " ", code: "Space", vk: 32, text: " " },
  " ": { key: " ", code: "Space", vk: 32, text: " " },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  Home: { key: "Home", code: "Home", vk: 36 },
  End: { key: "End", code: "End", vk: 35 },
  PageUp: { key: "PageUp", code: "PageUp", vk: 33 },
  PageDown: { key: "PageDown", code: "PageDown", vk: 34 },
};

/** How long an input stays down, or null for a wrong value. The lease lets go of it when the call ends early. */
export const parseHoldMs = (raw: unknown): number | undefined | null =>
  raw === undefined || (typeof raw === "number" && Number.isSafeInteger(raw) && raw >= 1 && raw <= 10_000) ? raw : null;
/** Whether the call would end before the hold and the look at what it did. */
export const holdTooLong = (holdMs: number | undefined, deadline: number, now: () => number): boolean =>
  holdMs !== undefined && now() + holdMs + 1_000 > deadline;

/** Derives a valid ledger sub-requestId from the host's `<epoch>.<client>:<seq>` without exceeding 95 client chars. */
export function stepRequestId(baseId: string, step: string): string {
  const dot = baseId.indexOf(".");
  const colon = baseId.lastIndexOf(":");
  if (dot <= 0 || colon <= dot) return baseId;
  const epoch = baseId.slice(0, dot);
  const client = baseId.slice(dot + 1, colon);
  const seq = baseId.slice(colon + 1);
  const suffix = `-${step}`;
  const trimmed = client.length + suffix.length <= 95 ? client : client.slice(0, 95 - suffix.length);
  return `${epoch}.${trimmed}${suffix}:${seq}`;
}

export function parseModifiers(raw: unknown): number | null {
  if (raw === undefined) return 0;
  if (!Array.isArray(raw)) return null;
  let mask = 0;
  for (const item of raw) {
    if (typeof item !== "string" || !(item in MODIFIER_BITS)) return null;
    mask |= MODIFIER_BITS[item] ?? 0;
  }
  return mask;
}

// Some platforms need an explicit editing command on the key event. AutomationPort refuses clipboard chords.
export function editingCommand(rawKey: string, modifiers: number): "selectAll" | "undo" | "redo" | null {
  const shift = (modifiers & 8) !== 0;
  const chord = modifiers & ~8;
  if (chord !== 2 && chord !== 4) return null;
  const key = rawKey.toLowerCase();
  if (key === "a" && !shift) return "selectAll";
  if (key === "z") return shift ? "redo" : "undo";
  return key === "y" && !shift && chord === 2 ? "redo" : null;
}

/** Presses a key that runs an editing command and lets go of it again, also when the press failed: it may have landed. */
export async function tapEditingKey<A extends object>(
  sendKey: (params: Record<string, unknown>, requestId: string) => Promise<A>,
  press: { readonly key: string; readonly command: string; readonly id: string; readonly releaseId: string },
): Promise<A> {
  let pressed: A;
  let released: A;
  try {
    pressed = await sendKey({ type: "rawKeyDown", key: press.key, commands: [press.command] }, press.id);
  } finally {
    released = await sendKey({ type: "keyUp", key: press.key }, press.releaseId);
  }
  return "kind" in pressed ? pressed : "kind" in released ? released : pressed;
}

export function quadCenter(quad: unknown): { readonly x: number; readonly y: number } | null {
  if (!Array.isArray(quad) || quad.length < 8) return null;
  const nums = quad.slice(0, 8);
  if (!nums.every((n): n is number => typeof n === "number" && Number.isFinite(n))) return null;
  const x = ((nums[0] ?? 0) + (nums[2] ?? 0) + (nums[4] ?? 0) + (nums[6] ?? 0)) / 4;
  const y = ((nums[1] ?? 0) + (nums[3] ?? 0) + (nums[5] ?? 0) + (nums[7] ?? 0)) / 4;
  return { x: Math.round(x), y: Math.round(y) };
}

export function keyDescriptor(rawKey: string, modifiers: number): { readonly key: string; readonly code?: string; readonly vk?: number; readonly text?: string } {
  const named = NAMED_KEYS[rawKey];
  if (named) {
    return {
      key: named.key,
      code: named.code,
      vk: named.vk,
      ...(named.text !== undefined && (modifiers & 6) === 0 ? { text: named.text } : {}),
    };
  }
  if (/^F([1-9]|1[0-2])$/.test(rawKey)) {
    const num = Number(rawKey.slice(1));
    return { key: rawKey, code: rawKey, vk: 111 + num };
  }
  if (rawKey.length === 1) {
    const upper = rawKey.toUpperCase();
    const charCode = upper.charCodeAt(0);
    const code =
      upper >= "A" && upper <= "Z"
        ? `Key${upper}`
        : rawKey >= "0" && rawKey <= "9"
          ? `Digit${rawKey}`
          : undefined;
    return {
      key: rawKey,
      ...(code !== undefined ? { code } : {}),
      vk: charCode,
      ...((modifiers & 6) === 0 ? { text: rawKey } : {}),
    };
  }
  return { key: rawKey };
}
