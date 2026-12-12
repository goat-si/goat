// The P3-B redaction delivery session (agreed with P3-S, 2026-11-30): the cross-call fence for page text sent to one
// model conversation. Every observe() / logs() / read / fetch / evaluate result is admitted here before it leaves the
// port. Recipient = ref.threadId, shared by all of that thread's tabs and calls. Secrets and history stay in P3-B
// memory; the host gets only Delivery metadata.
//
// Strict fail-closed secret memory per recipient:
// - Sensitive DOM field values, user-entered filledSecrets (`filled: true`), and eligible credential cookies
//   (filtered by `shouldRedactCookie` so public locale/currency/boolean/city/domain/analytics/consent cookies neither
//   shred public text nor bloat the dictionary) are enrolled and NEVER evicted while the session lives.
// - Caps (recipients, values, value sizes, forms, incomplete history) remain strictly fail-closed (`redaction_history_lost`).
//   Safe tab housekeeping (`list_tabs`, direct `select_tab`, `close_tab`, `status`, `emulate({ reset: true })`) checks
//   `isLost()` and returns redacted metadata so the thread browser never permanently bricks on cap loss.
//
// Restart (owner decision 2026-11-30, option A): sessions live in memory only (no secrets at rest).
import { type AutomationRefusal, refusal } from "./AutomationPort.ts";
import {
  COVERAGE_MIN_COOKIE_VALUE,
  COVERAGE_MIN_VALUE,
  expandRedactedCookies,
  shouldRedactCookie,
  shouldTrackCookieCoverage,
  shouldTrackValueCoverage,
} from "./cookieEligibility.ts";
import { buildObservationMasking, maskAcrossSlots, type ObservationMasking, type Slot } from "./Observation.ts";
import type { Cookie, Cookies } from "./pageSecrets.ts";

export { COVERAGE_MIN_COOKIE_VALUE, COVERAGE_MIN_VALUE, shouldRedactCookie, shouldTrackCookieCoverage, shouldTrackValueCoverage };

export const TAIL_CHARS = 4096;
export const MIN_FRAGMENT = 3;
const PROJECTION_PADDING = ["A".repeat(64), "0".repeat(64)];

export interface Delivery {
  readonly recipient: string;
  /** Per recipient, from 1, in this desktop process. */
  readonly seq: number;
  /** The recipient's first delivery since this desktop process started: earlier masking memory is gone. */
  readonly historyReset: boolean;
}

export interface DeliveryLimits {
  readonly maxRecipients: number;
  readonly maxValues: number;
  readonly maxForms: number;
  /** One value's length, and all of a recipient's values together (checked before encoding; review P2-3 on 13dc2f5). */
  readonly maxValueChars: number;
  readonly maxTotalValueChars: number;
  /** Distinct delivered tokens kept to seed coverage for values learned later (review P1-2 on 13dc2f5). */
  readonly maxHistoryTokens: number;
  readonly maxHistoryChars: number;
}

export const DEFAULT_DELIVERY_LIMITS: DeliveryLimits = {
  maxRecipients: 512,
  maxValues: 2048,
  maxForms: 16_384,
  maxValueChars: 16_384,
  maxTotalValueChars: 1_048_576,
  maxHistoryTokens: 250_000,
  maxHistoryChars: 10_000_000,
};

export interface RememberOptions {
  readonly selectLabels?: ReadonlyArray<string>;
}

/** The forms a value is tracked in (lower case): verbatim, JSON, URL-encoded, form-encoded, digits of a numeric value. */
export function coverageForms(value: string): string[] {
  const forms = new Set<string>([value, JSON.stringify(value).slice(1, -1)]);
  for (const encode of [encodeURIComponent, (text: string) => new URLSearchParams({ v: text }).toString().slice(2)]) {
    try {
      forms.add(encode(value));
    } catch {
      forms.add(encode(value.toWellFormed()));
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

interface Session {
  readonly values: Set<string>;
  readonly cookies: Map<string, Cookie>;
  /** Raw values already enrolled in session.coverage (distinct from values/cookies so mask-only entries can later upgrade to coverage). */
  readonly coverageValues: Set<string>;
  valueChars: number;
  /** form -> covered positions. */
  readonly coverage: Map<string, Uint8Array>;
  /** Distinct tokens already delivered (lower case), to seed a later value's coverage. */
  readonly history: Set<string>;
  historyChars: number;
  /** false once a delivered token could not be kept: a new value cannot be checked (fail closed). */
  historyComplete: boolean;
  tail: string;
  seq: number;
}

/** Marks every occurrence of every fragment in form; returns the new map or undefined when no new positions were covered. */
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

export function createDeliverySessions(input: {
  readonly redactText: (text: string) => string;
  readonly replacement: string;
  readonly limits?: DeliveryLimits;
}) {
  const limits = input.limits ?? DEFAULT_DELIVERY_LIMITS;
  const sessions = new Map<string, Session>();
  const lost = new Set<string>();
  const lostRefusal = (recipient: string) =>
    refusal("redaction_history_lost", `The masking memory for ${recipient} exceeded its bounds; page text is refused for this thread.`);

  const sessionFor = (recipient: string): Session | null => {
    if (lost.has(recipient)) return null;
    let session = sessions.get(recipient);
    if (session === undefined) {
      if (sessions.size >= limits.maxRecipients) {
        lost.add(recipient);
        return null;
      }
      session = {
        values: new Set(),
        cookies: new Map(),
        coverageValues: new Set(),
        valueChars: 0,
        coverage: new Map(),
        history: new Set(),
        historyChars: 0,
        historyComplete: true,
        tail: "",
        seq: 0,
      };
      sessions.set(recipient, session);
    }
    return session;
  };
  const fail = (recipient: string) => {
    lost.add(recipient);
    sessions.delete(recipient);
  };

  return {
    /** True when this recipient's redaction memory has been permanently invalidated. */
    isLost(recipient: string): boolean {
      return lost.has(recipient);
    },

    /**
     * Adds secrets a tab of this recipient holds or GOAT filled. false: a cap was hit and the recipient is lost.
     */
    remember(
      recipient: string,
      values: ReadonlyArray<string>,
      cookies: Cookies = [],
      options?: RememberOptions,
    ): boolean {
      const session = sessionFor(recipient);
      if (session === null) return false;
      const enrollCoverage = (value: string): boolean => {
        if (session.coverageValues.has(value)) return true;
        const forms = coverageForms(value);
        const newForms = forms.filter((form) => !session.coverage.has(form));
        if (newForms.length > 0 && session.history.size > 0 && !session.historyComplete) return false;
        if (session.coverage.size + newForms.length > limits.maxForms) return false;
        for (const form of newForms) {
          const covered = new Uint8Array(form.length);
          session.coverage.set(form, cover(form, covered, session.history) ?? covered);
        }
        session.coverageValues.add(value);
        return true;
      };
      const learn = (value: string, trackCoverage: boolean): boolean => {
        if (value.length > limits.maxValueChars) return false;
        if (session.values.size + session.cookies.size >= limits.maxValues) return false;
        if (session.valueChars + value.length > limits.maxTotalValueChars) return false;
        session.valueChars += value.length;
        return trackCoverage ? enrollCoverage(value) : true;
      };
      for (const value of values) {
        if (value === "") continue;
        const trackCoverage = shouldTrackValueCoverage(value);
        if (session.values.has(value)) {
          if (trackCoverage && !enrollCoverage(value)) return fail(recipient), false;
          continue;
        }
        if (!learn(value, trackCoverage)) return fail(recipient), false;
        session.values.add(value);
      }
      for (const label of options?.selectLabels ?? []) {
        if (label === "" || session.values.has(label)) continue;
        if (!learn(label, false)) return fail(recipient), false;
        session.values.add(label);
      }
      for (const { cookie, trackCoverage } of expandRedactedCookies(cookies, input.redactText)) {
        const key = `${cookie.name}=${cookie.value}`;
        const existing = session.cookies.get(key);
        if (existing !== undefined) {
          if (
            (cookie.filled === true && existing.filled !== true) ||
            (cookie.httpOnly === true && existing.httpOnly !== true)
          ) {
            session.cookies.set(key, {
              ...existing,
              ...(cookie.filled === true ? { filled: true } : {}),
              ...(cookie.httpOnly === true ? { httpOnly: true } : {}),
            });
          }
          if (trackCoverage && !enrollCoverage(cookie.value)) return fail(recipient), false;
          continue;
        }
        if (!learn(cookie.value, trackCoverage)) return fail(recipient), false;
        session.cookies.set(key, cookie);
      }
      return true;
    },

    /** The raw values this recipient's masking knows (field values, filled secrets, cookies): main-process checks only. */
    knownValues(recipient: string): ReadonlyArray<string> | AutomationRefusal {
      const session = sessionFor(recipient);
      if (session === null) return lostRefusal(recipient);
      return [...session.values, ...[...session.cookies.values()].map((cookie) => cookie.value)];
    },

    /** The masking finalizeObservation / finalizeLogs use for this recipient. */
    masking(recipient: string): ObservationMasking | AutomationRefusal {
      const session = sessionFor(recipient);
      if (session === null) return lostRefusal(recipient);
      return buildObservationMasking({
        fieldValues: [...session.values],
        cookies: [...session.cookies.values()],
        redactText: input.redactText,
        replacement: input.replacement,
      });
    },

    /**
     * Admits a finished result's slots (observationSlots / logsSlots) for delivery: contiguous check against the
     * tail, prefix projection and the coverage rule; it may replace slots. Refused: nothing is recorded and the
     * result must not be sent.
     */
    admit(recipient: string, slots: ReadonlyArray<Slot>): Delivery | AutomationRefusal {
      const session = sessionFor(recipient);
      if (session === null) return lostRefusal(recipient);
      const masking = this.masking(recipient) as ObservationMasking;
      const mask = (text: string) => masking.redactText(masking.maskDynamic(text));
      const rawTail = session.tail;
      const tail =
        input.replacement.length > 0 && rawTail.endsWith(input.replacement) ? `${rawTail} ` : rawTail;
      const tailChars = Math.max(TAIL_CHARS, masking.lookahead);
      const tailSlot: Slot = { get: () => tail, set: () => undefined, max: Infinity, readOnly: true };
      maskAcrossSlots([tailSlot, ...slots], mask, input.replacement);

      // Prefix projection: one P3-V pass over every candidate token, padded, one per line.
      const tokens = [...new Set(slots.flatMap((slot) => slot.get().split(/\s+/u)).filter((token) => token.length >= MIN_FRAGMENT))];
      if (tokens.length > 0) {
        const flagged = new Set<string>();
        for (const padding of PROJECTION_PADDING) {
          const lines = tokens.map((token) => token + padding);
          const redacted = input.redactText(lines.join("\n")).split("\n");
          if (redacted.length !== lines.length) {
            tokens.forEach((token) => flagged.add(token));
            break;
          }
          redacted.forEach((line, index) => {
            if (!line.startsWith(tokens[index] as string)) flagged.add(tokens[index] as string);
          });
        }
        if (flagged.size > 0)
          for (const slot of slots)
            slot.set(
              slot
                .get()
                .split(/(\s+)/u)
                .map((part) => (flagged.has(part) ? input.replacement : part))
                .join(""),
            );
      }

      // Coverage: tentative marks first; a completed form refuses the whole delivery.
      const pending = new Map<string, Uint8Array>();
      const fragments = new Set(slots.flatMap((slot) => fragmentTokens(slot.get())));
      for (const [form, covered] of session.coverage) {
        if (covered.every((bit) => bit === 1)) continue;
        const next = cover(form, covered, fragments);
        if (next === undefined) continue;
        if (next.every((bit) => bit === 1))
          return refusal("redaction_refused", "This page text together with text already sent would reveal a protected value.");
        pending.set(form, next);
      }
      for (const [form, next] of pending) session.coverage.set(form, next);
      for (const fragment of fragments) {
        if (session.history.has(fragment)) continue;
        if (session.history.size >= limits.maxHistoryTokens || session.historyChars + fragment.length > limits.maxHistoryChars) {
          session.historyComplete = false;
          break;
        }
        session.history.add(fragment);
        session.historyChars += fragment.length;
      }
      const replacement = input.replacement;
      const prefix: number[] = Array.from({ length: replacement.length }, () => 0);
      for (let i = 1, matched = 0; i < replacement.length; i++) {
        while (matched > 0 && replacement[i] !== replacement[matched]) matched = prefix[matched - 1] ?? 0;
        if (replacement[i] === replacement[matched]) matched++;
        prefix[i] = matched;
      }
      const tailParts: string[] = [];
      let matched = 0;
      const append = (value: string): void => {
        tailParts.push(value);
        if (replacement.length === 0) return;
        for (let i = 0; i < value.length; i++) {
          while (matched > 0 && (matched === replacement.length || value[i] !== replacement[matched])) matched = prefix[matched - 1] ?? 0;
          if (value[i] === replacement[matched]) matched++;
        }
      };
      append(tail);
      for (const slot of slots) {
        const value = slot.get();
        if (replacement.length > 0 && matched === replacement.length && value.length > 0) append(" ");
        append(value);
      }
      if (replacement.length > 0 && matched === replacement.length) append(" ");
      session.tail = tailParts.join("").slice(-tailChars);
      session.seq += 1;
      return { recipient, seq: session.seq, historyReset: session.seq === 1 };
    },

    /** The thread is gone: drop its session; its id is never served again in this process. */
    forget(recipient: string): void {
      sessions.delete(recipient);
      lost.add(recipient);
    },
  };
}
