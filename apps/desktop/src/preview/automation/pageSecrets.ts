// Dynamic secret masking for the automation port: the values the page currently holds in sensitive fields, and the
// tab's cookie values, masked wherever they appear in text leaving the port (P3-S sign-off blocker 1).
// Lifted from GOAT v1 apps/server/src/preview/pageSecrets.ts @ 916b5ccc1b2 (MIT), adapted: only the pure parts are
// kept, verbatim: MASKED_VALUE (:21), dottedSpans (:84-94), maskSecrets (:96-97), protectedNumbers (:104-110),
// redactValue (:117-146), dottedPattern (:361-385). Dropped: the Playwright readers (frameUrls, tabCookies,
// rememberSecret, openReaders), which P3-B's implementation replaces with CDP reads behind the port, and v1's
// ServerBrowserOperationError (a plain Error with v1's message here).
// GOAT 2 change in dottedPattern (review FAIL on 937f254, P1-3): v1 matched values shorter than four characters only
// as whole words, so "prefix123suffix" kept a sensitive "123"; here every known value masks wherever it stands
// (over-masking ordinary text that contains a short secret, never under-masking).
// GOAT 2 change in dottedPattern (review FAIL on 9696e78, P1-4): each value is also matched URL-encoded and
// form-encoded (the encodings v1 secretForms.ts encodedForms already applies to filled secrets), so "zebra 42!" is
// masked as "zebra%2042!" and "zebra+42%21" too.
// GOAT 2 change (review FAIL on 34e16bd, P1-4): percent escapes match in either hex case ("%2f" and "%2F"), each
// encoding is built on its own (one that throws no longer drops the others), and a value with an unpaired surrogate is
// also matched in its well-formed form (U+FFFD), which is how an encoder or a page writes it back.
import { redactCookieValues, type Span } from "./cookieValues.ts";
import { playwrightQuoted } from "./secretForms.ts";

export const MASKED_VALUE = "••••••••";

/** A cookie value, or a secret GOAT filled, which masks as a substring wherever it stands. */
export type Cookie = { readonly name: string; readonly value: string; readonly filled?: boolean };
export type Cookies = ReadonlyArray<Cookie>;

const VALUE_TOO_LONG = "A private field holds a value too long to mask.";

/** Where field values show, as dots; found with the other secrets so neither splits the other. */
const dottedSpans = (
  text: string,
  dotted: RegExp,
  offset = 0,
  kept = (_: number, __: number) => false,
) =>
  [...text.matchAll(dotted)].flatMap(({ index, 0: match }): Array<Span> =>
    kept(index, index + match.length)
      ? []
      : [[offset + index, offset + index + match.length, MASKED_VALUE]],
  );

export const maskSecrets = (dotted: RegExp | undefined, cookies: Cookies) => (text: string) =>
  redactCookieValues(text, cookies, dotted ? dottedSpans(text, dotted) : []);

/**
 * The numbers a page script gets from masked fields that hold digits (a one-time code, a phone or
 * card number): `Number()` of their digits, which drops separators and leading zeros and rounds
 * past 2^53 exactly as the page's own conversion does.
 */
export const protectedNumbers = (values: ReadonlyArray<string>): ReadonlySet<number> =>
  new Set(
    values.flatMap((value) => {
      const digits = value.replace(/\D/g, "");
      return /^[\d\s+().-]+$/.test(value) && digits.length > 0 ? [Number(digits)] : [];
    }),
  );

/**
 * Masks every string in an evaluation result, object keys included: all of it is the page's. A
 * number, or a run of digits in a string, equal to a masked field's numeric form is masked too;
 * this applies to evaluation results only, so short codes never mask ordinary page text.
 */
export const redactValue = (
  value: unknown,
  mask: (text: string) => string,
  numbers: ReadonlySet<number> = new Set(),
): unknown => {
  const text = (each: string) =>
    numbers.size === 0
      ? mask(each)
      : mask(each).replace(/\d+(?:\.\d+)?(?:e[+-]?\d+)?/gi, (token) =>
          numbers.has(Number(token)) ? MASKED_VALUE : token,
        );
  if (typeof value === "string") return text(value);
  if ((typeof value === "number" || typeof value === "bigint") && numbers.has(Number(value)))
    return MASKED_VALUE;
  if (Array.isArray(value)) return value.map((each) => redactValue(each, mask, numbers));
  if (value === null || typeof value !== "object") return value;
  // Two keys that mask alike both stay, the later one numbered.
  const entries = new Map<string, unknown>();
  for (const [key, each] of Object.entries(value)) {
    const masked = text(key);
    let name = masked;
    for (let copy = 2; entries.has(name); copy++) name = `${masked} (${copy})`;
    entries.set(name, redactValue(each, mask, numbers));
  }
  return Object.fromEntries(entries);
};

/** Short values need word boundaries to avoid masking unrelated text. */
export const dottedPattern = (values: ReadonlyArray<string>) => {
  const sources = values
    .flatMap((value) => {
      const json = JSON.stringify(value).slice(1, -1);
      const quoted = playwrightQuoted(value);
      const wellFormed = value.toWellFormed();
      const encoders: ReadonlyArray<(text: string) => string> = [
        encodeURIComponent,
        encodeURI,
        (text) => new URLSearchParams({ v: text }).toString().slice(2),
      ];
      const encoded = [value, wellFormed].flatMap((text) =>
        encoders.flatMap((encode) => {
          try {
            return [encode(text)];
          } catch {
            // An unpaired surrogate has no URL form; its well-formed variant above has one.
            return [];
          }
        }),
      );
      const forms = [value, wellFormed, json, quoted, ...encoded].flatMap((form) => [form, form.replaceAll("'", "''")]);
      return [...new Set(forms)].map((form) => ({ form, word: false }));
    })
    // Longest first, so a form inside another never leaves the rest showing.
    .toSorted((a, b) => b.form.length - a.form.length)
    .map(({ form, word }) => {
      // Percent escapes in either hex case: "%2F" also matches "%2f" and "%2F" written by another encoder.
      const literal = form
        .replace(/[.*+?^${}()|[\]\\]/g, "\\$&")
        .replace(/%([0-9A-Fa-f])([0-9A-Fa-f])/g, (_, high: string, low: string) =>
          `%[${high.toLowerCase()}${high.toUpperCase()}][${low.toLowerCase()}${low.toUpperCase()}]`,
        );
      return word ? `(?<![\\p{L}\\p{N}_])${literal}(?![\\p{L}\\p{N}_])` : literal;
    });
  if (sources.length === 0) return undefined;
  const pattern = new RegExp(sources.join("|"), "gu");
  try {
    // Force regex compilation for one-byte and two-byte strings now; size errors name every value.
    pattern.test("");
    pattern.test("\u2022");
  } catch {
    throw new Error(VALUE_TOO_LONG);
  }
  return pattern;
};
