// The P3-B redaction delivery session (agreed with P3-S, 2026-11-30): the cross-call fence for page text sent to one
// model conversation. Every observe() / logs() (and later read / fetch / evaluate) result is admitted here before it
// leaves the port. Recipient = ref.threadId, shared by all of that thread's tabs and calls. Secrets and history stay
// in P3-B memory; the host gets only Delivery metadata.
//
// Per recipient the session keeps:
// - the union of its tabs' dynamic secrets (sensitive field values seen, values GOAT filled, cookies), so tab B's
//   text is masked with tab A's secrets;
// - the delivered tail (last TAIL_CHARS characters): a new delivery is checked joined to it, so a value split at a
//   call boundary is caught (contiguous rule);
// - a coverage map per secret form (value, JSON, URL- and form-encoded, digits of a numeric value; compared in lower
//   case) for values of COVERAGE_MIN_VALUE (3) characters or more: every delivered whole token of 3 or more characters
//   (whitespace- or punctuation-delimited; numeric spellings normalised) that is a substring of a form marks the
//   positions it covers. A delivery that would complete a form's coverage is refused redaction_refused, and nothing
//   of it is recorded (non-adjacent rule);
// - P3-V prefix projection: a token that P3-V would redact once padded (token + 64 letters or digits) is masked.
// A value learned after text was delivered starts its coverage from the distinct tokens already delivered (bounded;
// once that history is incomplete, learning a new value fails closed). Caps (recipients, values, value sizes, forms)
// are checked before encoding and fail closed: that recipient answers redaction_history_lost from then on, in this
// desktop process.
//
// Restart (owner decision 2026-11-30, option A): sessions live in memory only (no secrets at rest). After a desktop
// restart a recipient's session starts empty; its first delivery in the process carries historyReset, and tabs
// restored at start are observed strict until they navigate or reload (finalizeObservation strict).
//
// Accepted residuals (docs/parity/goat2-browser-differences.md): fragments under 3 characters; a page that
// re-encodes a secret itself; a fragment delivered before a desktop restart combined with one after.
import { type AutomationRefusal, refusal } from "./AutomationPort.ts";
import { buildObservationMasking, maskAcrossSlots, type ObservationMasking, type Slot } from "./Observation.ts";
import type { Cookies } from "./pageSecrets.ts";

export const TAIL_CHARS = 4096;
/** Values (and forms) of 3 characters or more are tracked (P3-S recheck of 13dc2f5: 4- and 5-character values too). */
export const COVERAGE_MIN_VALUE = 3;
/** Minimum cookie value length eligible for thread-wide coverage refusal (BD-216: excludes locale/currency/theme cookies). */
export const COVERAGE_MIN_COOKIE_VALUE = 12;
export const MIN_FRAGMENT = 3;
const PROJECTION_PADDING = ["A".repeat(64), "0".repeat(64)];

const MIN_COOKIE_UNIQUE_CHARS = 6;
const MIN_COOKIE_ENTROPY_BITS = 2.5;
const MIN_NON_HTTPONLY_COOKIE_ENTROPY_BITS = 3.0;
const LOW_ENTROPY_COVERAGE_TOKENS: ReadonlySet<string> = new Set(["on", "off", "true", "false", "yes", "no"]);
const UI_PREFERENCE_COOKIE_NAME =
  /^(?:theme|mdn[-_]?theme|color[-_]?(?:scheme|mode)|dark[-_]?mode|lang|language|locale|preferred[-_]?locale|i18n[-_]?prefs?|lc-[a-z0-9_-]+|currency|timezone|tz|region|country|skin|layout|view|sort|consent|cookie[-_]?consent|optanon[-_]?consent|gdpr|ccpa|euconsent|sp-cdn|csm-hit|ab[-_]?test|pref|prefs|ui[-_]?prefs?|font[-_]?size|sidebar|banner|dismissed|_ga(?:_[a-z0-9]+)?|_gid|_gat|_fbp|_gcl_[a-z]+)$/i;
const SECRET_COOKIE_NAME =
  /token|secret|passw|credential|authoriz|^auth$|api[-_]?key|csrf|xsrf|otp|cvc|cvv|^sid$|(?:^|[._-])sid$|(?:^|[._-])(?:[a-z0-9]*sess(?:ion)?(?:[-_.]?(?:id|key|token|secret|auth|hash|sig|cookie))?)$/i;

function shannonEntropy(value: string): number {
  if (value.length === 0) return 0;
  const counts = new Map<string, number>();
  for (const ch of value) counts.set(ch, (counts.get(ch) ?? 0) + 1);
  let entropy = 0;
  for (const count of counts.values()) {
    const p = count / value.length;
    entropy -= p * Math.log2(p);
  }
  return entropy;
}

function isLowEntropyPreferenceValue(value: string): boolean {
  const trimmed = value.trim();
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(trimmed.toLowerCase())) return true;
  if (new Set(value).size < MIN_COOKIE_UNIQUE_CHARS) return true;
  if (shannonEntropy(value) < MIN_COOKIE_ENTROPY_BITS) return true;
  // IANA timezone (e.g. "America/Los_Angeles", "Asia/Seoul")
  if (/^[A-Za-z_]+\/[A-Za-z_]+(?:\/[A-Za-z_]+)?$/.test(trimmed)) return true;
  // Locale / Accept-Language list (e.g. "en-US,en;q=0.9,ko;q=0.8")
  if (/^[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:[,;]\s*[a-z]{2,3}(?:[-_][A-Za-z]{2,4})?(?:;q=[01](?:\.\d+)?)?)*$/i.test(trimmed)) return true;
  // Pure lowercase alphabetic slug/phrase with no digits (e.g. "default-light-theme", "os-default-mode")
  if (/^[a-z][a-z\s._:/,;=-]*$/.test(trimmed)) return true;
  // Packed UI key=value settings where every individual sub-value is shorter than COVERAGE_MIN_COOKIE_VALUE
  if (trimmed.includes("=") && /[&;]/.test(trimmed)) {
    const parts = trimmed.split(/[&;]+/).filter(Boolean);
    if (
      parts.length >= 2 &&
      parts.every((part) => {
        const eq = part.indexOf("=");
        return eq > 0 && part.slice(eq + 1).length < COVERAGE_MIN_COOKIE_VALUE;
      })
    ) {
      return true;
    }
  }
  return false;
}

export function shouldTrackValueCoverage(value: string): boolean {
  const trimmed = value.trim();
  if (trimmed.length < COVERAGE_MIN_VALUE) return false;
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(trimmed.toLowerCase())) return false;
  return true;
}

/**
 * Decides whether a cookie belongs in thread-wide coverage refusal (BD-216).
 * Excludes short (<12 chars), low-entropy, and non-HttpOnly UI preference/consent/analytics cookies
 * while keeping real high-entropy session cookies, HttpOnly cookies, CSRF tokens, and filled secrets fail-closed.
 */
export function shouldTrackCookieCoverage(cookie: Cookies[number]): boolean {
  if (cookie.filled === true) return shouldTrackValueCoverage(cookie.value);
  const value = cookie.value;
  if (value.length < COVERAGE_MIN_COOKIE_VALUE) return false;
  if (LOW_ENTROPY_COVERAGE_TOKENS.has(value.trim().toLowerCase())) return false;
  // HttpOnly cookies (>= 12 chars) are server-owned session/auth state and stay strictly fail-closed.
  if (cookie.httpOnly === true) return true;
  const uniqueChars = new Set(value).size;
  const entropy = shannonEntropy(value);
  if (uniqueChars < MIN_COOKIE_UNIQUE_CHARS || entropy < MIN_COOKIE_ENTROPY_BITS) return false;
  const secretNamed = SECRET_COOKIE_NAME.test(cookie.name);
  if (!secretNamed && UI_PREFERENCE_COOKIE_NAME.test(cookie.name)) return false;
  if (!secretNamed && isLowEntropyPreferenceValue(value)) return false;
  if (cookie.httpOnly === false && !secretNamed && entropy < MIN_NON_HTTPONLY_COOKIE_ENTROPY_BITS) return false;
  return true;
}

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
  maxValues: 512,
  maxForms: 4096,
  maxValueChars: 16_384,
  maxTotalValueChars: 262_144,
  maxHistoryTokens: 100_000,
  maxHistoryChars: 4_000_000,
};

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
    // Whole word, URL parts (so "q=zebra%2f42" yields "zebra%2f42"), and letter/digit runs.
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
  readonly cookies: Map<string, Cookies[number]>;
  /** Raw values whose coverageForms have been enrolled in session.coverage (prevents untracked entries from blocking later enrollment). */
  readonly coverageEnrolled: Set<string>;
  valueChars: number;
  /** form -> covered positions. */
  readonly coverage: Map<string, Uint8Array>;
  /** Distinct tokens already delivered (lower case), to seed a later value's coverage. */
  readonly history: Set<string>;
  historyChars: number;
  /** false once a delivered token could not be kept: a value learned afterwards cannot be checked (fail closed). */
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
        coverageEnrolled: new Set(),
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
    /**
     * Adds secrets a tab of this recipient holds or GOAT filled. false: a cap was hit and the recipient is lost.
     * Closing a tab does not remove anything here: the union and history belong to the thread (P3-S, 2026-11-30).
     */
    remember(
      recipient: string,
      values: ReadonlyArray<string>,
      cookies: Cookies = [],
      options?: { readonly selectLabels?: ReadonlyArray<string> },
    ): boolean {
      const session = sessionFor(recipient);
      if (session === null) return false;
      // Every cap is checked before the value is encoded or anything is allocated for it.
      const enrollCoverage = (value: string): boolean => {
        if (session.coverageEnrolled.has(value)) return true;
        for (const form of coverageForms(value)) {
          if (session.coverage.has(form)) continue;
          if (session.coverage.size >= limits.maxForms) return false;
          // A value learned after text was delivered: its coverage starts from that text, or fails closed when the
          // history is incomplete.
          if (session.history.size > 0 && !session.historyComplete) return false;
          const covered = new Uint8Array(form.length);
          session.coverage.set(form, cover(form, covered, session.history) ?? covered);
        }
        session.coverageEnrolled.add(value);
        return true;
      };
      const learn = (value: string, trackCoverage: boolean): boolean => {
        if (value.length > limits.maxValueChars || session.valueChars + value.length > limits.maxTotalValueChars) return false;
        if (session.values.size + session.cookies.size >= limits.maxValues) return false;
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
      for (const cookie of cookies) {
        const key = `${cookie.name}=${cookie.value}`;
        const existing = session.cookies.get(key);
        if (existing !== undefined) {
          const filled = existing.filled === true || cookie.filled === true;
          const httpOnly = existing.httpOnly === true || cookie.httpOnly === true;
          const merged: Cookies[number] = {
            ...existing,
            ...(filled ? { filled: true } : {}),
            ...(httpOnly ? { httpOnly: true } : {}),
          };
          if (merged.filled !== existing.filled || merged.httpOnly !== existing.httpOnly) {
            session.cookies.set(key, merged);
          }
          if (shouldTrackCookieCoverage(merged) && !enrollCoverage(merged.value)) return fail(recipient), false;
          continue;
        }
        if (!learn(cookie.value, shouldTrackCookieCoverage(cookie))) return fail(recipient), false;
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
      let nextTail = tail;
      for (const slot of slots) {
        const value = slot.get();
        if (input.replacement.length > 0 && nextTail.endsWith(input.replacement) && value.length > 0) {
          nextTail += " ";
        }
        nextTail += value;
      }
      if (input.replacement.length > 0 && nextTail.endsWith(input.replacement)) {
        nextTail += " ";
      }
      session.tail = nextTail.slice(-tailChars);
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
