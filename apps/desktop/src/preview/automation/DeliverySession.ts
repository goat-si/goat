// The P3-B redaction delivery session (agreed with P3-S, 2026-11-30): the cross-call fence for page text sent to one
// model conversation. Every observe() / logs() / read / fetch / evaluate result is admitted here before it leaves the
// port. Recipient = ref.threadId, shared by all of that thread's tabs and calls. Secrets and history stay in P3-B
// memory; the host gets only Delivery metadata.
//
// Two-tier secret memory per recipient:
// - Tier 1 (protected, never evicted): sensitive DOM field values and user-entered filledSecrets (`filled: true`).
//   Caps (recipients, values, value sizes, forms, incomplete history) remain strictly fail-closed (`redaction_history_lost`).
// - Tier 2 (scoped ambient cookies): eligible auth/session/CSRF/high-entropy/HttpOnly cookies (filtered by
//   `shouldRedactCookie` so locale/currency/boolean/city/domain/analytics/consent cookies neither shred public text nor
//   bloat memory). Under cap pressure, rotated, closed-tab, and least-recently-seen stale ambient cookies evict cleanly
//   without touching Tier 1 secrets or bricking multi-site browsing, while single oversized cookies still fail closed.
//
// Restart (owner decision 2026-11-30, option A): sessions live in memory only (no secrets at rest).
import { type AutomationRefusal, refusal } from "./AutomationPort.ts";
import {
  COVERAGE_MIN_COOKIE_VALUE,
  COVERAGE_MIN_VALUE,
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
  maxValues: 1024,
  maxForms: 8192,
  maxValueChars: 16_384,
  maxTotalValueChars: 524_288,
  maxHistoryTokens: 250_000,
  maxHistoryChars: 10_000_000,
};

export interface RememberOptions {
  readonly selectLabels?: ReadonlyArray<string>;
  readonly tabId?: string;
  readonly origin?: string;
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

interface AmbientCookieEntry {
  cookie: Cookie;
  readonly key: string;
  readonly name: string;
  readonly origin: string;
  readonly valueChars: number;
  lastSeenSeq: number;
  rotated: boolean;
  everHadTab: boolean;
  readonly tabIds: Set<string>;
  readonly forms: string[];
}

interface Session {
  /** Tier 1: sensitive DOM field values & select labels (never evicted). */
  readonly values: Set<string>;
  /** Tier 1: user-entered filledSecrets passed as filled cookies (never evicted). */
  readonly filledCookies: Map<string, Cookie>;
  /** Tier 2: eligible ambient cookies with origin/tab/LRU metadata (evictable under pressure). */
  readonly ambientCookies: Map<string, AmbientCookieEntry>;
  /** Raw Tier 1 values enrolled in session.coverage (protected forms are never evicted). */
  readonly tier1CoverageValues: Set<string>;
  readonly protectedForms: Set<string>;
  /** Reference count of ambient cookies owning each coverage form. */
  readonly ambientFormRefs: Map<string, number>;
  valueChars: number;
  /** form -> covered positions. */
  readonly coverage: Map<string, Uint8Array>;
  /** Distinct tokens already delivered (lower case), to seed a later value's coverage. */
  readonly history: Set<string>;
  historyChars: number;
  /** false once a delivered token could not be kept: a new Tier 1 value cannot be checked (fail closed). */
  historyComplete: boolean;
  tail: string;
  seq: number;
  rememberSeq: number;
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
        filledCookies: new Map(),
        ambientCookies: new Map(),
        tier1CoverageValues: new Set(),
        protectedForms: new Set(),
        ambientFormRefs: new Map(),
        valueChars: 0,
        coverage: new Map(),
        history: new Set(),
        historyChars: 0,
        historyComplete: true,
        tail: "",
        seq: 0,
        rememberSeq: 0,
      };
      sessions.set(recipient, session);
    }
    return session;
  };
  const fail = (recipient: string) => {
    lost.add(recipient);
    sessions.delete(recipient);
  };

  const totalEntries = (session: Session): number =>
    session.values.size + session.filledCookies.size + session.ambientCookies.size;

  const removeAmbientEntry = (
    session: Session,
    entry: AmbientCookieEntry,
    keepForms?: ReadonlySet<string>,
  ): void => {
    session.ambientCookies.delete(entry.key);
    session.valueChars = Math.max(0, session.valueChars - entry.valueChars);
    for (const form of entry.forms) {
      const nextCount = (session.ambientFormRefs.get(form) ?? 1) - 1;
      if (nextCount > 0) {
        session.ambientFormRefs.set(form, nextCount);
      } else {
        session.ambientFormRefs.delete(form);
        if (!session.protectedForms.has(form) && !keepForms?.has(form)) {
          session.coverage.delete(form);
        }
      }
    }
  };

  /**
   * Picks and evicts ONLY provably closed-tab, non-HttpOnly ambient cookies (never Tier 1, never HttpOnly,
   * never current-batch, never any cookie belonging to an open or unscoped tab even if rotated). Among
   * closed-tab candidates, rotated values evict before non-rotated ones, then oldest lastSeenSeq first.
   * Returns false when nothing safe can be evicted so callers fail closed (`redaction_history_lost`).
   */
  const evictOneAmbient = (
    session: Session,
    batchSeq: number,
    keepForms?: ReadonlySet<string>,
  ): boolean => {
    let victim: AmbientCookieEntry | null = null;
    let victimRank = Number.POSITIVE_INFINITY;
    for (const entry of session.ambientCookies.values()) {
      if (entry.cookie.httpOnly === true || entry.lastSeenSeq === batchSeq) continue;
      if (!entry.everHadTab || entry.tabIds.size > 0) continue;
      const rank = entry.rotated ? 0 : 1;
      if (
        victim === null ||
        rank < victimRank ||
        (rank === victimRank && entry.lastSeenSeq < victim.lastSeenSeq)
      ) {
        victim = entry;
        victimRank = rank;
      }
    }
    if (victim === null) return false;
    removeAmbientEntry(session, victim, keepForms);
    return true;
  };

  const makeRoomFor = (
    session: Session,
    extraEntries: number,
    extraChars: number,
    extraForms: number,
    batchSeq: number,
    keepForms?: ReadonlySet<string>,
  ): boolean => {
    while (
      totalEntries(session) + extraEntries > limits.maxValues ||
      session.valueChars + extraChars > limits.maxTotalValueChars ||
      session.coverage.size + extraForms > limits.maxForms
    ) {
      if (!evictOneAmbient(session, batchSeq, keepForms)) return false;
    }
    return true;
  };

  return {
    /** True when this recipient's redaction memory has been permanently invalidated. */
    isLost(recipient: string): boolean {
      return lost.has(recipient);
    },

    /** Marks a closed tab so its ambient cookies become first-priority eviction candidates under cap pressure. */
    onTabClosed(recipient: string, tabId: string): void {
      const session = sessions.get(recipient);
      if (!session) return;
      for (const entry of session.ambientCookies.values()) {
        entry.tabIds.delete(tabId);
      }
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
      const batchSeq = (session.rememberSeq += 1);
      const origin = options?.origin ?? "*";
      const tabId = options?.tabId;

      const enrollTier1Coverage = (value: string): boolean => {
        if (session.tier1CoverageValues.has(value)) return true;
        const forms = coverageForms(value);
        const keepForms = new Set(forms);
        const newForms = forms.filter((form) => !session.coverage.has(form));
        if (newForms.length > 0 && session.history.size > 0 && !session.historyComplete) return false;
        if (!makeRoomFor(session, 0, 0, newForms.length, batchSeq, keepForms)) return false;
        if (forms.some((form) => !session.coverage.has(form)) && session.history.size > 0 && !session.historyComplete) {
          return false;
        }
        for (const form of forms) {
          session.protectedForms.add(form);
          if (session.coverage.has(form)) continue;
          const covered = new Uint8Array(form.length);
          session.coverage.set(form, cover(form, covered, session.history) ?? covered);
        }
        session.tier1CoverageValues.add(value);
        return true;
      };

      const learnTier1 = (value: string, trackCoverage: boolean): boolean => {
        if (value.length > limits.maxValueChars) return false;
        const keepForms = trackCoverage ? new Set(coverageForms(value)) : undefined;
        if (!makeRoomFor(session, 1, value.length, 0, batchSeq, keepForms)) return false;
        session.valueChars += value.length;
        return trackCoverage ? enrollTier1Coverage(value) : true;
      };

      for (const value of values) {
        if (value === "") continue;
        const trackCoverage = shouldTrackValueCoverage(value);
        if (session.values.has(value)) {
          if (trackCoverage && !enrollTier1Coverage(value)) return fail(recipient), false;
          continue;
        }
        if (!learnTier1(value, trackCoverage)) return fail(recipient), false;
        session.values.add(value);
      }

      for (const label of options?.selectLabels ?? []) {
        if (label === "" || session.values.has(label)) continue;
        if (!learnTier1(label, false)) return fail(recipient), false;
        session.values.add(label);
      }

      for (const cookie of cookies) {
        if (!shouldRedactCookie(cookie, input.redactText)) continue;
        const key = `${cookie.name}=${cookie.value}`;

        // Tier 1: user-entered filledSecrets passed as cookies (never evicted, strictly fail-closed).
        if (cookie.filled === true) {
          const trackFilledCoverage = shouldTrackValueCoverage(cookie.value);
          const keepFilledForms = trackFilledCoverage ? new Set(coverageForms(cookie.value)) : undefined;
          const existingAmbient = session.ambientCookies.get(key);
          if (existingAmbient !== undefined) removeAmbientEntry(session, existingAmbient, keepFilledForms);
          const existingFilled = session.filledCookies.get(key);
          if (existingFilled !== undefined) {
            if (cookie.httpOnly === true && existingFilled.httpOnly !== true) {
              session.filledCookies.set(key, { ...existingFilled, httpOnly: true });
            }
            if (trackFilledCoverage && !enrollTier1Coverage(cookie.value)) {
              return fail(recipient), false;
            }
            continue;
          }
          if (!learnTier1(cookie.value, trackFilledCoverage)) return fail(recipient), false;
          session.filledCookies.set(key, cookie);
          continue;
        }

        // Already protected as a Tier 1 filled cookie: keep Tier 1 status.
        const existingFilled = session.filledCookies.get(key);
        if (existingFilled !== undefined) {
          if (cookie.httpOnly === true && existingFilled.httpOnly !== true) {
            session.filledCookies.set(key, { ...existingFilled, httpOnly: true });
          }
          continue;
        }

        // Single oversized cookie (> maxValueChars) fails closed.
        if (cookie.value.length > limits.maxValueChars) return fail(recipient), false;

        // Mark older ambient values of the same (origin, cookie.name) as rotated so they evict first.
        for (const prior of session.ambientCookies.values()) {
          if (prior.key !== key && prior.origin === origin && prior.name === cookie.name) {
            prior.rotated = true;
          }
        }

        const existingAmbient = session.ambientCookies.get(key);
        if (existingAmbient !== undefined) {
          existingAmbient.lastSeenSeq = batchSeq;
          existingAmbient.rotated = false;
          if (tabId !== undefined) {
            existingAmbient.everHadTab = true;
            existingAmbient.tabIds.add(tabId);
          }
          if (cookie.httpOnly === true && existingAmbient.cookie.httpOnly !== true) {
            existingAmbient.cookie = { ...existingAmbient.cookie, httpOnly: true };
          }
          continue;
        }

        const forms = shouldTrackCookieCoverage(cookie, input.redactText) ? coverageForms(cookie.value) : [];
        const keepForms = forms.length > 0 ? new Set(forms) : undefined;
        const newFormsCount = forms.filter((form) => !session.coverage.has(form)).length;
        // Fail closed on incomplete delivered-token history for every newly enrolled coverage value (Tier 1 & Tier 2).
        if (newFormsCount > 0 && session.history.size > 0 && !session.historyComplete) {
          return fail(recipient), false;
        }
        if (!makeRoomFor(session, 1, cookie.value.length, newFormsCount, batchSeq, keepForms)) {
          return fail(recipient), false;
        }
        // Post-eviction re-check: never enroll missing coverage forms against incomplete history.
        if (forms.some((form) => !session.coverage.has(form)) && session.history.size > 0 && !session.historyComplete) {
          return fail(recipient), false;
        }
        session.valueChars += cookie.value.length;
        const enrolledForms: string[] = [];
        for (const form of forms) {
          if (!session.coverage.has(form)) {
            const covered = new Uint8Array(form.length);
            session.coverage.set(form, cover(form, covered, session.history) ?? covered);
          }
          session.ambientFormRefs.set(form, (session.ambientFormRefs.get(form) ?? 0) + 1);
          enrolledForms.push(form);
        }
        session.ambientCookies.set(key, {
          cookie,
          key,
          name: cookie.name,
          origin,
          valueChars: cookie.value.length,
          lastSeenSeq: batchSeq,
          rotated: false,
          everHadTab: tabId !== undefined,
          tabIds: tabId !== undefined ? new Set([tabId]) : new Set(),
          forms: enrolledForms,
        });
      }
      return true;
    },

    /** The raw values this recipient's masking knows (field values, filled secrets, cookies): main-process checks only. */
    knownValues(recipient: string): ReadonlyArray<string> | AutomationRefusal {
      const session = sessionFor(recipient);
      if (session === null) return lostRefusal(recipient);
      return [
        ...session.values,
        ...[...session.filledCookies.values()].map((cookie) => cookie.value),
        ...[...session.ambientCookies.values()].map((entry) => entry.cookie.value),
      ];
    },

    /** The masking finalizeObservation / finalizeLogs use for this recipient. */
    masking(recipient: string): ObservationMasking | AutomationRefusal {
      const session = sessionFor(recipient);
      if (session === null) return lostRefusal(recipient);
      return buildObservationMasking({
        fieldValues: [...session.values],
        cookies: [
          ...session.filledCookies.values(),
          ...[...session.ambientCookies.values()].map((entry) => entry.cookie),
        ],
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
