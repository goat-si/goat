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
//   case) for values of COVERAGE_MIN_VALUE characters or more: every delivered whole token of 3 or more characters
//   (whitespace- or punctuation-delimited; numeric spellings normalised) that is a substring of a form marks the
//   positions it covers. A delivery that would complete a form's coverage is refused redaction_refused, and nothing
//   of it is recorded (non-adjacent rule);
// - P3-V prefix projection: a token that P3-V would redact once padded (token + 64 letters or digits) is masked.
// Caps (recipients, values, forms) fail closed: that recipient answers redaction_history_lost from then on, in this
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
export const COVERAGE_MIN_VALUE = 6;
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
}

export const DEFAULT_DELIVERY_LIMITS: DeliveryLimits = { maxRecipients: 512, maxValues: 512, maxForms: 4096 };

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
  /** form -> covered positions. */
  readonly coverage: Map<string, Uint8Array>;
  tail: string;
  seq: number;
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
      session = { values: new Set(), cookies: new Map(), coverage: new Map(), tail: "", seq: 0 };
      sessions.set(recipient, session);
    }
    return session;
  };
  const fail = (recipient: string) => {
    lost.add(recipient);
    sessions.delete(recipient);
  };

  return {
    /** Adds secrets a tab of this recipient holds or GOAT filled. false: a cap was hit and the recipient is lost. */
    remember(recipient: string, values: ReadonlyArray<string>, cookies: Cookies = []): boolean {
      const session = sessionFor(recipient);
      if (session === null) return false;
      for (const value of values) if (value !== "") session.values.add(value);
      for (const cookie of cookies) session.cookies.set(`${cookie.name}=${cookie.value}`, cookie);
      if (session.values.size + session.cookies.size > limits.maxValues) {
        fail(recipient);
        return false;
      }
      for (const value of [...session.values, ...[...session.cookies.values()].map((cookie) => cookie.value)])
        for (const form of coverageForms(value)) if (!session.coverage.has(form)) session.coverage.set(form, new Uint8Array(form.length));
      if (session.coverage.size > limits.maxForms) {
        fail(recipient);
        return false;
      }
      return true;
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
      const tail = session.tail;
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
        let next: Uint8Array | undefined;
        for (const fragment of fragments) {
          if (fragment.length > form.length) continue;
          for (let at = form.indexOf(fragment); at !== -1; at = form.indexOf(fragment, at + 1)) {
            next ??= covered.slice();
            next.fill(1, at, at + fragment.length);
          }
        }
        if (next === undefined) continue;
        if (next.every((bit) => bit === 1))
          return refusal("redaction_refused", "This page text together with text already sent would reveal a protected value.");
        pending.set(form, next);
      }
      for (const [form, next] of pending) session.coverage.set(form, next);
      session.tail = (tail + slots.map((slot) => slot.get()).join("")).slice(-TAIL_CHARS);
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
