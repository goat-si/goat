// The browser helper's delivery fence: the cross-call check for page text sent to one thread, matching the desktop's
// delivery session (apps/desktop/src/preview/automation/DeliverySession.ts). Per-call masking hides a value GOAT filled
// when it appears whole in one reply; this fence also catches it when it is split across replies or across fields.
//
// Per thread (recipient) the fence keeps:
// - the values GOAT filled into a page for this thread (remember), in every form a page could echo them in
//   (verbatim, JSON, URL- and form-encoded, digits of a numeric value; compared in lower case);
// - the delivered tail (last TAIL_CHARS characters): a reply is checked joined to it, and any form that ends inside
//   the new text refuses the reply (contiguous rule). A short form (under 4 characters, or 3 to 6 digits) counts only
//   as a whole word, as the per-reply redactor and the desktop mask it, so a CVC is not found inside a port number;
// - a coverage map per form: every delivered token of MIN_FRAGMENT or more characters that is a substring of a form
//   marks the positions it covers. A reply that would complete a form's coverage is refused, and nothing of it is
//   recorded (non-adjacent rule);
// - the distinct tokens already delivered, so a value learned later starts its coverage from them. Once that history
//   is incomplete, learning a new value fails closed (redaction_history_lost).
// Every cap fails closed for that thread: from then on it answers redaction_history_lost. Memory only, never on disk.

import type { ScreenTabOutcome } from "./observation.ts";

export const TAIL_CHARS = 4096;
export const COVERAGE_MIN_VALUE = 3;
export const MIN_FRAGMENT = 3;

export interface DeliveryLimits {
  readonly maxRecipients: number;
  readonly maxValues: number;
  readonly maxForms: number;
  readonly maxValueChars: number;
  readonly maxTotalValueChars: number;
  readonly maxHistoryTokens: number;
  readonly maxHistoryChars: number;
}

export const DEFAULT_DELIVERY_LIMITS: DeliveryLimits = {
  maxRecipients: 512,
  maxValues: 512,
  maxForms: 4096,
  maxValueChars: 16_384,
  maxTotalValueChars: 262_144,
  maxHistoryTokens: 100_000,
  maxHistoryChars: 4_000_000,
};

export type DeliveryVerdict =
  | { readonly kind: "admitted" }
  | { readonly kind: "refused"; readonly reason: "redaction_refused" | "redaction_history_lost" };

const LOW_ENTROPY_TOKENS: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);

function tracksCoverage(value: string): boolean {
  const trimmed = value.trim();
  return trimmed.length >= COVERAGE_MIN_VALUE && !LOW_ENTROPY_TOKENS.has(trimmed.toLowerCase());
}

/** Short forms match only as whole words (createDynamicSecretRedactor in dynamicSecrets.ts uses the same rule). */
function matchesAsWordOnly(form: string): boolean {
  return form.length < 4 || /^\d{3,6}$/.test(form);
}

const WORD_CHAR = /[\p{L}\p{N}_]/u;

function isWordBoundaryMatch(text: string, at: number, length: number): boolean {
  const before = at > 0 ? text[at - 1] : undefined;
  const after = text[at + length];
  return (before === undefined || !WORD_CHAR.test(before)) && (after === undefined || !WORD_CHAR.test(after));
}

/** The forms a value is tracked in (lower case): verbatim, JSON, URL-encoded, form-encoded, digits of a numeric value. */
export function coverageForms(value: string): string[] {
  const wellFormed = typeof value.toWellFormed === "function" ? value.toWellFormed() : value;
  const forms = new Set<string>([value, JSON.stringify(value).slice(1, -1)]);
  for (const encode of [encodeURIComponent, (text: string) => new URLSearchParams({ v: text }).toString().slice(2)]) {
    try {
      forms.add(encode(value));
    } catch {
      forms.add(encode(wellFormed));
    }
  }
  if (/^[\d\s+().-]+$/.test(value)) forms.add(value.replace(/\D/g, ""));
  return [...forms].filter((form) => form.length >= COVERAGE_MIN_VALUE).map((form) => form.toLowerCase());
}

const NUMERIC = /^[+-]?(?:0x[\da-f_]+|0o[0-7_]+|0b[01_]+|(?:\d[\d_]*\.?[\d_]*|\.\d[\d_]*)(?:e[+-]?\d+)?)$/i;

/** A delivered string's tokens (lower case): whitespace and punctuation runs, plus numeric spellings normalised. */
export function fragmentTokens(text: string): string[] {
  const out = new Set<string>();
  for (const word of text.split(/\s+/u)) {
    if (word.length === 0) continue;
    const pieces = [word, ...word.split(/[=&?#/:;,]+/u), ...word.split(/[^\p{L}\p{N}]+/u)];
    if (/^[\d().+-]+$/.test(word)) pieces.push(word.replace(/\D/g, ""));
    if (NUMERIC.test(word)) {
      const number = Number(word.replace(/_/g, ""));
      if (Number.isFinite(number)) pieces.push(String(number));
      if (Number.isSafeInteger(number)) pieces.push(BigInt(number).toString());
    }
    for (const piece of pieces) if (piece.length >= MIN_FRAGMENT) out.add(piece.toLowerCase());
  }
  return [...out];
}

/** Marks every occurrence of every fragment in form; returns the new map, or undefined when nothing new was covered. */
function cover(form: string, covered: Uint8Array, fragments: Iterable<string>): Uint8Array | undefined {
  let next: Uint8Array | undefined;
  for (const fragment of fragments) {
    if (fragment.length > form.length) continue;
    for (let at = form.indexOf(fragment); at !== -1; at = form.indexOf(fragment, at + 1)) {
      const end = at + fragment.length;
      const current = next ?? covered;
      let turnsNewBit = false;
      for (let i = at; i < end; i++) {
        if (current[i] === 0) {
          turnsNewBit = true;
          break;
        }
      }
      if (!turnsNewBit) continue;
      next ??= covered.slice();
      next.fill(1, at, end);
    }
  }
  return next;
}

interface Session {
  readonly values: Set<string>;
  valueChars: number;
  readonly coverage: Map<string, Uint8Array>;
  readonly history: Set<string>;
  historyChars: number;
  historyComplete: boolean;
  tail: string;
}

export class DeliverySessions {
  private readonly sessions = new Map<string, Session>();
  private readonly lost = new Set<string>();
  private readonly limits: DeliveryLimits;

  constructor(limits: DeliveryLimits = DEFAULT_DELIVERY_LIMITS) {
    this.limits = limits;
  }

  private sessionFor(recipient: string): Session | null {
    if (this.lost.has(recipient)) return null;
    let session = this.sessions.get(recipient);
    if (session === undefined) {
      if (this.sessions.size >= this.limits.maxRecipients) {
        this.lost.add(recipient);
        return null;
      }
      session = { values: new Set(), valueChars: 0, coverage: new Map(), history: new Set(), historyChars: 0, historyComplete: true, tail: "" };
      this.sessions.set(recipient, session);
    }
    return session;
  }

  private fail(recipient: string): false {
    this.lost.add(recipient);
    this.sessions.delete(recipient);
    return false;
  }

  /** Learns values GOAT is about to fill for this thread. false: a cap was hit and the thread is lost (fail closed). */
  remember(recipient: string, values: ReadonlyArray<string>): boolean {
    const session = this.sessionFor(recipient);
    if (session === null) return false;
    for (const value of values) {
      if (value === "" || session.values.has(value)) continue;
      if (value.length > this.limits.maxValueChars || session.valueChars + value.length > this.limits.maxTotalValueChars) {
        return this.fail(recipient);
      }
      if (session.values.size >= this.limits.maxValues) return this.fail(recipient);
      if (tracksCoverage(value)) {
        for (const form of coverageForms(value)) {
          if (session.coverage.has(form)) continue;
          if (session.coverage.size >= this.limits.maxForms) return this.fail(recipient);
          // Text already delivered seeds the new value's coverage; with an incomplete history it cannot be checked.
          if (session.history.size > 0 && !session.historyComplete) return this.fail(recipient);
          const covered = new Uint8Array(form.length);
          session.coverage.set(form, cover(form, covered, session.history) ?? covered);
        }
      }
      session.valueChars += value.length;
      session.values.add(value);
    }
    return true;
  }

  /** Whether this thread already holds filled values (the fence has something to protect). */
  hasValues(recipient: string): boolean {
    return (this.sessions.get(recipient)?.values.size ?? 0) > 0;
  }

  /**
   * Admits one reply's strings, in order, for delivery to the thread. Refused: nothing is recorded and the reply
   * must not be sent.
   */
  admit(recipient: string, texts: ReadonlyArray<string>): DeliveryVerdict {
    const session = this.sessionFor(recipient);
    if (session === null) return { kind: "refused", reason: "redaction_history_lost" };
    const joined = texts.join("");
    // Contiguous rule: a form that ends inside the new text, read joined to the tail, is a leak.
    const lowerTail = session.tail.toLowerCase();
    const combined = lowerTail + joined.toLowerCase();
    for (const form of session.coverage.keys()) {
      const wordOnly = matchesAsWordOnly(form);
      for (let at = combined.indexOf(form); at !== -1; at = combined.indexOf(form, at + 1)) {
        if (at + form.length <= lowerTail.length) continue;
        if (wordOnly && !isWordBoundaryMatch(combined, at, form.length)) continue;
        return { kind: "refused", reason: "redaction_refused" };
      }
    }
    // Coverage rule: tentative marks first; a completed form refuses the whole reply.
    const fragments = new Set(texts.flatMap((text) => fragmentTokens(text)));
    const pending = new Map<string, Uint8Array>();
    for (const [form, covered] of session.coverage) {
      if (covered.every((bit) => bit === 1)) continue;
      const next = cover(form, covered, fragments);
      if (next === undefined) continue;
      if (next.every((bit) => bit === 1)) return { kind: "refused", reason: "redaction_refused" };
      pending.set(form, next);
    }
    for (const [form, next] of pending) session.coverage.set(form, next);
    for (const fragment of fragments) {
      if (session.history.has(fragment)) continue;
      if (session.history.size >= this.limits.maxHistoryTokens || session.historyChars + fragment.length > this.limits.maxHistoryChars) {
        session.historyComplete = false;
        break;
      }
      session.history.add(fragment);
      session.historyChars += fragment.length;
    }
    session.tail = (session.tail + joined).slice(-TAIL_CHARS);
    return { kind: "admitted" };
  }

  clear(): void {
    this.sessions.clear();
    this.lost.clear();
  }
}

const MAX_WALK_DEPTH = 64;

/** Replies that carry an image, not page text: left out of the delivery fence (screenshot redaction covers them). */
const NON_TEXT_REPLY_OPS: ReadonlySet<string> = new Set(["screenshot", "live_frame"]);

/**
 * Passes an `ok` reply's strings through the thread's delivery fence before the reply is recorded or sent. A refused
 * read answers the fence's reason; a refused effecting op answers unknown, since it may already have acted.
 */
export function fenceReply(
  op: string,
  effecting: boolean,
  outcome: ScreenTabOutcome,
  admit: (texts: ReadonlyArray<string>) => DeliveryVerdict,
): ScreenTabOutcome {
  if (outcome.kind !== "ok" || NON_TEXT_REPLY_OPS.has(op)) return outcome;
  const verdict = admit(deliveredStrings(outcome.value ?? null));
  if (verdict.kind === "admitted") return outcome;
  return effecting ? { kind: "unknown", reason: "lost_channel" } : { kind: "refused", reason: verdict.reason };
}

/** Every string a reply value carries (object keys included, since page script can choose them), in order. */
export function deliveredStrings(value: unknown): string[] {
  const out: string[] = [];
  const walk = (node: unknown, depth: number): void => {
    if (typeof node === "string") {
      out.push(node);
      return;
    }
    if (typeof node === "number" || typeof node === "bigint") {
      out.push(String(node));
      return;
    }
    if (node === null || typeof node !== "object") return;
    if (depth >= MAX_WALK_DEPTH) {
      out.push(JSON.stringify(node) ?? "");
      return;
    }
    if (Array.isArray(node)) {
      for (const item of node) walk(item, depth + 1);
      return;
    }
    for (const [key, item] of Object.entries(node as Record<string, unknown>)) {
      out.push(key);
      walk(item, depth + 1);
    }
  };
  walk(value, 0);
  return out;
}
